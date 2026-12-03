#![cfg(feature = "runtime-tests")]
//! Order placement, matching across pages, cancels and margin checks.

mod common;
use common::*;

const PX: i64 = 1_000_000;
const DEPOSIT: u64 = 1_000_000_000;

fn setup() -> (Env, Address, Keypair, Keypair) {
    let mut env = Env::new();
    let m = env.list_market();
    env.post_price(&m, PX);
    let alice = env.trader(DEPOSIT);
    let bob = env.trader(DEPOSIT);
    env.deposit(&alice, DEPOSIT).unwrap();
    env.deposit(&bob, DEPOSIT).unwrap();
    (env, m, alice, bob)
}

#[test]
fn taker_settles_at_once_and_maker_waits_in_the_ring() {
    let (mut env, m, alice, bob) = setup();
    env.place(&alice, &m, ASK, LIMIT, PX, 10).unwrap();
    let maker = env.position(&alice.pubkey(), 0);
    assert_eq!(
        (maker.open_orders, maker.reserved_margin),
        (1, 1_000_000),
        "10% of 10 lots at 1.0"
    );
    assert_eq!(
        env.collateral(&alice.pubkey()),
        DEPOSIT as i64,
        "deposit credited on the first touch"
    );

    env.place(&bob, &m, BID, IOC, PX, 4).unwrap();
    let taker = env.position(&bob.pubkey(), 0);
    assert_eq!((taker.base, taker.entry), (4, 4 * PX));
    assert_eq!(
        env.collateral(&bob.pubkey()),
        DEPOSIT as i64 - 4_000,
        "10 bps taker fee on 4.0"
    );
    let state = env.get::<Market>(&m);
    assert_eq!(
        (
            state.events_pushed,
            state.events_consumed,
            state.open_interest_long
        ),
        (1, 0, 4)
    );
    assert_eq!(state.fees_accrued, 4_000);
    // The maker is untouched until the event is consumed.
    assert_eq!(env.position(&alice.pubkey(), 0).base, 0);
}

#[test]
fn matching_walks_price_time_across_pages_with_a_partial_last_fill() {
    let (mut env, m, alice, bob) = setup();
    // 70 asks fill more than one page (2n - 1 nodes > 115). Post the best
    // prices last so they live on page 1.
    for i in (0..70i64).rev() {
        env.place(&alice, &m, ASK, LIMIT, PX + i * 100, 2).unwrap();
    }
    // Page 0 holds the side's allocator: 139 nodes handed out, so page 1
    // holds the newest (best) leaves.
    assert_eq!(env.get::<BookPageHeader>(&page(&m, ASK, 0)).bump_index, 139);
    let page1 = env.data(&page(&m, ASK, 1));
    let leaf_tag_on_page1 = (0..139 - BOOK_NODES_PER_PAGE)
        .any(|slot| page1[BOOK_PAGE_HEADER_SIZE + slot * NODE_SIZE] == 2);
    assert!(leaf_tag_on_page1);

    env.place(&bob, &m, BID, IOC, PX + 10_000, 15).unwrap();
    let taker = env.position(&bob.pubkey(), 0);
    // 7 full fills at PX .. PX+600 and one lot at PX+700.
    let expected_entry: i64 = (0..7).map(|i| 2 * (PX + i * 100)).sum::<i64>() + PX + 700;
    assert_eq!((taker.base, taker.entry), (15, expected_entry));
    assert_eq!(env.get::<Market>(&m).events_pushed, 8);
    assert_eq!(
        env.position(&alice.pubkey(), 0).open_orders,
        70,
        "fills reach the maker at consume"
    );
}

#[test]
fn cross_margin_rejects_orders_beyond_collateral() {
    let mut env = Env::new();
    let m0 = env.list_market();
    let m1 = env.list_market();
    env.post_price(&m0, PX);
    env.post_price(&m1, PX);
    let carol = env.trader(1_000_000);
    env.deposit(&carol, 1_000_000).unwrap();
    // 10% initial margin: 1.0 USDC carries 10 lots at 1.0.
    assert_err(
        env.place(&carol, &m0, BID, LIMIT, PX, 11),
        Error::InsufficientMargin,
    );
    env.place(&carol, &m0, BID, LIMIT, PX, 10).unwrap();
    // The reservation in market 0 leaves nothing for market 1.
    assert_err(
        env.place(&carol, &m1, BID, LIMIT, PX, 1),
        Error::InsufficientMargin,
    );
}

#[test]
fn post_only_ioc_and_cancel() {
    let (mut env, m, alice, bob) = setup();
    env.place(&alice, &m, ASK, LIMIT, PX, 5).unwrap();
    assert_err(
        env.place(&bob, &m, BID, POST_ONLY, PX, 1),
        Error::PostOnlyWouldCross,
    );
    env.place(&bob, &m, BID, POST_ONLY, PX - 100, 3).unwrap();
    // IOC beyond the book never rests.
    env.place(&bob, &m, BID, IOC, PX - 200, 3).unwrap();
    assert_eq!(env.position(&bob.pubkey(), 0).open_orders, 1);

    // Cancel releases the whole reservation; someone else's order is not found.
    assert_err(env.cancel(&bob, &m, ASK, 0, PX), Error::OrderNotFound);
    env.cancel(&alice, &m, ASK, 0, PX).unwrap();
    let maker = env.position(&alice.pubkey(), 0);
    assert_eq!((maker.open_orders, maker.reserved_margin), (0, 0));
    assert_err(env.cancel(&alice, &m, ASK, 0, PX), Error::OrderNotFound);
}

