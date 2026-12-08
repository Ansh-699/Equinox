//! One side of a market's order book: v1's PATRICIA tree (`book.rs`,
//! `v3.rs::PagedBookV3`) over `BOOK_PAGES_PER_SIDE` pages of 88-byte nodes.
//! Handles are side-global (`page * BOOK_NODES_PER_PAGE + slot`); page 0
//! holds the root and the allocator.
//!
//! Keys are price-time: the high 64 bits are the price (asks) or
//! `u64::MAX - price` (bids), the low 64 bits the market's order sequence,
//! so the leftmost leaf is always the best order, earliest first.
//!
//! v2 keeps only the fixed-price tree. Expiry and oracle-pegged orders are
//! not part of this program.

use core::ptr;

use pinocchio::{error::ProgramError, AccountView, Address};

use crate::{
    error::Error,
    state::{
        bytes, cast, check_pda, BookPageHeader, Layout, BOOK_NODES_PER_PAGE, BOOK_PAGES_PER_SIDE,
        BOOK_PAGE_HEADER_SIZE, BOOK_SEED, BOOK_SLOTS_PER_SIDE, NODE_SIZE,
    },
};

pub const NONE: u32 = u32::MAX;
pub const TAG_INNER: u8 = 1;
pub const TAG_LEAF: u8 = 2;
const TAG_FREE: u8 = 3;
const TAG_LAST_FREE: u8 = 4;

pub const BID: u8 = 0;
pub const ASK: u8 = 1;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Leaf {
    pub tag: u8,
    pub side: u8,
    pub _pad: [u8; 6],
    pub key_hi: u64,
    pub key_lo: u64,
    pub quantity: u64,
    pub client_order_id: u64,
    /// The owner's wallet; its `UserAccount` is `["user", owner]`.
    pub owner: [u8; 32],
    /// Margin still reserved for the remaining quantity.
    pub reserve: u64,
    pub price: i64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Inner {
    tag: u8,
    _pad: [u8; 3],
    prefix_len: u32,
    key_hi: u64,
    key_lo: u64,
    children: [u32; 2],
    _reserved: [u8; 56],
}

const _: () = {
    assert!(core::mem::size_of::<Leaf>() == NODE_SIZE);
    assert!(core::mem::size_of::<Inner>() == NODE_SIZE);

    // clients/equinox-v2 `decodeBookPage` reads a leaf at these offsets.
    assert!(core::mem::offset_of!(Leaf, side) == 1);
    assert!(core::mem::offset_of!(Leaf, key_lo) == 16);
    assert!(core::mem::offset_of!(Leaf, quantity) == 24);
    assert!(core::mem::offset_of!(Leaf, client_order_id) == 32);
    assert!(core::mem::offset_of!(Leaf, owner) == 40);
    assert!(core::mem::offset_of!(Leaf, reserve) == 72);
    assert!(core::mem::offset_of!(Leaf, price) == 80);
    assert!(core::mem::offset_of!(BookPageHeader, side) == 10);
    assert!(core::mem::offset_of!(BookPageHeader, page) == 11);
    assert!(core::mem::offset_of!(BookPageHeader, epoch) == 12);
    assert!(core::mem::offset_of!(BookPageHeader, market) == 16);
};

impl Leaf {
    pub fn key(&self) -> u128 {
        (u128::from(self.key_hi) << 64) | u128::from(self.key_lo)
    }
}

pub fn order_key(side: u8, price: i64, sequence: u64) -> u128 {
    let normalized = if side == BID {
        u64::MAX - price as u64
    } else {
        price as u64
    };
    (u128::from(normalized) << 64) | u128::from(sequence)
}

fn bit(key: u128, prefix: u32) -> usize {
    ((key >> (127 - prefix)) & 1) as usize
}

fn common_prefix(a: u128, b: u128) -> u32 {
    (a ^ b).leading_zeros()
}

/// Checks a page belongs to `market`, `side`, index `page` and the
/// market's current book epoch.
pub fn check_page(
    view: &AccountView,
    program_id: &Address,
    market: &Address,
    side: u8,
    page: u8,
    epoch: u32,
) -> Result<(), ProgramError> {
    if !view.owned_by(program_id) || !view.is_writable() || view.data_len() != BookPageHeader::LEN {
        return Err(Error::BookNotReady.into());
    }
    let header = cast::<BookPageHeader>(bytes(view)).map_err(|_| Error::BookNotReady)?;
    if header.side != side
        || header.page != page
        || header.market != market.to_bytes()
        || header.epoch != epoch
    {
        return Err(Error::BookNotReady.into());
    }
    check_pda(
        view,
        &[BOOK_SEED, market.as_ref(), &[side], &[page]],
        program_id,
    )
}

pub struct BookSide<'a> {
    pages: &'a [AccountView],
}

impl<'a> BookSide<'a> {
    /// `pages` must already have passed `check_page`.
    pub fn new(pages: &'a [AccountView]) -> Result<Self, ProgramError> {
        if pages.len() != BOOK_PAGES_PER_SIDE {
            return Err(ProgramError::NotEnoughAccountKeys);
        }
        Ok(Self { pages })
    }

