//! V3 market admin and teardown: halt or close-only, protocol fee and insurance
//! withdrawal, and closing a finished market so its rent comes back.
//!
//! Teardown order: close-only -> traders exit -> withdraw fees and insurance ->
//! commit and undelegate -> `close_v3_market` -> traders `close_v3_receipt` ->
//! close the program. The program must stay deployed until every market is
//! closed: only the owning program can move an account's lamports.
//!
//! `close_v3_market` leaves the core as an 8-byte tombstone instead of deleting
//! it. Deposit and payout receipts are cumulative counters checked against seat
//! counters, so a fresh market at the same PDA would let an old receipt credit
//! or pay out a second time. The tombstone keeps the PDA occupied forever:
//! `registry::initialize_v3_account` refuses a non-zero header, so even a
//! topped-up, regrown tombstone never initializes into a market again.

use pinocchio::{
    cpi::{Seed, Signer},
    error::ProgramError,
    AccountView, Address, ProgramResult,
};
use pinocchio_token::{
    instructions::{CloseAccount, Transfer},
    state::Account as TokenAccount,
};

use crate::{
    book::NONE,
    error::EquinoxError,
    inbox,
    state::{DelegationStatus, TRADER_SEAT_SIZE},
    v3::{self, V3_EXECUTION_BUNDLE_LEN as BUNDLE},
};

pub const V3_CORE_TOMBSTONE: [u8; 8] = *b"STKMKX03";

const SEAT_SHARD_START: usize = 1 + 2 * v3::V3_BOOK_PAGES_PER_SIDE;
// Book page 0 metadata, see `v3.rs`.
const BOOK_FIXED_ROOT: usize = 44;
const BOOK_PEGGED_ROOT: usize = 48;
const SHARD_HEADER: usize = 44;

/// Opcode 68. `[core (writable), market authority (signer)]`, data `[68, mode]`.
/// Runs wherever the core lives (L1 or the rollup).
pub fn set_v3_admin_mode(
    program_id: &Address,
    accounts: &mut [AccountView],
    mode: u8,
) -> ProgramResult {
    if mode > v3::V3_ADMIN_HALTED {
        return Err(EquinoxError::InvalidInstruction.into());
    }
    v3::authority_core(program_id, accounts)?[v3::V3_CORE_ADMIN_MODE_OFFSET] = mode;
    Ok(())
}

