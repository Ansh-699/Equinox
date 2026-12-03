#![cfg(feature = "runtime-tests")]
//! Close paths: accounts, books and markets give their rent back once they
//! hold nothing.

mod common;
use common::*;

const PX: i64 = 1_000_000;
const DEPOSIT: u64 = 1_000_000_000;

fn rent(env: &Env, address: &Address) -> u64 {
    env.svm.get_account(address).map_or(0, |a| a.lamports)
}

#[test]
fn an_emptied_account_closes_and_returns_its_rent() {
    let mut env = Env::new();
    let alice = env.trader(DEPOSIT);
    let a = alice.pubkey();
    env.deposit(&alice, DEPOSIT).unwrap();
    env.request_withdrawal(&alice, DEPOSIT).unwrap();
    // Not yet paid: nothing closes.
    assert_err(env.close_account(&alice), Error::AccountNotEmpty);
    env.checkpoint();
    env.pay_withdrawal(&a).unwrap();
    env.release_account(&alice).unwrap();
    let rents = rent(&env, &user(&a)) + rent(&env, &receipt(&a)) + rent(&env, &ticket(&a));
    let before = rent(&env, &a);
    env.close_account(&alice).unwrap();
    for account in [user(&a), receipt(&a), ticket(&a)] {
        assert!(!env.exists(&account));
    }
    assert_eq!(rent(&env, &a), before + rents - 5_000);
    assert_eq!(env.token_balance(&env.ata(&a)), DEPOSIT);
}

#[test]
fn a_deposit_the_rollup_never_credited_is_paid_back_on_close() {
    let mut env = Env::new();
    let alice = env.trader(DEPOSIT);
    let a = alice.pubkey();
    env.deposit(&alice, 300).unwrap();
    env.close_account(&alice).unwrap();
    assert_eq!(env.token_balance(&env.ata(&a)), DEPOSIT);
    assert_eq!(env.token_balance(&vault()), 0);
}

#[test]
fn an_account_with_collateral_or_a_position_does_not_close() {
    let mut env = Env::new();
    let m = env.list_market();
    env.post_price(&m, PX);
    let alice = env.trader(DEPOSIT);
    env.deposit(&alice, DEPOSIT).unwrap();
    // A withdrawal request credits the deposit in the rollup: collateral
    // but no position.
    env.request_withdrawal(&alice, 1).unwrap();
    assert_err(env.release_account(&alice), Error::AccountNotEmpty);
    env.place(&alice, &m, BID, LIMIT, PX / 2, 1).unwrap();
    assert_err(env.release_account(&alice), Error::AccountNotEmpty);
    assert_err(env.close_account(&alice), Error::AccountNotEmpty);
    // Only the owner can release.
    let bob = env.trader(0);
    let b = bob.pubkey();
    let accounts = vec![
        rs(b),
        r(exchange()),
        w(user(&alice.pubkey())),
        r(receipt(&alice.pubkey())),
        w(ticket(&alice.pubkey())),
        w(checkpoint()),
    ];
    assert!(env
        .send(ix(vec![RELEASE_ACCOUNT], accounts), &[&bob])
        .is_err());
}

/// Alice and Bob trade one lot and trade it back: flat, but dirty until
/// a checkpoint. Alice also rests a bid that closing voids.
fn flat_market() -> (Env, Address, Address, Keypair) {
    let mut env = Env::new();
    let m = env.list_market();
    let other = env.list_market();
    env.post_price(&m, PX);
    env.post_price(&other, PX);
    let alice = env.trader(DEPOSIT);
    let bob = env.trader(DEPOSIT);
    env.deposit(&alice, DEPOSIT).unwrap();
    env.deposit(&bob, DEPOSIT).unwrap();
    env.place(&alice, &m, ASK, LIMIT, PX, 1).unwrap();
    env.place(&bob, &m, BID, IOC, PX, 1).unwrap();
    env.place(&alice, &m, BID, LIMIT, PX, 1).unwrap();
    env.place(&bob, &m, ASK, IOC, PX, 1).unwrap();
    env.consume_all();
    env.place(&alice, &m, BID, LIMIT, PX / 2, 3).unwrap();
    (env, m, other, alice)
}

