//! Orders and matching (rollup). Taker fills settle into the taker's
//! account at once; maker fills go into the market's fill ring and
//! `consume_events` applies them to maker accounts (OpenBook v2's model).

use core::ptr;

use pinocchio::{error::ProgramError, AccountView, Address, ProgramResult};

use crate::{
    book::{order_key, BookSide, Leaf, ASK, BID, TAG_LEAF},
    custody,
    error::Error,
    market::{self, check_pages, event_slot, load_ring},
    risk,
    state::*,
    Reader,
};

pub const LIMIT: u8 = 0;
pub const IMMEDIATE_OR_CANCEL: u8 = 1;
pub const POST_ONLY: u8 = 2;

/// Self-trade behaviour, as v1 `SelfTradeBehavior`.
pub const STP_ABORT: u8 = 0;
/// Remove the resting own order and keep matching.
pub const STP_CANCEL_PROVIDE: u8 = 1;
/// Shrink the taker by the own order's size and stop: the rest never rests.
pub const STP_DECREMENT_TAKE: u8 = 2;

pub const MAX_FILLS: usize = 8;

/// Marks a slot changed since the last checkpoint, counting it in the
/// market's `needs_count` the first time it starts to need one.
pub fn mark_dirty(pos: &mut Position, market: &mut Market) -> Result<(), Error> {
    if !pos.needs_checkpoint() {
        market.needs_count = market
            .needs_count
            .checked_add(1)
            .ok_or(Error::ArithmeticOverflow)?;
    }
    pos.flags |= POSITION_DIRTY;
    Ok(())
}

/// Drops reservations made under an older book epoch.
pub fn void_old_epoch(pos: &mut Position, market: &mut Market) -> Result<(), Error> {
    if pos.book_epoch != market.book_epoch {
        mark_dirty(pos, market)?;
        pos.reserved_margin = 0;
        pos.open_orders = 0;
        pos.open_lots = 0;
        pos.book_epoch = market.book_epoch;
    }
    Ok(())
}

/// Checks who may trade `owner`'s account for `action`: the owner itself,
/// a live `TradingSession` of the owner for the signer, or the LP vault's
/// strategy key with the `LpConfig` as the authority account. Returns the
/// config when the strategy acts, so its limits apply.
pub fn authorize<'a>(
    program_id: &Address,
    signer: &AccountView,
    owner: &[u8; 32],
    authority: Option<&'a AccountView>,
    action: u8,
) -> Result<Option<&'a LpConfig>, ProgramError> {
    if !signer.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    let key = signer.address().to_bytes();
    if key == *owner {
        return Ok(None);
    }
    let view = authority.ok_or(Error::Unauthorized)?;
    if bytes(view).get(..8) == Some(&TradingSession::DISC[..]) {
        // The PDA binds the session to this owner and this signer.
        let session =
            load::<TradingSession, 3>(view, &[SESSION_SEED, owner, &key], program_id, false)
                .map_err(|_| Error::Unauthorized)?;
        if session.actions & action == 0 || now()? >= session.expires_at {
            return Err(Error::Unauthorized.into());
        }
        return Ok(None);
    }
    let config = load::<LpConfig, 1>(view, &[LP_CONFIG_SEED], program_id, false)
        .map_err(|_| Error::Unauthorized)?;
    if config.strategy != key || *owner != fund_owner(FUND_LP_VAULT, program_id).to_bytes() {
        return Err(Error::Unauthorized.into());
    }
    Ok(Some(config))
}

/// Fills `fill` lots of the resting `maker` (at `handle` in `book`) for a
/// taker on `side`: settles the taker at once, queues the maker's half in
/// the ring, and shrinks or removes the resting leaf.
#[allow(clippy::too_many_arguments)]
pub fn take(
    book: &BookSide,
    handle: u32,
    mut maker: Leaf,
    fill: u64,
    side: u8,
    ring: &mut FillRingHeader,
    m: &mut Market,
    pos: &mut Position,
    collateral: &mut i64,
    fee_bps: u16,
) -> Result<(), ProgramError> {
    let release = if fill == maker.quantity {
        maker.reserve
    } else {
        (u128::from(maker.reserve) * u128::from(fill) / u128::from(maker.quantity)) as u64
    };
    let signed = if side == BID {
        fill as i64
    } else {
        -(fill as i64)
    };
    settle(pos, collateral, m, signed, maker.price, fee_bps)?;

    if ring.tail - ring.head >= RING_CAPACITY as u64 {
        return Err(Error::RingFull.into());
    }
    let event = FillEvent {
        maker: maker.owner,
        price: maker.price,
        quantity: fill,
        reserve_release: release,
        client_order_id: maker.client_order_id,
        sequence: maker.key_lo,
        book_epoch: m.book_epoch,
        maker_side: maker.side,
        order_done: (fill == maker.quantity) as u8,
        _pad: [0; 2],
        _reserved: [0; 8],
    };
    unsafe { ptr::write_unaligned(event_slot(ring, ring.tail), event) };
    ring.tail += 1;
    m.events_pushed += 1;

    if fill == maker.quantity {
        book.remove(maker.key())?;
    } else {
        maker.quantity -= fill;
        maker.reserve -= release;
        book.write_leaf(handle, &maker)?;
    }
    Ok(())
}

