//! Permissionless partial liquidation, the insurance fund and bad debt.
//!
//! Anyone may liquidate an account whose equity, with the market priced at
//! the median of book mid, index and last trade, is below maintenance
//! margin. Its orders in that market are cancelled and half its position
//! (at least one lot) is closed into the book, only against orders within
//! a band of the index; what the book cannot take, the LP vault takes at
//! the band edge if it was passed and stays healthy. A fee on the closed
//! notional, capped at what the account still holds, goes half to the
//! liquidator and half to the insurance fund.
//!
//! An account left flat with negative collateral is bad debt: the
//! insurance fund covers it first, then the LP vault's free collateral.
//! Anything beyond both stays on the account as a visible deficit; there is
//! no auto-deleveraging.

use pinocchio::{error::ProgramError, AccountView, Address, ProgramResult};

use crate::{
    book::{BookSide, ASK, BID},
    checkpoint::{load_checkpoint_mut, mark_user_dirty},
    custody,
    error::Error,
    funding,
    market::{self, check_pages, load_ring},
    risk,
    state::*,
    trade::{self, mark_dirty, void_old_epoch, MAX_FILLS},
};

pub const LIQUIDATION_FEE_BPS: u16 = 100;

/// Half the maintenance margin of `index`: closing a position that just
/// crossed maintenance inside this band leaves it solvent before fees.
pub fn band(index: i64, maintenance_bps: u16) -> i64 {
    (i128::from(index) * i128::from(maintenance_bps) / (2 * risk::BPS)) as i64
}

/// The LP vault's backstop price: the band edge on the side that favours
/// the vault, rounded inward to the tick.
pub fn backstop_price(index: i64, band: i64, tick: i64, taker_side: u8) -> i64 {
    if taker_side == ASK {
        let edge = index - band;
        (edge + tick - 1) / tick * tick
    } else {
        (index + band) / tick * tick
    }
}

fn shift(from: &mut UserAccount, to: &mut UserAccount, amount: i128) -> Result<(), Error> {
    from.collateral = risk::to_i64(i128::from(from.collateral) - amount)?;
    to.collateral = risk::to_i64(i128::from(to.collateral) + amount)?;
    Ok(())
}

