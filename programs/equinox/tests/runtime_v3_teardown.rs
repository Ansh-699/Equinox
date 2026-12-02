#![cfg(feature = "runtime-tests")]
//! Real-SVM tests for the V3 admin and teardown instructions (opcodes 68-72):
//! halt and close-only gating, fee and insurance withdrawal, closing an empty
//! market for its rent, receipt close after the market is a tombstone, and
//! that a tombstone can never be regrown into a market at the same address.

use std::path::PathBuf;

use equinox::{
    inbox::{
        derive_payout_receipt, derive_receipt, PAYOUT_DISCRIMINATOR, RECEIPT_DISCRIMINATOR,
        RECEIPT_SIZE,
    },
    registry::{INSTRUMENT_DISCRIMINATOR, INSTRUMENT_SIZE},
    state::TRADER_SEAT_SIZE,
    teardown::V3_CORE_TOMBSTONE,
    v3::{
        derive_book_page_v3, derive_event_shard_v3, derive_market_core_v3,
        derive_oracle_snapshot_v3, derive_seat_shard_v3, initialize_book_page_metadata,
        initialize_v3_risk_config, V3_BOOK_PAGES_PER_SIDE, V3_BOOK_PAGE_SIZE,
        V3_CORE_ADMIN_MODE_OFFSET, V3_CORE_DELEGATION_STATUS_OFFSET,
        V3_CORE_FUNDING_ACCUMULATOR_OFFSET, V3_CORE_INSURANCE_BALANCE_OFFSET,
        V3_CORE_MARKET_AUTHORITY_OFFSET, V3_CORE_MODE_OFFSET, V3_CORE_ORACLE_PRICE_OFFSET,
        V3_CORE_ORACLE_VALID_OFFSET, V3_CORE_PROTOCOL_FEE_BALANCE_OFFSET,
        V3_CORE_VAULT_LIABILITY_OFFSET, V3_EVENT_SHARD_SIZE, V3_MARKET_CORE_SIZE,
        V3_SEAT_AVAILABLE_COLLATERAL_OFFSET, V3_SEAT_BASE_POSITION_OFFSET,
        V3_SEAT_OCCUPANCY_OFFSET, V3_SEAT_OPEN_ORDER_COUNT_OFFSET,
        V3_SEAT_QUOTE_ENTRY_VALUE_OFFSET, V3_SEAT_REALIZED_PNL_OFFSET, V3_SEAT_SHARD_SIZE,
        V3_SEAT_TRADER_OFFSET,
    },
    ID,
};
use litesvm::LiteSVM;
use solana_account::Account;
use solana_address::Address;
use solana_instruction::{account_meta::AccountMeta, Instruction};
use solana_keypair::Keypair;
use solana_message::Message;
use solana_program_option::COption;
use solana_program_pack::Pack;
use solana_signer::Signer;
use solana_transaction::Transaction;
use spl_token_interface::{
    state::{Account as TokenAccount, AccountState, Mint},
    ID as TOKENKEG,
};

const SHARD_HEADER: usize = 44;
const SYSTEM: Address = Address::from_str_const("11111111111111111111111111111111");

fn program_path() -> PathBuf {
    std::env::var_os("EQUINOX_TEST_SBF")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/deploy/equinox.so")
        })
}

fn custom(code: u32) -> String {
    format!("Custom({code})")
}

struct Env {
    svm: LiteSVM,
    authority: Keypair,
    trader: Keypair,
    instrument: Address,
    core: Address,
    bundle: Vec<Address>,
    mint: Address,
    vault: Address,
    vault_authority: Address,
    destination: Address,
    snapshot: Address,
}

fn put(svm: &mut LiteSVM, address: Address, data: Vec<u8>, owner: Address) {
    let lamports = svm.minimum_balance_for_rent_exemption(data.len());
    svm.set_account(
        address,
        Account {
            lamports,
            data,
            owner,
            executable: false,
            rent_epoch: 0,
        },
    )
    .unwrap();
}

fn header(bytes: &mut [u8], discriminator: &[u8; 8], index: u8, parent: &Address) {
    bytes[0..8].copy_from_slice(discriminator);
    bytes[8..10].copy_from_slice(&3u16.to_le_bytes());
    bytes[10] = index;
    bytes[12..44].copy_from_slice(parent.as_ref());
}

fn token_account(mint: Address, owner: Address, amount: u64) -> Vec<u8> {
    let mut data = vec![0; TokenAccount::LEN];
    TokenAccount {
        mint,
        owner,
        amount,
        delegate: COption::None,
        state: AccountState::Initialized,
        is_native: COption::None,
        delegated_amount: 0,
        close_authority: COption::None,
    }
    .pack_into_slice(&mut data);
    data
}

