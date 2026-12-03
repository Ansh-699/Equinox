//! Margin maths, ported from v1 `risk.rs` to one cross-margin account.
//! Realised PnL and fees go straight into `collateral`.

use crate::{
    error::Error,
    state::{Position, PriceBoard, PriceSlot, UserAccount, MAX_MARKETS, NO_MARKET},
};

pub const BPS: i128 = 10_000;
/// A price older than this (seconds) is stale: its market is reduce-only
/// and withdrawals that depend on it wait. Same bound as v1.
pub const MAX_PRICE_AGE: i64 = 10;
/// Funding indexes are quote atoms per lot times this.
pub const FUNDING_SCALE: i128 = 1_000_000;

fn checked(value: Option<i128>) -> Result<i128, Error> {
    value.ok_or(Error::ArithmeticOverflow)
}

pub fn to_i64(value: i128) -> Result<i64, Error> {
    i64::try_from(value).map_err(|_| Error::ArithmeticOverflow)
}

/// Initial margin in bps after the spread rule: allowed leverage falls
/// linearly with the posted confidence, from `max_leverage` at 0 to 1x at
/// the 1% confidence ceiling, and the requirement is the larger of the
/// market's initial margin and `1 / allowed leverage`.
pub fn initial_margin_bps(slot: &PriceSlot) -> i128 {
    let confidence_bps = if slot.price > 0 {
        (i128::from(slot.confidence) * BPS / i128::from(slot.price)).min(100)
    } else {
        100
    };
    let leverage = (i128::from(slot.max_leverage) * (100 - confidence_bps) / 100).max(1);
    let leverage_bps = (BPS + leverage - 1) / leverage;
    i128::from(slot.initial_margin_bps).max(leverage_bps)
}

pub fn notional(base: i64, price: i64) -> Result<i128, Error> {
    checked(
        i128::from(base)
            .checked_abs()
            .and_then(|b| b.checked_mul(i128::from(price))),
    )
}

pub fn fee(notional: i128, bps: u16) -> Result<i128, Error> {
    Ok(checked(notional.checked_mul(i128::from(bps)))? / BPS)
}

/// Applies a fill of `quantity` lots (positive buys) at `price` to `pos`,
/// moving realised PnL into `collateral`. Entry value is allocated to the
/// closed quantity pro rata, as in v1.
pub fn apply_fill(
    pos: &mut Position,
    collateral: &mut i64,
    quantity: i64,
    price: i64,
) -> Result<(), Error> {
    if price <= 0 || quantity == 0 {
        return Err(Error::InvalidPrice);
    }
    let old = i128::from(pos.base);
    let qty = i128::from(quantity);
    let px = i128::from(price);
    let entry = i128::from(pos.entry);
    let (base, new_entry, realized) = if old == 0 || (old > 0) == (qty > 0) {
        (
            old + qty,
            checked(entry.checked_add(checked(qty.checked_mul(px))?))?,
            0,
        )
    } else {
        let old_abs = old.abs();
        let close = old_abs.min(qty.abs());
        let allocated = checked(entry.checked_mul(close))? / old_abs;
        let proceeds = checked(close.checked_mul(px))?;
        let realized = if old > 0 {
            proceeds - allocated
        } else {
            -allocated - proceeds
        };
        let remaining = qty.abs() - close;
        if remaining == 0 {
            let base = if old > 0 { old - close } else { old + close };
            (
                base,
                if base == 0 { 0 } else { entry - allocated },
                realized,
            )
        } else {
            let sign = qty.signum();
            (
                sign * remaining,
                checked((sign * remaining).checked_mul(px))?,
                realized,
            )
        }
    };
    pos.base = to_i64(base)?;
    pos.entry = to_i64(new_entry)?;
    *collateral = to_i64(checked(i128::from(*collateral).checked_add(realized))?)?;
    Ok(())
}

/// Funding a position owes for the index moving from `from` to `to`:
/// positive is paid (longs when the index rises), negative received.
/// Rounded up, so payers pay at least and receivers get at most the exact
/// amount and the vault keeps the dust.
pub fn funding_owed(base: i64, from: i64, to: i64) -> Result<i128, Error> {
    let raw = checked(i128::from(base).checked_mul(i128::from(to) - i128::from(from)))?;
    Ok(-(-raw).div_euclid(FUNDING_SCALE))
}

