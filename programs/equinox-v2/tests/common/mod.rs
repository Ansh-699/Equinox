//! LiteSVM harness for the built `equinox_v2.so`, in local mode (no rollup
//! validator): accounts stay program-owned and book pages are ordinary
//! program accounts, so every instruction runs for real.
#![allow(dead_code)]

use std::path::PathBuf;

pub use equinox_v2::{error::Error, opcode::*, state::*, ID};
use litesvm::{types::TransactionMetadata, LiteSVM};
use solana_account::Account;
pub use solana_address::Address;
use solana_clock::Clock;
use solana_instruction::{account_meta::AccountMeta, Instruction};
pub use solana_keypair::Keypair;
use solana_message::Message;
use solana_program_pack::Pack;
pub use solana_signer::Signer;
use solana_transaction::Transaction;
use spl_token_interface::{
    instruction as token_ix,
    state::{Account as TokenAccount, Mint},
    ID as TOKENKEG,
};

pub const SYSTEM: Address = Address::new_from_array([0; 32]);
/// `ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL`.
pub const ATA_PROGRAM: Address = Address::new_from_array([
    140, 151, 37, 143, 78, 36, 137, 241, 187, 61, 16, 41, 20, 142, 13, 131, 11, 90, 19, 153, 218,
    255, 16, 132, 4, 142, 123, 216, 219, 233, 248, 89,
]);
pub const START: i64 = 1_000_000;
pub const TAKER_FEE_BPS: u16 = 10;
pub const MAKER_FEE_BPS: u16 = 5;

pub const BID: u8 = 0;
pub const ASK: u8 = 1;
pub const LIMIT: u8 = 0;
pub const IOC: u8 = 1;
pub const POST_ONLY: u8 = 2;
pub const STP_ABORT: u8 = 0;
pub const STP_CANCEL_PROVIDE: u8 = 1;
pub const STP_DECREMENT_TAKE: u8 = 2;

pub fn program_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/deploy/equinox_v2.so")
}

pub fn pda(seeds: &[&[u8]]) -> Address {
    Address::find_program_address(seeds, &ID).0
}
pub fn exchange() -> Address {
    pda(&[EXCHANGE_SEED])
}
pub fn vault() -> Address {
    pda(&[VAULT_SEED])
}
pub fn vault_authority() -> Address {
    pda(&[VAULT_AUTHORITY_SEED])
}
pub fn checkpoint() -> Address {
    pda(&[CHECKPOINT_SEED])
}
pub fn board() -> Address {
    pda(&[PRICE_BOARD_SEED])
}
pub fn receipt(owner: &Address) -> Address {
    pda(&[RECEIPT_SEED, owner.as_ref()])
}
pub fn user(owner: &Address) -> Address {
    pda(&[USER_SEED, owner.as_ref()])
}
pub fn ticket(owner: &Address) -> Address {
    pda(&[TICKET_SEED, owner.as_ref()])
}
pub fn market(index: u16) -> Address {
    pda(&[MARKET_SEED, &index.to_le_bytes()])
}
pub fn page(market: &Address, side: u8, page: u8) -> Address {
    pda(&[BOOK_SEED, market.as_ref(), &[side], &[page]])
}
pub fn lp_config() -> Address {
    pda(&[LP_CONFIG_SEED])
}
pub fn lp_owner() -> Address {
    fund_owner(FUND_LP_VAULT, &ID)
}
pub fn insurance_owner() -> Address {
    fund_owner(FUND_INSURANCE, &ID)
}
pub fn session(owner: &Address, key: &Address) -> Address {
    pda(&[SESSION_SEED, owner.as_ref(), key.as_ref()])
}
pub fn ring(market: &Address) -> Address {
    pda(&[RING_SEED, market.as_ref()])
}

/// The custom error code as it appears in a failed transaction's debug text.
pub fn code(error: Error) -> String {
    format!("Custom({})", error as u32)
}