/// A V3 market with trader seat 0. `delegation_status` 1 trades on the
/// rollup; 3 (Restored) is back on L1 for custody and teardown.
fn setup(delegation_status: u8) -> Env {
    let mut svm = LiteSVM::new();
    svm.add_program_from_file(ID, program_path()).unwrap();
    let authority = Keypair::new_from_array([21; 32]);
    let trader = Keypair::new_from_array([22; 32]);
    for key in [&authority, &trader] {
        svm.airdrop(&key.pubkey(), 100_000_000_000).unwrap();
    }
    let instrument = Address::new_from_array([8; 32]);
    let core = derive_market_core_v3(&ID, &instrument);
    let mut bundle = vec![core];
    for flat in 0..2 * V3_BOOK_PAGES_PER_SIDE as u8 {
        bundle.push(derive_book_page_v3(&ID, &core, flat / 9, flat % 9));
    }
    for shard in 0..4 {
        bundle.push(derive_seat_shard_v3(&ID, &core, shard));
    }
    for shard in 0..4 {
        bundle.push(derive_event_shard_v3(&ID, &core, shard));
    }
    let mint = Address::new_from_array([31; 32]);
    let vault = Address::find_program_address(&[b"vault", core.as_ref()], &ID).0;
    let vault_authority =
        Address::find_program_address(&[b"vault-authority", core.as_ref()], &ID).0;
    let destination = Address::new_from_array([32; 32]);
    let snapshot = derive_oracle_snapshot_v3(&ID, &core);

    let mut bytes = vec![0u8; V3_MARKET_CORE_SIZE];
    header(&mut bytes, b"STKMK003", 1, &instrument);
    initialize_v3_risk_config(&mut bytes).unwrap();
    bytes[V3_CORE_MODE_OFFSET] = 1;
    bytes[V3_CORE_MARKET_AUTHORITY_OFFSET..][..32].copy_from_slice(authority.pubkey().as_ref());
    bytes[76..108].copy_from_slice(mint.as_ref());
    bytes[108..140].copy_from_slice(TOKENKEG.as_ref());
    bytes[V3_CORE_ORACLE_VALID_OFFSET] = 1;
    bytes[V3_CORE_ORACLE_PRICE_OFFSET..][..8].copy_from_slice(&100_000i64.to_le_bytes());
    bytes[V3_CORE_DELEGATION_STATUS_OFFSET] = delegation_status;
    put(&mut svm, core, bytes, ID);
    for flat in 0..18 {
        let mut page = vec![0u8; V3_BOOK_PAGE_SIZE];
        header(&mut page, b"STKBK003", (flat / 9) as u8, &core);
        page[11] = (flat % 9) as u8;
        initialize_book_page_metadata(&mut page, (flat % 9) as u8).unwrap();
        put(&mut svm, bundle[1 + flat], page, ID);
    }
    for shard in 0..4 {
        let mut bytes = vec![0u8; V3_SEAT_SHARD_SIZE];
        header(&mut bytes, b"STKST003", shard as u8, &core);
        if shard == 0 {
            bytes[SHARD_HEADER + V3_SEAT_OCCUPANCY_OFFSET] = 1;
            bytes[SHARD_HEADER + V3_SEAT_TRADER_OFFSET..][..32]
                .copy_from_slice(trader.pubkey().as_ref());
        }
        put(&mut svm, bundle[19 + shard], bytes, ID);
    }
    for shard in 0..4 {
        let mut bytes = vec![0u8; V3_EVENT_SHARD_SIZE];
        header(&mut bytes, b"STKEV003", shard as u8, &core);
        put(&mut svm, bundle[23 + shard], bytes, ID);
    }
    let mut mint_data = vec![0; Mint::LEN];
    Mint {
        mint_authority: COption::Some(authority.pubkey()),
        supply: u64::MAX / 2,
        decimals: 6,
        is_initialized: true,
        freeze_authority: COption::None,
    }
    .pack_into_slice(&mut mint_data);
    put(&mut svm, mint, mint_data, TOKENKEG);
    put(
        &mut svm,
        vault,
        token_account(mint, vault_authority, 0),
        TOKENKEG,
    );
    put(
        &mut svm,
        destination,
        token_account(mint, authority.pubkey(), 0),
        TOKENKEG,
    );
    let mut snapshot_data = vec![0u8; 128];
    snapshot_data[0..8].copy_from_slice(b"STKORS03");
    put(&mut svm, snapshot, snapshot_data, ID);
    let mut instrument_data = vec![0u8; INSTRUMENT_SIZE];
    instrument_data[0..8].copy_from_slice(&INSTRUMENT_DISCRIMINATOR);
    instrument_data[10] = 1;
    put(&mut svm, instrument, instrument_data, ID);
    Env {
        svm,
        authority,
        trader,
        instrument,
        core,
        bundle,
        mint,
        vault,
        vault_authority,
        destination,
        snapshot,
    }
}