/// Applies a fill to one party and keeps the market's open interest.
pub fn settle(
    pos: &mut Position,
    collateral: &mut i64,
    market: &mut Market,
    quantity: i64,
    price: i64,
    fee_bps: u16,
) -> Result<(), Error> {
    mark_dirty(pos, market)?;
    let before = pos.base;
    risk::settle_funding(pos, collateral, market.funding_index)?;
    risk::apply_fill(pos, collateral, quantity, price)?;
    let fee = risk::to_i64(risk::fee(risk::notional(quantity, price)?, fee_bps)?)?;
    *collateral = collateral
        .checked_sub(fee)
        .ok_or(Error::ArithmeticOverflow)?;
    market.fees_accrued = market
        .fees_accrued
        .checked_add(fee)
        .ok_or(Error::ArithmeticOverflow)?;
    let long = |b: i64| b.max(0) as i128;
    let short = |b: i64| (-(b as i128)).max(0);
    market.open_interest_long =
        u64::try_from(market.open_interest_long as i128 + long(pos.base) - long(before))
            .map_err(|_| Error::ArithmeticOverflow)?;
    market.open_interest_short =
        u64::try_from(market.open_interest_short as i128 + short(pos.base) - short(before))
            .map_err(|_| Error::ArithmeticOverflow)?;
    market.last_trade_price = price;
    Ok(())
}

