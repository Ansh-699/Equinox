#![cfg(feature = "runtime-tests")]
//! request_withdrawal (rollup) and pay_withdrawal (L1), including the
//! payout cap, rollup resets and the checkpoint-ahead refusal. L1 copies of
//! delegated accounts are simulated by writing their bytes into accounts
//! owned by the delegation program.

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

/// Makes the user, ticket and checkpoint look like L1 copies of delegated
/// accounts.
fn as_l1_copies(env: &mut Env, owner: &Address) {
    for address in [user(owner), ticket(owner), checkpoint()] {
        env.set_owner(address, DELEGATION_PROGRAM_ID);
    }
}

fn restore_program_owner(env: &mut Env, owner: &Address) {
    for address in [user(owner), ticket(owner), checkpoint()] {
        env.set_owner(address, ID);
    }
}

#[test]
fn deposits_are_withdrawable_before_any_checkpoint() {
    let (mut env, _m, alice, _bob) = setup();
    let key = alice.pubkey();
    env.request_withdrawal(&alice, 300).unwrap();
    assert_eq!(env.collateral(&key), DEPOSIT as i64 - 300);
    assert_eq!(
        env.get::<WithdrawTicket>(&ticket(&key)).requested_total,
        300
    );
    as_l1_copies(&mut env, &key);
    let meta = env.pay_withdrawal(&key).unwrap();
    println!("CU pay_withdrawal: {}", meta.compute_units_consumed);
    assert_eq!(env.token_balance(&env.ata(&key)), 300);
    assert_eq!(env.token_balance(&vault()), 2 * DEPOSIT - 300);
    assert_eq!(env.get::<Receipt>(&receipt(&key)).paid_total, 300);
    // Paying again is a no-op.
    env.pay_withdrawal(&key).unwrap();
    assert_eq!(env.token_balance(&env.ata(&key)), 300);
}

#[test]
fn requests_wait_while_a_checkpoint_runs() {
    let (mut env, _m, alice, _bob) = setup();
    env.begin_checkpoint().unwrap();
    assert_err(
        env.request_withdrawal(&alice, 1),
        Error::CheckpointInProgress,
    );
    env.finish_checkpoint().unwrap();
    env.request_withdrawal(&alice, 1).unwrap();
}

#[test]
fn request_checks_cross_margin_health() {
    let (mut env, m, alice, bob) = setup();
    env.place(&alice, &m, ASK, LIMIT, PX, 1_000).unwrap(); // reserves 100.0
    env.place(&bob, &m, BID, IOC, PX, 1_000).unwrap();
    // Bob: 1000 - 1.0 fee, 1000 lots need 100.0.
    let free = env.collateral(&bob.pubkey()) - 100_000_000;
    assert_err(
        env.request_withdrawal(&bob, free as u64 + 1),
        Error::InsufficientCollateral,
    );
    env.request_withdrawal(&bob, free as u64).unwrap();
    // A stale price blocks withdrawals for holders.
    env.set_time(env.now + 11);
    assert_err(env.request_withdrawal(&bob, 1), Error::StalePrice);
}

#[test]
fn payout_is_capped_by_the_last_checkpoint_then_completes_after_the_next() {
    let (mut env, m, alice, bob) = setup();
    let key = bob.pubkey();
    env.place(&alice, &m, ASK, LIMIT, PX, 100).unwrap();
    env.place(&bob, &m, BID, IOC, PX, 100).unwrap();
    env.checkpoint();
    let limit = env.get::<UserAccount>(&user(&key)).ckpt_limit;

    // Price rises 9%: bob closes for profit and asks for everything.
    env.set_time(env.now + 100);
    env.post_price(&m, 1_090_000);
    env.place(&alice, &m, BID, LIMIT, 1_090_000, 100).unwrap();
    env.place(&bob, &m, ASK, IOC, 1_090_000, 100).unwrap();
    let all = env.collateral(&key) as u64;
    assert!(all > limit);
    env.request_withdrawal(&bob, all).unwrap();
    as_l1_copies(&mut env, &key);
    env.pay_withdrawal(&key).unwrap();
    assert_eq!(
        env.token_balance(&env.ata(&key)),
        limit,
        "only what the checkpoint vouched for"
    );
    restore_program_owner(&mut env, &key);

    env.checkpoint();
    as_l1_copies(&mut env, &key);
    env.pay_withdrawal(&key).unwrap();
    assert_eq!(env.token_balance(&env.ata(&key)), all);
}

#[test]
fn a_record_ahead_of_the_complete_checkpoint_is_refused() {
    let (mut env, m, alice, bob) = setup();
    let key = bob.pubkey();
    env.place(&alice, &m, ASK, LIMIT, PX, 10).unwrap();
    env.place(&bob, &m, BID, IOC, PX, 10).unwrap();
    env.request_withdrawal(&bob, 1_000).unwrap();
    env.consume_all();
    env.begin_checkpoint().unwrap();
    env.checkpoint_user(&key).unwrap();
    // Bob's record landed on L1, the Checkpoint that vouches for it has not.
    as_l1_copies(&mut env, &key);
    assert_err(env.pay_withdrawal(&key), Error::CheckpointAhead);
    restore_program_owner(&mut env, &key);
    env.checkpoint_user(&alice.pubkey()).unwrap();
    env.finish_checkpoint().unwrap();
    as_l1_copies(&mut env, &key);
    env.pay_withdrawal(&key).unwrap();
    assert_eq!(env.token_balance(&env.ata(&key)), 1_000);
}

