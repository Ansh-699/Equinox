//! Rollup-mode creation against the REAL delegation program (`DELeGG...`).
//!
//! Every other runtime test runs in local mode, so none of them exercised the
//! delegation CPIs. The first devnet `InitSingletons` failed with
//! `UnbalancedInstruction` because `delegate` refunded its buffer to the payer
//! before the next CPI of the same instruction: the runtime saw the payer's
//! credit but not the buffer's debit. These tests catch that class of bug.
//!
//! They need the delegation program binary, which is too large to commit:
//!
//! ```sh
//! solana program dump DELeGGvXpWV2fqJUhqcF5ZSYMS4JTLjteaAMARRSaeSh target/deploy/dlp.so --url devnet
//! ```
//!
//! (or point `DLP_SO` at it). Without it each test prints a notice and passes.
mod common;
use common::*;
use litesvm::LiteSVM;
use solana_instruction::account_meta::AccountMeta;
use solana_program_pack::Pack;
use spl_token_interface::{instruction as token_ix, state::Mint, ID as TOKENKEG};
use std::path::PathBuf;

const VALIDATOR: [u8; 32] = [7; 32];

fn dlp_binary() -> Option<PathBuf> {
    let path = std::env::var("DLP_SO")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/deploy/dlp.so")
        });
    path.exists().then_some(path)
}

/// The five accounts a creating instruction appends to delegate `account`.
fn tail(account: &Address) -> Vec<AccountMeta> {
    let buffer = pda(&[b"buffer", account.as_ref()]);
    let record =
        Address::find_program_address(&[b"delegation", account.as_ref()], &DELEGATION_PROGRAM_ID).0;
    let metadata = Address::find_program_address(
        &[b"delegation-metadata", account.as_ref()],
        &DELEGATION_PROGRAM_ID,
    )
    .0;
    vec![
        w(buffer),
        w(record),
        w(metadata),
        r(DELEGATION_PROGRAM_ID),
        r(ID),
    ]
}

/// An exchange initialised for a rollup validator, with the real delegation
/// program loaded, and nothing else.
fn rollup_env() -> Option<Env> {
    let Some(dlp) = dlp_binary() else {
        eprintln!("skipped: no delegation program binary (see the header of runtime_rollup.rs)");
        return None;
    };
    let mut svm = LiteSVM::new();
    svm.add_program_from_file(ID, program_path())
        .expect("build equinox_v2.so first");
    svm.add_program_from_file(DELEGATION_PROGRAM_ID, dlp)
        .expect("load the delegation program");
    let admin = Keypair::new_from_array([1; 32]);
    svm.airdrop(&admin.pubkey(), 1_000_000_000_000).unwrap();
    let mint = Address::new_from_array([2; 32]);
    let mut env = Env {
        svm,
        admin,
        mint,
        now: START,
        owners: vec![],
        markets: vec![],
        sent: vec![],
    };
    env.set_time(START);
    env.install(mint, vec![0; Mint::LEN], TOKENKEG);
    let admin_key = env.admin.pubkey();
    env.send_admin(token_ix::initialize_mint2(&TOKENKEG, &mint, &admin_key, None, 6).unwrap())
        .unwrap();
    env.init_exchange(VALIDATOR).expect("InitExchange");
    Some(env)
}

fn init_singletons(env: &mut Env) -> Result<litesvm::types::TransactionMetadata, String> {
    let a = env.admin.pubkey();
    let mut accounts = vec![ws(a), r(exchange()), w(checkpoint()), w(board()), r(SYSTEM)];
    accounts.extend(tail(&checkpoint()));
    accounts.extend(tail(&board()));
    env.send_admin(ix(vec![INIT_SINGLETONS], accounts))
}

fn delegated_to_the_rollup(env: &Env, account: &Address) -> bool {
    env.svm
        .get_account(account)
        .is_some_and(|a| a.owner == DELEGATION_PROGRAM_ID)
}