impl Env {
    fn send(
        &mut self,
        signer: &Keypair,
        data: Vec<u8>,
        accounts: Vec<AccountMeta>,
    ) -> Result<(), String> {
        self.svm.expire_blockhash();
        let ix = Instruction {
            program_id: ID,
            accounts,
            data,
        };
        let message = Message::new(&[ix], Some(&signer.pubkey()));
        let tx = Transaction::new(&[signer], message, self.svm.latest_blockhash());
        self.svm
            .send_transaction(tx)
            .map(|_| ())
            .map_err(|failed| format!("{:?}", failed.err))
    }

    fn patch(&mut self, address: Address, offset: usize, bytes: &[u8]) {
        let mut account = self.svm.get_account(&address).unwrap();
        account.data[offset..offset + bytes.len()].copy_from_slice(bytes);
        self.svm.set_account(address, account).unwrap();
    }

    fn set_i128(&mut self, address: Address, offset: usize, value: i128) {
        self.patch(address, offset, &value.to_le_bytes());
    }

    fn set_vault_amount(&mut self, amount: u64) {
        let data = token_account(self.mint, self.vault_authority, amount);
        let mut account = self.svm.get_account(&self.vault).unwrap();
        account.data = data;
        self.svm.set_account(self.vault, account).unwrap();
    }

    fn token_amount(&self, address: Address) -> u64 {
        TokenAccount::unpack(&self.svm.get_account(&address).unwrap().data)
            .unwrap()
            .amount
    }

    fn lamports(&self, address: Address) -> u64 {
        self.svm
            .get_account(&address)
            .map(|account| account.lamports)
            .unwrap_or(0)
    }

    fn bundle_metas(&self) -> Vec<AccountMeta> {
        self.bundle
            .iter()
            .map(|key| AccountMeta::new(*key, false))
            .collect()
    }

    fn set_mode(&mut self, signer: &Keypair, mode: u8) -> Result<(), String> {
        let accounts = vec![
            AccountMeta::new(self.core, false),
            AccountMeta::new_readonly(signer.pubkey(), true),
        ];
        self.send(signer, vec![68, mode], accounts)
    }

    fn place(&mut self, side: u8, flags: u8, quantity: u64) -> Result<(), String> {
        let mut data = vec![3, side, 0, flags];
        data.extend_from_slice(&0u16.to_le_bytes());
        data.extend_from_slice(&quantity.to_le_bytes());
        data.extend_from_slice(&100_000i64.to_le_bytes());
        data.extend_from_slice(&u64::MAX.to_le_bytes());
        data.extend_from_slice(&0i64.to_le_bytes());
        data.extend_from_slice(&1u64.to_le_bytes());
        data.extend_from_slice(&0u64.to_le_bytes());
        let mut accounts = self.bundle_metas();
        accounts.push(AccountMeta::new_readonly(self.trader.pubkey(), true));
        let trader = self.trader.insecure_clone();
        self.send(&trader, data, accounts)
    }

    fn withdraw_ledger(&mut self, signer: &Keypair, opcode: u8, amount: u64) -> Result<(), String> {
        let mut data = vec![opcode];
        data.extend_from_slice(&amount.to_le_bytes());
        let mut accounts = self.bundle_metas();
        accounts.extend([
            AccountMeta::new_readonly(signer.pubkey(), true),
            AccountMeta::new(self.destination, false),
            AccountMeta::new_readonly(self.mint, false),
            AccountMeta::new(self.vault, false),
            AccountMeta::new_readonly(self.vault_authority, false),
            AccountMeta::new_readonly(TOKENKEG, false),
        ]);
        self.send(signer, data, accounts)
    }

    fn close_market(&mut self, signer: &Keypair) -> Result<(), String> {
        let mut accounts = self.bundle_metas();
        accounts.extend([
            AccountMeta::new(signer.pubkey(), true),
            AccountMeta::new(self.vault, false),
            AccountMeta::new_readonly(self.vault_authority, false),
            AccountMeta::new_readonly(TOKENKEG, false),
            AccountMeta::new(self.destination, false),
            AccountMeta::new(self.snapshot, false),
        ]);
        self.send(signer, vec![71], accounts)
    }

