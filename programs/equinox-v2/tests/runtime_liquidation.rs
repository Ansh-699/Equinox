#![cfg(feature = "runtime-tests")]
//! Permissionless partial liquidation into the book and the LP vault,
//! fees to the liquidator and insurance, and bad-debt cover.

mod common;
use common::*;

const PX: i64 = 1_000_000;
const RICH: u64 = 1_000_000_000;

struct Setup {
    env: Env,
    m: Address,
    alice: Keypair,
    carol: Keypair,
    liquidator: Keypair,
}

/// Alice is long 10 at 1.0 with 1.09 of collateral (10% initial, 5%
/// maintenance) and a resting bid; the LP vault holds 100.0.
fn setup() -> Setup {
    setup_with(100_000_000)
}

fn setup_with(vault_deposit: u64) -> Setup {
    let mut env = Env::new();
    let m = env.list_market();
    env.post_price(&m, PX);
    env.open_fund(FUND_INSURANCE);
    env.open_fund(FUND_LP_VAULT);
    let rich = |env: &mut Env| {
        let t = env.trader(RICH);
        env.deposit(&t, RICH).unwrap();
        t
    };
    let (bob, carol, dan) = (rich(&mut env), rich(&mut env), rich(&mut env));
    env.lp_deposit(&dan, vault_deposit).unwrap();
    let alice = env.trader(1_100_000);
    env.deposit(&alice, 1_100_000).unwrap();
    env.place(&bob, &m, ASK, LIMIT, PX, 10).unwrap();
    env.place(&alice, &m, BID, IOC, PX, 10).unwrap();
    env.place(&alice, &m, BID, LIMIT, 900_000, 1).unwrap();
    env.consume_all();
    let liquidator = env.trader(0);
    Setup {
        env,
        m,
        alice,
        carol,
        liquidator,
    }
}

#[test]
fn a_healthy_account_cannot_be_liquidated() {
    let Setup {
        mut env,
        m,
        alice,
        liquidator,
        ..
    } = setup();
    env.walk_price(&m, 940_000);
    // Equity 0.49 against 0.47 maintenance.
    assert_err(
        env.liquidate(&liquidator, &alice.pubkey(), &m, true),
        Error::NotLiquidatable,
    );
}

#[test]
fn half_the_position_closes_into_the_book_then_the_vault() {
    let Setup {
        mut env,
        m,
        alice,
        carol,
        liquidator,
    } = setup();
    let a = alice.pubkey();
    env.walk_price(&m, 930_000);
    env.place(&carol, &m, BID, LIMIT, 929_000, 3).unwrap();
    env.place(&carol, &m, ASK, LIMIT, 931_000, 2).unwrap();
    env.liquidate(&liquidator, &a, &m, true).unwrap();

    let pos = env.position(&a, 0);
    assert_eq!((pos.base, pos.entry), (5, 5_000_000));
    assert_eq!(
        (pos.open_orders, pos.reserved_margin, pos.open_lots),
        (0, 0, 0),
        "her bid was cancelled"
    );
    // 3 at 0.929 into Carol's bid, 2 at 0.9068 to the vault (band edge
    // 0.93 - 2.5%, rounded up to the tick), taker fees on both, then the
    // 1% liquidation fee on 5 lots at the index.
    let collateral = 1_090_000 - 213_000 - 2_787 - 186_400 - 1_813 - 46_500;
    assert_eq!(env.collateral(&a), collateral);
    assert_eq!(env.collateral(&liquidator.pubkey()), 23_250);
    assert_eq!(env.collateral(&insurance_owner()), 23_250);
    let vault = env.position(&lp_owner(), 0);
    assert_eq!((vault.base, vault.entry), (2, 1_813_600));
    env.consume_all();
    assert_eq!(env.position(&carol.pubkey(), 0).base, 3);
    // Healthy again: 0.2895 equity against 0.2325 maintenance.
    assert_err(
        env.liquidate(&liquidator, &a, &m, true),
        Error::NotLiquidatable,
    );
    // The reward and the insurance share are in the next checkpoint.
    for owner in [liquidator.pubkey(), insurance_owner()] {
        assert!(env.get::<UserAccount>(&user(&owner)).flags & USER_DIRTY != 0);
    }
    env.checkpoint();
}