/// Opcodes 69 (protocol fees) and 70 (insurance), on L1 after undelegation.
/// `[bundle x 27, authority (signer), destination token (w), mint, vault (w),
/// vault_authority, token_program]`, data `[op, amount: u64]`. The vault must
/// still cover every trader claim after the payout.
pub fn withdraw_v3_ledger(
    program_id: &Address,
    accounts: &mut [AccountView],
    amount: u64,
    from_insurance: bool,
) -> ProgramResult {
    if accounts.len() != BUNDLE + 6 || amount == 0 {
        return Err(ProgramError::NotEnoughAccountKeys);
    }
    reject_duplicates(accounts)?;
    v3::validate_v3_withdrawal_readiness(program_id, &accounts[..BUNDLE])?;
    let core_key = *accounts[0].address();
    let ledger_offset = if from_insurance {
        v3::V3_CORE_INSURANCE_BALANCE_OFFSET
    } else {
        v3::V3_CORE_PROTOCOL_FEE_BALANCE_OFFSET
    };
    let (balance, liability) = {
        let core = unsafe { accounts[0].borrow_unchecked() };
        check_authority(core, &accounts[BUNDLE])?;
        check_custody(program_id, core, &core_key, &accounts[BUNDLE + 2..])?;
        (
            v3::core_i128(core, ledger_offset)?,
            v3::core_i128(core, v3::V3_CORE_VAULT_LIABILITY_OFFSET)?,
        )
    };
    let updated = balance
        .checked_sub(i128::from(amount))
        .filter(|value| *value >= 0)
        .ok_or(EquinoxError::CustodyViolation)?;
    {
        let mint = accounts[BUNDLE + 2].address();
        let destination = TokenAccount::from_account_view(&accounts[BUNDLE + 1])
            .map_err(|_| EquinoxError::CustodyViolation)?;
        let vault = TokenAccount::from_account_view(&accounts[BUNDLE + 3])
            .map_err(|_| EquinoxError::CustodyViolation)?;
        if destination.mint() != mint || i128::from(vault.amount()) - i128::from(amount) < liability
        {
            return Err(EquinoxError::CustodyViolation.into());
        }
    }
    let (_, bump) = vault_authority(program_id, &core_key);
    let bump = [bump];
    let seeds = [
        Seed::from(b"vault-authority"),
        Seed::from(core_key.as_ref()),
        Seed::from(&bump),
    ];
    Transfer::<&AccountView>::new(
        &accounts[BUNDLE + 3],
        &accounts[BUNDLE + 1],
        &accounts[BUNDLE + 4],
        amount,
    )
    .invoke_signed_with_program(&[Signer::from(&seeds)], accounts[BUNDLE + 5].address())?;
    let (core_accounts, tail) = accounts.split_at_mut(1);
    v3::set_core_i128(
        unsafe { core_accounts[0].borrow_unchecked_mut() },
        ledger_offset,
        updated,
    )?;
    let events = &mut tail[SEAT_SHARD_START - 1 + v3::V3_SEAT_SHARDS..BUNDLE - 1];
    v3::append_event_record(
        program_id,
        &mut core_accounts[0],
        events,
        if from_insurance {
            crate::events::EventKind::InsuranceFundChanged as u16
        } else {
            crate::events::EventKind::ProtocolFeesChanged as u16
        },
        &crate::events::payload_seat_amount(crate::events::NO_SEAT, amount, updated as u64),
        crate::handlers::event_timestamp(),
    )
}