    #[allow(clippy::mut_from_ref)]
    fn header(&self) -> &mut BookPageHeader {
        // Layout, alignment and length were checked by `check_page`.
        unsafe { &mut *(self.pages[0].data_ptr() as *mut BookPageHeader) }
    }

    fn node(&self, handle: u32) -> Result<*mut u8, Error> {
        if handle as usize >= BOOK_SLOTS_PER_SIDE {
            return Err(Error::BookCorrupt);
        }
        let page = handle as usize / BOOK_NODES_PER_PAGE;
        let slot = handle as usize % BOOK_NODES_PER_PAGE;
        Ok(unsafe {
            (self.pages[page].data_ptr() as *mut u8).add(BOOK_PAGE_HEADER_SIZE + slot * NODE_SIZE)
        })
    }

    fn tag(&self, handle: u32) -> Result<u8, Error> {
        Ok(unsafe { *self.node(handle)? })
    }

    pub fn leaf(&self, handle: u32) -> Result<Leaf, Error> {
        if self.tag(handle)? != TAG_LEAF {
            return Err(Error::BookCorrupt);
        }
        Ok(unsafe { ptr::read_unaligned(self.node(handle)? as *const Leaf) })
    }

    fn inner(&self, handle: u32) -> Result<Inner, Error> {
        if self.tag(handle)? != TAG_INNER {
            return Err(Error::BookCorrupt);
        }
        Ok(unsafe { ptr::read_unaligned(self.node(handle)? as *const Inner) })
    }

    pub fn write_leaf(&self, handle: u32, leaf: &Leaf) -> Result<(), Error> {
        unsafe { ptr::write_unaligned(self.node(handle)? as *mut Leaf, *leaf) };
        Ok(())
    }

    fn write_inner(&self, handle: u32, inner: &Inner) -> Result<(), Error> {
        unsafe { ptr::write_unaligned(self.node(handle)? as *mut Inner, *inner) };
        Ok(())
    }

    fn free_slots(&self) -> u32 {
        let h = self.header();
        h.free_count + (BOOK_SLOTS_PER_SIDE as u32 - h.bump_index)
    }

    fn allocate(&self) -> Result<u32, Error> {
        let h = self.header();
        if h.free_head != NONE {
            let handle = h.free_head;
            let node = self.node(handle)?;
            h.free_head = match unsafe { *node } {
                TAG_FREE => unsafe { ptr::read_unaligned(node.add(4) as *const u32) },
                TAG_LAST_FREE => NONE,
                _ => return Err(Error::BookCorrupt),
            };
            h.free_count = h.free_count.checked_sub(1).ok_or(Error::BookCorrupt)?;
            return Ok(handle);
        }
        if h.bump_index as usize >= BOOK_SLOTS_PER_SIDE {
            return Err(Error::BookFull);
        }
        h.bump_index += 1;
        Ok(h.bump_index - 1)
    }

    fn recycle(&self, handle: u32) -> Result<(), Error> {
        let h = self.header();
        let node = self.node(handle)?;
        unsafe {
            ptr::write_bytes(node, 0, NODE_SIZE);
            if h.free_head == NONE {
                *node = TAG_LAST_FREE;
            } else {
                *node = TAG_FREE;
                ptr::write_unaligned(node.add(4) as *mut u32, h.free_head);
            }
        }
        h.free_head = handle;
        h.free_count += 1;
        Ok(())
    }

    fn replace_child(&self, path: &[(u32, u8)], replacement: u32) -> Result<(), Error> {
        match path.last() {
            Some(&(parent, branch)) => {
                let mut inner = self.inner(parent)?;
                inner.children[branch as usize] = replacement;
                self.write_inner(parent, &inner)
            }
            None => {
                self.header().root = replacement;
                Ok(())
            }
        }
    }

    pub fn insert(&self, leaf: &Leaf) -> Result<u32, Error> {
        let key = leaf.key();
        let root = self.header().root;
        let needed = if root == NONE { 1 } else { 2 };
        if self.free_slots() < needed {
            return Err(Error::BookFull);
        }
        if root == NONE {
            let handle = self.allocate()?;
            self.write_leaf(handle, leaf)?;
            self.header().root = handle;
            return Ok(handle);
        }
        let mut path = [(NONE, 0u8); 128];
        let mut depth = 0usize;
        let mut current = root;
        loop {
            let (node_key, prefix_len) = match self.tag(current)? {
                TAG_LEAF => (self.leaf(current)?.key(), 128),
                TAG_INNER => {
                    let inner = self.inner(current)?;
                    (
                        (u128::from(inner.key_hi) << 64) | u128::from(inner.key_lo),
                        inner.prefix_len,
                    )
                }
                _ => return Err(Error::BookCorrupt),
            };
            if node_key == key && prefix_len == 128 {
                return Err(Error::BookCorrupt);
            }
            let common = common_prefix(node_key, key);
            if common < prefix_len {
                let leaf_handle = self.allocate()?;
                let inner_handle = self.allocate()?;
                self.write_leaf(leaf_handle, leaf)?;
                let mut children = [current; 2];
                children[bit(key, common)] = leaf_handle;
                self.write_inner(
                    inner_handle,
                    &Inner {
                        tag: TAG_INNER,
                        _pad: [0; 3],
                        prefix_len: common,
                        key_hi: (node_key >> 64) as u64,
                        key_lo: node_key as u64,
                        children,
                        _reserved: [0; 56],
                    },
                )?;
                self.replace_child(&path[..depth], inner_handle)?;
                return Ok(leaf_handle);
            }
            if depth == path.len() {
                return Err(Error::BookCorrupt);
            }
            let branch = bit(key, prefix_len);
            path[depth] = (current, branch as u8);
            depth += 1;
            current = self.inner(current)?.children[branch];
        }
    }