#[test]
fn without_liquidity_in_the_band_nothing_closes() {
    let Setup {
        mut env,
        m,
        alice,
        carol,
        liquidator,
    } = setup();
    env.walk_price(&m, 930_000);
    // Carol's bid is 3% under the index, outside the 2.5% band.
    env.place(&carol, &m, BID, LIMIT, 902_000, 10).unwrap();
    assert_err(
        env.liquidate(&liquidator, &alice.pubkey(), &m, false),
        Error::NoLiquidity,
    );
}

#[test]
fn one_bad_trade_print_liquidates_no_one() {
    let Setup {
        mut env,
        m,
        alice,
        carol,
        liquidator,
    } = setup();
    env.walk_price(&m, 945_000);
    let erin = env.trader(RICH);
    env.deposit(&erin, RICH).unwrap();
    // A single 15% low print (after Alice's own bid at 0.9 fills), with the
    // book quoting around the index. At 0.8 Alice would be underwater.
    env.place(&carol, &m, BID, LIMIT, 800_000, 1).unwrap();
    env.place(&erin, &m, ASK, IOC, 800_000, 2).unwrap();
    env.consume_all();
    assert_eq!(env.get::<Market>(&m).last_trade_price, 800_000);
    env.place(&carol, &m, BID, LIMIT, 944_000, 1).unwrap();
    env.place(&carol, &m, ASK, LIMIT, 946_000, 1).unwrap();
    assert_err(
        env.liquidate(&liquidator, &alice.pubkey(), &m, true),
        Error::NotLiquidatable,
    );
}

#[test]
fn bad_debt_is_covered_by_insurance_then_the_vault() {
    let Setup {
        mut env,
        m,
        alice,
        carol,
        liquidator,
    } = setup();
    // Erin is long 1 lot at 1.0 on 0.1 of collateral.
    let erin = env.trader(101_000);
    env.deposit(&erin, 101_000).unwrap();
    env.place(&carol, &m, ASK, LIMIT, PX, 1).unwrap();
    env.place(&erin, &m, BID, IOC, PX, 1).unwrap();
    env.consume_all();
    // Alice's liquidation at 0.93 funds the insurance with 0.02325.
    env.walk_price(&m, 930_000);
    env.place(&carol, &m, BID, LIMIT, 929_000, 3).unwrap();
    env.liquidate(&liquidator, &alice.pubkey(), &m, true)
        .unwrap();
    env.consume_all();
    let e = erin.pubkey();
    // Nobody liquidated Erin on the way down to 0.88.
    env.walk_price(&m, 880_000);
    // The book is empty in the band, so the vault takes her lot at 0.858
    // (0.88 - 2.5%). She is left flat at -0.042858; the fee is capped at 0.
    let insurance = env.collateral(&insurance_owner());
    let vault = env.collateral(&lp_owner());
    env.liquidate(&liquidator, &e, &m, true).unwrap();
    assert_eq!(env.position(&e, 0).base, 0);
    let debt = 142_000 + 858 - 100_000;
    assert_eq!(
        env.collateral(&e),
        0,
        "the debt is covered in the same call"
    );
    assert_eq!(
        env.collateral(&insurance_owner()),
        0,
        "insurance pays first, all of it"
    );
    // The vault paid the rest, net of the 5 bps maker fee it was charged.
    assert_eq!(
        env.collateral(&lp_owner()),
        vault - 429 - (debt - insurance)
    );
    assert!(env.get::<UserAccount>(&user(&e)).flags & USER_DIRTY != 0);
    env.checkpoint();
}