    fn seat_offset(field: usize) -> usize {
        SHARD_HEADER + field
    }

    fn add_seat(&mut self, slot: usize, trader: &Keypair) {
        let base = SHARD_HEADER + slot * TRADER_SEAT_SIZE;
        self.patch(self.bundle[19], base + V3_SEAT_OCCUPANCY_OFFSET, &[1]);
        self.patch(
            self.bundle[19],
            base + V3_SEAT_TRADER_OFFSET,
            trader.pubkey().as_ref(),
        );
    }

    fn seat_i128(&self, slot: usize, field: usize) -> i128 {
        let data = self.svm.get_account(&self.bundle[19]).unwrap().data;
        i128::from_le_bytes(
            data[SHARD_HEADER + slot * TRADER_SEAT_SIZE + field..][..16]
                .try_into()
                .unwrap(),
        )
    }

    fn place_as(
        &mut self,
        trader: &Keypair,
        seat: u16,
        side: u8,
        flags: u8,
        quantity: u64,
        price: i64,
    ) -> Result<(), String> {
        let mut data = vec![3, side, 0, flags];
        data.extend_from_slice(&seat.to_le_bytes());
        data.extend_from_slice(&quantity.to_le_bytes());
        data.extend_from_slice(&price.to_le_bytes());
        data.extend_from_slice(&u64::MAX.to_le_bytes());
        data.extend_from_slice(&0i64.to_le_bytes());
        data.extend_from_slice(&1u64.to_le_bytes());
        data.extend_from_slice(&0u64.to_le_bytes());
        let mut accounts = self.bundle_metas();
        accounts.push(AccountMeta::new_readonly(trader.pubkey(), true));
        self.send(trader, data, accounts)
    }

    fn settle(&mut self, seat: u16) -> Result<(), String> {
        let mut data = vec![73];
        data.extend_from_slice(&seat.to_le_bytes());
        let accounts = vec![
            AccountMeta::new(self.core, false),
            AccountMeta::new(self.bundle[19], false),
        ];
        let payer = Keypair::new_from_array([25; 32]);
        self.svm.airdrop(&payer.pubkey(), 1_000_000_000).unwrap();
        self.send(&payer, data, accounts)
    }

    fn withdraw(
        &mut self,
        trader: &Keypair,
        seat: u16,
        destination: Address,
        amount: u64,
    ) -> Result<(), String> {
        let mut data = vec![54];
        data.extend_from_slice(&seat.to_le_bytes());
        data.extend_from_slice(&amount.to_le_bytes());
        let mut accounts = self.bundle_metas();
        accounts.extend([
            AccountMeta::new_readonly(trader.pubkey(), true),
            AccountMeta::new(destination, false),
            AccountMeta::new_readonly(self.mint, false),
            AccountMeta::new(self.vault, false),
            AccountMeta::new_readonly(self.vault_authority, false),
            AccountMeta::new_readonly(TOKENKEG, false),
        ]);
        self.send(trader, data, accounts)
    }
}

#[test]
fn admin_mode_is_authority_only_and_gates_orders() {
    let mut env = setup(1);
    env.set_i128(
        env.bundle[19],
        Env::seat_offset(V3_SEAT_AVAILABLE_COLLATERAL_OFFSET),
        1_000_000_000,
    );
    let stranger = Keypair::new_from_array([23; 32]);
    env.svm.airdrop(&stranger.pubkey(), 1_000_000_000).unwrap();
    let authority = env.authority.insecure_clone();

    assert!(
        env.set_mode(&stranger, 2).is_err(),
        "only the market authority sets the mode"
    );
    assert_eq!(
        env.set_mode(&authority, 3),
        Err(format!("InstructionError(0, {})", custom(0x6005)))
    );

    env.set_mode(&authority, 2).unwrap();
    assert_eq!(
        env.place(0, 0, 5),
        Err(format!("InstructionError(0, {})", custom(0x601C)))
    );
    assert_eq!(
        env.place(1, 4, 5),
        Err(format!("InstructionError(0, {})", custom(0x601C)))
    );

    env.set_mode(&authority, 1).unwrap();
    assert_eq!(
        env.place(0, 0, 5),
        Err(format!("InstructionError(0, {})", custom(0x601D)))
    );
    // Long 10: a reduce-only sell of 5 is the only order close-only accepts.
    env.set_i128(
        env.bundle[19],
        Env::seat_offset(V3_SEAT_BASE_POSITION_OFFSET),
        10,
    );
    env.set_i128(
        env.bundle[19],
        Env::seat_offset(V3_SEAT_QUOTE_ENTRY_VALUE_OFFSET),
        1_000_000,
    );
    env.place(1, 4, 5)
        .expect("reduce-only order in close-only mode");

    env.set_mode(&authority, 0).unwrap();
    // A plain ask: a bid would cross the reduce-only ask resting at the same price.
    env.place(1, 0, 5).expect("open again");
    assert_eq!(
        env.svm.get_account(&env.core).unwrap().data[V3_CORE_ADMIN_MODE_OFFSET],
        0
    );
}