#[test]
fn a_market_closes_only_when_halted_flat_and_checkpointed() {
    let (mut env, m, _other, _alice) = flat_market();
    env.set_mode(&m, MODE_HALTED).unwrap();
    // Flat, but the trades are not checkpointed yet.
    assert_err(env.close_books(&m), Error::MarketNotClosable);
    env.set_mode(&m, MODE_REDUCE_ONLY).unwrap();
    env.checkpoint();
    // Checkpointed, but still trading.
    assert_err(env.close_books(&m), Error::MarketNotClosable);
    env.set_mode(&m, MODE_HALTED).unwrap();
    assert_err(env.close_market(&m), Error::MarketNotClosable);
    env.checkpoint();
    env.close_books(&m).unwrap();
}

#[test]
fn open_interest_blocks_closing() {
    let mut env = Env::new();
    let m = env.list_market();
    env.post_price(&m, PX);
    let alice = env.trader(DEPOSIT);
    let bob = env.trader(DEPOSIT);
    env.deposit(&alice, DEPOSIT).unwrap();
    env.deposit(&bob, DEPOSIT).unwrap();
    env.place(&alice, &m, ASK, LIMIT, PX, 1).unwrap();
    env.place(&bob, &m, BID, IOC, PX, 1).unwrap();
    env.consume_all();
    env.checkpoint();
    env.set_mode(&m, MODE_HALTED).unwrap();
    assert_err(env.close_books(&m), Error::MarketNotClosable);
}

#[test]
fn closing_a_market_refunds_its_books_and_checkpoints_skip_it() {
    let (mut env, m, other, alice) = flat_market();
    let a = alice.pubkey();
    env.set_mode(&m, MODE_HALTED).unwrap();
    env.checkpoint();
    let mut rents = rent(&env, &ring(&m));
    for side in [BID, ASK] {
        for p in 0..BOOK_PAGES_PER_SIDE as u8 {
            rents += rent(&env, &page(&m, side, p));
        }
    }
    let admin = env.admin.pubkey();
    let before = rent(&env, &admin);
    env.close_books(&m).unwrap();
    assert_eq!(rent(&env, &admin), before + rents - 5_000);
    assert!(!env.exists(&ring(&m)) && !env.exists(&page(&m, BID, 0)));
    let state = env.get::<Market>(&m);
    assert_eq!(state.mode, MODE_CLOSING);
    // The epoch moved, so Alice's resting bid no longer holds margin.
    assert_eq!(
        env.get::<PriceBoard>(&board()).slots[0].book_epoch,
        state.book_epoch
    );
    // A closing market cannot be reopened or given new books.
    assert_err(env.set_mode(&m, MODE_ACTIVE), Error::MarketHalted);
    assert_err(
        env.create_book_account(&m, 0, BID, 0, page(&m, BID, 0)),
        Error::MarketHalted,
    );

    let before = rent(&env, &admin);
    let market_rent = rent(&env, &m);
    env.close_market(&m).unwrap();
    assert_eq!(rent(&env, &admin), before + market_rent - 5_000);
    assert_eq!(env.get::<Exchange>(&exchange()).closed_markets, 1);

    // Checkpoints go on over the remaining market, and the next one that
    // touches Alice drops her slot of the closed market.
    assert!(env.get::<UserAccount>(&user(&a)).slot(0).is_some());
    env.post_price(&other, PX);
    let bob = env.trader(DEPOSIT);
    env.deposit(&bob, DEPOSIT).unwrap();
    env.place(&bob, &other, ASK, LIMIT, PX, 1).unwrap();
    env.place(&alice, &other, BID, IOC, PX, 1).unwrap();
    env.checkpoint();
    let account = env.get::<UserAccount>(&user(&a));
    assert!(account.slot(0).is_none() && account.slot(1).is_some());
}

