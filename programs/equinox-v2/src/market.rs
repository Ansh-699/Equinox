//! Market listing, risk parameters and the rollup-only book accounts.

use pinocchio::{cpi::Signer, error::ProgramError, AccountView, Address, ProgramResult};
use pinocchio_system::instructions::Transfer;

use crate::{
    book::{self, check_page},
    error::Error,
    magicblock::{self, DelegationTail},
    state::*,
    Reader,
};

/// Lamports a market keeps to sponsor its rollup-only accounts: every book
/// page and the fill ring at the ephemeral rate `(len + 60) * 32`.
pub const BOOK_SPONSOR_LAMPORTS: u64 =
    ((2 * BOOK_PAGES_PER_SIDE * (BOOK_PAGE_SIZE + 60) + RING_SIZE + 60) * 32) as u64;

pub const KIND_PAGE: u8 = 0;
pub const KIND_RING: u8 = 1;

pub struct RiskParams {
    pub initial_margin_bps: u16,
    pub maintenance_margin_bps: u16,
    pub max_leverage: u16,
    pub max_open_interest: u64,
}

impl RiskParams {
    fn read(data: &mut Reader) -> Result<Self, ProgramError> {
        let params = Self {
            initial_margin_bps: data.u16()?,
            maintenance_margin_bps: data.u16()?,
            max_leverage: data.u16()?,
            max_open_interest: data.u64()?,
        };
        if params.maintenance_margin_bps == 0
            || params.initial_margin_bps < params.maintenance_margin_bps
            || params.initial_margin_bps > 10_000
            || params.max_leverage == 0
        {
            return Err(Error::InvalidInstruction.into());
        }
        Ok(params)
    }

    fn apply(&self, market: &mut Market) {
        market.initial_margin_bps = self.initial_margin_bps;
        market.maintenance_margin_bps = self.maintenance_margin_bps;
        market.max_leverage = self.max_leverage;
        market.max_open_interest = self.max_open_interest;
    }
}

/// Copies the market's risk limits into its price-board slot so health
/// checks need only the board.
pub fn sync_slot(market: &Market, slot: &mut PriceSlot) {
    slot.initial_margin_bps = market.initial_margin_bps;
    slot.maintenance_margin_bps = market.maintenance_margin_bps;
    slot.max_leverage = market.max_leverage;
    slot.mode = market.mode;
    slot.book_epoch = market.book_epoch;
    slot.funding_index = market.funding_index;
}

pub fn load_market_mut<'a>(
    view: &'a AccountView,
    program_id: &Address,
) -> Result<&'a mut Market, ProgramError> {
    let index = cast::<Market>(bytes(view))?.index.to_le_bytes();
    load_mut::<Market, 2>(view, &[MARKET_SEED, &index], program_id)
}

pub fn load_market<'a>(
    view: &'a AccountView,
    program_id: &Address,
) -> Result<&'a Market, ProgramError> {
    let index = cast::<Market>(bytes(view))?.index.to_le_bytes();
    load::<Market, 2>(view, &[MARKET_SEED, &index], program_id, false)
}