#[test]
fn halt_stops_funding_liquidation_and_withdrawals() {
    let halted = Err(format!("InstructionError(0, {})", custom(0x601C)));
    let mut env = setup(1);
    let authority = env.authority.insecure_clone();
    let trader = env.trader.insecure_clone();
    env.set_mode(&authority, 2).unwrap();
    let mut keeper = env.bundle_metas();
    keeper.push(AccountMeta::new_readonly(authority.pubkey(), true));
    let mut funding = vec![6];
    funding.extend_from_slice(&0i128.to_le_bytes());
    funding.extend_from_slice(&0u64.to_le_bytes());
    assert_eq!(
        env.send(&authority, funding, keeper.clone()),
        halted,
        "funding"
    );
    let mut liquidate = vec![7, 0, 0];
    liquidate.extend_from_slice(&1u64.to_le_bytes());
    assert_eq!(
        env.send(&authority, liquidate, keeper),
        halted,
        "liquidation"
    );
    let mut request = vec![62, 0, 0];
    request.extend_from_slice(&1u64.to_le_bytes());
    let mut accounts = vec![
        AccountMeta::new(env.core, false),
        AccountMeta::new(env.bundle[19], false),
    ];
    accounts.extend(
        env.bundle[23..]
            .iter()
            .map(|key| AccountMeta::new(*key, false)),
    );
    accounts.push(AccountMeta::new(trader.pubkey(), true));
    accounts.extend(
        (0..3).map(|i| AccountMeta::new_readonly(Address::new_from_array([90 + i; 32]), false)),
    );
    assert_eq!(
        env.send(&trader, request, accounts),
        halted,
        "rollup withdrawal request"
    );

    let mut env = setup(3);
    env.set_mode(&authority, 2).unwrap();
    let mut withdraw = vec![54, 0, 0];
    withdraw.extend_from_slice(&1u64.to_le_bytes());
    let mut accounts = env.bundle_metas();
    accounts.extend([
        AccountMeta::new_readonly(trader.pubkey(), true),
        AccountMeta::new(env.destination, false),
        AccountMeta::new_readonly(env.mint, false),
        AccountMeta::new(env.vault, false),
        AccountMeta::new_readonly(env.vault_authority, false),
        AccountMeta::new_readonly(TOKENKEG, false),
    ]);
    assert_eq!(
        env.send(&trader, withdraw, accounts),
        halted,
        "L1 withdrawal"
    );
}

#[test]
fn fee_and_insurance_withdrawals_keep_trader_claims_backed() {
    let mut env = setup(3);
    let core = env.core;
    env.set_i128(
        env.bundle[19],
        Env::seat_offset(V3_SEAT_AVAILABLE_COLLATERAL_OFFSET),
        1_000,
    );
    env.set_i128(core, V3_CORE_VAULT_LIABILITY_OFFSET, 1_000);
    env.set_i128(core, V3_CORE_PROTOCOL_FEE_BALANCE_OFFSET, 300);
    env.set_i128(core, V3_CORE_INSURANCE_BALANCE_OFFSET, 200);
    env.set_vault_amount(1_500);
    let authority = env.authority.insecure_clone();
    let trader = env.trader.insecure_clone();

    assert!(
        env.withdraw_ledger(&trader, 69, 100).is_err(),
        "only the market authority"
    );
    assert_eq!(
        env.withdraw_ledger(&authority, 69, 301),
        Err(format!("InstructionError(0, {})", custom(0x6018)))
    );
    env.withdraw_ledger(&authority, 69, 300)
        .expect("protocol fees");
    assert_eq!(env.token_amount(env.destination), 300);
    assert_eq!(env.token_amount(env.vault), 1_200);
    let data = env.svm.get_account(&core).unwrap().data;
    assert_eq!(
        i128::from_le_bytes(
            data[V3_CORE_PROTOCOL_FEE_BALANCE_OFFSET..][..16]
                .try_into()
                .unwrap()
        ),
        0
    );

    // The vault is short: paying insurance would leave trader claims unbacked.
    env.set_vault_amount(1_100);
    assert_eq!(
        env.withdraw_ledger(&authority, 70, 200),
        Err(format!("InstructionError(0, {})", custom(0x6018)))
    );
    env.set_vault_amount(1_200);
    env.withdraw_ledger(&authority, 70, 200).expect("insurance");
    assert_eq!(env.token_amount(env.destination), 500);

    // Still delegated: custody stays on the rollup, however well backed.
    env.patch(core, V3_CORE_DELEGATION_STATUS_OFFSET, &[1]);
    env.set_i128(core, V3_CORE_PROTOCOL_FEE_BALANCE_OFFSET, 10);
    env.set_vault_amount(1_000_000);
    assert!(env.withdraw_ledger(&authority, 69, 10).is_err());
}

