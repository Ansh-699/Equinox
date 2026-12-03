//! The global checkpoint (solvency rule).
//!
//! User and market state reach L1 only as one instant: `begin` pauses every
//! market with an empty fill ring, `checkpoint_user` records each changed or
//! exposed user's withdraw limit and commits it, and `finish` commits the
//! markets and then the `Checkpoint` account last. L1 trusts a user's record
//! only once a `Checkpoint` with an id at least as high has landed.

use pinocchio::{cpi::Signer, error::ProgramError, AccountView, Address, ProgramResult};

use crate::{custody, error::Error, magicblock::Commit, market::load_market_mut, risk, state::*};

pub fn load_checkpoint_mut<'a>(
    view: &'a AccountView,
    program_id: &Address,
) -> Result<&'a mut Checkpoint, ProgramError> {
    load_mut::<Checkpoint, 1>(view, &[CHECKPOINT_SEED], program_id)
}

/// Flags an account whose collateral moved outside its position slots (LP
/// shares, liquidation rewards, bad-debt cover) so the next checkpoint must
/// write it. Both sides of such a move are flagged, so a reset can never
/// restore one side of it without the other.
pub fn mark_user_dirty(user: &mut UserAccount, ckpt: &mut Checkpoint) -> Result<(), Error> {
    if ckpt.in_progress != 0 {
        return Err(Error::CheckpointInProgress);
    }
    if user.flags & USER_DIRTY == 0 {
        user.flags |= USER_DIRTY;
        ckpt.dirty_users = ckpt
            .dirty_users
            .checked_add(1)
            .ok_or(Error::ArithmeticOverflow)?;
    }
    Ok(())
}

/// Loads every listed market that is not closed, in index order, and
/// returns how many accounts that took.
fn for_each_market(
    program_id: &Address,
    state: &Exchange,
    markets: &[AccountView],
    mut f: impl FnMut(&mut Market) -> ProgramResult,
) -> Result<usize, ProgramError> {
    let mut views = markets.iter();
    let mut used = 0;
    for index in (0..state.market_count).filter(|&i| !state.is_closed(i)) {
        let m = load_market_mut(
            views.next().ok_or(ProgramError::NotEnoughAccountKeys)?,
            program_id,
        )?;
        if m.index != index {
            return Err(Error::InvalidAccount.into());
        }
        f(m)?;
        used += 1;
    }
    Ok(used)
}