/// 11 `PlaceOrder` (rollup): `[signer (s), exchange, user (w), receipt,
/// ticket, market (w), price_board, fill_ring (w), bid pages (w) x P, ask
/// pages (w) x P]`, then the authority account when the signer is not the
/// account's owner (see `authorize`). Data `side u8, kind u8, self_trade u8, price i64,
/// quantity u64, client_order_id u64`. Price is quote atoms per lot and a
/// multiple of the tick; quantity is lots.
pub fn place_order(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [owner, exchange, user, receipt, ticket, market_view, board, ring_view, pages @ ..] =
        accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let side = data.u8()?;
    let kind = data.u8()?;
    let stp = data.u8()?;
    let price = data.i64()?;
    let mut quantity = data.u64()?;
    let client_order_id = data.u64()?;
    let key = cast::<UserAccount>(bytes(user))?.owner;
    let strategy = authorize(
        program_id,
        owner,
        &key,
        pages.get(2 * BOOK_PAGES_PER_SIDE),
        SESSION_PLACE,
    )?;
    if side > ASK || kind > POST_ONLY || stp > STP_DECREMENT_TAKE {
        return Err(Error::InvalidInstruction.into());
    }
    let state = load_exchange(exchange, program_id)?;
    if state.pause & PAUSE_TRADING != 0 {
        return Err(Error::Paused.into());
    }
    let m = market::load_market_mut(market_view, program_id)?;
    if m.mode >= MODE_HALTED {
        return Err(Error::MarketHalted.into());
    }
    if m.checkpoint_lock != 0 {
        return Err(Error::CheckpointInProgress.into());
    }
    if price <= 0
        || quantity == 0
        || !(price as u64).is_multiple_of(m.tick_size)
        || quantity > i64::MAX as u64
    {
        return Err(Error::InvalidInstruction.into());
    }
    let board = load::<PriceBoard, 1>(board, &[PRICE_BOARD_SEED], program_id, false)?;
    let slot = risk::price_slot(board, m.index)?;
    let now = now()?;
    let reduce_only = m.mode == MODE_REDUCE_ONLY
        || slot.price <= 0
        || now > slot.publish_time + risk::MAX_PRICE_AGE;
    if let Some(config) = strategy {
        let distance = (i128::from(price) - i128::from(slot.price)).abs() * risk::BPS;
        if distance > i128::from(config.band_bps) * i128::from(slot.price) {
            return Err(Error::LpLimit.into());
        }
    }

    let account = custody::load_user(program_id, &key, user, receipt, ticket)?;
    let market_key = *market_view.address();
    let ring = load_ring(ring_view, program_id, &market_key, m)?;
    check_pages(pages, program_id, &market_key, m)?;
    let (bids, asks) = pages.split_at(BOOK_PAGES_PER_SIDE);
    let (own, opposite) = if side == BID {
        (
            BookSide::new(bids)?,
            BookSide::new(&asks[..BOOK_PAGES_PER_SIDE])?,
        )
    } else {
        (
            BookSide::new(&asks[..BOOK_PAGES_PER_SIDE])?,
            BookSide::new(bids)?,
        )
    };

    let index = account.slot_or_open(m.index, m.book_epoch)?;
    let mut collateral = account.collateral;
    let pos = &mut account.positions[index];
    void_old_epoch(pos, m)?;
    let base_before = pos.base;
    if reduce_only {
        let reducible = if side == BID {
            -base_before
        } else {
            base_before
        };
        if reducible <= 0 {
            return Err(Error::ReduceOnly.into());
        }
        quantity = quantity.min(reducible as u64);
    }

    let mut remaining = quantity;
    let mut fills = 0usize;
    let mut may_rest = kind != IMMEDIATE_OR_CANCEL && !reduce_only;
    while remaining > 0 && fills < MAX_FILLS {
        let Some((handle, maker)) = opposite.best()? else {
            break;
        };
        if (side == BID && maker.price > price) || (side == ASK && maker.price < price) {
            break;
        }
        if kind == POST_ONLY {
            return Err(Error::PostOnlyWouldCross.into());
        }
        if maker.owner == key {
            match stp {
                STP_CANCEL_PROVIDE => {
                    opposite.remove(maker.key())?;
                    mark_dirty(pos, m)?;
                    pos.reserved_margin = pos
                        .reserved_margin
                        .checked_sub(maker.reserve as i64)
                        .ok_or(Error::ArithmeticOverflow)?;
                    pos.open_orders = pos
                        .open_orders
                        .checked_sub(1)
                        .ok_or(Error::ArithmeticOverflow)?;
                    pos.open_lots = pos
                        .open_lots
                        .checked_sub(maker.quantity)
                        .ok_or(Error::ArithmeticOverflow)?;
                    continue;
                }
                STP_DECREMENT_TAKE => {
                    remaining -= remaining.min(maker.quantity);
                    may_rest = false;
                    break;
                }
                _ => return Err(Error::SelfTrade.into()),
            }
        }
        let fill = remaining.min(maker.quantity);
        take(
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

    let mut rested = false;
    if remaining > 0 && may_rest {
        let size = risk::notional(remaining as i64, price)?;
        let reserve = risk::to_i64(size * risk::initial_margin_bps(slot) / risk::BPS)?;
        let sequence = m.order_sequence;
        m.order_sequence += 1;
        let key128 = order_key(side, price, sequence);
        own.insert(&Leaf {
            tag: TAG_LEAF,
            side,
            _pad: [0; 6],
            key_hi: (key128 >> 64) as u64,
            key_lo: sequence,
            quantity: remaining,
            client_order_id,
            owner: key,
            reserve: reserve as u64,
            price,
        })?;
        mark_dirty(pos, m)?;
        pos.reserved_margin = pos
            .reserved_margin
            .checked_add(reserve)
            .ok_or(Error::ArithmeticOverflow)?;
        pos.open_orders += 1;
        pos.open_lots = pos
            .open_lots
            .checked_add(remaining)
            .ok_or(Error::ArithmeticOverflow)?;
        rested = true;
    }
    let exposure = u128::from(pos.base.unsigned_abs()) + u128::from(pos.open_lots);

    let base_after = pos.base;
    account.collateral = collateral;
    let grew_long = base_after > base_before && base_after > 0;
    let grew_short = base_after < base_before && base_after < 0;
    if m.max_open_interest > 0
        && ((grew_long && m.open_interest_long > m.max_open_interest)
            || (grew_short && m.open_interest_short > m.max_open_interest))
    {
        return Err(Error::OpenInterestCap.into());
    }
    let reduced = !rested && base_after.unsigned_abs() <= base_before.unsigned_abs();
    if let Some(config) = strategy {
        if !reduced && exposure > u128::from(config.max_position[m.index as usize]) {
            return Err(Error::LpLimit.into());
        }
    }
    if !reduced {
        let health = risk::health(account, board, now)?;
        if health.stale || health.equity < health.initial {
            return Err(Error::InsufficientMargin.into());
        }
    }
    Ok(())
}

/// 12 `CancelOrder` (rollup): `[signer (s), exchange, user (w), receipt,
/// ticket, market (w), pages of the order's side (w) x P]`, then the
/// authority account as in `PlaceOrder`. Data `side u8, sequence u64, price
/// i64` (the order's key).
pub fn cancel_order(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [owner, exchange, user, receipt, ticket, market_view, pages @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let side = data.u8()?;
    let sequence = data.u64()?;
    let price = data.i64()?;
    if side > ASK || price <= 0 || pages.len() < BOOK_PAGES_PER_SIDE {
        return Err(Error::InvalidInstruction.into());
    }
    load_exchange(exchange, program_id)?;
    let m = market::load_market_mut(market_view, program_id)?;
    if m.checkpoint_lock != 0 {
        return Err(Error::CheckpointInProgress.into());
    }
    let key = cast::<UserAccount>(bytes(user))?.owner;
    authorize(
        program_id,
        owner,
        &key,
        pages.get(BOOK_PAGES_PER_SIDE),
        SESSION_CANCEL,
    )?;
    let account = custody::load_user(program_id, &key, user, receipt, ticket)?;
    let market_key = *market_view.address();
    for (i, page) in pages[..BOOK_PAGES_PER_SIDE].iter().enumerate() {
        crate::book::check_page(page, program_id, &market_key, side, i as u8, m.book_epoch)?;
    }
    let book = BookSide::new(&pages[..BOOK_PAGES_PER_SIDE])?;
    let handle = book.find(order_key(side, price, sequence))?;
    if book.leaf(handle)?.owner != key {
        return Err(Error::OrderNotFound.into());
    }
    let leaf = book.remove(order_key(side, price, sequence))?;
    let index = account.slot(m.index).ok_or(Error::BookCorrupt)?;
    let pos = &mut account.positions[index];
    void_old_epoch(pos, m)?;
    mark_dirty(pos, m)?;
    pos.reserved_margin = pos
        .reserved_margin
        .checked_sub(leaf.reserve as i64)
        .ok_or(Error::ArithmeticOverflow)?;
    pos.open_orders = pos
        .open_orders
        .checked_sub(1)
        .ok_or(Error::ArithmeticOverflow)?;
    pos.open_lots = pos
        .open_lots
        .checked_sub(leaf.quantity)
        .ok_or(Error::ArithmeticOverflow)?;
    Ok(())
}

/// 13 `ConsumeEvents` (rollup, permissionless crank): `[exchange, market
/// (w), fill_ring (w), maker user accounts (w)...]`, data `max u8`. Applies
/// maker fills in order and stops at the first event whose maker account
/// was not supplied.
pub fn consume_events(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [exchange, market_view, ring_view, users @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let max = data.u8()?;
    let state = load_exchange(exchange, program_id)?;
    let m = market::load_market_mut(market_view, program_id)?;
    let ring = load_ring(ring_view, program_id, market_view.address(), m)?;
    let mut done = 0u8;
    while done < max && ring.head < ring.tail {
        let event = unsafe { ptr::read_unaligned(event_slot(ring, ring.head)) };
        let Some(view) = users
            .iter()
            .find(|u| bytes(u).get(16..48) == Some(&event.maker[..]) && u.owned_by(program_id))
        else {
            break;
        };
        let account = load_mut::<UserAccount, 2>(view, &[USER_SEED, &event.maker], program_id)?;
        let index = account.slot_or_open(m.index, m.book_epoch)?;
        let mut collateral = account.collateral;
        let pos = &mut account.positions[index];
        // Reservations from an older epoch were already voided.
        if pos.book_epoch == event.book_epoch {
            pos.reserved_margin = pos
                .reserved_margin
                .checked_sub(event.reserve_release as i64)
                .ok_or(Error::ArithmeticOverflow)?;
            if event.order_done != 0 {
                pos.open_orders = pos
                    .open_orders
                    .checked_sub(1)
                    .ok_or(Error::ArithmeticOverflow)?;
            }
            pos.open_lots = pos
                .open_lots
                .checked_sub(event.quantity)
                .ok_or(Error::ArithmeticOverflow)?;
        }
        void_old_epoch(pos, m)?;
        let signed = if event.maker_side == BID {
            event.quantity as i64
        } else {
            -(event.quantity as i64)
        };
        settle(
            pos,
            &mut collateral,
            m,
            signed,
            event.price,
            state.maker_fee_bps,
        )?;
        account.collateral = collateral;
        ring.head += 1;
        m.events_consumed += 1;
        done += 1;
    }
    Ok(())
}
