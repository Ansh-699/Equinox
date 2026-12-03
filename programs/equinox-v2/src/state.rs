//! Fixed account layouts. Every account starts with an 8-byte discriminator,
//! a version byte and its canonical PDA bump, so `load` can check type,
//! version and address (via `derive_address` with the stored bump) on every use.
//!
//! All fields are at most 8-byte aligned and every struct is padded by hand,
//! so the layout is identical on the host and on SBF and needs no packing.

use core::mem::{align_of, size_of};

use pinocchio::{
    cpi::Signer,
    error::ProgramError,
    sysvars::{clock::Clock, rent::Rent, Sysvar},
    AccountView, Address, ProgramResult,
};
use pinocchio_system::instructions::{Allocate, Assign, CreateAccount, Transfer};

use crate::error::Error;

pub const VERSION: u8 = 1;

/// `DELeGGvXpWV2fqJUhqcF5ZSYMS4JTLjteaAMARRSaeSh`. Asserted against
/// `dlp_api::id()` in `tests/encodings.rs`.
pub const DELEGATION_PROGRAM_ID: Address = Address::new_from_array([
    181, 183, 0, 225, 242, 87, 58, 192, 204, 6, 34, 1, 52, 74, 207, 151, 184, 53, 6, 235, 140, 229,
    25, 152, 204, 98, 126, 24, 147, 128, 167, 62,
]);

pub const EXCHANGE_SEED: &[u8] = b"exchange";
pub const VAULT_AUTHORITY_SEED: &[u8] = b"vault-authority";
pub const VAULT_SEED: &[u8] = b"vault";
pub const RECEIPT_SEED: &[u8] = b"receipt";
pub const USER_SEED: &[u8] = b"user";
pub const TICKET_SEED: &[u8] = b"ticket";
pub const CHECKPOINT_SEED: &[u8] = b"checkpoint";
pub const PRICE_BOARD_SEED: &[u8] = b"prices";
pub const MARKET_SEED: &[u8] = b"market";
pub const BOOK_SEED: &[u8] = b"book";
pub const RING_SEED: &[u8] = b"fills";
/// Owner keys of the two program-owned cross-margin accounts. No account
/// lives at these addresses and nobody can sign for them, so neither fund
/// can ever request a withdrawal.
pub const INSURANCE_SEED: &[u8] = b"insurance";
pub const LP_VAULT_SEED: &[u8] = b"lp-vault";
pub const LP_CONFIG_SEED: &[u8] = b"lp-config";
pub const SESSION_SEED: &[u8] = b"session";
pub const FUND_INSURANCE: u8 = 0;
pub const FUND_LP_VAULT: u8 = 1;

/// The owner key of a fund's user account.
pub fn fund_owner(kind: u8, program_id: &Address) -> Address {
    let seed = if kind == FUND_INSURANCE {
        INSURANCE_SEED
    } else {
        LP_VAULT_SEED
    };
    Address::find_program_address(&[seed], program_id).0
}

pub const MAX_MARKETS: usize = 64;
pub const MAX_POSITIONS: usize = 8;
pub const MAX_REPORTERS: usize = 2;
pub const NO_MARKET: u16 = u16::MAX;

/// Exchange pause bits. The guardian may only set bits; the admin may clear them.
pub const PAUSE_DEPOSITS: u8 = 1 << 0;
pub const PAUSE_TRADING: u8 = 1 << 1;
pub const PAUSE_WITHDRAWALS: u8 = 1 << 2;

pub const MODE_ACTIVE: u8 = 0;
pub const MODE_REDUCE_ONLY: u8 = 1;
pub const MODE_HALTED: u8 = 2;
/// Set by `CloseBooks`: the books are gone and the market waits for
/// `CloseMarket`. Treated as halted everywhere.
pub const MODE_CLOSING: u8 = 3;

/// Book pages and the fill ring are ordinary program-owned accounts (LiteSVM
/// and the rollup-less fallback) or MagicBlock ephemeral accounts.
pub const BOOK_PROGRAM_OWNED: u8 = 0;
pub const BOOK_EPHEMERAL: u8 = 1;