fn buffer_is_empty(env: &Env, account: &Address) -> bool {
    let buffer = pda(&[b"buffer", account.as_ref()]);
    env.svm.get_account(&buffer).is_none_or(|b| b.lamports == 0)
}

#[test]
fn init_singletons_delegates_both_accounts_and_refunds_both_buffers() {
    let Some(mut env) = rollup_env() else { return };
    let before = env.svm.get_balance(&env.admin.pubkey()).unwrap();
    init_singletons(&mut env).expect("InitSingletons in rollup mode");
    for account in [checkpoint(), board()] {
        assert!(
            delegated_to_the_rollup(&env, &account),
            "{account} is delegated"
        );
        assert!(
            buffer_is_empty(&env, &account),
            "{account}'s buffer lamports went back to the payer"
        );
    }
    // The payer paid rent for the two accounts and the delegation records,
    // and nothing more: the buffers (a full copy of each account) came back.
    let spent = before - env.svm.get_balance(&env.admin.pubkey()).unwrap();
    assert!(spent < 100_000_000, "spent {spent} lamports");
}

#[test]
fn open_account_delegates_user_and_ticket() {
    let Some(mut env) = rollup_env() else { return };
    init_singletons(&mut env).unwrap();
    let a = env.admin.pubkey();
    env.set_roles(&[0; 32], &[0; 32], &a.to_bytes(), &[0; 32], &a.to_bytes())
        .unwrap();
    let trader = Keypair::new_from_array([9; 32]);
    env.svm.airdrop(&trader.pubkey(), 10_000_000_000).unwrap();
    let key = trader.pubkey();
    let mut accounts = vec![
        ws(key),
        r(exchange()),
        w(receipt(&key)),
        w(user(&key)),
        w(ticket(&key)),
        r(SYSTEM),
    ];
    accounts.extend(tail(&user(&key)));
    accounts.extend(tail(&ticket(&key)));
    env.send(ix(vec![OPEN_ACCOUNT], accounts), &[&trader])
        .expect("OpenAccount in rollup mode");
    for account in [user(&key), ticket(&key)] {
        assert!(delegated_to_the_rollup(&env, &account));
        assert!(buffer_is_empty(&env, &account));
    }
    assert!(
        !delegated_to_the_rollup(&env, &receipt(&key)),
        "the receipt stays on L1"
    );
}

#[test]
fn list_market_delegates_the_market() {
    let Some(mut env) = rollup_env() else { return };
    init_singletons(&mut env).unwrap();
    let address = market(0);
    let mut data = vec![LIST_MARKET];
    data.extend_from_slice(&100u64.to_le_bytes());
    data.extend_from_slice(&1u64.to_le_bytes());
    for v in [1_000u16, 500, 10] {
        data.extend_from_slice(&v.to_le_bytes());
    }
    data.extend_from_slice(&0u64.to_le_bytes());
    let a = env.admin.pubkey();
    let mut accounts = vec![ws(a), w(exchange()), w(address), r(SYSTEM)];
    accounts.extend(tail(&address));
    env.send_admin(ix(data, accounts))
        .expect("ListMarket in rollup mode");
    assert!(delegated_to_the_rollup(&env, &address));
    assert!(buffer_is_empty(&env, &address));
}

#[test]
fn open_fund_delegates_the_fund_accounts() {
    let Some(mut env) = rollup_env() else { return };
    init_singletons(&mut env).unwrap();
    let owner = fund_owner(0, &ID);
    let a = env.admin.pubkey();
    let mut accounts = vec![
        ws(a),
        r(exchange()),
        w(receipt(&owner)),
        w(user(&owner)),
        w(ticket(&owner)),
        r(SYSTEM),
    ];
    accounts.extend(tail(&user(&owner)));
    accounts.extend(tail(&ticket(&owner)));
    env.send_admin(ix(vec![OPEN_FUND, 0], accounts))
        .expect("OpenFund in rollup mode");
    for account in [user(&owner), ticket(&owner)] {
        assert!(delegated_to_the_rollup(&env, &account));
        assert!(buffer_is_empty(&env, &account));
    }
}