    pub fn find(&self, key: u128) -> Result<u32, Error> {
        let mut current = self.header().root;
        while current != NONE {
            match self.tag(current)? {
                TAG_LEAF => {
                    return if self.leaf(current)?.key() == key {
                        Ok(current)
                    } else {
                        Err(Error::OrderNotFound)
                    };
                }
                TAG_INNER => {
                    let inner = self.inner(current)?;
                    let inner_key = (u128::from(inner.key_hi) << 64) | u128::from(inner.key_lo);
                    if common_prefix(inner_key, key) < inner.prefix_len {
                        return Err(Error::OrderNotFound);
                    }
                    current = inner.children[bit(key, inner.prefix_len)];
                }
                _ => return Err(Error::BookCorrupt),
            }
        }
        Err(Error::OrderNotFound)
    }

    pub fn remove(&self, key: u128) -> Result<Leaf, Error> {
        let mut path = [(NONE, 0u8); 128];
        let mut depth = 0usize;
        let mut current = self.header().root;
        if current == NONE {
            return Err(Error::OrderNotFound);
        }
        while self.tag(current)? == TAG_INNER {
            let inner = self.inner(current)?;
            let inner_key = (u128::from(inner.key_hi) << 64) | u128::from(inner.key_lo);
            if common_prefix(inner_key, key) < inner.prefix_len || depth == path.len() {
                return Err(Error::OrderNotFound);
            }
            let branch = bit(key, inner.prefix_len);
            path[depth] = (current, branch as u8);
            depth += 1;
            current = inner.children[branch];
        }
        let leaf = self.leaf(current)?;
        if leaf.key() != key {
            return Err(Error::OrderNotFound);
        }
        if depth == 0 {
            self.header().root = NONE;
        } else {
            let (parent, branch) = path[depth - 1];
            let sibling = self.inner(parent)?.children[1 - branch as usize];
            self.replace_child(&path[..depth - 1], sibling)?;
            self.recycle(parent)?;
        }
        self.recycle(current)?;
        Ok(leaf)
    }

    /// Removes every order of `owner`; returns (orders, reserve, lots).
    /// Removing a leaf frees only it and its parent inner node, so every
    /// other leaf keeps its handle and one pass over the handles suffices.
    pub fn remove_owner(&self, owner: &[u8; 32]) -> Result<(u32, u64, u64), Error> {
        let (mut orders, mut reserve, mut lots) = (0u32, 0u64, 0u64);
        for handle in 0..self.header().bump_index {
            if self.tag(handle)? != TAG_LEAF {
                continue;
            }
            let leaf = self.leaf(handle)?;
            if leaf.owner == *owner {
                self.remove(leaf.key())?;
                orders += 1;
                reserve = reserve
                    .checked_add(leaf.reserve)
                    .ok_or(Error::ArithmeticOverflow)?;
                lots = lots
                    .checked_add(leaf.quantity)
                    .ok_or(Error::ArithmeticOverflow)?;
            }
        }
        Ok((orders, reserve, lots))
    }

    /// The best (leftmost) order.
    pub fn best(&self) -> Result<Option<(u32, Leaf)>, Error> {
        let mut current = self.header().root;
        while current != NONE {
            match self.tag(current)? {
                TAG_LEAF => return Ok(Some((current, self.leaf(current)?))),
                TAG_INNER => current = self.inner(current)?.children[0],
                _ => return Err(Error::BookCorrupt),
            }
        }
        Ok(None)
    }
}

/// Resets a page to an empty tree for `epoch`.
pub fn init_page(
    data: &mut [u8],
    bump: u8,
    market: &Address,
    side: u8,
    page: u8,
    epoch: u32,
) -> Result<(), ProgramError> {
    data.fill(0);
    let header = crate::state::init_header::<BookPageHeader>(data, bump)?;
    header.side = side;
    header.page = page;
    header.epoch = epoch;
    header.market = market.to_bytes();
    header.root = NONE;
    header.free_head = NONE;
    Ok(())
}