/// # Safety
/// Implementors are `repr(C)`, contain only integer or byte-array fields,
/// have no implicit padding, start with `disc: [u8; 8], version: u8, bump: u8`,
/// and are valid for every bit pattern.
pub unsafe trait Layout: Copy {
    const DISC: [u8; 8];
    const LEN: usize = size_of::<Self>();
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Exchange {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub vault_authority_bump: u8,
    pub vault_bump: u8,
    pub pause: u8,
    pub _pad0: u8,
    pub taker_fee_bps: u16,
    pub maker_fee_bps: u16,
    pub market_count: u16,
    pub _pad1: [u8; 4],
    pub admin: [u8; 32],
    /// May only set pause bits.
    pub guardian: [u8; 32],
    pub reporters: [[u8; 32]; MAX_REPORTERS],
    /// Signs begin/finish checkpoint and book re-initialisation.
    pub keeper: [u8; 32],
    pub collateral_mint: [u8; 32],
    pub vault: [u8; 32],
    /// MagicBlock validator the singletons, users and markets are delegated
    /// to. All zero = no rollup: accounts stay program-owned and checkpoints
    /// and withdrawals complete without commits.
    pub validator: [u8; 32],
    /// Unused: the insurance fund is a program-owned user account.
    pub insurance_balance: i64,
    /// Reserved: USDC to charge per withdrawal to cover the L1 action fee.
    pub withdraw_fee: u64,
    /// Bit `i` set: market `i` was closed and its account is gone.
    pub closed_markets: u64,
    pub _reserved: [u8; 120],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Receipt {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub _pad: [u8; 6],
    pub owner: [u8; 32],
    /// Raised by every L1 deposit; the rollup credits the difference.
    pub deposited_total: u64,
    /// Raised by every L1 payout.
    pub paid_total: u64,
    pub _reserved: [u8; 32],
}

/// One market slot of a user's cross-margin account.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Position {
    pub market: u16,
    pub flags: u8,
    pub _pad0: u8,
    /// Book epoch the reservation below was made under. A lower value than
    /// the market's epoch voids `reserved_margin` and `open_orders`.
    pub book_epoch: u32,
    pub open_orders: u32,
    pub _pad1: u32,
    /// Signed lots.
    pub base: i64,
    /// Signed quote value of the open position at entry.
    pub entry: i64,
    pub reserved_margin: i64,
    /// Part 2: funding index snapshot.
    pub funding_index: i64,
    /// Checkpoint id this slot was last counted in.
    pub ckpt_seen: u64,
    /// Lots resting in this market's book under `book_epoch`, both sides.
    pub open_lots: u64,
}

pub const POSITION_DIRTY: u8 = 1;

impl Position {
    pub const EMPTY: Self = Self {
        market: NO_MARKET,
        flags: 0,
        _pad0: 0,
        book_epoch: 0,
        open_orders: 0,
        _pad1: 0,
        base: 0,
        entry: 0,
        reserved_margin: 0,
        funding_index: 0,
        ckpt_seen: 0,
        open_lots: 0,
    };

    pub fn is_dirty(&self) -> bool {
        self.flags & POSITION_DIRTY != 0
    }