#[test]
fn close_market_needs_an_empty_undelegated_market_and_returns_all_rent() {
    let mut env = setup(3);
    let core = env.core;
    let authority = env.authority.insecure_clone();
    let not_empty = Err(format!("InstructionError(0, {})", custom(0x601E)));

    env.set_i128(
        env.bundle[19],
        Env::seat_offset(V3_SEAT_AVAILABLE_COLLATERAL_OFFSET),
        1,
    );
    assert_eq!(env.close_market(&authority), not_empty, "seat collateral");
    env.set_i128(
        env.bundle[19],
        Env::seat_offset(V3_SEAT_AVAILABLE_COLLATERAL_OFFSET),
        0,
    );
    env.set_i128(
        env.bundle[19],
        Env::seat_offset(V3_SEAT_BASE_POSITION_OFFSET),
        -1,
    );
    assert_eq!(env.close_market(&authority), not_empty, "seat position");
    env.set_i128(
        env.bundle[19],
        Env::seat_offset(V3_SEAT_BASE_POSITION_OFFSET),
        0,
    );
    env.set_i128(
        env.bundle[19],
        Env::seat_offset(V3_SEAT_REALIZED_PNL_OFFSET),
        1,
    );
    assert_eq!(env.close_market(&authority), not_empty, "unpaid profit");
    // An unrecoverable loss is no claim on the vault.
    env.set_i128(
        env.bundle[19],
        Env::seat_offset(V3_SEAT_REALIZED_PNL_OFFSET),
        -1,
    );
    env.patch(env.bundle[10], 44, &0u32.to_le_bytes());
    assert_eq!(env.close_market(&authority), not_empty, "ask book root");
    env.patch(env.bundle[10], 44, &u32::MAX.to_le_bytes());
    // With no trader claim left, what the vault holds is fees, insurance and
    // rounding dust (or a gift): it goes to the authority and never blocks the close.
    env.set_i128(core, V3_CORE_VAULT_LIABILITY_OFFSET, 3);
    env.set_i128(core, V3_CORE_PROTOCOL_FEE_BALANCE_OFFSET, 5);
    env.set_vault_amount(9);
    env.patch(core, V3_CORE_DELEGATION_STATUS_OFFSET, &[2]);
    assert_eq!(
        env.close_market(&authority),
        Err(format!("InstructionError(0, {})", custom(0x6018))),
        "undelegating"
    );
    env.patch(core, V3_CORE_DELEGATION_STATUS_OFFSET, &[3]);
    let trader = env.trader.insecure_clone();
    assert_eq!(
        env.close_market(&trader),
        Err(format!("InstructionError(0, {})", custom(0x6018))),
        "authority"
    );

    // The optional snapshot slot must be this market's snapshot, never another
    // program-owned account.
    let snapshot = env.snapshot;
    env.snapshot = env.instrument;
    assert_eq!(
        env.close_market(&authority),
        Err(format!("InstructionError(0, {})", custom(0x6005))),
        "snapshot"
    );
    env.snapshot = snapshot;

    let mut expected: u64 = env.bundle.iter().map(|key| env.lamports(*key)).sum();
    expected += env.lamports(env.vault) + env.lamports(env.snapshot);
    let keep = env
        .svm
        .minimum_balance_for_rent_exemption(V3_CORE_TOMBSTONE.len());
    let before = env.lamports(authority.pubkey());
    env.close_market(&authority).expect("empty market closes");
    assert_eq!(
        env.lamports(authority.pubkey()),
        before + expected - keep - 5_000
    );
    assert_eq!(env.token_amount(env.destination), 9);
    for key in env.bundle[1..].iter().chain([&env.vault, &env.snapshot]) {
        assert_eq!(env.lamports(*key), 0, "{key} still holds lamports");
    }
    let tombstone = env.svm.get_account(&core).unwrap();
    assert_eq!(tombstone.data, V3_CORE_TOMBSTONE);
    assert_eq!((tombstone.owner, tombstone.lamports), (ID, keep));
    assert!(env.close_market(&authority).is_err(), "closes once");

    // Anyone can top up the tombstone, but it must never regrow into a market.
    env.svm.airdrop(&core, 1_000_000_000).unwrap();
    let create = vec![
        AccountMeta::new_readonly(env.instrument, false),
        AccountMeta::new(core, false),
        AccountMeta::new(authority.pubkey(), true),
        AccountMeta::new_readonly(SYSTEM, false),
    ];
    assert!(env.send(&authority, vec![46, 0, 0], create).is_err());
    assert_eq!(env.svm.get_account(&core).unwrap().data, V3_CORE_TOMBSTONE);
}