#[test]
fn a_reset_re_debits_withdrawals_so_nothing_is_paid_twice() {
    let (mut env, m, alice, bob) = setup();
    let key = bob.pubkey();
    env.place(&alice, &m, ASK, LIMIT, PX, 10).unwrap();
    env.place(&bob, &m, BID, IOC, PX, 10).unwrap();
    env.checkpoint();
    let l1_user = env.data(&user(&key));
    let collateral = env.collateral(&key);

    env.request_withdrawal(&bob, 500_000_000).unwrap();
    as_l1_copies(&mut env, &key);
    env.pay_withdrawal(&key).unwrap();
    restore_program_owner(&mut env, &key);

    // Reset: bob's account comes back from L1 without the debit; the
    // ticket (committed with the request) keeps it.
    env.set_data(user(&key), l1_user);
    assert_eq!(env.collateral(&key), collateral);
    let free = collateral - 1_000_000 - 500_000_000;
    assert_err(
        env.request_withdrawal(&bob, free as u64 + 1),
        Error::InsufficientCollateral,
    );
    env.request_withdrawal(&bob, free as u64).unwrap();
    assert_eq!(env.collateral(&key), collateral - 500_000_000 - free);
    as_l1_copies(&mut env, &key);
    env.pay_withdrawal(&key).unwrap();
    assert_eq!(env.token_balance(&env.ata(&key)) as i64, 500_000_000 + free);
}

#[test]
fn payout_only_to_the_owners_canonical_token_account_and_not_when_paused() {
    let (mut env, _m, alice, bob) = setup();
    let key = alice.pubkey();
    env.request_withdrawal(&alice, 100).unwrap();
    let wrong = env.pay_ix(&key, env.ata(&bob.pubkey()));
    assert_err(env.send_admin(wrong), Error::InvalidAccount);
    env.send_admin(ix(
        vec![SET_PAUSE, PAUSE_WITHDRAWALS],
        vec![rs(env.admin.pubkey()), w(exchange())],
    ))
    .unwrap();
    assert_err(env.pay_withdrawal(&key), Error::Paused);
    assert_err(env.request_withdrawal(&alice, 1), Error::Paused);
    env.send_admin(ix(
        vec![SET_PAUSE, 0],
        vec![rs(env.admin.pubkey()), w(exchange())],
    ))
    .unwrap();
    env.pay_withdrawal(&key).unwrap();
    assert_eq!(env.token_balance(&env.ata(&key)), 100);
}

#[test]
fn another_users_ticket_or_a_foreign_account_is_refused() {
    let (mut env, _m, alice, bob) = setup();
    env.request_withdrawal(&alice, 100).unwrap();
    let key = alice.pubkey();
    // Bob's ticket substituted into alice's payout.
    let mut forged = env.pay_ix(&key, env.ata(&key));
    forged.accounts[3] = r(ticket(&bob.pubkey()));
    assert_err(env.send_admin(forged), Error::InvalidAccount);
    // Alice's user account owned by some other program.
    env.set_owner(user(&key), Address::new_unique());
    assert_err(env.pay_withdrawal(&key), Error::InvalidAccount);
}

#[test]
fn a_reset_cannot_pay_out_profit_it_reverted() {
    let (mut env, m, alice, bob) = setup();
    let key = bob.pubkey();
    env.place(&alice, &m, ASK, LIMIT, PX, 100).unwrap();
    env.place(&bob, &m, BID, IOC, PX, 100).unwrap();
    env.checkpoint();
    let l1_user = env.data(&user(&key));
    let l1_alice = env.data(&user(&alice.pubkey()));
    let l1_market = env.data(&m);
    let l1_board = env.data(&board());
    let entitled = env.get::<UserAccount>(&user(&key)).ckpt_limit;

    // After the checkpoint bob closes at +9% and requests everything.
    env.set_time(env.now + 100);
    env.post_price(&m, 1_090_000);
    env.place(&alice, &m, BID, LIMIT, 1_090_000, 100).unwrap();
    env.place(&bob, &m, ASK, IOC, 1_090_000, 100).unwrap();
    let all = env.collateral(&key) as u64;
    env.request_withdrawal(&bob, all).unwrap();
    as_l1_copies(&mut env, &key);
    env.pay_withdrawal(&key).unwrap();
    restore_program_owner(&mut env, &key);

    // The rollup resets to the checkpoint: the close never happened.
    env.set_data(user(&key), l1_user);
    env.set_data(user(&alice.pubkey()), l1_alice);
    env.set_data(m, l1_market);
    env.set_data(board(), l1_board);
    let admin = env.admin.pubkey();
    env.send_admin(ix(
        vec![REINIT_BOOK],
        vec![rs(admin), r(exchange()), w(m), w(board())],
    ))
    .unwrap();
    env.create_books(&m);
    env.post_price(&m, PX);
    env.checkpoint();
    as_l1_copies(&mut env, &key);
    env.pay_withdrawal(&key).unwrap();
    assert_eq!(
        env.token_balance(&env.ata(&key)),
        entitled,
        "never more than the checkpoint vouched for"
    );
}
