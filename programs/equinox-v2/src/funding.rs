//! Two-sided clamped funding (rollup, permissionless crank).
//!
//! v1 took the new accumulator from the keeper and only let it rise
//! (`v3.rs` funding handler, `keeper.rs::funding_step`), so shorts never
//! paid. Here the program computes the step itself from the reference
//! price, in either direction, clamped per period.

use pinocchio::{error::ProgramError, AccountView, Address, ProgramResult};

use crate::{
    book::BookSide,
    error::Error,
    market::{self, check_pages},
    risk::{self, FUNDING_SCALE},
    state::*,
};

/// The premium is paid over this many seconds (8 hours).
pub const FUNDING_PERIOD: i128 = 8 * 3600;
/// Largest premium funded, in bps per period, either way.
pub const MAX_FUNDING_PREMIUM_BPS: i128 = 100;
/// A gap between cranks longer than this accrues only this much, so an
/// idle crank never applies one premium to hours of history.
pub const MAX_FUNDING_ELAPSED: i64 = 3600;

/// Median of the book mid, the index and the last trade. One bad print in
/// any of the three moves neither funding nor the liquidation trigger. A
/// missing input falls back to the index.
pub fn reference_price(
    index: i64,
    best_bid: Option<i64>,
    best_ask: Option<i64>,
    last_trade: i64,
) -> i64 {
    let mid = match (best_bid, best_ask) {
        (Some(bid), Some(ask)) => ((i128::from(bid) + i128::from(ask)) / 2) as i64,
        (Some(one), None) | (None, Some(one)) => one,
        (None, None) => index,
    };
    let last = if last_trade > 0 { last_trade } else { index };
    let (lo, hi) = (mid.min(index), mid.max(index));
    last.clamp(lo, hi)
}

/// Clamped premium of `reference` over `index`, in bps.
pub fn premium_bps(reference: i64, index: i64) -> i128 {
    ((i128::from(reference) - i128::from(index)) * risk::BPS / i128::from(index))
        .clamp(-MAX_FUNDING_PREMIUM_BPS, MAX_FUNDING_PREMIUM_BPS)
}

/// Funding index step for `elapsed` seconds at `premium` bps per period.
pub fn index_step(index: i64, premium: i128, elapsed: i64) -> Result<i64, Error> {
    let elapsed = i128::from(elapsed.clamp(0, MAX_FUNDING_ELAPSED));
    let step = i128::from(index)
        .checked_mul(premium * elapsed * FUNDING_SCALE)
        .ok_or(Error::ArithmeticOverflow)?
        / (risk::BPS * FUNDING_PERIOD);
    risk::to_i64(step)
}

/// Best bid and ask prices of a market's book.
pub fn best_prices(pages: &[AccountView]) -> Result<(Option<i64>, Option<i64>), ProgramError> {
    let (bids, asks) = pages.split_at(BOOK_PAGES_PER_SIDE);
    let bid = BookSide::new(bids)?.best()?.map(|(_, leaf)| leaf.price);
    let ask = BookSide::new(&asks[..BOOK_PAGES_PER_SIDE])?
        .best()?
        .map(|(_, leaf)| leaf.price);
    Ok((bid, ask))
}

/// 19 `UpdateFunding` (rollup, permissionless): `[exchange, market (w),
/// price_board (w), bid pages x4, ask pages x4]`.
///
/// Refuses while maker fills wait in the ring: a maker's new position must
/// be on its account before the index moves, or the two sides of a trade
/// would be funded differently. Send `ConsumeEvents` first in the same
/// transaction. A stale price accrues nothing.
pub fn update_funding(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [exchange, market_view, board, pages @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    load_exchange(exchange, program_id)?;
    let m = market::load_market_mut(market_view, program_id)?;
    if m.checkpoint_lock != 0 {
        return Err(Error::CheckpointInProgress.into());
    }
    if m.events_pushed != m.events_consumed {
        return Err(Error::EventsPending.into());
    }
    check_pages(pages, program_id, market_view.address(), m)?;
    let board = load_mut::<PriceBoard, 1>(board, &[PRICE_BOARD_SEED], program_id)?;
    let slot = &mut board.slots[m.index as usize];
    let now = now()?;
    let fresh = slot.price > 0 && now <= slot.publish_time.saturating_add(risk::MAX_PRICE_AGE);
    if fresh && m.funding_updated_at != 0 {
        let (bid, ask) = best_prices(pages)?;
        let premium = premium_bps(
            reference_price(slot.price, bid, ask, m.last_trade_price),
            slot.price,
        );
        let step = index_step(slot.price, premium, now - m.funding_updated_at)?;
        m.funding_index = m
            .funding_index
            .checked_add(step)
            .ok_or(Error::ArithmeticOverflow)?;
        m.funding_premium_bps = premium as i64;
    }
    m.funding_updated_at = now;
    market::sync_slot(m, slot);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_is_the_median_so_one_bad_print_cannot_move_it() {
        // A last trade 45% off is ignored: mid and index agree.
        assert_eq!(reference_price(1_000, Some(998), Some(1_004), 1_450), 1_001);
        // A crossed or empty book falls back on the other two.
        assert_eq!(reference_price(1_000, None, None, 1_010), 1_000);
        assert_eq!(reference_price(1_000, Some(1_020), None, 1_010), 1_010);
        // No trade yet counts as the index.
        assert_eq!(reference_price(1_000, Some(990), Some(994), 0), 1_000);
    }

    #[test]
    fn premium_is_two_sided_and_clamped() {
        assert_eq!(premium_bps(1_005, 1_000), 50);
        assert_eq!(premium_bps(995, 1_000), -50);
        assert_eq!(premium_bps(1_500, 1_000), MAX_FUNDING_PREMIUM_BPS);
        assert_eq!(premium_bps(500, 1_000), -MAX_FUNDING_PREMIUM_BPS);
    }

    #[test]
    fn a_full_period_at_the_cap_moves_the_index_by_one_percent_of_price() {
        // Eight one-hour cranks at +1% per period: 1% of 1,000,000 atoms.
        let mut index = 0i64;
        for _ in 0..8 {
            index += index_step(1_000_000, MAX_FUNDING_PREMIUM_BPS, 3_600).unwrap();
        }
        assert_eq!(index as i128, 10_000 * FUNDING_SCALE);
        // A longer gap is cut to one hour; a negative premium moves it down.
        assert_eq!(
            index_step(1_000_000, -100, 86_400).unwrap() as i128,
            -1_250 * FUNDING_SCALE
        );
    }
}
