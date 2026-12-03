//! Custody: accounts, deposits, the deposit credit and withdrawal-ticket
//! reconciliation every rollup touch runs, and the withdrawal pair.
//!
//! The only code that moves USDC is `deposit` (into the vault) and
//! `pay_withdrawal` (out of it). Everything else moves numbers in the rollup.

use pinocchio::{cpi::Signer, error::ProgramError, AccountView, Address, ProgramResult};
use pinocchio_token::instructions::Transfer;

use crate::{
    error::Error,
    magicblock::{self, Commit, DelegationTail},
    risk,
    state::*,
    Reader,
};

/// `ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL`.
pub const ASSOCIATED_TOKEN_PROGRAM_ID: Address = Address::new_from_array([
    140, 151, 37, 143, 78, 36, 137, 241, 187, 61, 16, 41, 20, 142, 13, 131, 11, 90, 19, 153, 218,
    255, 16, 132, 4, 142, 123, 216, 219, 233, 248, 89,
]);

/// 4 `OpenAccount`: `[owner (s,w), exchange, receipt (w), user (w), ticket
/// (w), system_program]`, then in rollup mode delegation tails for the user
/// account and the ticket. The receipt stays on L1.
pub fn open_account(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [owner, exchange, rest @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    if !owner.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    let state = load_exchange(exchange, program_id)?;
    open(program_id, state, owner, &owner.address().to_bytes(), rest)
}

/// 20 `OpenFund` (L1, admin): as `OpenAccount` with the admin paying, data
/// `kind u8` (0 insurance, 1 LP vault). Opens the receipt, user account and
/// ticket of the fund's owner key (`fund_owner`).
pub fn open_fund(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [admin, exchange, rest @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let kind = data.u8()?;
    let state = load_exchange(exchange, program_id)?;
    if !admin.is_signer() || admin.address().to_bytes() != state.admin {
        return Err(Error::Unauthorized.into());
    }
    if kind > FUND_LP_VAULT {
        return Err(Error::InvalidInstruction.into());
    }
    open(
        program_id,
        state,
        admin,
        &fund_owner(kind, program_id).to_bytes(),
        rest,
    )
}

/// Creates `[receipt, user, ticket]` for `owner_key`, paid by `payer`.
fn open(
    program_id: &Address,
    state: &Exchange,
    payer: &AccountView,
    owner_key: &[u8; 32],
    accounts: &[AccountView],
) -> ProgramResult {
    let [receipt, user, ticket, system, tails @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let key = &owner_key[..];
    let (receipt_address, receipt_bump) =
        Address::find_program_address(&[RECEIPT_SEED, key], program_id);
    let (user_address, user_bump) = Address::find_program_address(&[USER_SEED, key], program_id);
    let (ticket_address, ticket_bump) =
        Address::find_program_address(&[TICKET_SEED, key], program_id);
    if *receipt.address() != receipt_address
        || *user.address() != user_address
        || *ticket.address() != ticket_address
    {
        return Err(Error::InvalidAccount.into());
    }
    let rb = [receipt_bump];
    create_pda(
        payer,
        receipt,
        Receipt::LEN,
        program_id,
        &[Signer::from(&crate::seeds!(RECEIPT_SEED, key, &rb))],
    )?;
    init_header::<Receipt>(bytes_mut(receipt), receipt_bump)?.owner = *owner_key;

    let ub = [user_bump];
    let user_seeds = crate::seeds!(USER_SEED, key, &ub);
    let user_signer = Signer::from(&user_seeds);
    create_pda(
        payer,
        user,
        UserAccount::LEN,
        program_id,
        core::slice::from_ref(&user_signer),
    )?;
    let account = init_header::<UserAccount>(bytes_mut(user), user_bump)?;
    account.owner = *owner_key;
    account.positions = [Position::EMPTY; MAX_POSITIONS];

    let tb = [ticket_bump];
    let ticket_seeds = crate::seeds!(TICKET_SEED, key, &tb);
    let ticket_signer = Signer::from(&ticket_seeds);
    create_pda(
        payer,
        ticket,
        WithdrawTicket::LEN,
        program_id,
        core::slice::from_ref(&ticket_signer),
    )?;
    init_header::<WithdrawTicket>(bytes_mut(ticket), ticket_bump)?.owner = *owner_key;

    if state.rollup() {
        let validator = Address::new_from_array(state.validator);
        let first = DelegationTail::parse(tails)?;
        let second = DelegationTail::parse(tails.get(5..).unwrap_or(&[]))?;
        magicblock::delegate(
            program_id,
            user,
            &[USER_SEED, key],
            &user_signer,
            payer,
            system,
            &first,
            &validator,
        )?;
        magicblock::delegate(
            program_id,
            ticket,
            &[TICKET_SEED, key],
            &ticket_signer,
            payer,
            system,
            &second,
            &validator,
        )?;
    }
    Ok(())
}

pub fn load_receipt<'a>(
    view: &'a AccountView,
    owner: &[u8; 32],
    program_id: &Address,
) -> Result<&'a Receipt, ProgramError> {
    let receipt = load::<Receipt, 2>(view, &[RECEIPT_SEED, owner], program_id, false)?;
    if receipt.owner != *owner {
        return Err(Error::InvalidAccount.into());
    }
    Ok(receipt)
}

/// 5 `Deposit` (L1, one transaction): `[owner (s), exchange, receipt (w),
/// owner_token (w), vault (w), token_program]`, data `amount u64`.
pub fn deposit(program_id: &Address, accounts: &[AccountView], data: &mut Reader) -> ProgramResult {
    let [owner, exchange, receipt, source, vault, token_program, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let amount = data.u64()?;
    let state = load_exchange(exchange, program_id)?;
    if !owner.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    if state.pause & PAUSE_DEPOSITS != 0 {
        return Err(Error::Paused.into());
    }
    if amount == 0
        || vault.address().to_bytes() != state.vault
        || *token_program.address() != pinocchio_token::ID
    {
        return Err(Error::InvalidAccount.into());
    }
    let key = owner.address().to_bytes();
    let receipt = load_mut::<Receipt, 2>(receipt, &[RECEIPT_SEED, &key], program_id)?;
    if receipt.owner != key {
        return Err(Error::InvalidAccount.into());
    }
    receipt.deposited_total = receipt
        .deposited_total
        .checked_add(amount)
        .ok_or(Error::ArithmeticOverflow)?;
    // The token program rejects a source of another mint than the vault's.
    Transfer::<&AccountView>::new(source, vault, owner, amount).invoke()
}

/// Brings a user account up to date with its L1 receipt and ticket: credits
/// deposits made since the last touch, and re-debits withdrawals the ticket
/// records but the account does not (after a rollup reset restored the
/// account from an older checkpoint). Runs before every other change.
pub fn touch(
    user: &mut UserAccount,
    receipt: &Receipt,
    ticket: &WithdrawTicket,
) -> Result<(), Error> {
    if receipt.deposited_total > user.credited_deposits {
        let credit = receipt.deposited_total - user.credited_deposits;
        user.collateral = risk::to_i64(i128::from(user.collateral) + i128::from(credit))?;
        user.credited_deposits = receipt.deposited_total;
    }
    if ticket.requested_total > user.withdraw_debited_total {
        let debit = ticket.requested_total - user.withdraw_debited_total;
        user.collateral = risk::to_i64(i128::from(user.collateral) - i128::from(debit))?;
        user.withdraw_debited_total = ticket.requested_total;
    }
    Ok(())
}

/// Loads `[user (w), receipt, ticket]` for `owner` and runs `touch`.
pub fn load_user<'a>(
    program_id: &Address,
    owner: &[u8; 32],
    user: &'a AccountView,
    receipt: &AccountView,
    ticket: &AccountView,
) -> Result<&'a mut UserAccount, ProgramError> {
    let account = load_mut::<UserAccount, 2>(user, &[USER_SEED, owner], program_id)?;
    let ticket = load::<WithdrawTicket, 2>(ticket, &[TICKET_SEED, owner], program_id, false)?;
    let receipt = load_receipt(receipt, owner, program_id)?;
    if account.owner != *owner || ticket.owner != *owner {
        return Err(Error::InvalidAccount.into());
    }
    touch(account, receipt, ticket)?;
    Ok(account)
}

