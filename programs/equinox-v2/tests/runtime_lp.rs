#![cfg(feature = "runtime-tests")]
//! The LP vault: shares at NAV, the redemption delay, checkpoint marks, and
//! the strategy key's limits.

mod common;
use common::*;

const PX: i64 = 1_000_000;
const DEPOSIT: u64 = 1_000_000_000;
const LP_IN: u64 = 100_000_000;
const DELAY: i64 = 3_600;

struct Setup {
    env: Env,
    m: Address,
    strategy: Keypair,
    alice: Keypair,
    bob: Keypair,
    carol: Keypair,
}

fn setup() -> Setup {
    let mut env = Env::new();
    let m = env.list_market();
    env.post_price(&m, PX);
    env.open_fund(FUND_LP_VAULT);
    let strategy = Keypair::new();
    env.svm.airdrop(&strategy.pubkey(), 1_000_000_000).unwrap();
    env.set_lp_config(&strategy.pubkey(), 200, DELAY, 0, 10)
        .unwrap();
    let [alice, bob, carol] = [(); 3].map(|_| {
        let t = env.trader(DEPOSIT);
        env.deposit(&t, DEPOSIT).unwrap();
        t
    });
    Setup {
        env,
        m,
        strategy,
        alice,
        bob,
        carol,
    }
}

fn shares(env: &Env, owner: &Address) -> u64 {
    env.get::<UserAccount>(&user(owner)).lp_shares
}

#[test]
fn shares_track_nav_and_redeem_after_the_delay() {
    let Setup {
        mut env,
        m,
        strategy,
        alice,
        bob,
        carol,
    } = setup();
    let lp = lp_owner();
    env.lp_deposit(&alice, LP_IN).unwrap();
    assert_eq!(
        (shares(&env, &alice.pubkey()), shares(&env, &lp)),
        (LP_IN, LP_IN)
    );
    assert_eq!(env.collateral(&lp), LP_IN as i64);

    // The vault buys 10 lots at 1.0 and the index rises 1%.
    env.place_for(&strategy, &lp, lp_config(), &m, BID, LIMIT, PX, 10)
        .unwrap();
    env.place(&carol, &m, ASK, IOC, PX, 10).unwrap();
    env.consume_all();
    for p in [1_005_000, 1_010_000] {
        env.post_price(&m, p);
    }
    // NAV = 100.0 - 5 bps maker fee on 10.0 + 0.1 profit.
    let nav = LP_IN as i64 - 5_000 + 100_000;
    env.lp_deposit(&bob, nav as u64).unwrap();
    assert_eq!(shares(&env, &bob.pubkey()), LP_IN, "same NAV per share");

    env.lp_request_redeem(&alice, LP_IN).unwrap();
    assert_err(env.lp_redeem(&alice), Error::RedeemLocked);
    let t = env.now + DELAY;
    env.set_time(t);
    assert_err(env.lp_redeem(&alice), Error::StalePrice);
    env.post_price(&m, 1_010_000);
    let before = env.collateral(&alice.pubkey());
    env.lp_redeem(&alice).unwrap();
    assert_eq!(env.collateral(&alice.pubkey()), before + nav);
    assert_eq!(
        (shares(&env, &alice.pubkey()), shares(&env, &lp)),
        (0, LP_IN)
    );
    assert_err(env.lp_redeem(&alice), Error::InvalidInstruction);
}

#[test]
fn lp_moves_must_be_in_the_next_checkpoint() {
    let Setup { mut env, alice, .. } = setup();
    env.lp_deposit(&alice, LP_IN).unwrap();
    let flagged = |env: &Env, o: &Address| env.get::<UserAccount>(&user(o)).flags & USER_DIRTY != 0;
    assert!(flagged(&env, &alice.pubkey()) && flagged(&env, &lp_owner()));
    assert_eq!(env.get::<Checkpoint>(&checkpoint()).dirty_users, 2);
    // Neither side of the move can be left out of a checkpoint.
    env.begin_checkpoint().unwrap();
    env.checkpoint_user(&alice.pubkey()).unwrap();
    assert_err(env.finish_checkpoint(), Error::CheckpointIncomplete);
    assert_err(env.lp_deposit(&alice, 1), Error::CheckpointInProgress);
    env.checkpoint_user(&lp_owner()).unwrap();
    env.finish_checkpoint().unwrap();
    let ckpt = env.get::<Checkpoint>(&checkpoint());
    assert_eq!((ckpt.dirty_users, ckpt.dirty_remaining), (0, 0));
    assert!(!flagged(&env, &alice.pubkey()));
    // Alice's record now shows the 100.0 she moved out.
    assert_eq!(
        env.get::<UserAccount>(&user(&alice.pubkey())).ckpt_limit,
        DEPOSIT - LP_IN
    );
}

#[test]
fn deposits_need_free_collateral() {
    let Setup { mut env, .. } = setup();
    let dave = env.trader(1_000);
    env.deposit(&dave, 1_000).unwrap();
    assert_err(env.lp_deposit(&dave, 1_001), Error::InsufficientCollateral);
    env.lp_deposit(&dave, 1_000).unwrap();
    assert_eq!(env.collateral(&dave.pubkey()), 0);
}

