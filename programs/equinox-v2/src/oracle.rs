//! Reporters write the price board inside the rollup, at no fee.

use pinocchio::{error::ProgramError, AccountView, Address, ProgramResult};

use crate::{error::Error, market, state::*, Reader};

/// Confidence above `price / MAX_CONFIDENCE_DIVISOR` (1%) is rejected, as v1
/// `oracle_snapshot.rs`.
pub const MAX_CONFIDENCE_DIVISOR: u64 = 100;
/// A post may carry a publish time at most this far ahead of the clock.
pub const MAX_FUTURE_SECONDS: i64 = 2;

/// Largest move between two posts, in bps: 0.5% plus 0.1% per second since
/// the previous publish time, capped at 10% (v1 `handlers_oracle.rs`).
pub fn max_move_bps(elapsed_seconds: u64) -> u64 {
    elapsed_seconds
        .saturating_mul(10)
        .saturating_add(50)
        .min(1_000)
}

/// Validates a post against the previous one; `Ok` means it may be written.
pub fn check_post(
    previous: &PriceSlot,
    price: i64,
    confidence: u64,
    publish_time: i64,
    now: i64,
) -> Result<(), Error> {
    if price <= 0 {
        return Err(Error::InvalidPrice);
    }
    if confidence > price as u64 / MAX_CONFIDENCE_DIVISOR {
        return Err(Error::ConfidenceTooWide);
    }
    if publish_time > now.saturating_add(MAX_FUTURE_SECONDS)
        || publish_time <= previous.publish_time
    {
        return Err(Error::StalePrice);
    }
    if previous.price > 0 {
        let limit = max_move_bps((publish_time - previous.publish_time) as u64);
        let moved = (price as i128 - previous.price as i128).unsigned_abs() * 10_000;
        if moved > u128::from(limit) * previous.price as u128 {
            return Err(Error::PriceMoveTooLarge);
        }
    }
    Ok(())
}

/// 10 `PostPrice` (rollup): `[reporter (s), exchange, price_board (w),
/// market]`, data `price i64, confidence u64, publish_time i64`. Price is
/// in quote atoms per lot.
pub fn post_price(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [reporter, exchange, board, market_view, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let price = data.i64()?;
    let confidence = data.u64()?;
    let publish_time = data.i64()?;
    let state = load_exchange(exchange, program_id)?;
    if !reporter.is_signer() || !state.is_reporter(reporter.address()) {
        return Err(Error::Unauthorized.into());
    }
    let m = market::load_market(market_view, program_id)?;
    let board = load_mut::<PriceBoard, 1>(board, &[PRICE_BOARD_SEED], program_id)?;
    let slot = &mut board.slots[m.index as usize];
    check_post(slot, price, confidence, publish_time, now()?)?;
    slot.price = price;
    slot.confidence = confidence;
    slot.publish_time = publish_time;
    slot.sequence += 1;
    market::sync_slot(m, slot);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(price: i64, publish_time: i64) -> PriceSlot {
        PriceSlot {
            price,
            confidence: 0,
            publish_time,
            sequence: 1,
            initial_margin_bps: 0,
            maintenance_margin_bps: 0,
            max_leverage: 0,
            mode: 0,
            _pad: 0,
            book_epoch: 0,
            _reserved: 0,
            funding_index: 0,
        }
    }

    #[test]
    fn move_cap_grows_with_elapsed_time() {
        let previous = slot(10_000, 100);
        // One second allows 0.6%.
        assert_eq!(check_post(&previous, 10_060, 0, 101, 101), Ok(()));
        assert_eq!(
            check_post(&previous, 10_061, 0, 101, 101),
            Err(Error::PriceMoveTooLarge)
        );
        // Never more than 10%.
        assert_eq!(check_post(&previous, 11_000, 0, 10_000, 10_000), Ok(()));
        assert_eq!(
            check_post(&previous, 11_001, 0, 10_000, 10_000),
            Err(Error::PriceMoveTooLarge)
        );
    }

    #[test]
    fn confidence_time_and_sign_rules() {
        let previous = slot(0, 0);
        assert_eq!(check_post(&previous, 10_000, 100, 5, 5), Ok(()));
        assert_eq!(
            check_post(&previous, 10_000, 101, 5, 5),
            Err(Error::ConfidenceTooWide)
        );
        assert_eq!(
            check_post(&previous, 10_000, 0, 8, 5),
            Err(Error::StalePrice)
        );
        assert_eq!(
            check_post(&slot(10_000, 5), 10_000, 0, 5, 5),
            Err(Error::StalePrice)
        );
        assert_eq!(check_post(&previous, 0, 0, 5, 5), Err(Error::InvalidPrice));
    }
}
