//! The LP vault: one program-owned cross-margin account that quotes every
//! book through a strategy key. LPs move collateral in for shares at the
//! vault's equity (NAV) and back out after a delay. Every move is between
//! two accounts in the rollup, both flagged for the next checkpoint.

use pinocchio::{cpi::Signer, error::ProgramError, AccountView, Address, ProgramResult};

use crate::{
    checkpoint::{load_checkpoint_mut, mark_user_dirty},
    custody,
    error::Error,
    risk::{self, Health},
    state::*,
    Reader,
};

pub const MAX_BAND_BPS: u16 = 1_000;

/// 22 `SetLpConfig` (L1, admin): `[admin (s,w), exchange, lp_config (w),
/// system_program]`, data `strategy [32], band_bps u16, redeem_delay i64,
/// market u16, max_position u64`. Creates the config on first use. `market
/// = 0xFFFF` leaves every position cap as it is.
pub fn set_lp_config(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [admin, exchange, config, _system, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let strategy = data.key()?;
    let band_bps = data.u16()?;
    let redeem_delay = data.i64()?;
    let market = data.u16()?;
    let max_position = data.u64()?;
    let state = load_exchange(exchange, program_id)?;
    if !admin.is_signer() || admin.address().to_bytes() != state.admin {
        return Err(Error::Unauthorized.into());
    }
    if band_bps > MAX_BAND_BPS
        || redeem_delay < 0
        || (market != NO_MARKET && market as usize >= MAX_MARKETS)
    {
        return Err(Error::InvalidInstruction.into());
    }
    if config.owned_by(&pinocchio_system::ID) {
        let (address, bump) = Address::find_program_address(&[LP_CONFIG_SEED], program_id);
        if *config.address() != address {
            return Err(Error::InvalidAccount.into());
        }
        let b = [bump];
        create_pda(
            admin,
            config,
            LpConfig::LEN,
            program_id,
            &[Signer::from(&crate::seeds!(LP_CONFIG_SEED, &b))],
        )?;
        init_header::<LpConfig>(bytes_mut(config), bump)?;
    }
    let config = load_mut::<LpConfig, 1>(config, &[LP_CONFIG_SEED], program_id)?;
    config.strategy = strategy;
    config.band_bps = band_bps;
    config.redeem_delay = redeem_delay;
    if market != NO_MARKET {
        config.max_position[market as usize] = max_position;
    }
    Ok(())
}

fn load_vault<'a>(
    view: &'a AccountView,
    program_id: &Address,
) -> Result<&'a mut UserAccount, ProgramError> {
    let owner = fund_owner(FUND_LP_VAULT, program_id).to_bytes();
    load_mut::<UserAccount, 2>(view, &[USER_SEED, &owner], program_id)
}

fn fresh_health(user: &UserAccount, board: &PriceBoard, now: i64) -> Result<Health, Error> {
    let health = risk::health(user, board, now)?;
    if health.stale {
        return Err(Error::StalePrice);
    }
    Ok(health)
}

/// Shares for `amount` at the vault's `nav` with `issued` shares out,
/// rounded down. The first deposit sets one share per atom.
pub fn shares_for(amount: u64, nav: i128, issued: u64) -> Result<u64, Error> {
    if issued == 0 {
        return Ok(amount);
    }
    if nav <= 0 {
        return Err(Error::InsufficientCollateral);
    }
    u64::try_from(i128::from(amount) * i128::from(issued) / nav)
        .map_err(|_| Error::ArithmeticOverflow)
}

/// Value of `shares` at `nav`, rounded down.
pub fn value_of(shares: u64, nav: i128, issued: u64) -> Result<i128, Error> {
    if issued == 0 {
        return Err(Error::InvalidInstruction);
    }
    Ok(i128::from(shares) * nav.max(0) / i128::from(issued))
}

fn moved(from: &mut UserAccount, to: &mut UserAccount, amount: i128) -> Result<(), Error> {
    from.collateral = risk::to_i64(i128::from(from.collateral) - amount)?;
    to.collateral = risk::to_i64(i128::from(to.collateral) + amount)?;
    Ok(())
}

