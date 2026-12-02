//! Equinox v2: one vault, one cross-margin account per user, books kept only
//! in the MagicBlock rollup, and payouts bounded by a global checkpoint.
//! See `README.md` for the account model, opcode table and invariants.
#![no_std]

pinocchio::nostd_panic_handler!();

/// `[Seed; N]` for a PDA signer, from byte-slice expressions.
#[macro_export]
macro_rules! seeds {
    ($($seed:expr),+ $(,)?) => {
        [$(pinocchio::cpi::Seed::from(AsRef::<[u8]>::as_ref($seed))),+]
    };
}

pub mod book;
pub mod checkpoint;
pub mod close;
pub mod custody;
pub mod error;
pub mod exchange;
pub mod funding;
pub mod liquidation;
pub mod lp;
pub mod magicblock;
pub mod market;
pub mod oracle;
pub mod risk;
pub mod session;
pub mod state;
pub mod trade;

use pinocchio::{error::ProgramError, AccountView, Address, ProgramResult};

use crate::error::Error;

include!(concat!(env!("OUT_DIR"), "/program_id.rs"));

/// Opcodes.
pub mod opcode {
    pub const INIT_EXCHANGE: u8 = 0;
    pub const SET_ROLES: u8 = 1;
    pub const SET_PAUSE: u8 = 2;
    pub const INIT_SINGLETONS: u8 = 3;
    pub const OPEN_ACCOUNT: u8 = 4;
    pub const DEPOSIT: u8 = 5;
    pub const LIST_MARKET: u8 = 6;
    pub const SET_MARKET: u8 = 7;
    pub const CREATE_BOOK: u8 = 8;
    pub const REINIT_BOOK: u8 = 9;
    pub const POST_PRICE: u8 = 10;
    pub const PLACE_ORDER: u8 = 11;
    pub const CANCEL_ORDER: u8 = 12;
    pub const CONSUME_EVENTS: u8 = 13;
    pub const BEGIN_CHECKPOINT: u8 = 14;
    pub const CHECKPOINT_USER: u8 = 15;
    pub const FINISH_CHECKPOINT: u8 = 16;
    pub const REQUEST_WITHDRAWAL: u8 = 17;
    pub const PAY_WITHDRAWAL: u8 = 18;
    pub const UPDATE_FUNDING: u8 = 19;
    pub const OPEN_FUND: u8 = 20;
    pub const LIQUIDATE: u8 = 21;
    pub const SET_LP_CONFIG: u8 = 22;
    pub const LP_DEPOSIT: u8 = 23;
    pub const LP_REQUEST_REDEEM: u8 = 24;
    pub const LP_REDEEM: u8 = 25;
    pub const OPEN_SESSION: u8 = 26;
    pub const CLOSE_SESSION: u8 = 27;
    pub const RELEASE_ACCOUNT: u8 = 28;
    pub const CLOSE_ACCOUNT: u8 = 29;
    pub const CLOSE_BOOKS: u8 = 30;
    pub const CLOSE_MARKET: u8 = 31;
}