    /// A slot whose value can change without the user acting (open
    /// position) or that changed since the last checkpoint must be in the
    /// next checkpoint.
    pub fn needs_checkpoint(&self) -> bool {
        self.market != NO_MARKET && (self.is_dirty() || self.base != 0)
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct UserAccount {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub _pad: [u8; 6],
    pub owner: [u8; 32],
    /// Deposits credited, realised PnL and fees, minus withdrawals debited.
    pub collateral: i64,
    /// `receipt.deposited_total` already credited.
    pub credited_deposits: u64,
    /// Total withdrawals debited from `collateral`; mirrors the ticket.
    pub withdraw_debited_total: u64,
    /// Written only by `checkpoint_user`: the id, the cumulative withdraw
    /// limit (`withdraw_debited_total + free collateral`) and
    /// `credited_deposits` at that instant. `pay_withdrawal` reads only these.
    pub ckpt_id: u64,
    pub ckpt_limit: u64,
    pub ckpt_deposits: u64,
    /// LP vault shares held. On the LP vault's own account: shares issued.
    pub lp_shares: u64,
    /// Shares asked to redeem, and when.
    pub lp_redeem_shares: u64,
    pub lp_redeem_at: i64,
    /// `USER_DIRTY`: collateral moved outside any position slot since the
    /// last checkpoint, so the next checkpoint must write this account.
    pub flags: u8,
    pub _pad1: [u8; 7],
    pub positions: [Position; MAX_POSITIONS],
}

pub const USER_DIRTY: u8 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct WithdrawTicket {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub _pad: [u8; 6],
    pub owner: [u8; 32],
    pub requested_total: u64,
    pub _reserved: [u8; 24],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Checkpoint {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub in_progress: u8,
    pub _pad: [u8; 5],
    pub complete_id: u64,
    pub pending_id: u64,
    pub finished_at: i64,
    /// Users written in the pending checkpoint.
    pub users_written: u64,
    /// Accounts flagged `USER_DIRTY`, and of those not yet written in the
    /// pending checkpoint.
    pub dirty_users: u64,
    pub dirty_remaining: u64,
    pub _reserved: [u8; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PriceSlot {
    /// Quote atoms per lot.
    pub price: i64,
    pub confidence: u64,
    pub publish_time: i64,
    pub sequence: u64,
    /// Copied from the market so a health check needs only the board.
    pub initial_margin_bps: u16,
    pub maintenance_margin_bps: u16,
    pub max_leverage: u16,
    pub mode: u8,
    pub _pad: u8,
    pub book_epoch: u32,
    pub _reserved: u32,
    /// The market's cumulative funding per lot, copied with the risk limits.
    pub funding_index: i64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PriceBoard {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub _pad: [u8; 6],
    pub slots: [PriceSlot; MAX_MARKETS],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Market {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub mode: u8,
    /// Set between begin and finish checkpoint: matching is paused.
    pub checkpoint_lock: u8,
    pub book_kind: u8,
    pub _pad0: u8,
    pub index: u16,
    pub book_epoch: u32,
    /// Slots of this market whose `needs_checkpoint()` is true.
    pub needs_count: u32,
    /// Of those, slots not yet written in the pending checkpoint.
    pub ckpt_remaining: u32,
    pub initial_margin_bps: u16,
    pub maintenance_margin_bps: u16,
    pub max_leverage: u16,
    pub _pad1: [u8; 6],
    pub tick_size: u64,
    /// Base units per lot; informational for clients.
    pub lot_size: u64,
    /// Per-side cap in lots; 0 = uncapped.
    pub max_open_interest: u64,
    pub open_interest_long: u64,
    pub open_interest_short: u64,
    pub order_sequence: u64,
    pub events_pushed: u64,
    pub events_consumed: u64,
    pub fees_accrued: i64,
    pub last_trade_price: i64,
    /// Cumulative funding per lot in quote atoms times `FUNDING_SCALE`;
    /// longs pay its increase, shorts receive it.
    pub funding_index: i64,
    pub funding_updated_at: i64,
    /// Premium used by the last funding update, after the clamp.
    pub funding_premium_bps: i64,
    pub _funding_reserved: [u8; 40],
    pub _reserved: [u8; 72],
}

/// LP vault limits (L1 only; read in the rollup). The strategy key may
/// place and cancel the vault's orders within `band_bps` of the index and
/// within `max_position` lots per market (resting lots included); it can
/// never withdraw.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct LpConfig {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub _pad: [u8; 6],
    pub strategy: [u8; 32],
    pub band_bps: u16,
    pub _pad1: [u8; 6],
    /// Seconds between a redemption request and the redemption.
    pub redeem_delay: i64,
    /// Per market, in lots; 0 = the strategy may not trade it.
    pub max_position: [u64; MAX_MARKETS],
}

/// A scoped trading key (L1 only; read in the rollup): `key` may place
/// and/or cancel orders for `owner`'s account until `expires_at`. It can
/// never withdraw, and the owner closes it for the rent at any time.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct TradingSession {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub actions: u8,
    pub _pad: [u8; 5],
    pub owner: [u8; 32],
    pub key: [u8; 32],
    pub expires_at: i64,
    pub _reserved: [u8; 16],
}

pub const SESSION_PLACE: u8 = 1;
pub const SESSION_CANCEL: u8 = 2;

pub const BOOK_NODES_PER_PAGE: usize = 115;
pub const BOOK_PAGES_PER_SIDE: usize = 4;
pub const BOOK_SLOTS_PER_SIDE: usize = BOOK_NODES_PER_PAGE * BOOK_PAGES_PER_SIDE;
pub const NODE_SIZE: usize = 88;

/// Header of a book page. Page 0 of each side holds that side's tree root
/// and allocator; other pages only hold nodes.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct BookPageHeader {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub side: u8,
    pub page: u8,
    pub epoch: u32,
    pub market: [u8; 32],
    pub root: u32,
    pub free_head: u32,
    pub free_count: u32,
    pub bump_index: u32,
}

pub const BOOK_PAGE_HEADER_SIZE: usize = size_of::<BookPageHeader>();
pub const BOOK_PAGE_SIZE: usize = BOOK_PAGE_HEADER_SIZE + BOOK_NODES_PER_PAGE * NODE_SIZE;

/// A maker fill waiting for `consume_events`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FillEvent {
    pub maker: [u8; 32],
    pub price: i64,
    pub quantity: u64,
    /// Margin the maker reserved for the filled part.
    pub reserve_release: u64,
    pub client_order_id: u64,
    pub sequence: u64,
    pub book_epoch: u32,
    pub maker_side: u8,
    /// The maker order left the book with this fill.
    pub order_done: u8,
    pub _pad: [u8; 2],
    pub _reserved: [u8; 8],
}

pub const RING_CAPACITY: usize = 112;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FillRingHeader {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub _pad: [u8; 2],
    pub epoch: u32,
    pub market: [u8; 32],
    pub head: u64,
    pub tail: u64,
}

pub const RING_HEADER_SIZE: usize = size_of::<FillRingHeader>();
pub const RING_SIZE: usize = RING_HEADER_SIZE + RING_CAPACITY * size_of::<FillEvent>();

unsafe impl Layout for Exchange {
    const DISC: [u8; 8] = *b"EQ2EXCHG";
}
unsafe impl Layout for Receipt {
    const DISC: [u8; 8] = *b"EQ2RCPT_";
}
unsafe impl Layout for UserAccount {
    const DISC: [u8; 8] = *b"EQ2USER_";
}
unsafe impl Layout for WithdrawTicket {
    const DISC: [u8; 8] = *b"EQ2TICKT";
}
unsafe impl Layout for Checkpoint {
    const DISC: [u8; 8] = *b"EQ2CKPT_";
}
unsafe impl Layout for PriceBoard {
    const DISC: [u8; 8] = *b"EQ2PRICE";
}
unsafe impl Layout for Market {
    const DISC: [u8; 8] = *b"EQ2MRKT_";
}
unsafe impl Layout for LpConfig {
    const DISC: [u8; 8] = *b"EQ2LPCFG";
}
unsafe impl Layout for TradingSession {
    const DISC: [u8; 8] = *b"EQ2SESSN";
}
unsafe impl Layout for BookPageHeader {
    const DISC: [u8; 8] = *b"EQ2BOOK_";
    const LEN: usize = BOOK_PAGE_SIZE;
}
unsafe impl Layout for FillRingHeader {
    const DISC: [u8; 8] = *b"EQ2FILLS";
    const LEN: usize = RING_SIZE;
}

const _: () = {
    assert!(size_of::<Exchange>() == 424);
    assert!(size_of::<Receipt>() == 96);
    assert!(size_of::<Position>() == 64);
    assert!(size_of::<UserAccount>() == 640);
    assert!(size_of::<WithdrawTicket>() == 80);
    assert!(size_of::<Checkpoint>() == 80);
    assert!(size_of::<PriceSlot>() == 56);
    assert!(size_of::<PriceBoard>() == 16 + 56 * MAX_MARKETS);
    assert!(size_of::<Market>() == 256);
    assert!(size_of::<LpConfig>() == 576);
    assert!(size_of::<TradingSession>() == 104);
    assert!(size_of::<BookPageHeader>() == 64);
    assert!(size_of::<FillEvent>() == 88);
    assert!(size_of::<FillRingHeader>() == 64);
    assert!(BOOK_PAGE_SIZE == 10_184);
    assert!(RING_SIZE <= 10_240);
};

/// Reads the account's bytes. Accounts are distinct PDAs (checked by the
/// caller), so handing out one mutable view per account cannot alias.
#[allow(clippy::mut_from_ref)]
pub fn bytes_mut(view: &AccountView) -> &mut [u8] {
    unsafe { core::slice::from_raw_parts_mut(view.data_ptr() as *mut u8, view.data_len()) }
}

pub fn bytes(view: &AccountView) -> &[u8] {
    unsafe { core::slice::from_raw_parts(view.data_ptr(), view.data_len()) }
}

/// Casts a type-checked byte prefix. Fails on wrong length, discriminator,
/// version or alignment.
pub fn cast<T: Layout>(data: &[u8]) -> Result<&T, ProgramError> {
    if data.len() < T::LEN
        || data[0..8] != T::DISC
        || data[8] != VERSION
        || !(data.as_ptr() as usize).is_multiple_of(align_of::<T>())
    {
        return Err(Error::InvalidAccount.into());
    }
    Ok(unsafe { &*(data.as_ptr() as *const T) })
}

pub fn cast_mut<T: Layout>(data: &mut [u8]) -> Result<&mut T, ProgramError> {
    cast::<T>(data)?;
    Ok(unsafe { &mut *(data.as_mut_ptr() as *mut T) })
}

/// Checks `view` is the PDA of `seeds` using the bump stored at byte 9.
pub fn check_pda<const N: usize>(
    view: &AccountView,
    seeds: &[&[u8]; N],
    program_id: &Address,
) -> Result<(), ProgramError> {
    let data = bytes(view);
    if data.len() < 10 {
        return Err(Error::InvalidAccount.into());
    }
    if Address::derive_address(seeds, Some(data[9]), program_id) != *view.address() {
        return Err(Error::InvalidAccount.into());
    }
    Ok(())
}

/// Loads a program account for writing: owned by this program, right type,
/// canonical PDA, writable.
#[allow(clippy::mut_from_ref)]
pub fn load_mut<'a, T: Layout, const N: usize>(
    view: &'a AccountView,
    seeds: &[&[u8]; N],
    program_id: &Address,
) -> Result<&'a mut T, ProgramError> {
    if !view.owned_by(program_id) || !view.is_writable() {
        return Err(Error::InvalidAccount.into());
    }
    let account = cast_mut::<T>(bytes_mut(view))?;
    check_pda(view, seeds, program_id)?;
    Ok(account)
}

/// Loads a program account for reading. `delegated_ok` also accepts the
/// L1 copy of a delegated account, owned by the delegation program.
pub fn load<'a, T: Layout, const N: usize>(
    view: &'a AccountView,
    seeds: &[&[u8]; N],
    program_id: &Address,
    delegated_ok: bool,
) -> Result<&'a T, ProgramError> {
    if !(view.owned_by(program_id) || (delegated_ok && view.owned_by(&DELEGATION_PROGRAM_ID))) {
        return Err(Error::InvalidAccount.into());
    }
    let account = cast::<T>(bytes(view))?;
    check_pda(view, seeds, program_id)?;
    Ok(account)
}