/// 21 `Liquidate` (rollup, permissionless): `[liquidator (s), exchange,
/// checkpoint (w), price_board, market (w), fill_ring (w), target user
/// (w), target receipt, target ticket, liquidator user (w), insurance user
/// (w), bid pages (w) x4, ask pages (w) x4]`, then optionally the LP vault's
/// user account (w) as backstop and second bad-debt payer.
///
/// Refuses while maker fills wait in the ring (they may change the
/// target's position): send `ConsumeEvents` first in the same transaction.
pub fn liquidate(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [liquidator, exchange, checkpoint, board, market_view, ring_view, target_view, target_receipt, target_ticket, liquidator_view, insurance_view, rest @ ..] =
        accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    if !liquidator.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    let state = load_exchange(exchange, program_id)?;
    let ckpt = load_checkpoint_mut(checkpoint, program_id)?;
    let board = load::<PriceBoard, 1>(board, &[PRICE_BOARD_SEED], program_id, false)?;
    let m = market::load_market_mut(market_view, program_id)?;
    if m.checkpoint_lock != 0 || ckpt.in_progress != 0 {
        return Err(Error::CheckpointInProgress.into());
    }
    if m.mode >= MODE_HALTED {
        return Err(Error::MarketHalted.into());
    }
    if m.events_pushed != m.events_consumed {
        return Err(Error::EventsPending.into());
    }
    let pages = rest
        .get(..2 * BOOK_PAGES_PER_SIDE)
        .ok_or(ProgramError::NotEnoughAccountKeys)?;
    let market_key = *market_view.address();
    let ring = load_ring(ring_view, program_id, &market_key, m)?;
    check_pages(pages, program_id, &market_key, m)?;
    let (bids, asks) = pages.split_at(BOOK_PAGES_PER_SIDE);

    let owner = cast::<UserAccount>(bytes(target_view))?.owner;
    let me = liquidator.address().to_bytes();
    let insurance_owner = fund_owner(FUND_INSURANCE, program_id).to_bytes();
    let lp_owner = fund_owner(FUND_LP_VAULT, program_id).to_bytes();
    if owner == me || owner == insurance_owner {
        return Err(Error::InvalidAccount.into());
    }
    let target = custody::load_user(
        program_id,
        &owner,
        target_view,
        target_receipt,
        target_ticket,
    )?;
    let rewarded = load_mut::<UserAccount, 2>(liquidator_view, &[USER_SEED, &me], program_id)?;
    let insurance =
        load_mut::<UserAccount, 2>(insurance_view, &[USER_SEED, &insurance_owner], program_id)?;
    let mut vault = match rest.get(2 * BOOK_PAGES_PER_SIDE) {
        // The vault cannot back its own liquidation.
        Some(_) if owner == lp_owner => return Err(Error::InvalidAccount.into()),
        Some(view) => Some(load_mut::<UserAccount, 2>(
            view,
            &[USER_SEED, &lp_owner],
            program_id,
        )?),
        None => None,
    };
    let slot = *risk::price_slot(board, m.index)?;
    let now = now()?;
    let mut acted = false;

    if let Some(i) = target
        .slot(m.index)
        .filter(|&i| target.positions[i].base != 0)
    {
        let (best_bid, best_ask) = funding::best_prices(pages)?;
        let trigger = funding::reference_price(slot.price, best_bid, best_ask, m.last_trade_price);
        let health = risk::health_at(target, board, now, Some((m.index, trigger)))?;
        if health.stale {
            return Err(Error::StalePrice.into());
        }
        if health.equity >= health.maintenance {
            return Err(Error::NotLiquidatable.into());
        }
        let mut collateral = target.collateral;
        let pos = &mut target.positions[i];
        void_old_epoch(pos, m)?;
        for side_pages in [bids, &asks[..BOOK_PAGES_PER_SIDE]] {
            let (orders, reserve, lots) = BookSide::new(side_pages)?.remove_owner(&owner)?;
            if orders > 0 {
                mark_dirty(pos, m)?;
                pos.reserved_margin = pos
                    .reserved_margin
                    .checked_sub(reserve as i64)
                    .ok_or(Error::ArithmeticOverflow)?;
                pos.open_orders = pos
                    .open_orders
                    .checked_sub(orders)
                    .ok_or(Error::ArithmeticOverflow)?;
                pos.open_lots = pos
                    .open_lots
                    .checked_sub(lots)
                    .ok_or(Error::ArithmeticOverflow)?;
            }
        }

        let quantity = (pos.base.unsigned_abs() / 2).max(1);
        let side = if pos.base > 0 { ASK } else { BID };
        let band = band(slot.price, m.maintenance_margin_bps);
        let limit = if side == ASK {
            slot.price - band
        } else {
            slot.price + band
        };
        let opposite = BookSide::new(if side == ASK {
            bids
        } else {
            &asks[..BOOK_PAGES_PER_SIDE]
        })?;
        let mut remaining = quantity;
        let mut fills = 0;
        while remaining > 0 && fills < MAX_FILLS {
            let Some((handle, maker)) = opposite.best()? else {
                break;
            };
            if (side == ASK && maker.price < limit) || (side == BID && maker.price > limit) {
                break;
            }
            let fill = remaining.min(maker.quantity);
            trade::take(
                &opposite,
                handle,
                maker,
                fill,
                side,
                ring,
                m,
                pos,
                &mut collateral,
                state.taker_fee_bps,
            )?;
            remaining -= fill;
            fills += 1;
        }
        if let (true, Some(vault)) = (remaining > 0, vault.as_deref_mut()) {
            let price = backstop_price(slot.price, band, m.tick_size as i64, side);
            let signed = if side == BID {
                remaining as i64
            } else {
                -(remaining as i64)
            };
            trade::settle(pos, &mut collateral, m, signed, price, state.taker_fee_bps)?;
            let v = vault.slot_or_open(m.index, m.book_epoch)?;
            let mut vault_collateral = vault.collateral;
            void_old_epoch(&mut vault.positions[v], m)?;
            trade::settle(
                &mut vault.positions[v],
                &mut vault_collateral,
                m,
                -signed,
                price,
                state.maker_fee_bps,
            )?;
            vault.collateral = vault_collateral;
            let health = risk::health(vault, board, now)?;
            if health.stale || health.equity < health.initial {
                return Err(Error::InsufficientMargin.into());
            }
            remaining = 0;
        }
        let closed = quantity - remaining;
        if closed == 0 {
            return Err(Error::NoLiquidity.into());
        }
        target.collateral = collateral;

        let left = risk::health(target, board, now)?.equity.max(0);
        let fee = risk::to_i64(
            risk::fee(
                risk::notional(closed as i64, slot.price)?,
                LIQUIDATION_FEE_BPS,
            )?
            .min(left),
        )?;
        if fee > 0 {
            let reward = fee / 2;
            shift(target, rewarded, i128::from(reward))?;
            shift(target, insurance, i128::from(fee - reward))?;
            mark_user_dirty(rewarded, ckpt)?;
            mark_user_dirty(insurance, ckpt)?;
        }
        acted = true;
    }

    if target.positions.iter().all(|p| p.base == 0) && target.collateral < 0 {
        let debt = -i128::from(target.collateral);
        let from_insurance = debt.min(i128::from(insurance.collateral.max(0)));
        if from_insurance > 0 {
            shift(insurance, target, from_insurance)?;
            mark_user_dirty(insurance, ckpt)?;
            mark_user_dirty(target, ckpt)?;
            acted = true;
        }
        if let (true, Some(vault)) = (debt > from_insurance, vault) {
            let health = risk::health(vault, board, now)?;
            let from_vault = if health.stale {
                0
            } else {
                (debt - from_insurance).min(health.free(vault.collateral))
            };
            if from_vault > 0 {
                shift(vault, target, from_vault)?;
                mark_user_dirty(vault, ckpt)?;
                mark_user_dirty(target, ckpt)?;
                acted = true;
            }
        }
    }
    if !acted {
        return Err(Error::NotLiquidatable.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn band_is_half_the_maintenance_margin_and_backstop_rounds_inward() {
        assert_eq!(band(930_000, 500), 23_250);
        // Selling a long: the vault buys at the low edge, rounded up.
        assert_eq!(backstop_price(930_000, 23_250, 100, ASK), 906_800);
        // Buying back a short: the vault sells at the high edge, rounded down.
        assert_eq!(backstop_price(930_000, 23_250, 100, BID), 953_200);
    }
}