/// 17 `RequestWithdrawal` (rollup, wallet signature only): `[owner (s),
/// exchange, user (w), receipt, ticket (w), price_board, checkpoint (w),
/// owner_token]`, then in rollup mode `[magic_context, fee_vault,
/// magic_program]`. Data `amount u64`.
///
/// Debits the collateral after the health check, raises the ticket, and
/// commits the ticket with a post-commit action that calls this program's
/// `pay_withdrawal` on L1. `owner_token` is only named in that action; L1
/// checks it is the owner's canonical USDC account.
pub fn request_withdrawal(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [owner, exchange, user, receipt, ticket, board, checkpoint, owner_token, rest @ ..] =
        accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let amount = data.u64()?;
    if !owner.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    let state = load_exchange(exchange, program_id)?;
    if state.pause & PAUSE_WITHDRAWALS != 0 {
        return Err(Error::Paused.into());
    }
    let ckpt = load::<Checkpoint, 1>(checkpoint, &[CHECKPOINT_SEED], program_id, false)?;
    if ckpt.in_progress != 0 {
        return Err(Error::CheckpointInProgress.into());
    }
    let key = owner.address().to_bytes();
    let account = load_user(program_id, &key, user, receipt, ticket)?;
    let board = load::<PriceBoard, 1>(board, &[PRICE_BOARD_SEED], program_id, false)?;
    let health = risk::health(account, board, now()?)?;
    if health.stale {
        return Err(Error::StalePrice.into());
    }
    if amount == 0 || i128::from(amount) > health.free(account.collateral) {
        return Err(Error::InsufficientCollateral.into());
    }
    account.collateral = risk::to_i64(i128::from(account.collateral) - i128::from(amount))?;
    account.withdraw_debited_total = account
        .withdraw_debited_total
        .checked_add(amount)
        .ok_or(Error::ArithmeticOverflow)?;
    let ticket_state = load_mut::<WithdrawTicket, 2>(ticket, &[TICKET_SEED, &key], program_id)?;
    ticket_state.requested_total = account.withdraw_debited_total;

    if state.rollup() {
        let commit = Commit::parse(rest, checkpoint, &state.validator)?;
        let bump = [ckpt.bump];
        let seeds = crate::seeds!(CHECKPOINT_SEED, &bump);
        let vault = Address::new_from_array(state.vault);
        let vault_authority = Address::derive_address(
            &[VAULT_AUTHORITY_SEED],
            Some(state.vault_authority_bump),
            program_id,
        );
        commit.commit_with_action(
            ticket,
            &Signer::from(&seeds),
            program_id,
            &[crate::opcode::PAY_WITHDRAWAL],
            &[
                (exchange.address(), false),
                (receipt.address(), true),
                (user.address(), false),
                (ticket.address(), false),
                (checkpoint.address(), false),
                (&vault, true),
                (&vault_authority, false),
                (owner_token.address(), true),
                (&pinocchio_token::ID, false),
            ],
        )?;
    }
    Ok(())
}