/// 14 `BeginCheckpoint` (rollup, keeper or admin): `[keeper (s), exchange,
/// checkpoint (w), market 0..n (w)]`, every listed market in index order.
pub fn begin(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [keeper, exchange, checkpoint, markets @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let state = load_exchange(exchange, program_id)?;
    if !keeper.is_signer() || !state.is_keeper(keeper.address()) {
        return Err(Error::Unauthorized.into());
    }
    let ckpt = load_checkpoint_mut(checkpoint, program_id)?;
    if ckpt.in_progress != 0 {
        return Err(Error::CheckpointInProgress.into());
    }
    for_each_market(program_id, state, markets, |m| {
        if m.events_pushed != m.events_consumed {
            return Err(Error::EventsPending.into());
        }
        m.checkpoint_lock = 1;
        m.ckpt_remaining = m.needs_count;
        Ok(())
    })?;
    ckpt.in_progress = 1;
    ckpt.dirty_remaining = ckpt.dirty_users;
    // Ids carry the clock in the high bits so one never repeats after a
    // rollup reset that dropped an unfinished checkpoint: a user record
    // committed under the dropped id must not count as already written.
    ckpt.pending_id = (ckpt.complete_id + 1).max((now()? as u64) << 16);
    ckpt.users_written = 0;
    Ok(())
}

/// 15 `CheckpointUser` (rollup, permissionless while a checkpoint is open):
/// `[checkpoint (w), exchange, price_board, user (w), receipt, ticket, one
/// market (w) per occupied position slot in slot order]`, then in rollup
/// mode `[magic_context, fee_vault, magic_program]`.
///
/// Writes `ckpt_limit = withdraw_debited_total + free collateral`, where
/// free collateral is `min(equity - initial margin, collateral)`, may be
/// negative, and counts only its negative part while a held price is stale.
/// Then commits the account.
pub fn checkpoint_user(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [checkpoint, exchange, board, user, receipt, ticket, rest @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let state = load_exchange(exchange, program_id)?;
    let ckpt = load_checkpoint_mut(checkpoint, program_id)?;
    if ckpt.in_progress == 0 {
        return Err(Error::CheckpointNotInProgress.into());
    }
    let owner = cast::<UserAccount>(bytes(user))?.owner;
    let account = custody::load_user(program_id, &owner, user, receipt, ticket)?;
    // A slot of a closed market may hold margin its voided orders reserved
    // at the last checkpoint: dropping it raises the withdrawal limit.
    let stale = account
        .positions
        .iter()
        .any(|p| p.market != NO_MARKET && state.is_closed(p.market));
    if account.ckpt_id == ckpt.pending_id || !(account.needs_checkpoint() || stale) {
        return Err(Error::NothingToCheckpoint.into());
    }
    if account.flags & USER_DIRTY != 0 {
        account.flags &= !USER_DIRTY;
        ckpt.dirty_users = ckpt
            .dirty_users
            .checked_sub(1)
            .ok_or(Error::CheckpointIncomplete)?;
        ckpt.dirty_remaining = ckpt
            .dirty_remaining
            .checked_sub(1)
            .ok_or(Error::CheckpointIncomplete)?;
    }
    let mut markets = rest.iter();
    for pos in account
        .positions
        .iter_mut()
        .filter(|p| p.market != NO_MARKET)
    {
        if state.is_closed(pos.market) {
            // Closing needed zero open interest and a clean checkpoint, so
            // only voided reservations can be left here.
            *pos = Position::EMPTY;
            continue;
        }
        let m = load_market_mut(
            markets.next().ok_or(ProgramError::NotEnoughAccountKeys)?,
            program_id,
        )?;
        if m.index != pos.market {
            return Err(Error::InvalidAccount.into());
        }
        if pos.needs_checkpoint() && pos.ckpt_seen != ckpt.pending_id {
            m.ckpt_remaining = m
                .ckpt_remaining
                .checked_sub(1)
                .ok_or(Error::CheckpointIncomplete)?;
            pos.ckpt_seen = ckpt.pending_id;
            pos.flags &= !POSITION_DIRTY;
            if !pos.needs_checkpoint() {
                m.needs_count = m
                    .needs_count
                    .checked_sub(1)
                    .ok_or(Error::CheckpointIncomplete)?;
            }
        }
        if pos.base == 0 && pos.open_orders == 0 && pos.reserved_margin == 0 && !pos.is_dirty() {
            *pos = Position::EMPTY;
        }
    }
    let board = load::<PriceBoard, 1>(board, &[PRICE_BOARD_SEED], program_id, false)?;
    let health = risk::health(account, board, now()?)?;
    // Signed on purpose: after a reset re-debits a withdrawal the account
    // can owe more than it holds, and that shortfall must come off the
    // payout limit rather than be clamped away.
    let free = (health.equity - health.initial).min(i128::from(account.collateral));
    let free = if health.stale { free.min(0) } else { free };
    let limit = (i128::from(account.withdraw_debited_total) + free).max(0);
    account.ckpt_id = ckpt.pending_id;
    account.ckpt_limit = u64::try_from(limit).map_err(|_| Error::ArithmeticOverflow)?;
    account.ckpt_deposits = account.credited_deposits;
    ckpt.users_written += 1;

    if state.rollup() {
        let commit = Commit::parse(markets.as_slice(), checkpoint, &state.validator)?;
        let bump = [ckpt.bump];
        let seeds = crate::seeds!(CHECKPOINT_SEED, &bump);
        commit.commit(user, &Signer::from(&seeds))?;
    }
    Ok(())
}

/// 16 `FinishCheckpoint` (rollup, keeper or admin): `[keeper (s), exchange,
/// checkpoint (w), price_board (w), market 0..n (w)]`, then in rollup mode
/// `[magic_context, fee_vault, magic_program]`. Requires every exposed or
/// changed slot to have been written, resumes matching, commits the price
/// board and each market, and then the checkpoint last.
pub fn finish(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [keeper, exchange, checkpoint, board, markets @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let state = load_exchange(exchange, program_id)?;
    if !keeper.is_signer() || !state.is_keeper(keeper.address()) {
        return Err(Error::Unauthorized.into());
    }
    load_mut::<PriceBoard, 1>(board, &[PRICE_BOARD_SEED], program_id)?;
    let ckpt = load_checkpoint_mut(checkpoint, program_id)?;
    if ckpt.in_progress == 0 {
        return Err(Error::CheckpointNotInProgress.into());
    }
    if ckpt.dirty_remaining != 0 {
        return Err(Error::CheckpointIncomplete.into());
    }
    let open = for_each_market(program_id, state, markets, |m| {
        if m.ckpt_remaining != 0 {
            return Err(Error::CheckpointIncomplete.into());
        }
        m.checkpoint_lock = 0;
        Ok(())
    })?;
    ckpt.complete_id = ckpt.pending_id;
    ckpt.in_progress = 0;
    ckpt.finished_at = now()?;

    if state.rollup() {
        let commit = Commit::parse(&markets[open..], checkpoint, &state.validator)?;
        let bump = [ckpt.bump];
        let seeds = crate::seeds!(CHECKPOINT_SEED, &bump);
        let signer = Signer::from(&seeds);
        commit.commit(board, &signer)?;
        for market in &markets[..open] {
            commit.commit(market, &signer)?;
        }
        commit.commit_payer(&signer)?;
    }
    Ok(())
}