#[test]
fn an_account_left_with_a_closed_markets_slot_still_closes() {
    let (mut env, m, _other, alice) = flat_market();
    let a = alice.pubkey();
    env.set_mode(&m, MODE_HALTED).unwrap();
    env.checkpoint();
    env.close_books(&m).unwrap();
    env.close_market(&m).unwrap();
    // Her voided bid holds no margin, so she can take everything out.
    let all = env.collateral(&a) as u64;
    env.request_withdrawal(&alice, all).unwrap();
    // The last checkpoint still counted the bid's margin; this one drops
    // her slot of the closed market and with it that reservation.
    env.begin_checkpoint().unwrap();
    env.checkpoint_user(&a).unwrap();
    env.finish_checkpoint().unwrap();
    env.pay_withdrawal(&a).unwrap();
    env.release_account(&alice).unwrap();
    env.close_account(&alice).unwrap();
    assert_eq!(env.token_balance(&env.ata(&a)), DEPOSIT - 1_000);
}

#[test]
fn only_the_admin_closes_books_and_markets() {
    let (mut env, m, _other, alice) = flat_market();
    env.set_mode(&m, MODE_HALTED).unwrap();
    env.checkpoint();
    let a = alice.pubkey();
    let mut accounts = vec![
        ws(a),
        r(exchange()),
        w(m),
        w(board()),
        w(checkpoint()),
        w(equinox_v2::magicblock::EPHEMERAL_VAULT_ID),
    ];
    accounts.extend(Env::page_metas(&m));
    accounts.push(w(ring(&m)));
    assert_err(
        env.send(ix(vec![CLOSE_BOOKS], accounts), &[&alice]),
        Error::Unauthorized,
    );
    env.close_books(&m).unwrap();
    assert_err(
        env.send(
            ix(vec![CLOSE_MARKET], vec![ws(a), w(exchange()), w(m)]),
            &[&alice],
        ),
        Error::Unauthorized,
    );
}

#[test]
fn the_undelegate_callback_needs_the_delegation_programs_buffer_signature() {
    let mut env = Env::new();
    let alice = env.trader(0);
    let a = alice.pubkey();
    // An address with no account yet, as after the rollup handed it back.
    let owner = Keypair::new().pubkey();
    let target = user(&owner);
    let mut data = equinox_v2::magicblock::EXTERNAL_UNDELEGATE_DISCRIMINATOR.to_vec();
    data.extend_from_slice(&2u32.to_le_bytes());
    data.extend_from_slice(&(USER_SEED.len() as u32).to_le_bytes());
    data.extend_from_slice(USER_SEED);
    data.extend_from_slice(&32u32.to_le_bytes());
    data.extend_from_slice(owner.as_ref());
    // A forged buffer the caller can sign for is not the delegation PDA.
    let forged = Keypair::new();
    let accounts = vec![w(target), rs(forged.pubkey()), ws(a), r(SYSTEM)];
    assert_err(
        env.send(ix(data.clone(), accounts), &[&alice, &forged]),
        Error::MagicBlockInvalidAccount,
    );
    // The real buffer address without its signature fails too.
    let (buffer, _) = Address::find_program_address(
        &[b"undelegate-buffer", target.as_ref()],
        &DELEGATION_PROGRAM_ID,
    );
    let accounts = vec![w(target), r(buffer), ws(a), r(SYSTEM)];
    assert_err(
        env.send(ix(data, accounts), &[&alice]),
        Error::MagicBlockInvalidAccount,
    );
}

#[test]
fn uncredited_deposits_go_only_to_the_owners_token_account() {
    let mut env = Env::new();
    let alice = env.trader(DEPOSIT);
    let bob = env.trader(0);
    let (a, b) = (alice.pubkey(), bob.pubkey());
    env.deposit(&alice, 300).unwrap();
    let accounts = vec![
        ws(a),
        r(exchange()),
        w(receipt(&a)),
        w(user(&a)),
        w(ticket(&a)),
        w(vault()),
        r(vault_authority()),
        w(env.ata(&b)),
        r(spl_token_interface::ID),
    ];
    assert_err(
        env.send(ix(vec![CLOSE_ACCOUNT], accounts), &[&alice]),
        Error::InvalidAccount,
    );
}