#[test]
fn guards() {
    let Setup {
        mut env,
        m,
        alice,
        carol,
        liquidator,
    } = setup();
    let a = alice.pubkey();
    env.walk_price(&m, 930_000);
    env.place(&carol, &m, BID, LIMIT, 929_000, 3).unwrap();
    // You cannot liquidate yourself.
    let mut own = Env::liquidate_ix(&a, &a, &m, true);
    own.accounts[9] = w(user(&a));
    assert_err(env.send(own, &[&alice]), Error::InvalidAccount);
    // Pending maker fills must be consumed first.
    let dave = env.trader(RICH);
    env.deposit(&dave, RICH).unwrap();
    env.place(&dave, &m, ASK, IOC, 929_000, 1).unwrap();
    assert_err(
        env.liquidate(&liquidator, &a, &m, true),
        Error::EventsPending,
    );
    env.consume_all();
    // A stale price stops liquidations.
    let t = env.now + 30;
    env.set_time(t);
    assert_err(env.liquidate(&liquidator, &a, &m, true), Error::StalePrice);
    env.post_price(&m, 930_000);
    // Not while a checkpoint is open.
    env.begin_checkpoint().unwrap();
    assert_err(
        env.liquidate(&liquidator, &a, &m, true),
        Error::CheckpointInProgress,
    );
}

/// Erin goes long `lots` at 1.0 with 0.1 of collateral per lot.
fn erin(env: &mut Env, m: &Address, carol: &Keypair, lots: u64) -> Keypair {
    let erin = env.trader(101_000 * lots);
    env.deposit(&erin, 101_000 * lots).unwrap();
    env.place(carol, m, ASK, LIMIT, PX, lots).unwrap();
    env.place(&erin, m, BID, IOC, PX, lots).unwrap();
    env.consume_all();
    erin
}

#[test]
fn book_and_last_trade_together_can_trigger_before_the_index() {
    let Setup {
        mut env,
        m,
        alice,
        carol,
        liquidator,
    } = setup();
    env.walk_price(&m, 945_000);
    // Healthy at the index: 0.54 equity against 0.4725 maintenance.
    let seller = env.trader(RICH);
    env.deposit(&seller, RICH).unwrap();
    env.place(&carol, &m, BID, LIMIT, 920_000, 1).unwrap();
    env.place(&seller, &m, ASK, IOC, 920_000, 1).unwrap();
    env.consume_all();
    env.place(&carol, &m, BID, LIMIT, 919_000, 1).unwrap();
    env.place(&carol, &m, ASK, LIMIT, 921_000, 1).unwrap();
    // Mid and last trade both say 0.92: two of three, so it triggers. The
    // fill still happens inside the band around the index (the vault at
    // 0.945 - 2.5% = 0.921375, rounded up to the tick).
    env.liquidate(&liquidator, &alice.pubkey(), &m, true)
        .unwrap();
    assert_eq!(env.position(&lp_owner(), 0).entry, 5 * 921_400);
}

#[test]
fn a_small_vault_backs_only_what_its_margin_allows() {
    let Setup {
        mut env,
        m,
        alice,
        carol,
        liquidator,
    } = setup_with(30_000);
    env.cancel(&alice, &m, BID, 1, 900_000).unwrap();
    let e = erin(&mut env, &m, &carol, 1).pubkey();
    env.walk_price(&m, 880_000);
    // Taking her lot would leave the vault under initial margin.
    assert_err(
        env.liquidate(&liquidator, &e, &m, true),
        Error::InsufficientMargin,
    );
    env.place(&carol, &m, BID, LIMIT, 860_000, 1).unwrap();
    env.liquidate(&liquidator, &e, &m, true).unwrap();
    // Flat at 0.1 - 0.14 - 0.00086. Insurance is empty and the vault's
    // 0.03 is all it can give; the rest stays visible on the account.
    assert_eq!(env.collateral(&lp_owner()), 0);
    assert_eq!(env.collateral(&e), 100_000 - 140_000 - 860 + 30_000);
}

#[test]
fn no_liquidation_inside_a_checkpoint_even_without_a_fee() {
    let Setup {
        mut env,
        m,
        carol,
        liquidator,
        ..
    } = setup();
    let e = erin(&mut env, &m, &carol, 2).pubkey();
    env.walk_price(&m, 880_000);
    env.consume_all();
    // Underwater: no fee and no bad debt yet, so nothing else would refuse.
    env.begin_checkpoint().unwrap();
    assert_err(
        env.liquidate(&liquidator, &e, &m, true),
        Error::CheckpointInProgress,
    );
}