/// Opcode 71, on L1 after undelegation. `[bundle x 27 (w), authority (signer, w),
/// vault (w), vault_authority, token_program, oracle_snapshot (w, optional)]`,
/// data `[71]`. Requires an empty market: no trader claims, positions or
/// orders, zero fee and insurance ledgers, and an empty vault. Every lamport of
/// the 26 child accounts, the vault and the snapshot goes to the authority; the
/// core keeps only the rent of its 8-byte tombstone.
pub fn close_v3_market(program_id: &Address, accounts: &mut [AccountView]) -> ProgramResult {
    if accounts.len() != BUNDLE + 4 && accounts.len() != BUNDLE + 5 {
        return Err(ProgramError::NotEnoughAccountKeys);
    }
    reject_duplicates(accounts)?;
    v3::validate_execution_bundle(program_id, &accounts[..BUNDLE], true)?;
    let core_key = *accounts[0].address();
    if !accounts[BUNDLE].is_writable() {
        return Err(ProgramError::InvalidAccountData);
    }
    {
        let core = unsafe { accounts[0].borrow_unchecked() };
        check_authority(core, &accounts[BUNDLE])?;
        let status = core[v3::V3_CORE_DELEGATION_STATUS_OFFSET];
        if status != DelegationStatus::NotDelegated as u8
            && status != DelegationStatus::Restored as u8
        {
            return Err(EquinoxError::CustodyViolation.into());
        }
        if *accounts[BUNDLE + 1].address() != crate::handlers::derive_vault(&core_key, program_id)
            || *accounts[BUNDLE + 2].address() != vault_authority(program_id, &core_key).0
            || *accounts[BUNDLE + 3].address() != pinocchio_token::ID
        {
            return Err(EquinoxError::CustodyViolation.into());
        }
        if v3::core_i128(core, v3::V3_CORE_VAULT_LIABILITY_OFFSET)? != 0
            || v3::core_i128(core, v3::V3_CORE_PROTOCOL_FEE_BALANCE_OFFSET)? != 0
            || v3::core_i128(core, v3::V3_CORE_INSURANCE_BALANCE_OFFSET)? != 0
        {
            return Err(EquinoxError::MarketNotEmpty.into());
        }
    }
    check_market_empty(&accounts[..BUNDLE])?;
    if accounts.len() == BUNDLE + 5
        && (*accounts[BUNDLE + 4].address() != v3::derive_oracle_snapshot_v3(program_id, &core_key)
            || !accounts[BUNDLE + 4].owned_by(program_id))
    {
        return Err(EquinoxError::InvalidInstruction.into());
    }
    if accounts[BUNDLE + 1].data_len() != 0 {
        if TokenAccount::from_account_view(&accounts[BUNDLE + 1])
            .map_err(|_| EquinoxError::CustodyViolation)?
            .amount()
            != 0
        {
            return Err(EquinoxError::MarketNotEmpty.into());
        }
        let (_, bump) = vault_authority(program_id, &core_key);
        let bump = [bump];
        let seeds = [
            Seed::from(b"vault-authority"),
            Seed::from(core_key.as_ref()),
            Seed::from(&bump),
        ];
        CloseAccount::<&AccountView>::new(
            &accounts[BUNDLE + 1],
            &accounts[BUNDLE],
            &accounts[BUNDLE + 2],
        )
        .invoke_signed_with_program(&[Signer::from(&seeds)], accounts[BUNDLE + 3].address())?;
    }
    let (owned, rest) = accounts.split_at_mut(BUNDLE);
    let (authority, rest) = rest
        .split_first_mut()
        .ok_or(ProgramError::NotEnoughAccountKeys)?;
    for account in owned[1..].iter_mut().chain(rest.get_mut(3)) {
        drain(account, authority, 0)?;
        account.close()?;
    }
    let keep = crate::handlers::current_rent()?.try_minimum_balance(V3_CORE_TOMBSTONE.len())?;
    let core = &mut owned[0];
    drain(core, authority, keep)?;
    unsafe {
        core.borrow_unchecked_mut()[..V3_CORE_TOMBSTONE.len()].copy_from_slice(&V3_CORE_TOMBSTONE);
        // Shrinking needs no resize API: the runtime takes the new length
        // from the account descriptor, as in `registry::create_market_account`.
        core::ptr::write_unaligned(
            &mut (*core.account_mut_ptr()).data_len as *mut u64,
            V3_CORE_TOMBSTONE.len() as u64,
        );
    }
    Ok(())
}

/// Opcode 72. `[receipt (w), trader (signer, w), core]`, data `[72]`. A trader
/// reclaims a deposit or payout receipt once its market is a tombstone.
pub fn close_v3_receipt(program_id: &Address, accounts: &mut [AccountView]) -> ProgramResult {
    let [receipt, trader, core] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    if !trader.is_signer() || !trader.is_writable() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    if !core.owned_by(program_id) || unsafe { core.borrow_unchecked() } != &V3_CORE_TOMBSTONE[..] {
        return Err(EquinoxError::MarketNotEmpty.into());
    }
    {
        let bytes = unsafe { receipt.borrow_unchecked() };
        if !receipt.owned_by(program_id) || bytes.len() != inbox::RECEIPT_SIZE {
            return Err(EquinoxError::InvalidInstruction.into());
        }
        // The PDA binds the receipt to this core and this trader.
        let expected = if bytes[0..8] == inbox::RECEIPT_DISCRIMINATOR {
            inbox::derive_receipt(program_id, core.address(), trader.address()).0
        } else if bytes[0..8] == inbox::PAYOUT_DISCRIMINATOR {
            inbox::derive_payout_receipt(program_id, core.address(), trader.address()).0
        } else {
            return Err(EquinoxError::InvalidInstruction.into());
        };
        if expected != *receipt.address() {
            return Err(EquinoxError::InvalidInstruction.into());
        }
    }
    drain(receipt, trader, 0)?;
    receipt.close()
}