#[test]
fn receipts_close_only_after_their_market_is_a_tombstone() {
    let mut env = setup(3);
    let trader = env.trader.insecure_clone();
    let core = env.core;
    let receipts = [
        (
            derive_receipt(&ID, &core, &trader.pubkey()).0,
            RECEIPT_DISCRIMINATOR,
        ),
        (
            derive_payout_receipt(&ID, &core, &trader.pubkey()).0,
            PAYOUT_DISCRIMINATOR,
        ),
    ];
    for (address, discriminator) in receipts {
        let mut data = vec![0u8; RECEIPT_SIZE];
        data[0..8].copy_from_slice(&discriminator);
        data[12..44].copy_from_slice(core.as_ref());
        data[44..76].copy_from_slice(trader.pubkey().as_ref());
        data[76..84].copy_from_slice(&7u64.to_le_bytes());
        put(&mut env.svm, address, data, ID);
    }
    let close = |env: &mut Env, signer: &Keypair, receipt: Address| {
        let accounts = vec![
            AccountMeta::new(receipt, false),
            AccountMeta::new(signer.pubkey(), true),
            AccountMeta::new_readonly(core, false),
        ];
        env.send(signer, vec![72], accounts)
    };
    assert_eq!(
        close(&mut env, &trader, receipts[0].0),
        Err(format!("InstructionError(0, {})", custom(0x601E))),
        "market still live"
    );
    let authority = env.authority.insecure_clone();
    env.close_market(&authority).expect("empty market closes");
    assert!(
        close(&mut env, &authority, receipts[0].0).is_err(),
        "only the receipt's trader"
    );
    for (address, _) in receipts {
        let refund = env.lamports(address);
        let before = env.lamports(trader.pubkey());
        close(&mut env, &trader, address).expect("receipt closes");
        assert_eq!(env.lamports(trader.pubkey()), before + refund - 5_000);
        assert_eq!(env.lamports(address), 0);
    }
}

/// The whole exit of a market that traded: seat 0 sells to seat 1, funding
/// moves, the market goes close-only and both flatten lower. Seat 0 won,
/// seat 1 lost and paid every taker fee. Settling turns each seat's realized
/// PnL into collateral, both withdraw everything, and the close sweeps the
/// fees: every token and every lamport comes back.
#[test]
fn a_traded_market_settles_pays_everyone_out_and_closes() {
    let mut env = setup(1);
    let authority = env.authority.insecure_clone();
    let maker = env.trader.insecure_clone();
    let taker = Keypair::new_from_array([24; 32]);
    env.svm.airdrop(&taker.pubkey(), 10_000_000_000).unwrap();
    env.add_seat(1, &taker);
    for slot in 0..2 {
        env.set_i128(
            env.bundle[19],
            Env::seat_offset(slot * TRADER_SEAT_SIZE + V3_SEAT_AVAILABLE_COLLATERAL_OFFSET),
            1_000_000_000,
        );
    }
    env.set_i128(env.core, V3_CORE_VAULT_LIABILITY_OFFSET, 2_000_000_000);
    env.set_vault_amount(2_000_000_000);

    env.place_as(&maker, 0, 1, 1, 10, 100_000)
        .expect("maker ask rests");
    env.place_as(&taker, 1, 0, 2, 10, 100_000)
        .expect("taker buys");
    env.set_i128(env.core, V3_CORE_FUNDING_ACCUMULATOR_OFFSET, 3_333_333);
    env.set_mode(&authority, 1).unwrap();
    env.place_as(&maker, 0, 0, 1 | 4, 10, 99_000)
        .expect("maker closes");
    env.place_as(&taker, 1, 1, 2 | 4, 10, 99_000)
        .expect("taker closes");
    // +10,000 trading, +33 funding; -10,000, -33 funding, -995 taker fees.
    assert_eq!(
        (
            env.seat_i128(0, V3_SEAT_REALIZED_PNL_OFFSET),
            env.seat_i128(1, V3_SEAT_REALIZED_PNL_OFFSET)
        ),
        (10_033, -11_028)
    );

    // Nothing collected yet, so the winner is paid nothing.
    env.settle(0).expect("settle winner first");
    assert_eq!(
        env.seat_i128(0, V3_SEAT_AVAILABLE_COLLATERAL_OFFSET),
        1_000_000_000
    );
    env.settle(1).expect("settle loser");
    env.settle(0).expect("settle winner");
    assert_eq!(
        env.seat_i128(0, V3_SEAT_AVAILABLE_COLLATERAL_OFFSET),
        1_000_010_033
    );
    assert_eq!(
        env.seat_i128(1, V3_SEAT_AVAILABLE_COLLATERAL_OFFSET),
        999_988_972
    );
    for slot in 0..2 {
        assert_eq!(env.seat_i128(slot, V3_SEAT_REALIZED_PNL_OFFSET), 0);
    }

    env.patch(env.core, V3_CORE_DELEGATION_STATUS_OFFSET, &[3]);
    for (slot, trader, key) in [(0u16, &maker, 41u8), (1, &taker, 42)] {
        let destination = Address::new_from_array([key; 32]);
        put(
            &mut env.svm,
            destination,
            token_account(env.mint, trader.pubkey(), 0),
            TOKENKEG,
        );
        let amount = env.seat_i128(slot as usize, V3_SEAT_AVAILABLE_COLLATERAL_OFFSET) as u64;
        env.withdraw(trader, slot, destination, amount)
            .expect("withdraw everything");
        assert_eq!(env.token_amount(destination), amount);
    }
    assert_eq!(env.token_amount(env.vault), 995, "only the fees are left");
    env.close_market(&authority).expect("traded market closes");
    assert_eq!(env.token_amount(env.destination), 995);
    assert_eq!(env.lamports(env.vault), 0);
}