/// 23 `LpDeposit` (rollup): `[owner (s), exchange, user (w), receipt,
/// ticket, lp_user (w), price_board, checkpoint (w)]`, data `amount u64`.
/// Moves free collateral into the vault for shares at its current NAV.
pub fn lp_deposit(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [owner, exchange, user, receipt, ticket, vault, board, checkpoint, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let amount = data.u64()?;
    if !owner.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    let state = load_exchange(exchange, program_id)?;
    if state.pause & PAUSE_TRADING != 0 {
        return Err(Error::Paused.into());
    }
    let ckpt = load_checkpoint_mut(checkpoint, program_id)?;
    let account = custody::load_user(
        program_id,
        &owner.address().to_bytes(),
        user,
        receipt,
        ticket,
    )?;
    let vault = load_vault(vault, program_id)?;
    let board = load::<PriceBoard, 1>(board, &[PRICE_BOARD_SEED], program_id, false)?;
    let now = now()?;
    let health = fresh_health(account, board, now)?;
    if amount == 0 || i128::from(amount) > health.free(account.collateral) {
        return Err(Error::InsufficientCollateral.into());
    }
    let shares = shares_for(
        amount,
        fresh_health(vault, board, now)?.equity,
        vault.lp_shares,
    )?;
    if shares == 0 {
        return Err(Error::InvalidInstruction.into());
    }
    moved(account, vault, i128::from(amount))?;
    account.lp_shares = account
        .lp_shares
        .checked_add(shares)
        .ok_or(Error::ArithmeticOverflow)?;
    vault.lp_shares = vault
        .lp_shares
        .checked_add(shares)
        .ok_or(Error::ArithmeticOverflow)?;
    mark_user_dirty(account, ckpt)?;
    mark_user_dirty(vault, ckpt)?;
    Ok(())
}

/// 24 `LpRequestRedeem` (rollup): `[owner (s), exchange, user (w), receipt,
/// ticket]`, data `shares u64`. Starts the redemption delay; a new request
/// replaces the old one and restarts it.
pub fn lp_request_redeem(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [owner, exchange, user, receipt, ticket, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let shares = data.u64()?;
    if !owner.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    load_exchange(exchange, program_id)?;
    let account = custody::load_user(
        program_id,
        &owner.address().to_bytes(),
        user,
        receipt,
        ticket,
    )?;
    if shares == 0 || shares > account.lp_shares {
        return Err(Error::InvalidInstruction.into());
    }
    account.lp_redeem_shares = shares;
    account.lp_redeem_at = now()?;
    Ok(())
}

/// 25 `LpRedeem` (rollup): `[owner (s), exchange, lp_config, user (w),
/// receipt, ticket, lp_user (w), price_board, checkpoint (w)]`. After the
/// delay, burns the requested shares for their NAV value, paid from the
/// vault's free collateral only.
pub fn lp_redeem(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [owner, exchange, config, user, receipt, ticket, vault, board, checkpoint, ..] = accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    if !owner.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    let state = load_exchange(exchange, program_id)?;
    if state.pause & PAUSE_TRADING != 0 {
        return Err(Error::Paused.into());
    }
    let config = load::<LpConfig, 1>(config, &[LP_CONFIG_SEED], program_id, false)?;
    let ckpt = load_checkpoint_mut(checkpoint, program_id)?;
    let account = custody::load_user(
        program_id,
        &owner.address().to_bytes(),
        user,
        receipt,
        ticket,
    )?;
    let vault = load_vault(vault, program_id)?;
    let board = load::<PriceBoard, 1>(board, &[PRICE_BOARD_SEED], program_id, false)?;
    let now = now()?;
    let shares = account.lp_redeem_shares.min(account.lp_shares);
    if shares == 0 {
        return Err(Error::InvalidInstruction.into());
    }
    if now < account.lp_redeem_at.saturating_add(config.redeem_delay) {
        return Err(Error::RedeemLocked.into());
    }
    let health = fresh_health(vault, board, now)?;
    let value = value_of(shares, health.equity, vault.lp_shares)?;
    if value > health.free(vault.collateral) {
        return Err(Error::InsufficientCollateral.into());
    }
    moved(vault, account, value)?;
    account.lp_shares -= shares;
    vault.lp_shares = vault
        .lp_shares
        .checked_sub(shares)
        .ok_or(Error::ArithmeticOverflow)?;
    account.lp_redeem_shares = 0;
    mark_user_dirty(account, ckpt)?;
    mark_user_dirty(vault, ckpt)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_and_value_round_toward_the_vault() {
        assert_eq!(shares_for(1_000, 0, 0), Ok(1_000));
        // NAV 3,000 over 2,000 shares: 1,000 buys 666.67 -> 666 shares.
        assert_eq!(shares_for(1_000, 3_000, 2_000), Ok(666));
        // 666 shares of 2,666 at NAV 4,000 are worth 999.25 -> 999.
        assert_eq!(value_of(666, 4_000, 2_666), Ok(999));
        assert_eq!(shares_for(1_000, 0, 10), Err(Error::InsufficientCollateral));
        assert_eq!(value_of(10, -5, 10), Ok(0));
    }
}
