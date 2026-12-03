//! Close paths: every account the program creates can be closed for its
//! rent. Delegated accounts first go back to L1 (commit and undelegate in
//! the rollup, `external_undelegate` on L1), then close there.

use pinocchio::{cpi::Signer, error::ProgramError, AccountView, Address, ProgramResult};
use pinocchio_token::instructions::Transfer;

use crate::{
    checkpoint::load_checkpoint_mut,
    custody::{self, ASSOCIATED_TOKEN_PROGRAM_ID},
    error::Error,
    magicblock::{self, Commit},
    market::{self, KIND_PAGE, KIND_RING},
    state::*,
};

/// Flat, empty and checkpointed. A slot of a closed market holds at most
/// voided orders (closing needed zero open interest), so it counts as empty.
fn closable(user: &UserAccount, state: &Exchange) -> bool {
    user.collateral == 0
        && user.lp_shares == 0
        && user.flags & USER_DIRTY == 0
        && user
            .positions
            .iter()
            .all(|p| p.market == NO_MARKET || state.is_closed(p.market))
}

/// 28 `ReleaseAccount` (rollup): `[owner (s), exchange, user (w), receipt,
/// ticket (w), checkpoint (w)]`, then in rollup mode `[magic_context,
/// fee_vault, magic_program]`. For an account that is flat, empty and
/// already checkpointed clean: commits the user account and the ticket and
/// hands both back to L1 for `CloseAccount`. A no-op check in local mode.
pub fn release_account(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [owner, exchange, user, receipt, ticket, checkpoint, rest @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    if !owner.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    let state = load_exchange(exchange, program_id)?;
    let ckpt = load_checkpoint_mut(checkpoint, program_id)?;
    if ckpt.in_progress != 0 {
        return Err(Error::CheckpointInProgress.into());
    }
    let account = custody::load_user(
        program_id,
        &owner.address().to_bytes(),
        user,
        receipt,
        ticket,
    )?;
    if !closable(account, state) {
        return Err(Error::AccountNotEmpty.into());
    }
    load_mut::<WithdrawTicket, 2>(ticket, &[TICKET_SEED, owner.address().as_ref()], program_id)?;
    if state.rollup() {
        let commit = Commit::parse(rest, checkpoint, &state.validator)?;
        let bump = [ckpt.bump];
        let seeds = crate::seeds!(CHECKPOINT_SEED, &bump);
        commit.commit_and_undelegate(user, Some(ticket), &Signer::from(&seeds))?;
    }
    Ok(())
}

/// 29 `CloseAccount` (L1): `[owner (s,w), exchange, receipt (w), user (w),
/// ticket (w), vault (w), vault_authority, owner_token (w),
/// token_program]`. Needs the user account and ticket back on L1, empty,
/// and every requested withdrawal paid. Deposits that never reached the
/// rollup are paid back to the owner's token account; then all three
/// accounts close to the owner.
pub fn close_account(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [owner, exchange, receipt_view, user_view, ticket_view, vault, vault_authority, owner_token, token_program, ..] =
        accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    if !owner.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    let state = load_exchange(exchange, program_id)?;
    let key = owner.address().to_bytes();
    let receipt = load_mut::<Receipt, 2>(receipt_view, &[RECEIPT_SEED, &key], program_id)?;
    // Owned by this program again, not the delegation program.
    let user = load_mut::<UserAccount, 2>(user_view, &[USER_SEED, &key], program_id)?;
    let ticket = load_mut::<WithdrawTicket, 2>(ticket_view, &[TICKET_SEED, &key], program_id)?;
    if !closable(user, state)
        || ticket.requested_total != user.withdraw_debited_total
        || receipt.paid_total != ticket.requested_total
    {
        return Err(Error::AccountNotEmpty.into());
    }
    let uncredited = receipt
        .deposited_total
        .checked_sub(user.credited_deposits)
        .ok_or(Error::ArithmeticOverflow)?;
    if uncredited > 0 {
        if state.pause & PAUSE_WITHDRAWALS != 0 {
            return Err(Error::Paused.into());
        }
        let (canonical, _) = Address::find_program_address(
            &[&key, pinocchio_token::ID.as_ref(), &state.collateral_mint],
            &ASSOCIATED_TOKEN_PROGRAM_ID,
        );
        if vault.address().to_bytes() != state.vault
            || *owner_token.address() != canonical
            || *token_program.address() != pinocchio_token::ID
        {
            return Err(Error::InvalidAccount.into());
        }
        receipt.paid_total += uncredited;
        let bump = [state.vault_authority_bump];
        let seeds = crate::seeds!(VAULT_AUTHORITY_SEED, &bump);
        Transfer::<&AccountView>::new(vault, owner_token, vault_authority, uncredited)
            .invoke_signed(&[Signer::from(&seeds)])?;
    }
    for view in [receipt_view, user_view, ticket_view] {
        crate::state::close_account(view, owner)?;
    }
    Ok(())
}

/// 30 `CloseBooks` (rollup, admin): `[admin (s,w), exchange, market (w),
/// price_board (w), checkpoint (w), magic_vault, bid pages (w) x4, ask
/// pages (w) x4, fill ring (w)]`, then in rollup mode `[magic_context,
/// fee_vault, magic_program]`.
///
/// For a halted market with no open interest, no unconsumed fills and a
/// clean checkpoint (`needs_count == 0`): raises the book epoch (voiding
/// every resting order and reservation), closes the pages and the ring
/// (ephemeral close, refunding the market; or program accounts, refunding
/// the admin), marks the market closing, and in rollup mode undelegates it
/// for `CloseMarket`. Accounts already gone are skipped.
pub fn close_books(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [admin, exchange, market_view, board, checkpoint, magic_vault, rest @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let state = load_exchange(exchange, program_id)?;
    if !admin.is_signer() || admin.address().to_bytes() != state.admin {
        return Err(Error::Unauthorized.into());
    }
    let ckpt = load_checkpoint_mut(checkpoint, program_id)?;
    let m = market::load_market_mut(market_view, program_id)?;
    let board = load_mut::<PriceBoard, 1>(board, &[PRICE_BOARD_SEED], program_id)?;
    if ckpt.in_progress != 0 {
        return Err(Error::CheckpointInProgress.into());
    }
    if m.mode != MODE_HALTED
        || m.open_interest_long != 0
        || m.open_interest_short != 0
        || m.events_pushed != m.events_consumed
        || m.needs_count != 0
    {
        return Err(Error::MarketNotClosable.into());
    }
    let books = rest
        .get(..2 * BOOK_PAGES_PER_SIDE + 1)
        .ok_or(ProgramError::NotEnoughAccountKeys)?;
    let market_key = *market_view.address();
    let index = m.index.to_le_bytes();
    let mb = [m.bump];
    let market_seeds = crate::seeds!(MARKET_SEED, &index, &mb);
    for (i, view) in books.iter().enumerate() {
        let (kind, side, page) = if i < 2 * BOOK_PAGES_PER_SIDE {
            (
                KIND_PAGE,
                (i / BOOK_PAGES_PER_SIDE) as u8,
                (i % BOOK_PAGES_PER_SIDE) as u8,
            )
        } else {
            (KIND_RING, 0, 0)
        };
        let expected = if kind == KIND_PAGE {
            Address::find_program_address(
                &[BOOK_SEED, market_key.as_ref(), &[side], &[page]],
                program_id,
            )
            .0
        } else {
            Address::find_program_address(&[RING_SEED, market_key.as_ref()], program_id).0
        };
        if *view.address() != expected {
            return Err(Error::InvalidAccount.into());
        }
        if !view.owned_by(program_id) {
            continue;
        }
        if m.book_kind == BOOK_EPHEMERAL {
            magicblock::close_ephemeral(
                market_view,
                view,
                magic_vault,
                &Signer::from(&market_seeds),
            )?;
        } else {
            crate::state::close_account(view, admin)?;
        }
    }
    let next = m
        .book_epoch
        .checked_add(1)
        .ok_or(Error::ArithmeticOverflow)?;
    m.book_epoch = next.max(u32::try_from(now()?).map_err(|_| Error::ArithmeticOverflow)?);
    m.mode = MODE_CLOSING;
    market::sync_slot(m, &mut board.slots[m.index as usize]);
    if state.rollup() {
        let commit = Commit::parse(
            &rest[2 * BOOK_PAGES_PER_SIDE + 1..],
            checkpoint,
            &state.validator,
        )?;
        let bump = [ckpt.bump];
        let seeds = crate::seeds!(CHECKPOINT_SEED, &bump);
        commit.commit_and_undelegate(market_view, None, &Signer::from(&seeds))?;
    }
    Ok(())
}

/// 31 `CloseMarket` (L1, admin): `[admin (s,w), exchange (w), market (w)]`.
/// Closes a market `CloseBooks` finished with, back on L1, and marks its
/// index closed so checkpoints skip it.
pub fn close_market(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [admin, exchange, market_view, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let state = load_mut::<Exchange, 1>(exchange, &[EXCHANGE_SEED], program_id)?;
    if !admin.is_signer() || admin.address().to_bytes() != state.admin {
        return Err(Error::Unauthorized.into());
    }
    let m = market::load_market_mut(market_view, program_id)?;
    if m.mode != MODE_CLOSING {
        return Err(Error::MarketNotClosable.into());
    }
    state.closed_markets |= 1 << m.index;
    crate::state::close_account(market_view, admin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_flat_empty_clean_account_is_closable() {
        // SAFETY: both are plain repr(C) integers and arrays.
        let (mut state, mut empty): (Exchange, UserAccount) =
            unsafe { (core::mem::zeroed(), core::mem::zeroed()) };
        empty.positions = [Position::EMPTY; MAX_POSITIONS];
        assert!(closable(&empty, &state));
        let mut held = empty;
        held.positions[1].market = 2;
        assert!(!closable(&held, &state));
        state.closed_markets = 1 << 2;
        assert!(closable(&held, &state));
        let changes: [fn(&mut UserAccount); 3] = [
            |u| u.collateral = 1,
            |u| u.lp_shares = 1,
            |u| u.flags = USER_DIRTY,
        ];
        for change in changes {
            let mut user = empty;
            change(&mut user);
            assert!(!closable(&user, &state));
        }
    }
}