#[test]
fn self_trade_modes() {
    let (mut env, m, alice, bob) = setup();
    env.place(&alice, &m, ASK, LIMIT, PX, 5).unwrap(); // seq 0
    env.place(&bob, &m, ASK, LIMIT, PX + 100, 5).unwrap(); // seq 1
    assert_err(
        env.place_stp(&alice, &m, BID, LIMIT, STP_ABORT, PX + 100, 6),
        Error::SelfTrade,
    );

    // Decrement-take: shrink by the own order and stop; nothing rests.
    env.place_stp(&alice, &m, BID, LIMIT, STP_DECREMENT_TAKE, PX + 100, 6)
        .unwrap();
    let a = env.position(&alice.pubkey(), 0);
    assert_eq!((a.base, a.open_orders), (0, 1));

    // Cancel-provide: drop the own ask and take bob's.
    env.place_stp(&alice, &m, BID, LIMIT, STP_CANCEL_PROVIDE, PX + 100, 5)
        .unwrap();
    let a = env.position(&alice.pubkey(), 0);
    assert_eq!((a.base, a.open_orders, a.reserved_margin), (5, 0, 0));
}

#[test]
fn stale_price_and_reduce_only_mode_allow_only_reductions() {
    let (mut env, m, alice, bob) = setup();
    env.place(&alice, &m, ASK, LIMIT, PX, 5).unwrap();
    env.place(&bob, &m, BID, IOC, PX, 5).unwrap();
    env.place(&alice, &m, BID, LIMIT, PX - 100, 3).unwrap();
    // Eleven seconds without a post: stale.
    let t = env.now + 11;
    env.set_time(t);
    assert_err(env.place(&alice, &m, ASK, LIMIT, PX, 1), Error::ReduceOnly);
    // Bob can close (clipped to his size) but nothing rests.
    env.place(&bob, &m, ASK, LIMIT, PX - 100, 9).unwrap();
    let b = env.position(&bob.pubkey(), 0);
    assert_eq!((b.base, b.open_orders), (2, 0));

    env.post_price(&m, PX);
    let mut data = vec![SET_MARKET, MODE_HALTED];
    data.extend_from_slice(&1_000u16.to_le_bytes());
    data.extend_from_slice(&500u16.to_le_bytes());
    data.extend_from_slice(&10u16.to_le_bytes());
    data.extend_from_slice(&0u64.to_le_bytes());
    let admin = env.admin.pubkey();
    env.send_admin(ix(data, vec![rs(admin), r(exchange()), w(m), w(board())]))
        .unwrap();
    assert_err(env.place(&bob, &m, ASK, IOC, PX, 1), Error::MarketHalted);
}

#[test]
fn open_interest_cap_and_trading_pause() {
    let mut env = Env::new();
    let m = env.list_market_with(1_000, 500, 10, 5);
    env.post_price(&m, PX);
    let alice = env.trader(DEPOSIT);
    let bob = env.trader(DEPOSIT);
    env.deposit(&alice, DEPOSIT).unwrap();
    env.deposit(&bob, DEPOSIT).unwrap();
    env.place(&alice, &m, ASK, LIMIT, PX, 10).unwrap();
    assert_err(env.place(&bob, &m, BID, IOC, PX, 6), Error::OpenInterestCap);
    env.place(&bob, &m, BID, IOC, PX, 5).unwrap();

    env.send_admin(ix(
        vec![SET_PAUSE, PAUSE_TRADING],
        vec![rs(env.admin.pubkey()), w(exchange())],
    ))
    .unwrap();
    assert_err(env.place(&bob, &m, BID, IOC, PX, 1), Error::Paused);
}

/// Prints compute units for 1, 2 and 4 fills (`--nocapture` to see them).
#[test]
fn compute_units_per_fill_count() {
    for fills in [1u64, 2, 4] {
        let (mut env, m, alice, bob) = setup();
        for i in 0..fills as i64 {
            env.place(&alice, &m, ASK, LIMIT, PX + i * 100, 1).unwrap();
        }
        let meta = env.place(&bob, &m, BID, IOC, PX + 1_000, fills).unwrap();
        assert_eq!(env.position(&bob.pubkey(), 0).base, fills as i64);
        println!(
            "CU place_order {fills} fill(s): {}",
            meta.compute_units_consumed
        );
        let rest = env.place(&bob, &m, BID, LIMIT, PX - 1_000, 1).unwrap();
        if fills == 1 {
            println!(
                "CU place_order resting, no fill: {}",
                rest.compute_units_consumed
            );
        }
    }
}
