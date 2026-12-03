#![cfg(feature = "runtime-tests")]
//! Two-sided funding: the crank moves the index from the median of book
//! mid, index and last trade, and positions settle it on their next fill.

mod common;
use common::*;

const PX: i64 = 1_000_000;
const DEPOSIT: u64 = 1_000_000_000;
/// One hour at a 50 bps premium: 1,000,000 * 0.5% / 8 = 625 atoms per lot.
const STEP: i64 = 625;

struct Setup {
    env: Env,
    m: Address,
    alice: Keypair,
    bob: Keypair,
}

/// Bob buys 10 lots from Alice at `trade`, Carol quotes one tick either
/// side of `mid`, and an hour of funding accrues against index `PX`.
fn setup(trade: i64, mid: i64) -> Setup {
    let mut env = Env::new();
    let m = env.list_market();
    env.post_price(&m, PX);
    let [alice, bob, carol] = [(); 3].map(|_| {
        let t = env.trader(DEPOSIT);
        env.deposit(&t, DEPOSIT).unwrap();
        t
    });
    env.place(&alice, &m, ASK, LIMIT, trade, 10).unwrap();
    env.place(&bob, &m, BID, IOC, trade, 10).unwrap();
    env.place(&carol, &m, BID, LIMIT, mid - 1_000, 5).unwrap();
    env.place(&carol, &m, ASK, LIMIT, mid + 1_000, 5).unwrap();
    env.consume_all();
    env.update_funding(&m)
        .expect("first crank only starts the clock");
    assert_eq!(env.get::<Market>(&m).funding_index, 0);
    let t = env.now + 3_599;
    env.set_time(t);
    env.post_price(&m, PX);
    env.update_funding(&m).expect("UpdateFunding");
    Setup { env, m, alice, bob }
}

fn fee(notional: i64, bps: u16) -> i64 {
    notional * bps as i64 / 10_000
}

#[test]
fn a_book_above_the_index_makes_longs_pay_shorts() {
    let Setup {
        mut env,
        m,
        alice,
        bob,
    } = setup(1_005_000, 1_005_000);
    let state = env.get::<Market>(&m);
    assert_eq!(
        (state.funding_index, state.funding_premium_bps),
        (STEP * 1_000_000, 50)
    );
    assert_eq!(
        env.get::<PriceBoard>(&board()).slots[0].funding_index,
        state.funding_index
    );

    // Before it settles, the funding Bob owes already counts against his
    // health: collateral less his entry fee, his loss at the index, the
    // funding owed and 10% initial margin on 10.0.
    let free = DEPOSIT as i64 - fee(10_050_000, TAKER_FEE_BPS) - 50_000 - 10 * STEP - 1_000_000;
    assert_err(
        env.request_withdrawal(&bob, free as u64 + 1),
        Error::InsufficientCollateral,
    );
    env.request_withdrawal(&bob, free as u64).unwrap();

    // Bob (long 10) sells one lot into Carol's bid: he pays 10 * 625.
    let before = env.collateral(&bob.pubkey());
    env.place(&bob, &m, ASK, IOC, 1_004_000, 1).unwrap();
    let realized = 1_004_000 - 1_005_000;
    assert_eq!(
        env.collateral(&bob.pubkey()),
        before - 10 * STEP + realized - fee(1_004_000, TAKER_FEE_BPS)
    );

    // Alice (short 10) buys one lot from Carol's ask: she receives it.
    let before = env.collateral(&alice.pubkey());
    env.place(&alice, &m, BID, IOC, 1_006_000, 1).unwrap();
    let realized = 1_005_000 - 1_006_000;
    assert_eq!(
        env.collateral(&alice.pubkey()),
        before + 10 * STEP + realized - fee(1_006_000, TAKER_FEE_BPS)
    );
}

#[test]
fn a_book_below_the_index_makes_shorts_pay_longs() {
    let Setup {
        mut env,
        m,
        alice,
        bob,
    } = setup(995_000, 995_000);
    assert_eq!(env.get::<Market>(&m).funding_index, -STEP * 1_000_000);
    let before = env.collateral(&bob.pubkey());
    env.place(&bob, &m, ASK, IOC, 994_000, 1).unwrap();
    assert_eq!(
        env.collateral(&bob.pubkey()),
        before + 10 * STEP - 1_000 - fee(994_000, TAKER_FEE_BPS)
    );
    let before = env.collateral(&alice.pubkey());
    env.place(&alice, &m, BID, IOC, 996_000, 1).unwrap();
    assert_eq!(
        env.collateral(&alice.pubkey()),
        before - 10 * STEP - 1_000 - fee(996_000, TAKER_FEE_BPS)
    );
}

#[test]
fn one_bad_trade_print_does_not_move_funding() {
    // The trade printed 0.5% over the index but the book's mid is at it.
    let Setup { env, m, .. } = setup(1_005_000, PX);
    assert_eq!(env.get::<Market>(&m).funding_index, 0);
}

#[test]
fn stale_prices_accrue_nothing_and_pending_fills_block_the_crank() {
    let mut env = Env::new();
    let m = env.list_market();
    env.post_price(&m, PX);
    let alice = env.trader(DEPOSIT);
    let bob = env.trader(DEPOSIT);
    env.deposit(&alice, DEPOSIT).unwrap();
    env.deposit(&bob, DEPOSIT).unwrap();
    env.place(&alice, &m, ASK, LIMIT, 1_010_000, 3).unwrap();
    env.place(&bob, &m, BID, IOC, 1_010_000, 1).unwrap();
    assert_err(env.update_funding(&m), Error::EventsPending);
    env.consume_all();
    env.update_funding(&m).unwrap();
    // No post for an hour: the price is stale and nothing accrues.
    let t = env.now + 3_600;
    env.set_time(t);
    env.update_funding(&m).unwrap();
    let state = env.get::<Market>(&m);
    assert_eq!((state.funding_index, state.funding_updated_at), (0, t));
}
