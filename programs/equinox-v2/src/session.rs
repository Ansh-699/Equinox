//! Scoped trading sessions, ported from v1 `session.rs` without its
//! per-market and notional limits: a key that may place and cancel orders
//! for one account, expires, and can never withdraw. Withdrawals and LP
//! moves check the account owner's own signature, never a session.

use pinocchio::{cpi::Signer, error::ProgramError, AccountView, Address, ProgramResult};

use crate::{error::Error, state::*, Reader};

/// Longest session a wallet can grant in one signature.
pub const MAX_SESSION_SECONDS: i64 = 7 * 24 * 3600;

/// 26 `OpenSession` (L1): `[owner (s,w), session (w), system_program]`,
/// data `key [32], expires_at i64, actions u8` (1 place, 2 cancel).
pub fn open_session(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [owner, session, _system, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let key = data.key()?;
    let expires_at = data.i64()?;
    let actions = data.u8()?;
    if !owner.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    let owner_key = owner.address().to_bytes();
    let now = now()?;
    if key == [0; 32]
        || key == owner_key
        || actions == 0
        || actions & !(SESSION_PLACE | SESSION_CANCEL) != 0
        || expires_at <= now
        || expires_at > now + MAX_SESSION_SECONDS
    {
        return Err(Error::InvalidInstruction.into());
    }
    let (address, bump) =
        Address::find_program_address(&[SESSION_SEED, &owner_key, &key], program_id);
    if *session.address() != address {
        return Err(Error::InvalidAccount.into());
    }
    let b = [bump];
    create_pda(
        owner,
        session,
        TradingSession::LEN,
        program_id,
        &[Signer::from(&crate::seeds!(
            SESSION_SEED,
            &owner_key,
            &key,
            &b
        ))],
    )?;
    let state = init_header::<TradingSession>(bytes_mut(session), bump)?;
    state.owner = owner_key;
    state.key = key;
    state.expires_at = expires_at;
    state.actions = actions;
    Ok(())
}

/// 27 `CloseSession` (L1): `[owner (s,w), session (w)]`. Revokes the key
/// and returns the rent; works before or after expiry.
pub fn close_session(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [owner, session, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    if !owner.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    let owner_key = owner.address().to_bytes();
    let key = cast::<TradingSession>(bytes(session))?.key;
    // Only the PDA of this owner's signature and the stored key passes.
    load_mut::<TradingSession, 3>(session, &[SESSION_SEED, &owner_key, &key], program_id)?;
    close_account(session, owner)
}