pub fn process_instruction(
    program_id: &Address,
    accounts: &mut [AccountView],
    data: &[u8],
) -> ProgramResult {
    if program_id != &ID {
        return Err(ProgramError::IncorrectProgramId);
    }
    let accounts: &[AccountView] = accounts;
    if data.starts_with(&magicblock::EXTERNAL_UNDELEGATE_DISCRIMINATOR) {
        return magicblock::external_undelegate(program_id, accounts, data);
    }
    let (&tag, rest) = data.split_first().ok_or(Error::InvalidInstruction)?;
    let mut data = Reader(rest);
    let data = &mut data;
    use opcode::*;
    match tag {
        INIT_EXCHANGE => exchange::init_exchange(program_id, accounts, data),
        SET_ROLES => exchange::set_roles(program_id, accounts, data),
        SET_PAUSE => exchange::set_pause(program_id, accounts, data),
        INIT_SINGLETONS => exchange::init_singletons(program_id, accounts),
        OPEN_ACCOUNT => custody::open_account(program_id, accounts),
        DEPOSIT => custody::deposit(program_id, accounts, data),
        LIST_MARKET => market::list_market(program_id, accounts, data),
        SET_MARKET => market::set_market(program_id, accounts, data),
        CREATE_BOOK => market::create_book(program_id, accounts, data),
        REINIT_BOOK => market::reinit_book(program_id, accounts),
        POST_PRICE => oracle::post_price(program_id, accounts, data),
        PLACE_ORDER => trade::place_order(program_id, accounts, data),
        CANCEL_ORDER => trade::cancel_order(program_id, accounts, data),
        CONSUME_EVENTS => trade::consume_events(program_id, accounts, data),
        BEGIN_CHECKPOINT => checkpoint::begin(program_id, accounts),
        CHECKPOINT_USER => checkpoint::checkpoint_user(program_id, accounts),
        FINISH_CHECKPOINT => checkpoint::finish(program_id, accounts),
        REQUEST_WITHDRAWAL => custody::request_withdrawal(program_id, accounts, data),
        PAY_WITHDRAWAL => custody::pay_withdrawal(program_id, accounts),
        UPDATE_FUNDING => funding::update_funding(program_id, accounts),
        OPEN_FUND => custody::open_fund(program_id, accounts, data),
        LIQUIDATE => liquidation::liquidate(program_id, accounts),
        SET_LP_CONFIG => lp::set_lp_config(program_id, accounts, data),
        LP_DEPOSIT => lp::lp_deposit(program_id, accounts, data),
        LP_REQUEST_REDEEM => lp::lp_request_redeem(program_id, accounts, data),
        LP_REDEEM => lp::lp_redeem(program_id, accounts),
        OPEN_SESSION => session::open_session(program_id, accounts, data),
        CLOSE_SESSION => session::close_session(program_id, accounts),
        RELEASE_ACCOUNT => close::release_account(program_id, accounts),
        CLOSE_ACCOUNT => close::close_account(program_id, accounts),
        CLOSE_BOOKS => close::close_books(program_id, accounts),
        CLOSE_MARKET => close::close_market(program_id, accounts),
        _ => Err(Error::InvalidInstruction.into()),
    }
}

/// Little-endian instruction data reader.
pub struct Reader<'a>(pub &'a [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], ProgramError> {
        if self.0.len() < N {
            return Err(Error::InvalidInstruction.into());
        }
        let (head, tail) = self.0.split_at(N);
        self.0 = tail;
        Ok(head.try_into().map_err(|_| Error::InvalidInstruction)?)
    }
    pub fn u8(&mut self) -> Result<u8, ProgramError> {
        Ok(self.take::<1>()?[0])
    }
    pub fn u16(&mut self) -> Result<u16, ProgramError> {
        Ok(u16::from_le_bytes(self.take()?))
    }
    pub fn u32(&mut self) -> Result<u32, ProgramError> {
        Ok(u32::from_le_bytes(self.take()?))
    }
    pub fn u64(&mut self) -> Result<u64, ProgramError> {
        Ok(u64::from_le_bytes(self.take()?))
    }
    pub fn i64(&mut self) -> Result<i64, ProgramError> {
        Ok(i64::from_le_bytes(self.take()?))
    }
    pub fn key(&mut self) -> Result<[u8; 32], ProgramError> {
        self.take()
    }
}

#[cfg(feature = "bpf-entrypoint")]
mod entrypoint {
    use pinocchio::{no_allocator, program_entrypoint, AccountView, Address, ProgramResult};

    program_entrypoint!(process_instruction);
    no_allocator!();

    fn process_instruction(
        program_id: &Address,
        accounts: &mut [AccountView],
        data: &[u8],
    ) -> ProgramResult {
        crate::process_instruction(program_id, accounts, data)
    }
}