#[track_caller]
pub fn assert_err(result: Result<TransactionMetadata, String>, error: Error) {
    match result {
        Ok(_) => panic!("expected {error:?}, got success"),
        Err(text) => assert!(
            text.contains(&code(error)),
            "expected {error:?} ({}), got {text}",
            code(error)
        ),
    }
}

pub fn ix(data: Vec<u8>, accounts: Vec<AccountMeta>) -> Instruction {
    Instruction {
        program_id: ID,
        accounts,
        data,
    }
}
pub fn w(address: Address) -> AccountMeta {
    AccountMeta::new(address, false)
}
pub fn r(address: Address) -> AccountMeta {
    AccountMeta::new_readonly(address, false)
}
pub fn ws(address: Address) -> AccountMeta {
    AccountMeta::new(address, true)
}
pub fn rs(address: Address) -> AccountMeta {
    AccountMeta::new_readonly(address, true)
}

pub fn read<T: Layout>(data: &[u8]) -> T {
    assert!(data.len() >= T::LEN);
    unsafe { std::ptr::read_unaligned(data.as_ptr() as *const T) }
}

pub struct Env {
    pub svm: LiteSVM,
    pub admin: Keypair,
    pub mint: Address,
    pub now: i64,
    /// Owners with an account, in creation order.
    pub owners: Vec<Address>,
    pub markets: Vec<Address>,
    /// Every program instruction sent, for the client fixtures.
    pub sent: Vec<Instruction>,
}

