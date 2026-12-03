//! Exchange setup and roles (all L1).

use pinocchio::{cpi::Signer, error::ProgramError, AccountView, Address, ProgramResult};
use pinocchio_token::instructions::InitializeAccount3;

use crate::{
    error::Error,
    magicblock::{self, DelegationTail},
    state::*,
    Reader,
};

pub const MAX_FEE_BPS: u16 = 100;
const TOKEN_ACCOUNT_LEN: usize = 165;

/// 0 `InitExchange`: `[admin (s,w), exchange (w), vault_authority, vault (w),
/// mint, token_program, system_program]`, data `taker_fee_bps u16,
/// maker_fee_bps u16, validator [32]` (zero validator = no rollup).
pub fn init_exchange(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [admin, exchange, vault_authority, vault, mint, token_program, _system, ..] = accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let taker_fee_bps = data.u16()?;
    let maker_fee_bps = data.u16()?;
    let validator = data.key()?;
    if !admin.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    if taker_fee_bps > MAX_FEE_BPS || maker_fee_bps > taker_fee_bps {
        return Err(Error::InvalidInstruction.into());
    }
    if *token_program.address() != pinocchio_token::ID || !mint.owned_by(&pinocchio_token::ID) {
        return Err(Error::InvalidAccount.into());
    }
    let (exchange_address, bump) = exchange_address(program_id);
    let (authority_address, authority_bump) =
        Address::find_program_address(&[VAULT_AUTHORITY_SEED], program_id);
    let (vault_address, vault_bump) = Address::find_program_address(&[VAULT_SEED], program_id);
    if *exchange.address() != exchange_address
        || *vault_authority.address() != authority_address
        || *vault.address() != vault_address
    {
        return Err(Error::InvalidAccount.into());
    }
    let b = [bump];
    create_pda(
        admin,
        exchange,
        Exchange::LEN,
        program_id,
        &[Signer::from(&crate::seeds!(EXCHANGE_SEED, &b))],
    )?;
    let vb = [vault_bump];
    create_pda(
        admin,
        vault,
        TOKEN_ACCOUNT_LEN,
        &pinocchio_token::ID,
        &[Signer::from(&crate::seeds!(VAULT_SEED, &vb))],
    )?;
    InitializeAccount3::new(vault, mint, &authority_address).invoke()?;

    let state = init_header::<Exchange>(bytes_mut(exchange), bump)?;
    state.vault_authority_bump = authority_bump;
    state.vault_bump = vault_bump;
    state.taker_fee_bps = taker_fee_bps;
    state.maker_fee_bps = maker_fee_bps;
    state.admin = admin.address().to_bytes();
    state.collateral_mint = mint.address().to_bytes();
    state.vault = vault_address.to_bytes();
    state.validator = validator;
    Ok(())
}

fn load_exchange_mut<'a>(
    view: &'a AccountView,
    program_id: &Address,
) -> Result<&'a mut Exchange, ProgramError> {
    load_mut::<Exchange, 1>(view, &[EXCHANGE_SEED], program_id)
}

/// 1 `SetRoles`: `[admin (s), exchange (w)]`, data `new_admin [32]
/// (zero = keep), guardian [32], reporter0 [32], reporter1 [32], keeper [32],
/// taker_fee_bps u16, maker_fee_bps u16`.
pub fn set_roles(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [admin, exchange, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let state = load_exchange_mut(exchange, program_id)?;
    if !admin.is_signer() || admin.address().to_bytes() != state.admin {
        return Err(Error::Unauthorized.into());
    }
    let new_admin = data.key()?;
    let guardian = data.key()?;
    let reporters = [data.key()?, data.key()?];
    let keeper = data.key()?;
    let taker_fee_bps = data.u16()?;
    let maker_fee_bps = data.u16()?;
    if taker_fee_bps > MAX_FEE_BPS || maker_fee_bps > taker_fee_bps {
        return Err(Error::InvalidInstruction.into());
    }
    if new_admin != [0; 32] {
        state.admin = new_admin;
    }
    state.guardian = guardian;
    state.reporters = reporters;
    state.keeper = keeper;
    state.taker_fee_bps = taker_fee_bps;
    state.maker_fee_bps = maker_fee_bps;
    Ok(())
}

/// 2 `SetPause`: `[signer, exchange (w)]`, data `flags u8`. The admin sets
/// the flags; the guardian can only add pause bits.
pub fn set_pause(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [signer, exchange, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let flags = data.u8()?;
    let state = load_exchange_mut(exchange, program_id)?;
    let key = signer.address().to_bytes();
    if !signer.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    if key == state.admin {
        state.pause = flags;
    } else if state.guardian != [0; 32] && key == state.guardian {
        state.pause |= flags;
    } else {
        return Err(Error::Unauthorized.into());
    }
    Ok(())
}

/// 3 `InitSingletons`: `[admin (s,w), exchange, checkpoint (w), price_board
/// (w), system_program]`, then in rollup mode two delegation tails
/// (checkpoint, price board), each `[buffer, record, metadata,
/// delegation_program, this_program]`.
pub fn init_singletons(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [admin, exchange, checkpoint, board, system, tails @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let state = load_exchange(exchange, program_id)?;
    if !admin.is_signer() || admin.address().to_bytes() != state.admin {
        return Err(Error::Unauthorized.into());
    }
    let (checkpoint_address, checkpoint_bump) =
        Address::find_program_address(&[CHECKPOINT_SEED], program_id);
    let (board_address, board_bump) =
        Address::find_program_address(&[PRICE_BOARD_SEED], program_id);
    if *checkpoint.address() != checkpoint_address || *board.address() != board_address {
        return Err(Error::InvalidAccount.into());
    }
    let cb = [checkpoint_bump];
    let checkpoint_seeds = crate::seeds!(CHECKPOINT_SEED, &cb);
    let checkpoint_signer = Signer::from(&checkpoint_seeds);
    create_pda(
        admin,
        checkpoint,
        Checkpoint::LEN,
        program_id,
        core::slice::from_ref(&checkpoint_signer),
    )?;
    init_header::<Checkpoint>(bytes_mut(checkpoint), checkpoint_bump)?;

    let bb = [board_bump];
    let board_seeds = crate::seeds!(PRICE_BOARD_SEED, &bb);
    let board_signer = Signer::from(&board_seeds);
    create_pda(
        admin,
        board,
        PriceBoard::LEN,
        program_id,
        core::slice::from_ref(&board_signer),
    )?;
    init_header::<PriceBoard>(bytes_mut(board), board_bump)?;

    if state.rollup() {
        let validator = Address::new_from_array(state.validator);
        let first = DelegationTail::parse(tails)?;
        let second = DelegationTail::parse(tails.get(5..).unwrap_or(&[]))?;
        magicblock::delegate(
            program_id,
            checkpoint,
            &[CHECKPOINT_SEED],
            &checkpoint_signer,
            admin,
            system,
            &first,
            &validator,
        )?;
        magicblock::delegate(
            program_id,
            board,
            &[PRICE_BOARD_SEED],
            &board_signer,
            admin,
            system,
            &second,
            &validator,
        )?;
    }
    Ok(())
}
