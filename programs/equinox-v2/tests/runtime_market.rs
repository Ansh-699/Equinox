#![cfg(feature = "runtime-tests")]
//! Market listing, risk parameters and book pages (program-owned mode).

mod common;
use common::*;

#[test]
fn listing_creates_market_pages_and_ring() {
    let mut env = Env::new();
    let m = env.list_market();
    let state = env.get::<Market>(&m);
    assert_eq!(
        (state.index, state.book_epoch, state.book_kind),
        (0, 0, BOOK_PROGRAM_OWNED)
    );
    assert_eq!(
        (
            state.initial_margin_bps,
            state.maintenance_margin_bps,
            state.max_leverage
        ),
        (1_000, 500, 10)
    );
    assert_eq!(env.get::<Exchange>(&exchange()).market_count, 1);
    for side in [BID, ASK] {
        for p in 0..BOOK_PAGES_PER_SIDE as u8 {
            let header = env.get::<BookPageHeader>(&page(&m, side, p));
            assert_eq!(
                (header.side, header.page, header.epoch, header.market),
                (side, p, 0, m.to_bytes())
            );
        }
    }
    let ring_header = env.get::<FillRingHeader>(&ring(&m));
    assert_eq!(
        (ring_header.head, ring_header.tail, ring_header.market),
        (0, 0, m.to_bytes())
    );
    assert_eq!(env.list_market(), market(1));
}

#[test]
fn only_admin_lists_and_pages_cannot_be_created_twice() {
    let mut env = Env::new();
    let outsider = Keypair::new();
    env.svm.airdrop(&outsider.pubkey(), 10_000_000_000).unwrap();
    let mut data = vec![LIST_MARKET];
    data.extend_from_slice(&100u64.to_le_bytes());
    data.extend_from_slice(&1u64.to_le_bytes());
    data.extend_from_slice(&1_000u16.to_le_bytes());
    data.extend_from_slice(&500u16.to_le_bytes());
    data.extend_from_slice(&10u16.to_le_bytes());
    data.extend_from_slice(&0u64.to_le_bytes());
    let result = env.send(
        ix(
            data,
            vec![
                ws(outsider.pubkey()),
                w(exchange()),
                w(market(0)),
                r(SYSTEM),
            ],
        ),
        &[&outsider],
    );
    assert_err(result, Error::Unauthorized);

    let m = env.list_market();
    assert_err(
        env.create_book_account(&m, 0, BID, 0, page(&m, BID, 0)),
        Error::AlreadyInitialized,
    );
    // A page address of another slot is refused.
    assert_err(
        env.create_book_account(&m, 0, BID, 1, page(&m, BID, 2)),
        Error::InvalidAccount,
    );
    assert_err(
        env.create_book_account(&m, 0, BID, BOOK_PAGES_PER_SIDE as u8, page(&m, BID, 4)),
        Error::InvalidInstruction,
    );
}

#[test]
fn reinit_book_raises_the_epoch_and_pages_are_rebuilt() {
    let mut env = Env::new();
    let m = env.list_market();
    let a = env.admin.pubkey();
    env.send_admin(ix(
        vec![REINIT_BOOK],
        vec![rs(a), r(exchange()), w(m), w(board())],
    ))
    .unwrap();
    let epoch = env.get::<Market>(&m).book_epoch;
    assert_eq!(epoch, START as u32, "epochs carry the clock");
    assert_eq!(env.get::<PriceBoard>(&board()).slots[0].book_epoch, epoch);
    // The old pages are re-initialised in place for the new epoch.
    env.create_books(&m);
    assert_eq!(env.get::<BookPageHeader>(&page(&m, ASK, 3)).epoch, epoch);
    assert_eq!(env.get::<FillRingHeader>(&ring(&m)).epoch, epoch);
    assert_err(
        env.create_book_account(&m, 0, ASK, 3, page(&m, ASK, 3)),
        Error::AlreadyInitialized,
    );

    let outsider = Keypair::new();
    env.svm.airdrop(&outsider.pubkey(), 1_000_000_000).unwrap();
    let result = env.send(
        ix(
            vec![REINIT_BOOK],
            vec![rs(outsider.pubkey()), r(exchange()), w(m), w(board())],
        ),
        &[&outsider],
    );
    assert_err(result, Error::Unauthorized);
}

#[test]
fn set_market_changes_mode_and_risk_and_copies_to_the_board() {
    let mut env = Env::new();
    let m = env.list_market();
    let mut data = vec![SET_MARKET, MODE_REDUCE_ONLY];
    data.extend_from_slice(&2_000u16.to_le_bytes());
    data.extend_from_slice(&1_000u16.to_le_bytes());
    data.extend_from_slice(&5u16.to_le_bytes());
    data.extend_from_slice(&50u64.to_le_bytes());
    let a = env.admin.pubkey();
    env.send_admin(ix(
        data.clone(),
        vec![rs(a), r(exchange()), w(m), w(board())],
    ))
    .unwrap();
    let state = env.get::<Market>(&m);
    assert_eq!(
        (
            state.mode,
            state.initial_margin_bps,
            state.max_open_interest
        ),
        (MODE_REDUCE_ONLY, 2_000, 50)
    );
    let slot = env.get::<PriceBoard>(&board()).slots[0];
    assert_eq!(
        (
            slot.mode,
            slot.initial_margin_bps,
            slot.maintenance_margin_bps,
            slot.max_leverage
        ),
        (MODE_REDUCE_ONLY, 2_000, 1_000, 5)
    );
    // Maintenance above initial margin is refused.
    data[4..6].copy_from_slice(&3_000u16.to_le_bytes());
    assert_err(
        env.send_admin(ix(data, vec![rs(a), r(exchange()), w(m), w(board())])),
        Error::InvalidInstruction,
    );
}
