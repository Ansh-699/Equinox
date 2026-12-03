#![cfg(feature = "runtime-tests")]
//! Accounts and deposits.

mod common;
use common::*;

#[test]
fn open_account_creates_receipt_user_and_ticket() {
    let mut env = Env::new();
    let alice = env.trader(0);
    let key = alice.pubkey();
    assert_eq!(env.get::<Receipt>(&receipt(&key)).owner, key.to_bytes());
    let account = env.get::<UserAccount>(&user(&key));
    assert_eq!(account.owner, key.to_bytes());
    assert!(account.positions.iter().all(|p| p.market == NO_MARKET));
    assert_eq!(
        env.get::<WithdrawTicket>(&ticket(&key)).owner,
        key.to_bytes()
    );
    assert_err(env.open_account(&alice), Error::AlreadyInitialized);
}

#[test]
fn deposit_moves_tokens_and_raises_the_receipt_only() {
    let mut env = Env::new();
    let alice = env.trader(1_000);
    let key = alice.pubkey();
    env.deposit(&alice, 400).unwrap();
    env.deposit(&alice, 100).unwrap();
    assert_eq!(env.token_balance(&vault()), 500);
    assert_eq!(env.token_balance(&env.ata(&key)), 500);
    assert_eq!(env.get::<Receipt>(&receipt(&key)).deposited_total, 500);
    // Credit happens on the next rollup touch, not here.
    assert_eq!(env.collateral(&key), 0);
}

#[test]
fn deposit_rejects_pause_zero_and_wrong_vault() {
    let mut env = Env::new();
    let alice = env.trader(1_000);
    assert_err(env.deposit(&alice, 0), Error::InvalidAccount);
    env.send_admin(ix(
        vec![SET_PAUSE, PAUSE_DEPOSITS],
        vec![rs(env.admin.pubkey()), w(exchange())],
    ))
    .unwrap();
    assert_err(env.deposit(&alice, 10), Error::Paused);
    env.send_admin(ix(
        vec![SET_PAUSE, 0],
        vec![rs(env.admin.pubkey()), w(exchange())],
    ))
    .unwrap();

    // A token account the exchange does not own as its vault.
    let key = alice.pubkey();
    let fake = env.ata(&env.admin.pubkey());
    let mut data = vec![DEPOSIT];
    data.extend_from_slice(&10u64.to_le_bytes());
    let ata = env.ata(&key);
    let result = env.send(
        ix(
            data,
            vec![
                rs(key),
                r(exchange()),
                w(receipt(&key)),
                w(ata),
                w(fake),
                r(Address::new_from_array(spl_token_id())),
            ],
        ),
        &[&alice],
    );
    assert_err(result, Error::InvalidAccount);
}

#[test]
fn deposit_into_someone_elses_receipt_is_rejected() {
    let mut env = Env::new();
    let alice = env.trader(1_000);
    let bob = env.trader(0);
    let key = alice.pubkey();
    let mut data = vec![DEPOSIT];
    data.extend_from_slice(&10u64.to_le_bytes());
    let ata = env.ata(&key);
    let result = env.send(
        ix(
            data,
            vec![
                rs(key),
                r(exchange()),
                w(receipt(&bob.pubkey())),
                w(ata),
                w(vault()),
                r(Address::new_from_array(spl_token_id())),
            ],
        ),
        &[&alice],
    );
    assert_err(result, Error::InvalidAccount);
}

fn spl_token_id() -> [u8; 32] {
    spl_token_interface::ID.to_bytes()
}
