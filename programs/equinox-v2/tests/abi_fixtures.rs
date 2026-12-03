#![cfg(feature = "runtime-tests")]
//! Fixtures for `clients/equinox-v2`: account layouts, PDAs, live account
//! bytes and one instruction per opcode, each taken from a scenario that
//! runs every instruction against the program. The TypeScript builders and
//! decoders must reproduce them byte for byte.
//!
//! ```sh
//! GENERATE_FIXTURES=1 cargo test -p equinox-v2 --features runtime-tests --test abi_fixtures
//! ```
//! rewrites `clients/equinox-v2/fixtures/v2.json`; without the variable the
//! test fails if the committed file is stale.

mod common;
use common::*;
use core::mem::offset_of;
use equinox_v2::magicblock::{
    fee_vault_address, EPHEMERAL_VAULT_ID, MAGIC_CONTEXT_ID, MAGIC_PROGRAM_ID,
};
use solana_instruction::Instruction;

const PX: i64 = 1_000_000;
const RICH: u64 = 1_000_000_000;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn key(seed: u8) -> Keypair {
    Keypair::new_from_array([seed; 32])
}

fn instruction_json(name: &str, args: &str, ix: &Instruction) -> String {
    let accounts: Vec<String> = ix
        .accounts
        .iter()
        .map(|m| format!("[\"{}\", {}, {}]", m.pubkey, m.is_signer, m.is_writable))
        .collect();
    format!(
        "    {{\"name\": \"{name}\", \"args\": {args}, \"data\": \"{}\", \"accounts\": [{}]}}",
        hex(&ix.data),
        accounts.join(", ")
    )
}

struct Recorder {
    entries: Vec<String>,
}

impl Recorder {
    /// Records the last instruction `env` sent, which must have succeeded.
    fn last(&mut self, env: &Env, name: &str, args: String) {
        self.entries
            .push(instruction_json(name, &args, env.sent.last().unwrap()));
    }
}

macro_rules! layout {
    ($t:ty, $($f:ident),+) => {{
        let fields: Vec<String> = vec![$(format!("\"{}\": {}", stringify!($f), offset_of!($t, $f))),+];
        format!("    \"{}\": {{\"size\": {}, \"fields\": {{{}}}}}", stringify!($t), size_of::<$t>(), fields.join(", "))
    }};
}

fn layouts() -> String {
    [
        layout!(
            Exchange,
            bump,
            vault_authority_bump,
            vault_bump,
            pause,
            taker_fee_bps,
            maker_fee_bps,
            market_count,
            admin,
            guardian,
            reporters,
            keeper,
            collateral_mint,
            vault,
            validator,
            closed_markets
        ),
        layout!(Receipt, owner, deposited_total, paid_total),
        layout!(
            Position,
            market,
            flags,
            book_epoch,
            open_orders,
            base,
            entry,
            reserved_margin,
            funding_index,
            ckpt_seen,
            open_lots
        ),
        layout!(
            UserAccount,
            owner,
            collateral,
            credited_deposits,
            withdraw_debited_total,
            ckpt_id,
            ckpt_limit,
            ckpt_deposits,
            lp_shares,
            lp_redeem_shares,
            lp_redeem_at,
            flags,
            positions
        ),
        layout!(WithdrawTicket, owner, requested_total),
        layout!(
            Checkpoint,
            in_progress,
            complete_id,
            pending_id,
            finished_at,
            users_written,
            dirty_users,
            dirty_remaining
        ),
        layout!(
            PriceSlot,
            price,
            confidence,
            publish_time,
            sequence,
            initial_margin_bps,
            maintenance_margin_bps,
            max_leverage,
            mode,
            book_epoch,
            funding_index
        ),
        layout!(PriceBoard, slots),
        layout!(
            Market,
            mode,
            checkpoint_lock,
            book_kind,
            index,
            book_epoch,
            needs_count,
            ckpt_remaining,
            initial_margin_bps,
            maintenance_margin_bps,
            max_leverage,
            tick_size,
            lot_size,
            max_open_interest,
            open_interest_long,
            open_interest_short,
            order_sequence,
            events_pushed,
            events_consumed,
            fees_accrued,
            last_trade_price,
            funding_index,
            funding_updated_at,
            funding_premium_bps
        ),
        layout!(LpConfig, strategy, band_bps, redeem_delay, max_position),
        layout!(TradingSession, actions, owner, key, expires_at),
        layout!(FillRingHeader, epoch, market, head, tail),
        layout!(
            FillEvent,
            maker,
            price,
            quantity,
            reserve_release,
            client_order_id,
            sequence,
            book_epoch,
            maker_side,
            order_done
        ),
    ]
    .join(",\n")
}