#[test]
fn settle_is_for_flat_seats_of_a_closing_market_and_pays_only_collected_losses() {
    let mut env = setup(3);
    let authority = env.authority.insecure_clone();
    let winner = Keypair::new_from_array([24; 32]);
    env.add_seat(1, &winner);
    let refused = Err(format!("InstructionError(0, {})", custom(0x600A)));
    let field = |slot: usize, offset: usize| Env::seat_offset(slot * TRADER_SEAT_SIZE + offset);
    // Seat 0 lost 300 but holds only 100; seat 1 won 300.
    env.set_i128(
        env.bundle[19],
        field(0, V3_SEAT_AVAILABLE_COLLATERAL_OFFSET),
        100,
    );
    env.set_i128(env.bundle[19], field(0, V3_SEAT_REALIZED_PNL_OFFSET), -300);
    env.set_i128(env.bundle[19], field(1, V3_SEAT_REALIZED_PNL_OFFSET), 300);

    assert_eq!(env.settle(0), refused, "open market");
    env.set_mode(&authority, 2).unwrap();
    env.set_i128(env.bundle[19], field(0, V3_SEAT_BASE_POSITION_OFFSET), 1);
    assert_eq!(env.settle(0), refused, "open position");
    env.set_i128(env.bundle[19], field(0, V3_SEAT_BASE_POSITION_OFFSET), 0);
    env.patch(
        env.bundle[19],
        field(0, V3_SEAT_OPEN_ORDER_COUNT_OFFSET),
        &1u32.to_le_bytes(),
    );
    assert_eq!(env.settle(0), refused, "resting order");
    env.patch(
        env.bundle[19],
        field(0, V3_SEAT_OPEN_ORDER_COUNT_OFFSET),
        &0u32.to_le_bytes(),
    );
    assert!(env.settle(2).is_err(), "empty seat");

    env.settle(0).unwrap();
    env.settle(1).unwrap();
    assert_eq!(
        (
            env.seat_i128(0, V3_SEAT_AVAILABLE_COLLATERAL_OFFSET),
            env.seat_i128(0, V3_SEAT_REALIZED_PNL_OFFSET)
        ),
        (0, -200)
    );
    assert_eq!(
        (
            env.seat_i128(1, V3_SEAT_AVAILABLE_COLLATERAL_OFFSET),
            env.seat_i128(1, V3_SEAT_REALIZED_PNL_OFFSET)
        ),
        (100, 200)
    );
    // The unpaid 200 is still owed: the market cannot close over it.
    env.set_vault_amount(0);
    env.set_i128(
        env.bundle[19],
        field(1, V3_SEAT_AVAILABLE_COLLATERAL_OFFSET),
        0,
    );
    assert_eq!(
        env.close_market(&authority),
        Err(format!("InstructionError(0, {})", custom(0x601E)))
    );
}
