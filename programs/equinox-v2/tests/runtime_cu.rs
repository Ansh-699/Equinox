#![cfg(feature = "runtime-tests")]
//! Compute units per instruction in local mode. Run with `--nocapture` to
//! print the table the README quotes.

mod common;
use common::*;
use litesvm::types::TransactionMetadata;

const PX: i64 = 1_000_000;
const RICH: u64 = 1_000_000_000;

#[test]
fn compute_units_per_instruction() {
    let mut rows: Vec<(&str, u64)> = vec![];
    let mut row = |name, result: Result<TransactionMetadata, String>| {
        rows.push((
            name,
            result
                .unwrap_or_else(|e| panic!("{name}: {e}"))
                .compute_units_consumed,
        ))
    };
    let mut env = Env::new();
    let m = env.list_market();
    env.post_price(&m, PX);
    env.open_fund(FUND_INSURANCE);
    env.open_fund(FUND_LP_VAULT);
    let bob = env.trader(RICH);
    let carol = env.trader(RICH);
    let dan = env.trader(RICH);
    let liquidator = env.trader(0);
    let alice = env.trader(1_100_000);
    row("Deposit", env.deposit(&bob, RICH));
    env.deposit(&carol, RICH).unwrap();
    env.deposit(&dan, RICH).unwrap();
    env.deposit(&alice, 1_100_000).unwrap();
    row("LpDeposit", env.lp_deposit(&dan, 100_000_000));
    row("LpRequestRedeem", env.lp_request_redeem(&dan, 1));
    row("PlaceOrder, rests", env.place(&bob, &m, ASK, LIMIT, PX, 10));
    row(
        "PlaceOrder, 1 fill",
        env.place(&alice, &m, BID, IOC, PX, 10),
    );
    row("ConsumeEvents, 1 event", env.consume(&m, 8));
    env.place(&carol, &m, BID, LIMIT, PX / 2, 1).unwrap();
    row(
        "CancelOrder",
        env.cancel(
            &carol,
            &m,
            BID,
            env.get::<Market>(&m).order_sequence - 1,
            PX / 2,
        ),
    );
    env.set_time(env.now + 60);
    env.post_price(&m, PX);
    row("UpdateFunding", env.update_funding(&m));
    env.walk_price(&m, 930_000);
    env.place(&carol, &m, BID, LIMIT, 920_000, 2).unwrap();
    row(
        "Liquidate (book, then vault)",
        env.liquidate(&liquidator, &alice.pubkey(), &m, true),
    );
    env.consume_all();
    row("BeginCheckpoint, 1 market", env.begin_checkpoint());
    row("CheckpointUser, 1 slot", env.checkpoint_user(&bob.pubkey()));
    for owner in env
        .owners
        .clone()
        .into_iter()
        .filter(|o| *o != bob.pubkey())
    {
        if env.get::<UserAccount>(&user(&owner)).needs_checkpoint() {
            env.checkpoint_user(&owner).unwrap();
        }
    }
    row("FinishCheckpoint, 1 market", env.finish_checkpoint());
    row("RequestWithdrawal", env.request_withdrawal(&carol, 1_000));
    env.checkpoint();
    row("PayWithdrawal", env.pay_withdrawal(&carol.pubkey()));
    let key = Keypair::new();
    env.svm.airdrop(&key.pubkey(), 1_000_000_000).unwrap();
    let k = key.pubkey();
    let expires = env.now + 3_600;
    row(
        "OpenSession",
        env.open_session(&bob, &k, expires, SESSION_PLACE),
    );
    let b = bob.pubkey();
    row(
        "PlaceOrder via session, rests",
        env.place_for(&key, &b, session(&b, &k), &m, ASK, LIMIT, 2 * PX, 1),
    );
    row("CloseSession", env.close_session(&bob, &k));
    // A deposit after the release never reaches the rollup.
    let eve = env.trader(500);
    row("ReleaseAccount (local mode)", env.release_account(&eve));
    env.deposit(&eve, 500).unwrap();
    row("CloseAccount, pays back a deposit", env.close_account(&eve));
    let spare = env.list_market();
    env.set_mode(&spare, MODE_HALTED).unwrap();
    row("CloseBooks (8 pages + ring)", env.close_books(&spare));
    row("CloseMarket", env.close_market(&spare));
    for line in std::iter::once("| Instruction | CU |\n| --- | --- |".to_string())
        .chain(rows.iter().map(|(name, cu)| format!("| {name} | {cu} |")))
    {
        println!("{line}");
    }
}