fn pdas(owner: &Address, session_key: &Address) -> String {
    let m = market(3);
    let validator = Address::new_from_array([9; 32]);
    let pairs = [
        ("exchange", exchange()),
        ("vault", vault()),
        ("vaultAuthority", vault_authority()),
        ("checkpoint", checkpoint()),
        ("priceBoard", board()),
        ("lpConfig", lp_config()),
        ("insuranceOwner", insurance_owner()),
        ("lpOwner", lp_owner()),
        ("receipt", receipt(owner)),
        ("user", user(owner)),
        ("ticket", ticket(owner)),
        ("session", session(owner, session_key)),
        ("market3", m),
        ("market3AskPage2", page(&m, ASK, 2)),
        ("market3Ring", ring(&m)),
        ("feeVault", fee_vault_address(&validator.to_bytes())),
        ("magicContext", MAGIC_CONTEXT_ID),
        ("magicProgram", MAGIC_PROGRAM_ID),
        ("magicVault", EPHEMERAL_VAULT_ID),
        (
            "delegationBuffer",
            Address::find_program_address(&[b"buffer", user(owner).as_ref()], &ID).0,
        ),
        (
            "delegationRecord",
            Address::find_program_address(
                &[b"delegation", user(owner).as_ref()],
                &DELEGATION_PROGRAM_ID,
            )
            .0,
        ),
        (
            "delegationMetadata",
            Address::find_program_address(
                &[b"delegation-metadata", user(owner).as_ref()],
                &DELEGATION_PROGRAM_ID,
            )
            .0,
        ),
    ];
    let body: Vec<String> = pairs
        .iter()
        .map(|(k, v)| format!("    \"{k}\": \"{v}\""))
        .collect();
    format!(
        "  \"pdaInputs\": {{\"owner\": \"{owner}\", \"sessionKey\": \"{session_key}\", \"market\": 3, \"validator\": \"{validator}\"}},\n  \"pdas\": {{\n{}\n  }}",
        body.join(",\n")
    )
}

