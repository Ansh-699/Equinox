#![cfg(feature = "runtime-tests")]
//! The permissionless fill-event crank.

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
fn consume_settles_the_maker_and_releases_its_reservation() {
    let (mut env, m, alice, bob) = setup();
    env.place(&alice, &m, ASK, LIMIT, PX, 10).unwrap();
    env.place(&bob, &m, BID, IOC, PX, 4).unwrap();
    let meta = env.consume(&m, 8).unwrap();
    println!("CU consume_events 1 event: {}", meta.compute_units_consumed);

    let maker = env.position(&alice.pubkey(), 0);
    assert_eq!(
        (
            maker.base,
            maker.entry,
            maker.open_orders,
            maker.reserved_margin
        ),
        (-4, -4 * PX, 1, 600_000)
    );
    assert_eq!(
        env.collateral(&alice.pubkey()),
        DEPOSIT as i64 - 2_000,
        "5 bps maker fee on 4.0"
    );
    let state = env.get::<Market>(&m);
    assert_eq!(
        (
            state.events_consumed,
            state.open_interest_long,
            state.open_interest_short
        ),
        (1, 4, 4)
    );
    assert_eq!(state.fees_accrued, 6_000);
    let ring_header = env.get::<FillRingHeader>(&ring(&m));
    assert_eq!((ring_header.head, ring_header.tail), (1, 1));

    // The rest of the order fills; the last event closes the order.
    env.place(&bob, &m, BID, IOC, PX, 6).unwrap();
    env.consume(&m, 8).unwrap();
    let maker = env.position(&alice.pubkey(), 0);
    assert_eq!(
        (maker.base, maker.open_orders, maker.reserved_margin),
        (-10, 0, 0)
    );
}

#[test]
fn consume_stops_at_a_missing_maker_and_resumes_later() {
    let (mut env, m, alice, bob) = setup();
    let carol = env.trader(DEPOSIT);
    env.deposit(&carol, DEPOSIT).unwrap();
    env.place(&alice, &m, ASK, LIMIT, PX, 1).unwrap();
    env.place(&carol, &m, ASK, LIMIT, PX + 100, 1).unwrap();
    env.place(&bob, &m, BID, IOC, PX + 100, 2).unwrap();

    // Only carol supplied: the first event (alice's) blocks.
    let accounts = vec![r(exchange()), w(m), w(ring(&m)), w(user(&carol.pubkey()))];
    env.send_admin(ix(vec![CONSUME_EVENTS, 8], accounts))
        .unwrap();
    assert_eq!(env.get::<Market>(&m).events_consumed, 0);
    env.consume(&m, 1).unwrap();
    assert_eq!(env.get::<Market>(&m).events_consumed, 1);
    let meta = env.consume(&m, 8).unwrap();
    assert_eq!(env.get::<Market>(&m).events_consumed, 2);
    assert_eq!(env.position(&carol.pubkey(), 0).base, -1);
    println!(
        "CU consume_events 1 event, 3 accounts scanned: {}",
        meta.compute_units_consumed
    );
}

#[test]
fn a_forged_maker_account_is_refused() {
    let (mut env, m, alice, bob) = setup();
    env.place(&alice, &m, ASK, LIMIT, PX, 1).unwrap();
    env.place(&bob, &m, BID, IOC, PX, 1).unwrap();
    // A copy of alice's account at another address, owned by the program.
    let forged = Address::new_unique();
    let data = env.data(&user(&alice.pubkey()));
    env.install(forged, data, ID);
    let accounts = vec![r(exchange()), w(m), w(ring(&m)), w(forged)];
    assert_err(
        env.send_admin(ix(vec![CONSUME_EVENTS, 8], accounts)),
        Error::InvalidAccount,
    );
}

#[test]
fn compute_units_for_eight_events() {
    let (mut env, m, alice, bob) = setup();
    for i in 0..8i64 {
        env.place(&alice, &m, ASK, LIMIT, PX + i * 100, 1).unwrap();
    }
    env.place(&bob, &m, BID, IOC, PX + 1_000, 8).unwrap();
    let meta = env.consume(&m, 8).unwrap();
    assert_eq!(env.position(&alice.pubkey(), 0).base, -8);
    println!(
        "CU consume_events 8 events: {}",
        meta.compute_units_consumed
    );
}