impl Env {
    /// Program loaded, mint created, exchange and singletons initialised in
    /// local mode, the admin as reporter and keeper.
    pub fn new() -> Self {
        let mut svm = LiteSVM::new();
        svm.add_program_from_file(ID, program_path())
            .expect("build equinox_v2.so first");
        let admin = Keypair::new_from_array([1; 32]);
        svm.airdrop(&admin.pubkey(), 1_000_000_000_000).unwrap();
        let mint = Address::new_from_array([2; 32]);
        let mut env = Self {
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
        env.init_exchange([0; 32]).expect("InitExchange");
        let a = env.admin.pubkey();
        env.send_admin(ix(
            vec![INIT_SINGLETONS],
            vec![ws(a), r(exchange()), w(checkpoint()), w(board()), r(SYSTEM)],
        ))
        .expect("InitSingletons");
        env.set_roles(&[0; 32], &[0; 32], &a.to_bytes(), &[0; 32], &a.to_bytes())
            .expect("SetRoles");
        env
    }

    pub fn init_exchange(&mut self, validator: [u8; 32]) -> Result<TransactionMetadata, String> {
        let mut data = vec![INIT_EXCHANGE];
        data.extend_from_slice(&TAKER_FEE_BPS.to_le_bytes());
        data.extend_from_slice(&MAKER_FEE_BPS.to_le_bytes());
        data.extend_from_slice(&validator);
        let a = self.admin.pubkey();
        self.send_admin(ix(
            data,
            vec![
                ws(a),
                w(exchange()),
                r(vault_authority()),
                w(vault()),
                r(self.mint),
                r(TOKENKEG),
                r(SYSTEM),
            ],
        ))
    }

    pub fn set_roles(
        &mut self,
        new_admin: &[u8; 32],
        guardian: &[u8; 32],
        reporter0: &[u8; 32],
        reporter1: &[u8; 32],
        keeper: &[u8; 32],
    ) -> Result<TransactionMetadata, String> {
        let mut data = vec![SET_ROLES];
        for key in [new_admin, guardian, reporter0, reporter1, keeper] {
            data.extend_from_slice(key);
        }
        data.extend_from_slice(&TAKER_FEE_BPS.to_le_bytes());
        data.extend_from_slice(&MAKER_FEE_BPS.to_le_bytes());
        let a = self.admin.pubkey();
        self.send_admin(ix(data, vec![rs(a), w(exchange())]))
    }

    pub fn set_time(&mut self, now: i64) {
        self.now = now;
        let mut clock: Clock = self.svm.get_sysvar();
        clock.unix_timestamp = now;
        self.svm.set_sysvar(&clock);
    }

    pub fn install(&mut self, address: Address, data: Vec<u8>, owner: Address) {
        let lamports = self.svm.minimum_balance_for_rent_exemption(data.len());
        self.svm
            .set_account(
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

    pub fn data(&self, address: &Address) -> Vec<u8> {
        self.svm
            .get_account(address)
            .map(|a| a.data)
            .unwrap_or_default()
    }

    pub fn set_data(&mut self, address: Address, data: Vec<u8>) {
        let mut account = self.svm.get_account(&address).unwrap();
        account.data = data;
        self.svm.set_account(address, account).unwrap();
    }

    pub fn set_owner(&mut self, address: Address, owner: Address) {
        let mut account = self.svm.get_account(&address).unwrap();
        account.owner = owner;
        self.svm.set_account(address, account).unwrap();
    }

    pub fn get<T: Layout>(&self, address: &Address) -> T {
        read(&self.data(address))
    }

    pub fn send(
        &mut self,
        instruction: Instruction,
        signers: &[&Keypair],
    ) -> Result<TransactionMetadata, String> {
        self.svm.expire_blockhash();
        if instruction.program_id == ID {
            self.sent.push(instruction.clone());
        }
        let message = Message::new(&[instruction], Some(&signers[0].pubkey()));
        let tx = Transaction::new(signers, message, self.svm.latest_blockhash());
        self.svm
            .send_transaction(tx)
            .map_err(|f| format!("{:?} | {}", f.err, f.meta.pretty_logs()))
    }

    pub fn send_admin(&mut self, instruction: Instruction) -> Result<TransactionMetadata, String> {
        let admin = self.admin.insecure_clone();
        self.send(instruction, &[&admin])
    }

    pub fn ata(&self, owner: &Address) -> Address {
        Address::find_program_address(
            &[owner.as_ref(), TOKENKEG.as_ref(), self.mint.as_ref()],
            &ATA_PROGRAM,
        )
        .0
    }

    pub fn token_balance(&self, address: &Address) -> u64 {
        TokenAccount::unpack(&self.data(address)).unwrap().amount
    }

    /// A funded wallet with an open account and `tokens` USDC in its
    /// canonical associated token account.
    pub fn trader(&mut self, tokens: u64) -> Keypair {
        self.trader_with(Keypair::new(), tokens)
    }

    pub fn trader_with(&mut self, owner: Keypair, tokens: u64) -> Keypair {
        self.svm.airdrop(&owner.pubkey(), 10_000_000_000).unwrap();
        let key = owner.pubkey();
        let ata = self.ata(&key);
        self.install(ata, vec![0; TokenAccount::LEN], TOKENKEG);
        self.send_admin(token_ix::initialize_account3(&TOKENKEG, &ata, &self.mint, &key).unwrap())
            .unwrap();
        if tokens > 0 {
            let admin = self.admin.pubkey();
            self.send_admin(
                token_ix::mint_to(&TOKENKEG, &self.mint, &ata, &admin, &[], tokens).unwrap(),
            )
            .unwrap();
        }
        self.open_account(&owner).expect("OpenAccount");
        owner
    }

    pub fn open_account(&mut self, owner: &Keypair) -> Result<TransactionMetadata, String> {
        let key = owner.pubkey();
        let result = self.send(
            ix(
                vec![OPEN_ACCOUNT],
                vec![
                    ws(key),
                    r(exchange()),
                    w(receipt(&key)),
                    w(user(&key)),
                    w(ticket(&key)),
                    r(SYSTEM),
                ],
            ),
            &[owner],
        );
        if result.is_ok() {
            self.owners.push(key);
        }
        result
    }

    /// Opens a fund's accounts (0 insurance, 1 LP vault) and returns its
    /// owner key.
    pub fn open_fund(&mut self, kind: u8) -> Address {
        let owner = fund_owner(kind, &ID);
        self.open_fund_again(kind).expect("OpenFund");
        self.owners.push(owner);
        owner
    }

    pub fn open_fund_again(&mut self, kind: u8) -> Result<TransactionMetadata, String> {
        let owner = fund_owner(kind, &ID);
        let a = self.admin.pubkey();
        self.send_admin(ix(
            vec![OPEN_FUND, kind],
            vec![
                ws(a),
                r(exchange()),
                w(receipt(&owner)),
                w(user(&owner)),
                w(ticket(&owner)),
                r(SYSTEM),
            ],
        ))
    }

    pub fn deposit(&mut self, owner: &Keypair, amount: u64) -> Result<TransactionMetadata, String> {
        let key = owner.pubkey();
        let mut data = vec![DEPOSIT];
        data.extend_from_slice(&amount.to_le_bytes());
        let ata = self.ata(&key);
        self.send(
            ix(
                data,
                vec![
                    rs(key),
                    r(exchange()),
                    w(receipt(&key)),
                    w(ata),
                    w(vault()),
                    r(TOKENKEG),
                ],
            ),
            &[owner],
        )
    }

    /// Lists a market (10% initial, 5% maintenance, 10x) and creates its
    /// book pages and fill ring.
    pub fn list_market(&mut self) -> Address {
        self.list_market_with(1_000, 500, 10, 0)
    }

    pub fn list_market_with(&mut self, imr: u16, mmr: u16, leverage: u16, max_oi: u64) -> Address {
        let index = self.markets.len() as u16;
        let address = market(index);
        let mut data = vec![LIST_MARKET];
        data.extend_from_slice(&100u64.to_le_bytes()); // tick
        data.extend_from_slice(&1u64.to_le_bytes()); // lot
        data.extend_from_slice(&imr.to_le_bytes());
        data.extend_from_slice(&mmr.to_le_bytes());
        data.extend_from_slice(&leverage.to_le_bytes());
        data.extend_from_slice(&max_oi.to_le_bytes());
        let a = self.admin.pubkey();
        self.send_admin(ix(data, vec![ws(a), w(exchange()), w(address), r(SYSTEM)]))
            .expect("ListMarket");
        self.markets.push(address);
        self.create_books(&address);
        address
    }

    pub fn create_book_account(
        &mut self,
        market: &Address,
        kind: u8,
        side: u8,
        page: u8,
        target: Address,
    ) -> Result<TransactionMetadata, String> {
        let a = self.admin.pubkey();
        self.send_admin(ix(
            vec![CREATE_BOOK, kind, side, page],
            vec![
                ws(a),
                r(exchange()),
                w(*market),
                w(target),
                r(SYSTEM),
                w(equinox_v2::magicblock::EPHEMERAL_VAULT_ID),
                r(equinox_v2::magicblock::MAGIC_PROGRAM_ID),
            ],
        ))
    }

    pub fn create_books(&mut self, market: &Address) {
        for side in [BID, ASK] {
            for p in 0..BOOK_PAGES_PER_SIDE as u8 {
                self.create_book_account(market, 0, side, p, page(market, side, p))
                    .expect("CreateBook page");
            }
        }
        self.create_book_account(market, 1, 0, 0, ring(market))
            .expect("CreateBook ring");
    }

    pub fn market_index(&self, market: &Address) -> u16 {
        self.get::<Market>(market).index
    }

    pub fn post_price_at(
        &mut self,
        market: &Address,
        price: i64,
        confidence: u64,
        publish_time: i64,
    ) -> Result<TransactionMetadata, String> {
        let mut data = vec![POST_PRICE];
        data.extend_from_slice(&price.to_le_bytes());
        data.extend_from_slice(&confidence.to_le_bytes());
        data.extend_from_slice(&publish_time.to_le_bytes());
        let a = self.admin.pubkey();
        self.send_admin(ix(data, vec![rs(a), r(exchange()), w(board()), r(*market)]))
    }

    /// Advances the clock one second and posts `price` with zero confidence.
    pub fn post_price(&mut self, market: &Address, price: i64) {
        let now = self.now + 1;
        self.set_time(now);
        self.post_price_at(market, price, 0, now)
            .expect("PostPrice");
    }

    pub fn place_ix(
        owner: &Address,
        market: &Address,
        side: u8,
        kind: u8,
        stp: u8,
        price: i64,
        quantity: u64,
    ) -> Instruction {
        let mut data = vec![PLACE_ORDER, side, kind, stp];
        data.extend_from_slice(&price.to_le_bytes());
        data.extend_from_slice(&quantity.to_le_bytes());
        data.extend_from_slice(&7u64.to_le_bytes());
        let mut accounts = vec![
            rs(*owner),
            r(exchange()),
            w(user(owner)),
            r(receipt(owner)),
            r(ticket(owner)),
            w(*market),
            r(board()),
            w(ring(market)),
        ];
        for side in [BID, ASK] {
            for p in 0..BOOK_PAGES_PER_SIDE as u8 {
                accounts.push(w(page(market, side, p)));
            }
        }
        ix(data, accounts)
    }

    pub fn place(
        &mut self,
        owner: &Keypair,
        market: &Address,
        side: u8,
        kind: u8,
        price: i64,
        quantity: u64,
    ) -> Result<TransactionMetadata, String> {
        self.place_stp(owner, market, side, kind, STP_ABORT, price, quantity)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn place_stp(
        &mut self,
        owner: &Keypair,
        market: &Address,
        side: u8,
        kind: u8,
        stp: u8,
        price: i64,
        quantity: u64,
    ) -> Result<TransactionMetadata, String> {
        let instruction = Self::place_ix(&owner.pubkey(), market, side, kind, stp, price, quantity);
        self.send(instruction, &[owner])
    }

    pub fn cancel(
        &mut self,
        owner: &Keypair,
        market: &Address,
        side: u8,
        sequence: u64,
        price: i64,
    ) -> Result<TransactionMetadata, String> {
        let key = owner.pubkey();
        let mut data = vec![CANCEL_ORDER, side];
        data.extend_from_slice(&sequence.to_le_bytes());
        data.extend_from_slice(&price.to_le_bytes());
        let mut accounts = vec![
            rs(key),
            r(exchange()),
            w(user(&key)),
            r(receipt(&key)),
            r(ticket(&key)),
            w(*market),
        ];
        for p in 0..BOOK_PAGES_PER_SIDE as u8 {
            accounts.push(w(page(market, side, p)));
        }
        self.send(ix(data, accounts), &[owner])
    }

    /// Consumes up to `max` fill events, supplying every known account.
    pub fn consume(&mut self, market: &Address, max: u8) -> Result<TransactionMetadata, String> {
        let mut accounts = vec![r(exchange()), w(*market), w(ring(market))];
        accounts.extend(self.owners.iter().map(|o| w(user(o))));
        self.send_admin(ix(vec![CONSUME_EVENTS, max], accounts))
    }

    pub fn consume_all(&mut self) {
        let live: Vec<Address> = self
            .markets
            .iter()
            .filter(|m| self.exists(m))
            .copied()
            .collect();
        for market in live {
            loop {
                let m = self.get::<Market>(&market);
                if m.events_pushed == m.events_consumed {
                    break;
                }
                self.consume(&market, 8).expect("ConsumeEvents");
            }
        }
    }

    /// False once `CloseMarket` took the account.
    pub fn exists(&self, address: &Address) -> bool {
        self.svm
            .get_account(address)
            .is_some_and(|a| a.lamports > 0)
    }

    fn market_metas(&self) -> Vec<AccountMeta> {
        self.markets
            .iter()
            .filter(|m| self.exists(m))
            .map(|m| w(*m))
            .collect()
    }

    pub fn begin_checkpoint(&mut self) -> Result<TransactionMetadata, String> {
        let a = self.admin.pubkey();
        let mut accounts = vec![rs(a), r(exchange()), w(checkpoint())];
        accounts.extend(self.market_metas());
        self.send_admin(ix(vec![BEGIN_CHECKPOINT], accounts))
    }

    pub fn checkpoint_user(&mut self, owner: &Address) -> Result<TransactionMetadata, String> {
        let account = self.get::<UserAccount>(&user(owner));
        let mut accounts = vec![
            w(checkpoint()),
            r(exchange()),
            r(board()),
            w(user(owner)),
            r(receipt(owner)),
            r(ticket(owner)),
        ];
        for pos in account
            .positions
            .iter()
            .filter(|p| p.market != NO_MARKET && self.exists(&market(p.market)))
        {
            accounts.push(w(market(pos.market)));
        }
        self.send_admin(ix(vec![CHECKPOINT_USER], accounts))
    }

    pub fn finish_checkpoint(&mut self) -> Result<TransactionMetadata, String> {
        let a = self.admin.pubkey();
        let mut accounts = vec![rs(a), r(exchange()), w(checkpoint()), w(board())];
        accounts.extend(self.market_metas());
        self.send_admin(ix(vec![FINISH_CHECKPOINT], accounts))
    }

    /// begin, every user that needs it, finish.
    pub fn checkpoint(&mut self) {
        self.consume_all();
        self.begin_checkpoint().expect("BeginCheckpoint");
        for owner in self.owners.clone() {
            let account = self.get::<UserAccount>(&user(&owner));
            if account.needs_checkpoint() {
                self.checkpoint_user(&owner).expect("CheckpointUser");
            }
        }
        self.finish_checkpoint().expect("FinishCheckpoint");
    }

    pub fn request_withdrawal(
        &mut self,
        owner: &Keypair,
        amount: u64,
    ) -> Result<TransactionMetadata, String> {
        let key = owner.pubkey();
        let mut data = vec![REQUEST_WITHDRAWAL];
        data.extend_from_slice(&amount.to_le_bytes());
        let ata = self.ata(&key);
        self.send(
            ix(
                data,
                vec![
                    rs(key),
                    r(exchange()),
                    w(user(&key)),
                    r(receipt(&key)),
                    w(ticket(&key)),
                    r(board()),
                    w(checkpoint()),
                    r(ata),
                ],
            ),
            &[owner],
        )
    }

    pub fn pay_ix(&self, owner: &Address, destination: Address) -> Instruction {
        ix(
            vec![PAY_WITHDRAWAL],
            vec![
                r(exchange()),
                w(receipt(owner)),
                r(user(owner)),
                r(ticket(owner)),
                r(checkpoint()),
                w(vault()),
                r(vault_authority()),
                w(destination),
                r(TOKENKEG),
            ],
        )
    }

    pub fn pay_withdrawal(&mut self, owner: &Address) -> Result<TransactionMetadata, String> {
        let instruction = self.pay_ix(owner, self.ata(owner));
        self.send_admin(instruction)
    }

    pub fn page_metas(market: &Address) -> Vec<AccountMeta> {
        let mut accounts = vec![];
        for side in [BID, ASK] {
            for p in 0..BOOK_PAGES_PER_SIDE as u8 {
                accounts.push(w(page(market, side, p)));
            }
        }
        accounts
    }

    pub fn update_funding(&mut self, market: &Address) -> Result<TransactionMetadata, String> {
        let mut accounts = vec![r(exchange()), w(*market), w(board())];
        accounts.extend(Self::page_metas(market));
        self.send_admin(ix(vec![UPDATE_FUNDING], accounts))
    }

    pub fn set_lp_config(
        &mut self,
        strategy: &Address,
        band_bps: u16,
        redeem_delay: i64,
        market: u16,
        cap: u64,
    ) -> Result<TransactionMetadata, String> {
        let mut data = vec![SET_LP_CONFIG];
        data.extend_from_slice(strategy.as_ref());
        data.extend_from_slice(&band_bps.to_le_bytes());
        data.extend_from_slice(&redeem_delay.to_le_bytes());
        data.extend_from_slice(&market.to_le_bytes());
        data.extend_from_slice(&cap.to_le_bytes());
        let a = self.admin.pubkey();
        self.send_admin(ix(
            data,
            vec![ws(a), r(exchange()), w(lp_config()), r(SYSTEM)],
        ))
    }

    pub fn lp_deposit(
        &mut self,
        owner: &Keypair,
        amount: u64,
    ) -> Result<TransactionMetadata, String> {
        let key = owner.pubkey();
        let mut data = vec![LP_DEPOSIT];
        data.extend_from_slice(&amount.to_le_bytes());
        let accounts = vec![
            rs(key),
            r(exchange()),
            w(user(&key)),
            r(receipt(&key)),
            r(ticket(&key)),
            w(user(&lp_owner())),
            r(board()),
            w(checkpoint()),
        ];
        self.send(ix(data, accounts), &[owner])
    }

    pub fn lp_request_redeem(
        &mut self,
        owner: &Keypair,
        shares: u64,
    ) -> Result<TransactionMetadata, String> {
        let key = owner.pubkey();
        let mut data = vec![LP_REQUEST_REDEEM];
        data.extend_from_slice(&shares.to_le_bytes());
        self.send(
            ix(
                data,
                vec![
                    rs(key),
                    r(exchange()),
                    w(user(&key)),
                    r(receipt(&key)),
                    r(ticket(&key)),
                ],
            ),
            &[owner],
        )
    }

    pub fn lp_redeem(&mut self, owner: &Keypair) -> Result<TransactionMetadata, String> {
        let key = owner.pubkey();
        let accounts = vec![
            rs(key),
            r(exchange()),
            r(lp_config()),
            w(user(&key)),
            r(receipt(&key)),
            r(ticket(&key)),
            w(user(&lp_owner())),
            r(board()),
            w(checkpoint()),
        ];
        self.send(ix(vec![LP_REDEEM], accounts), &[owner])
    }

    /// `PlaceOrder` signed by `signer` for `owner`'s account, with an
    /// authority account appended.
    #[allow(clippy::too_many_arguments)]
    pub fn place_for(
        &mut self,
        signer: &Keypair,
        owner: &Address,
        authority: Address,
        market: &Address,
        side: u8,
        kind: u8,
        price: i64,
        quantity: u64,
    ) -> Result<TransactionMetadata, String> {
        let mut instruction = Self::place_ix(owner, market, side, kind, STP_ABORT, price, quantity);
        instruction.accounts[0] = rs(signer.pubkey());
        instruction.accounts.push(r(authority));
        self.send(instruction, &[signer])
    }

    #[allow(clippy::too_many_arguments)]
    pub fn cancel_for(
        &mut self,
        signer: &Keypair,
        owner: &Address,
        authority: Address,
        market: &Address,
        side: u8,
        sequence: u64,
        price: i64,
    ) -> Result<TransactionMetadata, String> {
        let mut data = vec![CANCEL_ORDER, side];
        data.extend_from_slice(&sequence.to_le_bytes());
        data.extend_from_slice(&price.to_le_bytes());
        let mut accounts = vec![
            rs(signer.pubkey()),
            r(exchange()),
            w(user(owner)),
            r(receipt(owner)),
            r(ticket(owner)),
            w(*market),
        ];
        for p in 0..BOOK_PAGES_PER_SIDE as u8 {
            accounts.push(w(page(market, side, p)));
        }
        accounts.push(r(authority));
        self.send(ix(data, accounts), &[signer])
    }

    pub fn liquidate_ix(
        liquidator: &Address,
        target: &Address,
        market: &Address,
        with_lp: bool,
    ) -> Instruction {
        let mut accounts = vec![
            rs(*liquidator),
            r(exchange()),
            w(checkpoint()),
            r(board()),
            w(*market),
            w(ring(market)),
            w(user(target)),
            r(receipt(target)),
            r(ticket(target)),
            w(user(liquidator)),
            w(user(&insurance_owner())),
        ];
        accounts.extend(Self::page_metas(market));
        if with_lp {
            accounts.push(w(user(&lp_owner())));
        }
        ix(vec![LIQUIDATE], accounts)
    }

    pub fn liquidate(
        &mut self,
        liquidator: &Keypair,
        target: &Address,
        market: &Address,
        with_lp: bool,
    ) -> Result<TransactionMetadata, String> {
        self.send(
            Self::liquidate_ix(&liquidator.pubkey(), target, market, with_lp),
            &[liquidator],
        )
    }

    /// Posts `to` in steps of at most 0.5% a second.
    pub fn walk_price(&mut self, market: &Address, to: i64) {
        let index = self.market_index(market) as usize;
        let mut price = self.get::<PriceBoard>(&board()).slots[index].price;
        while price != to {
            let step = price / 200;
            price = if to > price {
                (price + step).min(to)
            } else {
                (price - step).max(to)
            };
            self.post_price(market, price);
        }
    }

    pub fn open_session(
        &mut self,
        owner: &Keypair,
        key: &Address,
        expires_at: i64,
        actions: u8,
    ) -> Result<TransactionMetadata, String> {
        let o = owner.pubkey();
        let mut data = vec![OPEN_SESSION];
        data.extend_from_slice(key.as_ref());
        data.extend_from_slice(&expires_at.to_le_bytes());
        data.push(actions);
        self.send(
            ix(data, vec![ws(o), w(session(&o, key)), r(SYSTEM)]),
            &[owner],
        )
    }

    pub fn close_session(
        &mut self,
        owner: &Keypair,
        key: &Address,
    ) -> Result<TransactionMetadata, String> {
        let o = owner.pubkey();
        self.send(
            ix(vec![CLOSE_SESSION], vec![ws(o), w(session(&o, key))]),
            &[owner],
        )
    }

    pub fn release_account(&mut self, owner: &Keypair) -> Result<TransactionMetadata, String> {
        let o = owner.pubkey();
        let accounts = vec![
            rs(o),
            r(exchange()),
            w(user(&o)),
            r(receipt(&o)),
            w(ticket(&o)),
            w(checkpoint()),
        ];
        self.send(ix(vec![RELEASE_ACCOUNT], accounts), &[owner])
    }

    pub fn close_account(&mut self, owner: &Keypair) -> Result<TransactionMetadata, String> {
        let o = owner.pubkey();
        let accounts = vec![
            ws(o),
            r(exchange()),
            w(receipt(&o)),
            w(user(&o)),
            w(ticket(&o)),
            w(vault()),
            r(vault_authority()),
            w(self.ata(&o)),
            r(TOKENKEG),
        ];
        self.send(ix(vec![CLOSE_ACCOUNT], accounts), &[owner])
    }

    pub fn close_books(&mut self, market: &Address) -> Result<TransactionMetadata, String> {
        let a = self.admin.pubkey();
        let mut accounts = vec![
            ws(a),
            r(exchange()),
            w(*market),
            w(board()),
            w(checkpoint()),
            w(equinox_v2::magicblock::EPHEMERAL_VAULT_ID),
        ];
        accounts.extend(Self::page_metas(market));
        accounts.push(w(ring(market)));
        self.send_admin(ix(vec![CLOSE_BOOKS], accounts))
    }

    pub fn close_market(&mut self, market: &Address) -> Result<TransactionMetadata, String> {
        let a = self.admin.pubkey();
        self.send_admin(ix(
            vec![CLOSE_MARKET],
            vec![ws(a), w(exchange()), w(*market)],
        ))
    }

    pub fn set_mode(&mut self, market: &Address, mode: u8) -> Result<TransactionMetadata, String> {
        let m = self.get::<Market>(market);
        let mut data = vec![SET_MARKET, mode];
        data.extend_from_slice(&m.initial_margin_bps.to_le_bytes());
        data.extend_from_slice(&m.maintenance_margin_bps.to_le_bytes());
        data.extend_from_slice(&m.max_leverage.to_le_bytes());
        data.extend_from_slice(&m.max_open_interest.to_le_bytes());
        let a = self.admin.pubkey();
        self.send_admin(ix(data, vec![rs(a), r(exchange()), w(*market), w(board())]))
    }

    pub fn collateral(&self, owner: &Address) -> i64 {
        self.get::<UserAccount>(&user(owner)).collateral
    }

    pub fn position(&self, owner: &Address, market_index: u16) -> Position {
        let account = self.get::<UserAccount>(&user(owner));
        account
            .positions
            .iter()
            .copied()
            .find(|p| p.market == market_index)
            .unwrap_or(Position::EMPTY)
    }
}