/// Moves everything above `keep` lamports from `account` to `recipient`.
fn drain(account: &mut AccountView, recipient: &mut AccountView, keep: u64) -> ProgramResult {
    let amount = account.lamports().saturating_sub(keep);
    account.set_lamports(account.lamports() - amount);
    recipient.set_lamports(
        recipient
            .lamports()
            .checked_add(amount)
            .ok_or(EquinoxError::ArithmeticOverflow)?,
    );
    Ok(())
}

fn reject_duplicates(accounts: &[AccountView]) -> ProgramResult {
    for index in 0..accounts.len() {
        if accounts[..index]
            .iter()
            .any(|other| other.address() == accounts[index].address())
        {
            return Err(EquinoxError::CustodyViolation.into());
        }
    }
    Ok(())
}

fn check_authority(core: &[u8], authority: &AccountView) -> ProgramResult {
    if !authority.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    if core[v3::V3_CORE_MARKET_AUTHORITY_OFFSET..v3::V3_CORE_MARKET_AUTHORITY_OFFSET + 32]
        != *authority.address().as_ref()
    {
        return Err(EquinoxError::CustodyViolation.into());
    }
    Ok(())
}

/// `[mint, vault, vault_authority, token_program]` match the core.
fn check_custody(
    program_id: &Address,
    core: &[u8],
    core_key: &Address,
    custody: &[AccountView],
) -> ProgramResult {
    let vault =
        TokenAccount::from_account_view(&custody[1]).map_err(|_| EquinoxError::CustodyViolation)?;
    if *custody[0].address() != Address::new_from_array(core[76..108].try_into().unwrap())
        || *custody[1].address() != crate::handlers::derive_vault(core_key, program_id)
        || *custody[2].address() != vault_authority(program_id, core_key).0
        || *custody[3].address() != pinocchio_token::ID
        || vault.mint() != custody[0].address()
        || vault.owner() != custody[2].address()
    {
        return Err(EquinoxError::CustodyViolation.into());
    }
    Ok(())
}

fn vault_authority(program_id: &Address, core_key: &Address) -> (Address, u8) {
    Address::find_program_address(&[b"vault-authority", core_key.as_ref()], program_id)
}

/// No resting order on either side and no occupied seat holding collateral,
/// a position, reserved margin or open orders.
fn check_market_empty(bundle: &[AccountView]) -> ProgramResult {
    for side in 0..2 {
        let page = unsafe { bundle[1 + side * v3::V3_BOOK_PAGES_PER_SIDE].borrow_unchecked() };
        for root in [BOOK_FIXED_ROOT, BOOK_PEGGED_ROOT] {
            if u32::from_le_bytes(page[root..root + 4].try_into().unwrap()) != NONE {
                return Err(EquinoxError::MarketNotEmpty.into());
            }
        }
    }
    for shard in &bundle[SEAT_SHARD_START..SEAT_SHARD_START + v3::V3_SEAT_SHARDS] {
        let bytes = unsafe { shard.borrow_unchecked() };
        for slot in 0..v3::V3_SEATS_PER_SHARD {
            let seat = &bytes[SHARD_HEADER + slot * TRADER_SEAT_SIZE..][..TRADER_SEAT_SIZE];
            let field = |offset: usize, len: usize| {
                seat[offset..offset + len].iter().any(|byte| *byte != 0)
            };
            if seat[v3::V3_SEAT_OCCUPANCY_OFFSET] != 0
                && (field(v3::V3_SEAT_AVAILABLE_COLLATERAL_OFFSET, 16)
                    || field(v3::V3_SEAT_RESERVED_MARGIN_OFFSET, 16)
                    || field(v3::V3_SEAT_BASE_POSITION_OFFSET, 16)
                    || field(v3::V3_SEAT_OPEN_ORDER_COUNT_OFFSET, 4))
            {
                return Err(EquinoxError::MarketNotEmpty.into());
            }
        }
    }
    Ok(())
}