/// Moves the funding a position owes into `collateral` and re-anchors it at
/// `index`. Runs before every fill, so a position that opens from zero
/// starts at the current index.
pub fn settle_funding(pos: &mut Position, collateral: &mut i64, index: i64) -> Result<(), Error> {
    let owed = funding_owed(pos.base, pos.funding_index, index)?;
    *collateral = to_i64(checked(i128::from(*collateral).checked_sub(owed))?)?;
    pos.funding_index = index;
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Health {
    pub equity: i128,
    /// Initial margin of positions plus margin reserved for open orders.
    pub initial: i128,
    pub maintenance: i128,
    /// A held position's price is stale.
    pub stale: bool,
}

impl Health {
    /// Collateral that can leave without breaking initial margin; never
    /// unrealised profit (capped at collateral) and never negative.
    pub fn free(&self, collateral: i64) -> i128 {
        (self.equity - self.initial)
            .min(i128::from(collateral))
            .max(0)
    }
}

pub fn price_slot(board: &PriceBoard, market: u16) -> Result<&PriceSlot, Error> {
    board
        .slots
        .get(market as usize)
        .filter(|_| (market as usize) < MAX_MARKETS)
        .ok_or(Error::InvalidAccount)
}

/// Cross-margin health over every slot, priced from the board.
pub fn health(user: &UserAccount, board: &PriceBoard, now: i64) -> Result<Health, Error> {
    health_at(user, board, now, None)
}

/// `health` with one market priced at `mark` instead of its index (the
/// liquidation trigger price).
pub fn health_at(
    user: &UserAccount,
    board: &PriceBoard,
    now: i64,
    mark: Option<(u16, i64)>,
) -> Result<Health, Error> {
    let mut h = Health {
        equity: i128::from(user.collateral),
        ..Health::default()
    };
    for pos in user.positions.iter().filter(|p| p.market != NO_MARKET) {
        let slot = price_slot(board, pos.market)?;
        if pos.base != 0 {
            let price = match mark {
                Some((market, price)) if market == pos.market => price,
                _ => slot.price,
            };
            if price <= 0 {
                return Err(Error::InvalidPrice);
            }
            let value = checked(i128::from(pos.base).checked_mul(i128::from(price)))?;
            let owed = funding_owed(pos.base, pos.funding_index, slot.funding_index)?;
            h.equity = checked(h.equity.checked_add(value - i128::from(pos.entry) - owed))?;
            let size = notional(pos.base, price)?;
            h.initial = checked(
                h.initial
                    .checked_add(checked(size.checked_mul(initial_margin_bps(slot)))? / BPS),
            )?;
            h.maintenance = checked(
                h.maintenance
                    .checked_add(fee(size, slot.maintenance_margin_bps)?),
            )?;
            h.stale |= now > slot.publish_time.saturating_add(MAX_PRICE_AGE);
        }
        if pos.book_epoch == slot.book_epoch {
            h.initial = checked(h.initial.checked_add(i128::from(pos.reserved_margin)))?;
        }
    }
    Ok(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pos() -> Position {
        let mut p = Position::EMPTY;
        p.market = 0;
        p
    }

    #[test]
    fn round_trip_realizes_profit_into_collateral() {
        let (mut p, mut c) = (pos(), 1_000);
        apply_fill(&mut p, &mut c, 10, 100).unwrap();
        assert_eq!((p.base, p.entry, c), (10, 1_000, 1_000));
        apply_fill(&mut p, &mut c, -4, 150).unwrap();
        assert_eq!((p.base, p.entry, c), (6, 600, 1_200));
        apply_fill(&mut p, &mut c, -6, 90).unwrap();
        assert_eq!((p.base, p.entry, c), (0, 0, 1_140));
    }

    #[test]
    fn flip_through_zero_reopens_at_fill_price() {
        let (mut p, mut c) = (pos(), 0);
        apply_fill(&mut p, &mut c, -5, 200).unwrap();
        apply_fill(&mut p, &mut c, 8, 150).unwrap();
        assert_eq!((p.base, p.entry, c), (3, 450, 250));
    }

    #[test]
    fn funding_rounds_against_the_position() {
        // Index up by 1.5 atoms per lot: a 3-lot long owes 4.5, rounded up.
        let scale = FUNDING_SCALE as i64;
        assert_eq!(funding_owed(3, 0, 3 * scale / 2).unwrap(), 5);
        // The 3-lot short receives 4.5, rounded down to 4.
        assert_eq!(funding_owed(-3, 0, 3 * scale / 2).unwrap(), -4);
        // Index down: longs receive, shorts pay.
        assert_eq!(funding_owed(2, 10 * scale, 9 * scale).unwrap(), -2);
        assert_eq!(funding_owed(-2, 10 * scale, 9 * scale).unwrap(), 2);
        let (mut p, mut c) = (pos(), 100);
        p.base = 3;
        settle_funding(&mut p, &mut c, 3 * scale / 2).unwrap();
        assert_eq!((c, p.funding_index), (95, 3 * scale / 2));
    }

    #[test]
    fn spread_lowers_leverage_linearly() {
        let mut slot = PriceSlot {
            price: 10_000,
            confidence: 0,
            publish_time: 0,
            sequence: 1,
            initial_margin_bps: 1_000,
            maintenance_margin_bps: 500,
            max_leverage: 20,
            mode: 0,
            _pad: 0,
            book_epoch: 0,
            _reserved: 0,
            funding_index: 0,
        };
        // 20x allowed but the market's own 10% initial margin binds.
        assert_eq!(initial_margin_bps(&slot), 1_000);
        // 0.5% confidence halves leverage to 10x: still 10%.
        slot.confidence = 50;
        assert_eq!(initial_margin_bps(&slot), 1_000);
        // 0.75% confidence leaves 5x: 20%.
        slot.confidence = 75;
        assert_eq!(initial_margin_bps(&slot), 2_000);
        // At the 1% ceiling leverage is 1x: full collateral.
        slot.confidence = 100;
        assert_eq!(initial_margin_bps(&slot), 10_000);
    }
}