pub fn exchange_address(program_id: &Address) -> (Address, u8) {
    Address::find_program_address(&[EXCHANGE_SEED], program_id)
}

pub fn load_exchange<'a>(
    view: &'a AccountView,
    program_id: &Address,
) -> Result<&'a Exchange, ProgramError> {
    load::<Exchange, 1>(view, &[EXCHANGE_SEED], program_id, false)
}

impl Exchange {
    pub fn rollup(&self) -> bool {
        self.validator != [0; 32]
    }

    pub fn is_reporter(&self, key: &Address) -> bool {
        let key = key.to_bytes();
        key != [0; 32] && self.reporters.contains(&key)
    }

    pub fn is_closed(&self, market: u16) -> bool {
        market < 64 && self.closed_markets & (1 << market) != 0
    }

    pub fn is_keeper(&self, key: &Address) -> bool {
        let key = key.to_bytes();
        key == self.admin || (key != [0; 32] && key == self.keeper)
    }
}

impl UserAccount {
    /// The next checkpoint must write this account.
    pub fn needs_checkpoint(&self) -> bool {
        self.flags & USER_DIRTY != 0 || self.positions.iter().any(|p| p.needs_checkpoint())
    }

    pub fn slot(&self, market: u16) -> Option<usize> {
        self.positions.iter().position(|p| p.market == market)
    }

