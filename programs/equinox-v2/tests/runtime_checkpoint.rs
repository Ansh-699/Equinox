#![cfg(feature = "runtime-tests")]
//! The global checkpoint: begin, per-user records, finish.

mod common;
use common::*;

const PX: i64 = 1_000_000;
const DEPOSIT: u64 = 1_000_000_000;

fn traded() -> (Env, Address, Keypair, Keypair) {
    let mut env = Env::new();
    let m = env.list_market();
    env.post_price(&m, PX);
    let alice = env.trader(DEPOSIT);
    let bob = env.trader(DEPOSIT);
    env.deposit(&alice, DEPOSIT).unwrap();
    env.deposit(&bob, DEPOSIT).unwrap();
    env.place(&alice, &m, ASK, LIMIT, PX, 10).unwrap();
    env.place(&bob, &m, BID, IOC, PX, 4).unwrap();
    (env, m, alice, bob)
}

#[test]
fn full_sequence_writes_limits_and_unlocks() {
    let (mut env, m, alice, bob) = traded();
    assert_err(env.begin_checkpoint(), Error::EventsPending);
    env.consume_all();
    assert_eq!(env.get::<Market>(&m).needs_count, 2);
    env.begin_checkpoint().unwrap();
    let pending = env.get::<Checkpoint>(&checkpoint()).pending_id;
    assert!(pending > 0);
    // Matching and cancels pause while it runs.
    assert_err(
        env.place(&bob, &m, BID, IOC, PX, 1),
        Error::CheckpointInProgress,
    );
    assert_err(env.finish_checkpoint(), Error::CheckpointIncomplete);

    env.checkpoint_user(&alice.pubkey()).unwrap();
    assert_err(
        env.checkpoint_user(&alice.pubkey()),
        Error::NothingToCheckpoint,
    );
    env.checkpoint_user(&bob.pubkey()).unwrap();
    let meta = env.finish_checkpoint().unwrap();
    println!(
        "CU finish_checkpoint 1 market: {}",
        meta.compute_units_consumed
    );

    let ckpt = env.get::<Checkpoint>(&checkpoint());
    assert_eq!(
        (ckpt.in_progress, ckpt.complete_id, ckpt.users_written),
        (0, pending, 2)
    );
    let b = env.get::<UserAccount>(&user(&bob.pubkey()));
    // Bob: 1000 - 0.004 fee, 4 lots long needs 0.4 initial margin.
    assert_eq!(b.ckpt_id, pending);
    assert_eq!(b.ckpt_limit as i64, b.collateral - 400_000);
    assert_eq!(b.ckpt_deposits, DEPOSIT);
    let a = env.get::<UserAccount>(&user(&alice.pubkey()));
    // Alice also has 6 lots resting: 0.4 + 0.6 reserved.
    assert_eq!(a.ckpt_limit as i64, a.collateral - 1_000_000);
    assert_eq!(env.get::<Market>(&m).checkpoint_lock, 0);
    env.place(&bob, &m, BID, IOC, PX, 1).unwrap();
}

#[test]
fn exposed_users_are_written_every_time_and_flat_users_are_freed() {
    let (mut env, m, alice, bob) = traded();
    env.checkpoint();
    // Nothing changed, but both still hold positions.
    env.begin_checkpoint().unwrap();
    assert_eq!(env.get::<Market>(&m).ckpt_remaining, 2);
    env.checkpoint_user(&alice.pubkey()).unwrap();
    env.checkpoint_user(&bob.pubkey()).unwrap();
    env.finish_checkpoint().unwrap();

    // Bob closes and his slot is released by the next checkpoint.
    env.cancel(&alice, &m, ASK, 0, PX).unwrap();
    env.place(&alice, &m, BID, LIMIT, PX, 4).unwrap();
    env.place(&bob, &m, ASK, IOC, PX, 4).unwrap();
    env.checkpoint();
    assert_eq!(env.position(&bob.pubkey(), 0).market, NO_MARKET);
    assert_eq!(env.get::<Market>(&m).needs_count, 0);
    env.begin_checkpoint().unwrap();
    assert_err(
        env.checkpoint_user(&bob.pubkey()),
        Error::NothingToCheckpoint,
    );
    env.finish_checkpoint().unwrap();
}

#[test]
fn begin_and_finish_need_the_keeper_and_every_market() {
    let (mut env, m, _alice, _bob) = traded();
    env.consume_all();
    let outsider = Keypair::new();
    env.svm.airdrop(&outsider.pubkey(), 1_000_000_000).unwrap();
    let result = env.send(
        ix(
            vec![BEGIN_CHECKPOINT],
            vec![rs(outsider.pubkey()), r(exchange()), w(checkpoint()), w(m)],
        ),
        &[&outsider],
    );
    assert_err(result, Error::Unauthorized);
    let a = env.admin.pubkey();
    let result = env.send_admin(ix(
        vec![BEGIN_CHECKPOINT],
        vec![rs(a), r(exchange()), w(checkpoint())],
    ));
    assert!(result.is_err(), "a listed market is missing");
    env.begin_checkpoint().unwrap();
    assert_err(env.begin_checkpoint(), Error::CheckpointInProgress);
}

#[test]
fn ids_never_repeat_after_a_reset_drops_an_open_checkpoint() {
    let (mut env, _m, alice, bob) = traded();
    env.checkpoint();
    let l1_checkpoint = env.data(&checkpoint());
    let l1_markets: Vec<_> = env.markets.iter().map(|m| env.data(m)).collect();
    env.begin_checkpoint().unwrap();
    let dropped = env.get::<Checkpoint>(&checkpoint()).pending_id;
    env.checkpoint_user(&alice.pubkey()).unwrap();

    // The rollup resets to L1: alice's record (committed under `dropped`)
    // survives, the checkpoint and markets roll back.
    env.set_data(checkpoint(), l1_checkpoint);
    for (m, data) in env.markets.clone().into_iter().zip(l1_markets) {
        env.set_data(m, data);
    }
    env.set_time(env.now + 1);
    env.begin_checkpoint().unwrap();
    assert!(env.get::<Checkpoint>(&checkpoint()).pending_id > dropped);
    env.checkpoint_user(&alice.pubkey()).unwrap();
    env.checkpoint_user(&bob.pubkey()).unwrap();
    env.finish_checkpoint().unwrap();
}