/// 18 `PayWithdrawal` (L1, permissionless; also the post-commit action):
/// `[exchange, receipt (w), user, ticket, checkpoint, vault (w),
/// vault_authority, owner_token (w), token_program]`; trailing accounts the
/// delegation program appends to an action are ignored.
///
/// Pays `min(ticket.requested_total, cap) - receipt.paid_total`, where
/// `cap = user.ckpt_limit + (receipt.deposited_total - user.ckpt_deposits)`
/// read from the user's last committed checkpoint record, and only into the
/// owner's associated token account. Refuses while that record is ahead of
/// the last complete checkpoint. Paying is idempotent; anyone can call it
/// again later for the remainder.
pub fn pay_withdrawal(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [exchange, receipt, user, ticket, checkpoint, vault, vault_authority, owner_token, token_program, ..] =
        accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let state = load_exchange(exchange, program_id)?;
    if state.pause & PAUSE_WITHDRAWALS != 0 {
        return Err(Error::Paused.into());
    }
    let owner = cast::<Receipt>(bytes(receipt))?.owner;
    let receipt = load_mut::<Receipt, 2>(receipt, &[RECEIPT_SEED, &owner], program_id)?;
    let account = load::<UserAccount, 2>(user, &[USER_SEED, &owner], program_id, true)?;
    let ticket = load::<WithdrawTicket, 2>(ticket, &[TICKET_SEED, &owner], program_id, true)?;
    let ckpt = load::<Checkpoint, 1>(checkpoint, &[CHECKPOINT_SEED], program_id, true)?;
    if account.owner != owner || ticket.owner != owner || receipt.owner != owner {
        return Err(Error::InvalidAccount.into());
    }
    if vault.address().to_bytes() != state.vault
        || *vault_authority.address()
            != Address::derive_address(
                &[VAULT_AUTHORITY_SEED],
                Some(state.vault_authority_bump),
                program_id,
            )
        || *token_program.address() != pinocchio_token::ID
    {
        return Err(Error::InvalidAccount.into());
    }
    let (canonical, _) = Address::find_program_address(
        &[&owner, pinocchio_token::ID.as_ref(), &state.collateral_mint],
        &ASSOCIATED_TOKEN_PROGRAM_ID,
    );
    if *owner_token.address() != canonical {
        return Err(Error::InvalidAccount.into());
    }
    if account.ckpt_id > ckpt.complete_id {
        return Err(Error::CheckpointAhead.into());
    }
    let amount = payable(account, ticket, receipt);
    if amount == 0 {
        return Ok(());
    }
    receipt.paid_total += amount;
    let bump = [state.vault_authority_bump];
    let seeds = crate::seeds!(VAULT_AUTHORITY_SEED, &bump);
    Transfer::<&AccountView>::new(vault, owner_token, vault_authority, amount)
        .invoke_signed(&[Signer::from(&seeds)])
}