/// 6 `ListMarket` (L1): `[admin (s,w), exchange (w), market (w),
/// system_program]`, then in rollup mode one delegation tail. Data
/// `tick_size u64, lot_size u64, initial_margin_bps u16,
/// maintenance_margin_bps u16, max_leverage u16, max_open_interest u64`.
pub fn list_market(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [admin, exchange, market, system, tails @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let tick_size = data.u64()?;
    let lot_size = data.u64()?;
    let params = RiskParams::read(data)?;
    let state = load_mut::<Exchange, 1>(exchange, &[EXCHANGE_SEED], program_id)?;
    if !admin.is_signer() || admin.address().to_bytes() != state.admin {
        return Err(Error::Unauthorized.into());
    }
    if tick_size == 0 || lot_size == 0 {
        return Err(Error::InvalidInstruction.into());
    }
    if state.market_count as usize >= MAX_MARKETS {
        return Err(Error::TooManyMarkets.into());
    }
    let index = state.market_count;
    let index_seed = index.to_le_bytes();
    let (address, bump) = Address::find_program_address(&[MARKET_SEED, &index_seed], program_id);
    if *market.address() != address {
        return Err(Error::InvalidAccount.into());
    }
    let b = [bump];
    let seeds = crate::seeds!(MARKET_SEED, &index_seed, &b);
    let signer = Signer::from(&seeds);
    create_pda(
        admin,
        market,
        Market::LEN,
        program_id,
        core::slice::from_ref(&signer),
    )?;
    let m = init_header::<Market>(bytes_mut(market), bump)?;
    m.index = index;
    m.tick_size = tick_size;
    m.lot_size = lot_size;
    params.apply(m);
    m.book_kind = if state.rollup() {
        BOOK_EPHEMERAL
    } else {
        BOOK_PROGRAM_OWNED
    };
    state.market_count += 1;

    if state.rollup() {
        Transfer {
            from: admin,
            to: market,
            lamports: BOOK_SPONSOR_LAMPORTS,
        }
        .invoke()?;
        let validator = Address::new_from_array(state.validator);
        let tail = DelegationTail::parse(tails)?;
        magicblock::delegate(
            program_id,
            market,
            &[MARKET_SEED, &index_seed],
            &signer,
            admin,
            system,
            &tail,
            &validator,
        )?;
    }
    Ok(())
}

/// 7 `SetMarket` (rollup, admin): `[admin (s), exchange, market (w),
/// price_board (w)]`, data `mode u8`, then the risk parameters as in
/// `ListMarket`.
pub fn set_market(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [admin, exchange, market, board, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let mode = data.u8()?;
    let params = RiskParams::read(data)?;
    let state = load_exchange(exchange, program_id)?;
    if !admin.is_signer() || admin.address().to_bytes() != state.admin {
        return Err(Error::Unauthorized.into());
    }
    if mode > MODE_HALTED {
        return Err(Error::InvalidInstruction.into());
    }
    let m = load_market_mut(market, program_id)?;
    let board = load_mut::<PriceBoard, 1>(board, &[PRICE_BOARD_SEED], program_id)?;
    if m.mode == MODE_CLOSING {
        return Err(Error::MarketHalted.into());
    }
    m.mode = mode;
    params.apply(m);
    sync_slot(m, &mut board.slots[m.index as usize]);
    Ok(())
}

/// 8 `CreateBook` (rollup; permissionless): `[payer (s,w), exchange,
/// market (w), target (w), system_program, magic_vault, magic_program]`,
/// data `kind u8 (0 page, 1 fill ring), side u8, page u8`.
///
/// Creates one book page or the fill ring for the market's current epoch,
/// or re-initialises one left from an older epoch. In rollup mode the
/// account is a MagicBlock ephemeral account sponsored by the market;
/// otherwise an ordinary program account paid by `payer`.
pub fn create_book(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [payer, exchange, market, target, _system, magic_vault, _magic_program, ..] = accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let kind = data.u8()?;
    let side = data.u8()?;
    let page = data.u8()?;
    load_exchange(exchange, program_id)?;
    let m = load_market_mut(market, program_id)?;
    if m.mode == MODE_CLOSING {
        return Err(Error::MarketHalted.into());
    }
    let market_key = *market.address();
    let (address, bump) = match kind {
        KIND_PAGE if side <= book::ASK && (page as usize) < BOOK_PAGES_PER_SIDE => {
            Address::find_program_address(
                &[BOOK_SEED, market_key.as_ref(), &[side], &[page]],
                program_id,
            )
        }
        KIND_RING => Address::find_program_address(&[RING_SEED, market_key.as_ref()], program_id),
        _ => return Err(Error::InvalidInstruction.into()),
    };
    if *target.address() != address || !target.is_writable() {
        return Err(Error::InvalidAccount.into());
    }
    let len = if kind == KIND_PAGE {
        BookPageHeader::LEN
    } else {
        FillRingHeader::LEN
    };
    if target.owned_by(program_id) {
        // Re-initialise only an account left from an older epoch.
        let current = bytes(target);
        let epoch = u32::from_le_bytes(
            current[12..16]
                .try_into()
                .map_err(|_| Error::InvalidAccount)?,
        );
        if current.len() != len || epoch >= m.book_epoch && current[0..8] != [0; 8] {
            return Err(Error::AlreadyInitialized.into());
        }
    } else {
        let (side_seed, page_seed, b) = ([side], [page], [bump]);
        let page_seeds = crate::seeds!(BOOK_SEED, market_key.as_ref(), &side_seed, &page_seed, &b);
        let ring_seeds = crate::seeds!(RING_SEED, market_key.as_ref(), &b);
        let target_signer = if kind == KIND_PAGE {
            Signer::from(&page_seeds)
        } else {
            Signer::from(&ring_seeds)
        };
        if m.book_kind == BOOK_EPHEMERAL {
            let index = m.index.to_le_bytes();
            let mb = [m.bump];
            let market_seeds = crate::seeds!(MARKET_SEED, &index, &mb);
            magicblock::create_ephemeral(
                market,
                target,
                magic_vault,
                len as u32,
                &[Signer::from(&market_seeds), target_signer],
            )?;
        } else {
            if !payer.is_signer() {
                return Err(ProgramError::MissingRequiredSignature);
            }
            create_pda(payer, target, len, program_id, &[target_signer])?;
        }
    }
    let data = bytes_mut(target);
    if kind == KIND_PAGE {
        book::init_page(data, bump, &market_key, side, page, m.book_epoch)
    } else {
        if m.events_pushed != m.events_consumed {
            return Err(Error::EventsPending.into());
        }
        data.fill(0);
        let ring = init_header::<FillRingHeader>(data, bump)?;
        ring.epoch = m.book_epoch;
        ring.market = market_key.to_bytes();
        ring.head = m.events_consumed;
        ring.tail = m.events_consumed;
        Ok(())
    }
}

/// 9 `ReinitBook` (rollup, keeper or admin): `[signer, exchange, market (w),
/// price_board (w)]`. Raises the book epoch, which voids every resting
/// order and every margin reservation made under the old one; the pages
/// and ring are then recreated with `CreateBook`. Refuses while maker fills
/// are unconsumed, since those settle balances.
pub fn reinit_book(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [signer, exchange, market, board, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let state = load_exchange(exchange, program_id)?;
    if !signer.is_signer() || !state.is_keeper(signer.address()) {
        return Err(Error::Unauthorized.into());
    }
    let m = load_market_mut(market, program_id)?;
    let board = load_mut::<PriceBoard, 1>(board, &[PRICE_BOARD_SEED], program_id)?;
    if m.events_pushed != m.events_consumed {
        return Err(Error::EventsPending.into());
    }
    // The clock keeps epochs from repeating when a rollup reset rolls the
    // market back to an older epoch while pages or reservations made under
    // a later one survive.
    let next = m
        .book_epoch
        .checked_add(1)
        .ok_or(Error::ArithmeticOverflow)?;
    m.book_epoch = next.max(u32::try_from(now()?).map_err(|_| Error::ArithmeticOverflow)?);
    sync_slot(m, &mut board.slots[m.index as usize]);
    Ok(())
}

/// Validates the fill ring of `market` for the current epoch.
pub fn load_ring<'a>(
    view: &'a AccountView,
    program_id: &Address,
    market_key: &Address,
    market: &Market,
) -> Result<&'a mut FillRingHeader, ProgramError> {
    if !view.owned_by(program_id) || !view.is_writable() || view.data_len() != FillRingHeader::LEN {
        return Err(Error::BookNotReady.into());
    }
    let ring = cast_mut::<FillRingHeader>(bytes_mut(view)).map_err(|_| Error::BookNotReady)?;
    if ring.market != market_key.to_bytes()
        || ring.epoch != market.book_epoch
        || ring.tail != market.events_pushed
        || ring.head != market.events_consumed
    {
        return Err(Error::BookNotReady.into());
    }
    check_pda(view, &[RING_SEED, market_key.as_ref()], program_id)?;
    Ok(ring)
}

/// Validates both sides' pages: `pages[..P]` bids, `pages[P..]` asks.
pub fn check_pages(
    pages: &[AccountView],
    program_id: &Address,
    market_key: &Address,
    market: &Market,
) -> ProgramResult {
    if pages.len() < 2 * BOOK_PAGES_PER_SIDE {
        return Err(ProgramError::NotEnoughAccountKeys);
    }
    for (i, page) in pages[..2 * BOOK_PAGES_PER_SIDE].iter().enumerate() {
        let side = (i / BOOK_PAGES_PER_SIDE) as u8;
        check_page(
            page,
            program_id,
            market_key,
            side,
            (i % BOOK_PAGES_PER_SIDE) as u8,
            market.book_epoch,
        )?;
    }
    Ok(())
}

pub fn event_slot(ring: &mut FillRingHeader, sequence: u64) -> *mut FillEvent {
    let index = (sequence % RING_CAPACITY as u64) as usize;
    unsafe {
        (ring as *mut FillRingHeader as *mut u8)
            .add(RING_HEADER_SIZE + index * core::mem::size_of::<FillEvent>())
            as *mut FillEvent
    }
}