    /// The market's slot, opening a free one if needed.
    pub fn slot_or_open(&mut self, market: u16, book_epoch: u32) -> Result<usize, ProgramError> {
        if let Some(index) = self.slot(market) {
            return Ok(index);
        }
        let index = self
            .positions
            .iter()
            .position(|p| p.market == NO_MARKET)
            .ok_or(Error::TooManyPositions)?;
        self.positions[index] = Position::EMPTY;
        self.positions[index].market = market;
        self.positions[index].book_epoch = book_epoch;
        Ok(index)
    }
}

/// Creates a program-owned PDA of `space` bytes. An address someone
/// pre-funded to block creation is still taken over: transfer the shortfall,
/// allocate and assign, each signed by the PDA.
pub fn create_pda(
    payer: &AccountView,
    account: &AccountView,
    space: usize,
    program_id: &Address,
    signer: &[Signer],
) -> ProgramResult {
    if !account.owned_by(&pinocchio_system::ID) || account.data_len() != 0 {
        return Err(Error::AlreadyInitialized.into());
    }
    let rent = Rent::get()?.try_minimum_balance(space)?;
    let current = account.lamports();
    if current == 0 {
        return CreateAccount {
            from: payer,
            to: account,
            lamports: rent,
            space: space as u64,
            owner: program_id,
        }
        .invoke_signed(signer);
    }
    if rent > current {
        Transfer {
            from: payer,
            to: account,
            lamports: rent - current,
        }
        .invoke()?;
    }
    Allocate {
        account,
        space: space as u64,
    }
    .invoke_signed(signer)?;
    Assign {
        account,
        owner: program_id,
    }
    .invoke_signed(signer)
}

/// Closes a program account: its lamports go to `destination` and its data
/// is dropped.
pub fn close_account(account: &AccountView, destination: &AccountView) -> ProgramResult {
    let (mut account, mut destination) = (account.clone(), destination.clone());
    let lamports = destination
        .lamports()
        .checked_add(account.lamports())
        .ok_or(Error::ArithmeticOverflow)?;
    destination.set_lamports(lamports);
    account.set_lamports(0);
    account.close()
}

pub fn now() -> Result<i64, ProgramError> {
    Ok(Clock::get()?.unix_timestamp)
}

/// Writes the common header of a freshly created account.
pub fn init_header<T: Layout>(data: &mut [u8], bump: u8) -> Result<&mut T, ProgramError> {
    if data.len() < T::LEN || data[0..8] != [0; 8] {
        return Err(Error::AlreadyInitialized.into());
    }
    data[0..8].copy_from_slice(&T::DISC);
    data[8] = VERSION;
    data[9] = bump;
    cast_mut::<T>(data)
}