#[test]
fn the_strategy_trades_only_inside_its_band_and_caps() {
    let Setup {
        mut env,
        m,
        strategy,
        alice,
        carol,
        ..
    } = setup();
    let lp = lp_owner();
    env.lp_deposit(&alice, LP_IN).unwrap();
    // 2% band around 1.0.
    assert_err(
        env.place_for(&strategy, &lp, lp_config(), &m, BID, LIMIT, PX - 20_100, 1),
        Error::LpLimit,
    );
    env.place_for(&strategy, &lp, lp_config(), &m, BID, LIMIT, PX - 20_000, 4)
        .unwrap();
    env.place_for(&strategy, &lp, lp_config(), &m, ASK, LIMIT, PX + 20_000, 6)
        .unwrap();
    // Cap 10 lots counts resting orders on both sides.
    assert_err(
        env.place_for(&strategy, &lp, lp_config(), &m, BID, LIMIT, PX, 1),
        Error::LpLimit,
    );
    env.cancel_for(&strategy, &lp, lp_config(), &m, ASK, 1, PX + 20_000)
        .unwrap();
    env.place_for(&strategy, &lp, lp_config(), &m, BID, LIMIT, PX - 10_000, 6)
        .unwrap();
    assert_eq!(env.position(&lp, 0).open_lots, 10);
    // Fills move lots from resting to the position; the total stays capped.
    env.place(&carol, &m, ASK, IOC, PX - 20_000, 10).unwrap();
    env.consume_all();
    let pos = env.position(&lp, 0);
    assert_eq!((pos.base, pos.open_lots), (10, 0));
    assert_err(
        env.place_for(&strategy, &lp, lp_config(), &m, BID, LIMIT, PX, 1),
        Error::LpLimit,
    );
    // At the cap the vault can still reduce, with an order that does not rest.
    assert_err(
        env.place_for(&strategy, &lp, lp_config(), &m, ASK, LIMIT, PX + 10_000, 3),
        Error::LpLimit,
    );
    env.place(&carol, &m, BID, LIMIT, PX - 5_000, 3).unwrap();
    env.place_for(&strategy, &lp, lp_config(), &m, ASK, IOC, PX - 5_000, 3)
        .unwrap();
    assert_eq!(env.position(&lp, 0).base, 7);
}

#[test]
fn only_the_strategy_signs_for_the_vault_and_it_cannot_withdraw() {
    let Setup {
        mut env,
        m,
        strategy,
        alice,
        carol,
        ..
    } = setup();
    let lp = lp_owner();
    env.lp_deposit(&alice, LP_IN).unwrap();
    // Another key, or the strategy without the config, is refused.
    assert_err(
        env.place_for(&carol, &lp, lp_config(), &m, BID, LIMIT, PX, 1),
        Error::Unauthorized,
    );
    let mut bare = Env::place_ix(&lp, &m, BID, LIMIT, STP_ABORT, PX, 1);
    bare.accounts[0] = rs(strategy.pubkey());
    assert_err(env.send(bare, &[&strategy]), Error::Unauthorized);
    // The strategy cannot trade Alice's account either.
    assert_err(
        env.place_for(
            &strategy,
            &alice.pubkey(),
            lp_config(),
            &m,
            BID,
            LIMIT,
            PX,
            1,
        ),
        Error::Unauthorized,
    );
    // Withdrawals need the owner's signature, which the vault never has.
    let mut data = vec![REQUEST_WITHDRAWAL];
    data.extend_from_slice(&1u64.to_le_bytes());
    let s = strategy.pubkey();
    let accounts = vec![
        rs(s),
        r(exchange()),
        w(user(&lp)),
        r(receipt(&lp)),
        w(ticket(&lp)),
        r(board()),
        w(checkpoint()),
        r(env.ata(&lp)),
    ];
    assert_err(
        env.send(ix(data, accounts), &[&strategy]),
        Error::InvalidAccount,
    );
    // Only the admin sets the limits.
    let mut data = vec![SET_LP_CONFIG];
    data.extend_from_slice(s.as_ref());
    data.extend_from_slice(&[0; 2 + 8 + 2 + 8]);
    assert_err(
        env.send(
            ix(data, vec![ws(s), r(exchange()), w(lp_config()), r(SYSTEM)]),
            &[&strategy],
        ),
        Error::Unauthorized,
    );
}

#[test]
fn redemptions_come_only_from_the_vaults_free_collateral() {
    let Setup {
        mut env,
        m,
        strategy,
        alice,
        bob,
        carol,
    } = setup();
    let lp = lp_owner();
    env.set_lp_config(&strategy.pubkey(), 200, 0, 0, 20)
        .unwrap();
    env.lp_deposit(&alice, 1_000_000).unwrap();
    env.lp_deposit(&bob, 1_000_000).unwrap();
    // 15 lots at 1.0 lock 1.5 of the vault's 2.0 as initial margin.
    env.place_for(&strategy, &lp, lp_config(), &m, BID, LIMIT, PX, 15)
        .unwrap();
    env.place(&carol, &m, ASK, IOC, PX, 15).unwrap();
    env.consume_all();
    env.lp_request_redeem(&alice, 1_000_000).unwrap();
    assert_err(env.lp_redeem(&alice), Error::InsufficientCollateral);
    env.lp_request_redeem(&alice, 400_000).unwrap();
    env.lp_redeem(&alice).unwrap();
    assert_eq!(shares(&env, &alice.pubkey()), 600_000);
}