fn build() -> String {
    let mut rec = Recorder { entries: vec![] };
    let mut env = Env::new();
    let a = env.admin.pubkey();
    let zero = Address::new_from_array([0; 32]);
    let mint = env.mint;
    for (i, name) in [(0, "initExchange"), (1, "initSingletons"), (2, "setRoles")] {
        let args = match name {
            "initExchange" => format!("{{\"admin\": \"{a}\", \"mint\": \"{mint}\", \"takerFeeBps\": {TAKER_FEE_BPS}, \"makerFeeBps\": {MAKER_FEE_BPS}, \"validator\": \"{zero}\"}}"),
            "initSingletons" => format!("{{\"admin\": \"{a}\"}}"),
            _ => format!("{{\"admin\": \"{a}\", \"newAdmin\": \"{zero}\", \"guardian\": \"{zero}\", \"reporters\": [\"{a}\", \"{zero}\"], \"keeper\": \"{a}\", \"takerFeeBps\": {TAKER_FEE_BPS}, \"makerFeeBps\": {MAKER_FEE_BPS}}}"),
        };
        rec.entries
            .push(instruction_json(name, &args, &env.sent[i]));
    }
    env.send_admin(ix(vec![SET_PAUSE, 0], vec![rs(a), w(exchange())]))
        .unwrap();
    rec.last(
        &env,
        "setPause",
        format!("{{\"signer\": \"{a}\", \"flags\": 0}}"),
    );

    let m = env.list_market();
    // ListMarket, then 8 pages and the ring.
    let list_at = env.sent.len() - 10;
    rec.entries.push(instruction_json(
        "listMarket",
        &format!("{{\"admin\": \"{a}\", \"index\": 0, \"tick\": \"100\", \"lot\": \"1\", \"imrBps\": 1000, \"mmrBps\": 500, \"maxLeverage\": 10, \"maxOpenInterest\": \"0\"}}"),
        &env.sent[list_at],
    ));
    rec.entries.push(instruction_json(
        "createBook",
        &format!("{{\"payer\": \"{a}\", \"index\": 0, \"kind\": 0, \"side\": 0, \"page\": 0}}"),
        &env.sent[list_at + 1],
    ));
    rec.entries.push(instruction_json(
        "createBook",
        &format!("{{\"payer\": \"{a}\", \"index\": 0, \"kind\": 1, \"side\": 0, \"page\": 0}}"),
        &env.sent[list_at + 9],
    ));
    let now = env.now + 1;
    env.set_time(now);
    env.post_price_at(&m, PX, 0, now).unwrap();
    rec.last(&env, "postPrice", format!("{{\"reporter\": \"{a}\", \"index\": 0, \"price\": \"{PX}\", \"confidence\": \"0\", \"publishTime\": \"{now}\"}}"));
    env.set_mode(&m, MODE_ACTIVE).unwrap();
    rec.last(&env, "setMarket", format!("{{\"admin\": \"{a}\", \"index\": 0, \"mode\": 0, \"imrBps\": 1000, \"mmrBps\": 500, \"maxLeverage\": 10, \"maxOpenInterest\": \"0\"}}"));

    env.open_fund(FUND_INSURANCE);
    rec.last(
        &env,
        "openFund",
        format!("{{\"admin\": \"{a}\", \"kind\": 0}}"),
    );
    env.open_fund(FUND_LP_VAULT);

    let bob = env.trader_with(key(12), RICH);
    rec.last(
        &env,
        "openAccount",
        format!("{{\"owner\": \"{}\"}}", bob.pubkey()),
    );
    env.deposit(&bob, RICH).unwrap();
    rec.last(
        &env,
        "deposit",
        format!(
            "{{\"owner\": \"{}\", \"mint\": \"{mint}\", \"amount\": \"{RICH}\"}}",
            bob.pubkey()
        ),
    );
    let carol = env.trader_with(key(13), RICH);
    let dan = env.trader_with(key(14), RICH);
    let liquidator = env.trader_with(key(15), 0);
    let alice = env.trader_with(key(11), 1_100_000);
    env.deposit(&carol, RICH).unwrap();
    env.deposit(&dan, RICH).unwrap();
    env.deposit(&alice, 1_100_000).unwrap();
    let (al, b, c, d) = (alice.pubkey(), bob.pubkey(), carol.pubkey(), dan.pubkey());

    env.lp_deposit(&dan, 100_000_000).unwrap();
    rec.last(
        &env,
        "lpDeposit",
        format!("{{\"owner\": \"{d}\", \"amount\": \"100000000\"}}"),
    );
    let strategy = key(18).pubkey();
    env.set_lp_config(&strategy, 100, 0, 0, 100).unwrap();
    rec.last(&env, "setLpConfig", format!("{{\"admin\": \"{a}\", \"strategy\": \"{strategy}\", \"bandBps\": 100, \"redeemDelay\": \"0\", \"market\": 0, \"maxPosition\": \"100\"}}"));
    env.lp_request_redeem(&dan, 1).unwrap();
    rec.last(
        &env,
        "lpRequestRedeem",
        format!("{{\"owner\": \"{d}\", \"shares\": \"1\"}}"),
    );
    env.lp_redeem(&dan).unwrap();
    rec.last(&env, "lpRedeem", format!("{{\"owner\": \"{d}\"}}"));

    env.place(&bob, &m, ASK, LIMIT, PX, 10).unwrap();
    rec.last(&env, "placeOrder", format!("{{\"signer\": \"{b}\", \"index\": 0, \"side\": 1, \"kind\": 0, \"stp\": 0, \"price\": \"{PX}\", \"quantity\": \"10\", \"clientOrderId\": \"7\"}}"));
    env.place(&alice, &m, BID, IOC, PX, 10).unwrap();
    env.place(&alice, &m, BID, LIMIT, 900_000, 1).unwrap();
    let makers: Vec<String> = env.owners.iter().map(|o| format!("\"{o}\"")).collect();
    env.consume(&m, 8).unwrap();
    rec.last(
        &env,
        "consumeEvents",
        format!(
            "{{\"index\": 0, \"max\": 8, \"makers\": [{}]}}",
            makers.join(", ")
        ),
    );
    env.update_funding(&m).unwrap();
    rec.last(&env, "updateFunding", "{\"index\": 0}".to_string());
    env.place(&carol, &m, BID, LIMIT, PX / 2, 1).unwrap();
    let sequence = env.get::<Market>(&m).order_sequence - 1;
    env.cancel(&carol, &m, BID, sequence, PX / 2).unwrap();
    rec.last(&env, "cancelOrder", format!("{{\"signer\": \"{c}\", \"index\": 0, \"side\": 0, \"sequence\": \"{sequence}\", \"price\": \"{}\"}}", PX / 2));

    let skey = key(16);
    let sk = skey.pubkey();
    env.svm.airdrop(&sk, 1_000_000_000).unwrap();
    let expires = env.now + 3_600;
    env.open_session(&carol, &sk, expires, SESSION_PLACE | SESSION_CANCEL)
        .unwrap();
    rec.last(&env, "openSession", format!("{{\"owner\": \"{c}\", \"key\": \"{sk}\", \"expiresAt\": \"{expires}\", \"actions\": 3}}"));
    let session_bytes = env.data(&session(&c, &sk));
    env.place_for(&skey, &c, session(&c, &sk), &m, BID, LIMIT, PX / 2, 2)
        .unwrap();
    rec.last(&env, "placeOrder", format!("{{\"signer\": \"{sk}\", \"owner\": \"{c}\", \"authority\": \"{}\", \"index\": 0, \"side\": 0, \"kind\": 0, \"stp\": 0, \"price\": \"{}\", \"quantity\": \"2\", \"clientOrderId\": \"7\"}}", session(&c, &sk), PX / 2));
    let sequence = env.get::<Market>(&m).order_sequence - 1;
    env.cancel_for(&skey, &c, session(&c, &sk), &m, BID, sequence, PX / 2)
        .unwrap();
    rec.last(&env, "cancelOrder", format!("{{\"signer\": \"{sk}\", \"owner\": \"{c}\", \"authority\": \"{}\", \"index\": 0, \"side\": 0, \"sequence\": \"{sequence}\", \"price\": \"{}\"}}", session(&c, &sk), PX / 2));
    env.close_session(&carol, &sk).unwrap();
    rec.last(
        &env,
        "closeSession",
        format!("{{\"owner\": \"{c}\", \"key\": \"{sk}\"}}"),
    );

    env.walk_price(&m, 930_000);
    env.place(&carol, &m, BID, LIMIT, 920_000, 2).unwrap();
    env.liquidate(&liquidator, &al, &m, true).unwrap();
    rec.last(
        &env,
        "liquidate",
        format!(
            "{{\"liquidator\": \"{}\", \"target\": \"{al}\", \"index\": 0, \"withLp\": true}}",
            liquidator.pubkey()
        ),
    );

    env.consume_all();
    let ring_bytes = env.data(&ring(&m));
    env.begin_checkpoint().unwrap();
    rec.last(
        &env,
        "beginCheckpoint",
        format!("{{\"keeper\": \"{a}\", \"indexes\": [0]}}"),
    );
    let ckpt_bytes = env.data(&checkpoint());
    let slots: Vec<String> = env
        .get::<UserAccount>(&user(&b))
        .positions
        .iter()
        .filter(|p| p.market != NO_MARKET)
        .map(|p| p.market.to_string())
        .collect();
    env.checkpoint_user(&b).unwrap();
    rec.last(
        &env,
        "checkpointUser",
        format!(
            "{{\"owner\": \"{b}\", \"positionMarkets\": [{}]}}",
            slots.join(", ")
        ),
    );
    for owner in env.owners.clone().into_iter().filter(|o| *o != b) {
        if env.get::<UserAccount>(&user(&owner)).needs_checkpoint() {
            env.checkpoint_user(&owner).unwrap();
        }
    }
    env.finish_checkpoint().unwrap();
    rec.last(
        &env,
        "finishCheckpoint",
        format!("{{\"keeper\": \"{a}\", \"indexes\": [0]}}"),
    );
    env.request_withdrawal(&carol, 1_000).unwrap();
    rec.last(
        &env,
        "requestWithdrawal",
        format!("{{\"owner\": \"{c}\", \"mint\": \"{mint}\", \"amount\": \"1000\"}}"),
    );
    env.checkpoint();
    env.pay_withdrawal(&c).unwrap();
    rec.last(
        &env,
        "payWithdrawal",
        format!("{{\"owner\": \"{c}\", \"mint\": \"{mint}\"}}"),
    );

    let spare = env.list_market();
    env.send_admin(ix(
        vec![REINIT_BOOK],
        vec![rs(a), r(exchange()), w(spare), w(board())],
    ))
    .unwrap();
    rec.last(
        &env,
        "reinitBook",
        format!("{{\"keeper\": \"{a}\", \"index\": 1}}"),
    );
    env.create_books(&spare);
    env.set_mode(&spare, MODE_HALTED).unwrap();
    env.close_books(&spare).unwrap();
    rec.last(
        &env,
        "closeBooks",
        format!("{{\"admin\": \"{a}\", \"index\": 1}}"),
    );
    env.close_market(&spare).unwrap();
    rec.last(
        &env,
        "closeMarket",
        format!("{{\"admin\": \"{a}\", \"index\": 1}}"),
    );

    let eve = env.trader_with(key(17), 500);
    let e = eve.pubkey();
    env.release_account(&eve).unwrap();
    rec.last(&env, "releaseAccount", format!("{{\"owner\": \"{e}\"}}"));
    env.deposit(&eve, 500).unwrap();
    env.close_account(&eve).unwrap();
    rec.last(
        &env,
        "closeAccount",
        format!("{{\"owner\": \"{e}\", \"mint\": \"{mint}\"}}"),
    );

    let alice_user = env.get::<UserAccount>(&user(&al));
    let p = alice_user.positions[0];
    let mk = env.get::<Market>(&m);
    let slot = env.get::<PriceBoard>(&board()).slots[0];
    let ck: Checkpoint = read(&ckpt_bytes);
    let ex = env.get::<Exchange>(&exchange());
    let lp = env.get::<LpConfig>(&lp_config());
    let ring_header: FillRingHeader = read(&ring_bytes);
    // SAFETY: FillEvent is plain repr(C) data and the ring holds at least one.
    let first: FillEvent = unsafe {
        std::ptr::read_unaligned(
            ring_bytes[size_of::<FillRingHeader>()..].as_ptr() as *const FillEvent
        )
    };
    let samples = [
        ("exchange", env.data(&exchange()), format!("{{\"marketCount\": {}, \"admin\": \"{a}\", \"closedMarkets\": \"{}\", \"takerFeeBps\": {}}}", ex.market_count, ex.closed_markets, ex.taker_fee_bps)),
        ("user", env.data(&user(&al)), format!(
            "{{\"owner\": \"{al}\", \"collateral\": \"{}\", \"creditedDeposits\": \"{}\", \"ckptId\": \"{}\", \"flags\": {}, \"position0\": {{\"market\": {}, \"base\": \"{}\", \"entry\": \"{}\", \"fundingIndex\": \"{}\", \"bookEpoch\": {}}}}}",
            alice_user.collateral, alice_user.credited_deposits, alice_user.ckpt_id, alice_user.flags, p.market, p.base, p.entry, p.funding_index, p.book_epoch
        )),
        ("market", env.data(&m), format!(
            "{{\"index\": {}, \"mode\": {}, \"bookEpoch\": {}, \"tickSize\": \"{}\", \"openInterestLong\": \"{}\", \"eventsPushed\": \"{}\", \"eventsConsumed\": \"{}\", \"lastTradePrice\": \"{}\", \"fundingIndex\": \"{}\", \"fundingUpdatedAt\": \"{}\", \"needsCount\": {}}}",
            mk.index, mk.mode, mk.book_epoch, mk.tick_size, mk.open_interest_long, mk.events_pushed, mk.events_consumed, mk.last_trade_price, mk.funding_index, mk.funding_updated_at, mk.needs_count
        )),
        ("priceBoard", env.data(&board()), format!(
            "{{\"slot0\": {{\"price\": \"{}\", \"publishTime\": \"{}\", \"mode\": {}, \"maintenanceMarginBps\": {}, \"fundingIndex\": \"{}\"}}, \"slot1Mode\": {}}}",
            slot.price, slot.publish_time, slot.mode, slot.maintenance_margin_bps, slot.funding_index, env.get::<PriceBoard>(&board()).slots[1].mode
        )),
        ("checkpoint", ckpt_bytes.clone(), format!("{{\"inProgress\": {}, \"pendingId\": \"{}\", \"completeId\": \"{}\", \"dirtyUsers\": \"{}\"}}", ck.in_progress, ck.pending_id, ck.complete_id, ck.dirty_users)),
        ("lpConfig", env.data(&lp_config()), format!("{{\"strategy\": \"{strategy}\", \"bandBps\": {}, \"maxPosition0\": \"{}\"}}", lp.band_bps, lp.max_position[0])),
        ("session", session_bytes, format!("{{\"owner\": \"{c}\", \"key\": \"{sk}\", \"expiresAt\": \"{expires}\", \"actions\": 3}}")),
        ("ring", ring_bytes.clone(), format!(
            "{{\"head\": \"{}\", \"tail\": \"{}\", \"event0\": {{\"maker\": \"{}\", \"price\": \"{}\", \"quantity\": \"{}\", \"makerSide\": {}, \"orderDone\": {}}}}}",
            ring_header.head, ring_header.tail, Address::new_from_array(first.maker), first.price, first.quantity, first.maker_side, first.order_done
        )),
    ];
    let samples: Vec<String> = samples
        .iter()
        .map(|(name, bytes, values)| {
            format!(
                "    \"{name}\": {{\"hex\": \"{}\", \"values\": {values}}}",
                hex(bytes)
            )
        })
        .collect();

    format!(
        "{{\n  \"programId\": \"{}\",\n  \"layouts\": {{\n{}\n  }},\n{},\n  \"samples\": {{\n{}\n  }},\n  \"instructions\": [\n{}\n  ]\n}}\n",
        ID,
        layouts(),
        pdas(&key(11).pubkey(), &key(16).pubkey()),
        samples.join(",\n"),
        rec.entries.join(",\n")
    )
}

#[test]
fn client_fixtures_are_current() {
    let json = build();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../clients/equinox-v2/fixtures/v2.json");
    if std::env::var("GENERATE_FIXTURES").is_ok() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, json).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(&path).expect("run with GENERATE_FIXTURES=1 first");
    assert!(
        committed == json,
        "clients/equinox-v2/fixtures/v2.json is stale: rerun with GENERATE_FIXTURES=1"
    );
}