/// `min(requested, cap) - paid`, floored at zero.
pub fn payable(user: &UserAccount, ticket: &WithdrawTicket, receipt: &Receipt) -> u64 {
    let deposits_since = receipt.deposited_total.saturating_sub(user.ckpt_deposits);
    let cap = user.ckpt_limit.saturating_add(deposits_since);
    ticket
        .requested_total
        .min(cap)
        .saturating_sub(receipt.paid_total)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zeroed<T: Layout>() -> T {
        unsafe { core::mem::zeroed() }
    }

    #[test]
    fn touch_credits_deposits_once() {
        let mut user = zeroed::<UserAccount>();
        let mut receipt = zeroed::<Receipt>();
        let ticket = zeroed::<WithdrawTicket>();
        receipt.deposited_total = 500;
        touch(&mut user, &receipt, &ticket).unwrap();
        touch(&mut user, &receipt, &ticket).unwrap();
        assert_eq!((user.collateral, user.credited_deposits), (500, 500));
        receipt.deposited_total = 800;
        touch(&mut user, &receipt, &ticket).unwrap();
        assert_eq!(user.collateral, 800);
    }

    #[test]
    fn touch_re_debits_a_ticket_the_account_forgot() {
        // The account was restored from a checkpoint taken before a
        // withdrawal of 300 whose ticket already reached L1.
        let mut user = zeroed::<UserAccount>();
        user.collateral = 1_000;
        user.credited_deposits = 1_000;
        let mut receipt = zeroed::<Receipt>();
        receipt.deposited_total = 1_000;
        let mut ticket = zeroed::<WithdrawTicket>();
        ticket.requested_total = 300;
        touch(&mut user, &receipt, &ticket).unwrap();
        assert_eq!((user.collateral, user.withdraw_debited_total), (700, 300));
        touch(&mut user, &receipt, &ticket).unwrap();
        assert_eq!(user.collateral, 700);
    }

    #[test]
    fn payable_is_capped_by_the_checkpoint_and_never_repays() {
        let mut user = zeroed::<UserAccount>();
        user.ckpt_limit = 400;
        user.ckpt_deposits = 1_000;
        let mut receipt = zeroed::<Receipt>();
        receipt.deposited_total = 1_000;
        let mut ticket = zeroed::<WithdrawTicket>();
        ticket.requested_total = 600;
        assert_eq!(payable(&user, &ticket, &receipt), 400);
        receipt.paid_total = 400;
        assert_eq!(payable(&user, &ticket, &receipt), 0);
        // A later deposit is withdrawable without a new checkpoint.
        receipt.deposited_total = 1_100;
        assert_eq!(payable(&user, &ticket, &receipt), 100);
    }
}
