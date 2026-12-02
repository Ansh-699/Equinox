//! Custody: accounts, deposits, the deposit credit and withdrawal-ticket
//! reconciliation every rollup touch runs, and the withdrawal pair.
//!
//! The only code that moves USDC is `deposit` (into the vault) and
//! `pay_withdrawal` (out of it). Everything else moves numbers in the rollup.

use pinocchio::{cpi::Signer, error::ProgramError, AccountView, Address, ProgramResult};
use pinocchio_token::instructions::Transfer;

use crate::{
    error::Error,
    magicblock::{self, DelegationTail},
    risk,
    state::*,
    Reader,
};

/// 4 `OpenAccount`: `[owner (s,w), exchange, receipt (w), user (w), ticket
/// (w), system_program]`, then in rollup mode delegation tails for the user
/// account and the ticket. The receipt stays on L1.
pub fn open_account(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [owner, exchange, receipt, user, ticket, system, tails @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    if !owner.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    let state = load_exchange(exchange, program_id)?;
    let key = owner.address().as_ref();
    let (receipt_address, receipt_bump) = Address::find_program_address(&[RECEIPT_SEED, key], program_id);
    let (user_address, user_bump) = Address::find_program_address(&[USER_SEED, key], program_id);
    let (ticket_address, ticket_bump) = Address::find_program_address(&[TICKET_SEED, key], program_id);
    if *receipt.address() != receipt_address || *user.address() != user_address || *ticket.address() != ticket_address {
        return Err(Error::InvalidAccount.into());
    }
    let rb = [receipt_bump];
    create_pda(owner, receipt, Receipt::LEN, program_id, &[Signer::from(&crate::seeds!(RECEIPT_SEED, key, &rb))])?;
    init_header::<Receipt>(bytes_mut(receipt), receipt_bump)?.owner = owner.address().to_bytes();

    let ub = [user_bump];
    let user_seeds = crate::seeds!(USER_SEED, key, &ub);
    let user_signer = Signer::from(&user_seeds);
    create_pda(owner, user, UserAccount::LEN, program_id, core::slice::from_ref(&user_signer))?;
    let account = init_header::<UserAccount>(bytes_mut(user), user_bump)?;
    account.owner = owner.address().to_bytes();
    account.positions = [Position::EMPTY; MAX_POSITIONS];

    let tb = [ticket_bump];
    let ticket_seeds = crate::seeds!(TICKET_SEED, key, &tb);
    let ticket_signer = Signer::from(&ticket_seeds);
    create_pda(owner, ticket, WithdrawTicket::LEN, program_id, core::slice::from_ref(&ticket_signer))?;
    init_header::<WithdrawTicket>(bytes_mut(ticket), ticket_bump)?.owner = owner.address().to_bytes();

    if state.rollup() {
        let validator = Address::new_from_array(state.validator);
        let first = DelegationTail::parse(tails)?;
        let second = DelegationTail::parse(tails.get(5..).unwrap_or(&[]))?;
        magicblock::delegate(program_id, user, &[USER_SEED, key], &user_signer, owner, system, &first, &validator)?;
        magicblock::delegate(program_id, ticket, &[TICKET_SEED, key], &ticket_signer, owner, system, &second, &validator)?;
    }
    Ok(())
}

pub fn load_receipt<'a>(view: &'a AccountView, owner: &[u8; 32], program_id: &Address) -> Result<&'a Receipt, ProgramError> {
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
    if amount == 0 || vault.address().to_bytes() != state.vault || *token_program.address() != pinocchio_token::ID {
        return Err(Error::InvalidAccount.into());
    }
    let key = owner.address().to_bytes();
    let receipt = load_mut::<Receipt, 2>(receipt, &[RECEIPT_SEED, &key], program_id)?;
    if receipt.owner != key {
        return Err(Error::InvalidAccount.into());
    }
    receipt.deposited_total = receipt.deposited_total.checked_add(amount).ok_or(Error::ArithmeticOverflow)?;
    // The token program rejects a source of another mint than the vault's.
    Transfer::<&AccountView>::new(source, vault, owner, amount).invoke()
}

/// Brings a user account up to date with its L1 receipt and ticket: credits
/// deposits made since the last touch, and re-debits withdrawals the ticket
/// records but the account does not (after a rollup reset restored the
/// account from an older checkpoint). Runs before every other change.
pub fn touch(user: &mut UserAccount, receipt: &Receipt, ticket: &WithdrawTicket) -> Result<(), Error> {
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
}
