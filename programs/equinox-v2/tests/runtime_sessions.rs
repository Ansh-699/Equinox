#![cfg(feature = "runtime-tests")]
//! Trading sessions: a key that trades for its owner, expires, and can
//! never withdraw.

mod common;
use common::*;

const PX: i64 = 1_000_000;
const DEPOSIT: u64 = 1_000_000_000;
const HOUR: i64 = 3_600;

fn setup() -> (Env, Address, Keypair, Keypair, Keypair) {
    let mut env = Env::new();
    let m = env.list_market();
    env.post_price(&m, PX);
    let alice = env.trader(DEPOSIT);
    let bob = env.trader(DEPOSIT);
    env.deposit(&alice, DEPOSIT).unwrap();
    env.deposit(&bob, DEPOSIT).unwrap();
    let key = Keypair::new();
    env.svm.airdrop(&key.pubkey(), 1_000_000_000).unwrap();
    (env, m, alice, bob, key)
}

#[test]
fn a_session_key_trades_for_its_owner_until_it_expires() {
    let (mut env, m, alice, bob, key) = setup();
    let (a, k) = (alice.pubkey(), key.pubkey());
    let expires = env.now + HOUR;
    env.open_session(&alice, &k, expires, SESSION_PLACE | SESSION_CANCEL)
        .unwrap();
    env.place_for(&key, &a, session(&a, &k), &m, ASK, LIMIT, PX, 5)
        .unwrap();
    // The order is Alice's: Bob's fill lands on her account.
    env.place(&bob, &m, BID, IOC, PX, 2).unwrap();
    env.consume_all();
    assert_eq!(env.position(&a, 0).base, -2);
    env.cancel_for(&key, &a, session(&a, &k), &m, ASK, 0, PX)
        .unwrap();
    assert_eq!(env.position(&a, 0).open_orders, 0);

    env.set_time(expires);
    env.post_price(&m, PX);
    assert_err(
        env.place_for(&key, &a, session(&a, &k), &m, ASK, LIMIT, PX, 1),
        Error::Unauthorized,
    );
}

#[test]
fn a_session_does_only_what_it_was_granted_and_only_for_its_owner() {
    let (mut env, m, alice, bob, key) = setup();
    let (a, b, k) = (alice.pubkey(), bob.pubkey(), key.pubkey());
    let expires = env.now + HOUR;
    env.open_session(&alice, &k, expires, SESSION_CANCEL)
        .unwrap();
    assert_err(
        env.place_for(&key, &a, session(&a, &k), &m, ASK, LIMIT, PX, 1),
        Error::Unauthorized,
    );
    let trader = Keypair::new();
    let t = trader.pubkey();
    env.svm.airdrop(&t, 1_000_000_000).unwrap();
    env.open_session(&alice, &t, expires, SESSION_PLACE)
        .unwrap();
    env.place_for(&trader, &a, session(&a, &t), &m, ASK, LIMIT, PX, 1)
        .unwrap();
    // Alice's session cannot trade Bob's account.
    assert_err(
        env.place_for(&trader, &b, session(&a, &t), &m, ASK, LIMIT, PX, 1),
        Error::Unauthorized,
    );
    // Nor can any other key use it.
    let other = Keypair::new();
    env.svm.airdrop(&other.pubkey(), 1_000_000_000).unwrap();
    assert_err(
        env.place_for(&other, &a, session(&a, &t), &m, ASK, LIMIT, PX, 1),
        Error::Unauthorized,
    );
}

#[test]
fn a_session_key_cannot_withdraw() {
    let (mut env, _m, alice, _bob, key) = setup();
    let (a, k) = (alice.pubkey(), key.pubkey());
    let expires = env.now + HOUR;
    env.open_session(&alice, &k, expires, SESSION_PLACE | SESSION_CANCEL)
        .unwrap();
    let mut data = vec![REQUEST_WITHDRAWAL];
    data.extend_from_slice(&1u64.to_le_bytes());
    let accounts = vec![
        rs(k),
        r(exchange()),
        w(user(&a)),
        r(receipt(&a)),
        w(ticket(&a)),
        r(board()),
        w(checkpoint()),
        r(env.ata(&a)),
        r(session(&a, &k)),
    ];
    assert_err(env.send(ix(data, accounts), &[&key]), Error::InvalidAccount);
    let mut data = vec![LP_DEPOSIT];
    data.extend_from_slice(&1u64.to_le_bytes());
    let accounts = vec![
        rs(k),
        r(exchange()),
        w(user(&a)),
        r(receipt(&a)),
        r(ticket(&a)),
        w(user(&lp_owner())),
        r(board()),
        w(checkpoint()),
    ];
    assert!(env.send(ix(data, accounts), &[&key]).is_err());
}

#[test]
fn opening_rules_and_closing_returns_the_rent() {
    let (mut env, m, alice, _bob, key) = setup();
    let (a, k) = (alice.pubkey(), key.pubkey());
    let now = env.now;
    for (expires, actions) in [
        (now, SESSION_PLACE),
        (now + 8 * 24 * HOUR, SESSION_PLACE),
        (now + HOUR, 0),
        (now + HOUR, 4),
    ] {
        assert_err(
            env.open_session(&alice, &k, expires, actions),
            Error::InvalidInstruction,
        );
    }
    assert_err(
        env.open_session(&alice, &a, now + HOUR, SESSION_PLACE),
        Error::InvalidInstruction,
    );
    env.open_session(&alice, &k, now + HOUR, SESSION_PLACE)
        .unwrap();
    let rent = env.svm.get_account(&session(&a, &k)).unwrap().lamports;
    let before = env.svm.get_account(&a).unwrap().lamports;
    env.close_session(&alice, &k).unwrap();
    assert!(env
        .svm
        .get_account(&session(&a, &k))
        .is_none_or(|acc| acc.lamports == 0));
    // The fee payer is Alice, so the rent comes back less one signature.
    assert_eq!(
        env.svm.get_account(&a).unwrap().lamports,
        before + rent - 5_000
    );
    assert_err(
        env.place_for(&key, &a, session(&a, &k), &m, ASK, LIMIT, PX, 1),
        Error::Unauthorized,
    );
}

#[test]
fn only_the_owner_closes_a_session() {
    let (mut env, _m, alice, bob, key) = setup();
    let (a, k) = (alice.pubkey(), key.pubkey());
    let expires = env.now + HOUR;
    env.open_session(&alice, &k, expires, SESSION_PLACE)
        .unwrap();
    let b = bob.pubkey();
    assert_err(
        env.send(
            ix(vec![CLOSE_SESSION], vec![ws(b), w(session(&a, &k))]),
            &[&bob],
        ),
        Error::InvalidAccount,
    );
}
