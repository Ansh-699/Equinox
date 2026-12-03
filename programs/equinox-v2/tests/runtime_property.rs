#![cfg(feature = "runtime-tests")]
//! Seeded random walk over deposits, trades, price moves, checkpoints,
//! withdrawals, payouts and rollup resets. After every step the vault must
//! cover every user's claim:
//!
//! * conservation: vault = sum of claims + fees, where a user's claim is
//!   unpaid requested withdrawals plus equity (collateral, uncredited
//!   deposits, undebited tickets and unrealised PnL);
//! * no claim is negative, so nobody was paid what others own;
//! * paid never exceeds requested.
//!
//! Payouts read L1 copies: each user's bytes from its last checkpoint
//! record and the checkpoint from the last finish, owned by the delegation
//! program. A reset restores those copies, raises the book epoch and
//! rebuilds the pages. Prices stay within 2% of the start so no account
//! goes bankrupt from trading alone (liquidation is part 2).

mod common;
use common::*;

const PX: i64 = 1_000_000;
const STEPS: usize = 400;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        // SplitMix64.
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

struct World {
    env: Env,
    traders: Vec<Keypair>,
    /// L1 bytes of each user account: its last checkpoint record.
    l1_users: Vec<Vec<u8>>,
    /// L1 bytes of checkpoint, board and markets at the last finish.
    l1_checkpoint: Vec<u8>,
    l1_board: Vec<u8>,
    l1_markets: Vec<Vec<u8>>,
    price: Vec<i64>,
}

impl World {
    fn new(seed: u64) -> (Self, Rng) {
        let mut env = Env::new();
        let mut rng = Rng(seed);
        env.list_market();
        env.list_market();
        let mut traders = vec![];
        for _ in 0..4 {
            traders.push(env.trader(10_000_000_000));
        }
        let price = vec![PX, PX];
        for m in env.markets.clone() {
            env.post_price(&m, PX);
        }
        let l1_users = traders
            .iter()
            .map(|t| env.data(&user(&t.pubkey())))
            .collect();
        let l1_markets = env.markets.iter().map(|m| env.data(m)).collect();
        let world = Self {
            l1_checkpoint: env.data(&checkpoint()),
            l1_board: env.data(&board()),
            l1_markets,
            l1_users,
            env,
            traders,
            price,
        };
        let _ = rng.next();
        (world, rng)
    }

    fn post_prices(&mut self) {
        for i in 0..self.price.len() {
            let m = self.env.markets[i];
            let p = self.price[i];
            let now = self.env.now;
            // A rejected post (move cap after a reset) keeps the old price.
            if self.env.post_price_at(&m, p, 0, now).is_err() {
                self.price[i] = self.env.get::<PriceBoard>(&board()).slots[i].price;
            }
        }
    }

    fn tick(&mut self) {
        let t = self.env.now + 1;
        self.env.set_time(t);
        self.post_prices();
    }

    fn checkpoint(&mut self) {
        self.env.consume_all();
        self.env.begin_checkpoint().unwrap();
        for (i, t) in self.traders.iter().enumerate() {
            let key = t.pubkey();
            let account = self.env.get::<UserAccount>(&user(&key));
            if account.needs_checkpoint() {
                self.env.checkpoint_user(&key).unwrap();
                self.l1_users[i] = self.env.data(&user(&key));
            }
        }
        self.env.finish_checkpoint().unwrap();
        self.l1_checkpoint = self.env.data(&checkpoint());
        self.l1_board = self.env.data(&board());
        self.l1_markets = self.env.markets.iter().map(|m| self.env.data(m)).collect();
    }

    fn pay(&mut self, i: usize) {
        let key = self.traders[i].pubkey();
        let live_user = self.env.data(&user(&key));
        let live_checkpoint = self.env.data(&checkpoint());
        self.env.set_data(user(&key), self.l1_users[i].clone());
        self.env.set_data(checkpoint(), self.l1_checkpoint.clone());
        for a in [user(&key), ticket(&key), checkpoint()] {
            self.env.set_owner(a, DELEGATION_PROGRAM_ID);
        }
        self.env
            .pay_withdrawal(&key)
            .expect("PayWithdrawal from L1 copies");
        for a in [user(&key), ticket(&key), checkpoint()] {
            self.env.set_owner(a, ID);
        }
        self.env.set_data(user(&key), live_user);
        self.env.set_data(checkpoint(), live_checkpoint);
    }

    fn reset(&mut self) {
        for (i, t) in self.traders.iter().enumerate() {
            self.env
                .set_data(user(&t.pubkey()), self.l1_users[i].clone());
        }
        self.env.set_data(checkpoint(), self.l1_checkpoint.clone());
        self.env.set_data(board(), self.l1_board.clone());
        let admin = self.env.admin.pubkey();
        for (m, data) in self
            .env
            .markets
            .clone()
            .into_iter()
            .zip(self.l1_markets.clone())
        {
            self.env.set_data(m, data);
            self.env
                .send_admin(ix(
                    vec![REINIT_BOOK],
                    vec![rs(admin), r(exchange()), w(m), w(board())],
                ))
                .unwrap();
            self.env.create_books(&m);
        }
        self.tick();
    }

    fn check(&mut self, step: usize) {
        self.env.consume_all();
        let board_state = self.env.get::<PriceBoard>(&board());
        let mut total = 0i128;
        for t in &self.traders {
            let key = t.pubkey();
            let u = self.env.get::<UserAccount>(&user(&key));
            let rc = self.env.get::<Receipt>(&receipt(&key));
            let tk = self.env.get::<WithdrawTicket>(&ticket(&key));
            assert!(
                rc.paid_total <= tk.requested_total,
                "step {step}: paid more than requested"
            );
            let mut equity = u.collateral as i128
                + (rc.deposited_total - u.credited_deposits) as i128
                - (tk.requested_total - u.withdraw_debited_total) as i128;
            for p in u.positions.iter().filter(|p| p.market != NO_MARKET) {
                equity += p.base as i128 * board_state.slots[p.market as usize].price as i128
                    - p.entry as i128;
            }
            let claim = (tk.requested_total - rc.paid_total) as i128 + equity;
            assert!(claim >= 0, "step {step}: a claim went negative ({claim})");
            total += claim;
        }
        let fees: i128 = self
            .env
            .markets
            .iter()
            .map(|m| self.env.get::<Market>(m).fees_accrued as i128)
            .sum();
        let vault_balance = self.env.token_balance(&vault()) as i128;
        assert_eq!(vault_balance, total + fees, "step {step}: conservation");
    }
}

fn run(seed: u64) -> [usize; 9] {
    let (mut world, mut rng) = World::new(seed);
    let mut counts = [0usize; 9];
    for step in 0..STEPS {
        let i = rng.below(world.traders.len() as u64) as usize;
        let trader = world.traders[i].insecure_clone();
        let op = rng.below(100);
        let kind = match op {
            0..=14 => {
                let amount = 1 + rng.below(2_000_000_000);
                if world.env.deposit(&trader, amount).is_ok() {
                    counts[0] += 1;
                }
                0
            }
            15..=54 => {
                let mi = rng.below(2) as usize;
                let m = world.env.markets[mi];
                let side = rng.below(2) as u8;
                let kind = if rng.below(3) == 0 { IOC } else { LIMIT };
                let price = world.price[mi] + (rng.below(11) as i64 - 5) * 100;
                let quantity = 1 + rng.below(300);
                if world
                    .env
                    .place(&trader, &m, side, kind, price, quantity)
                    .is_ok()
                {
                    counts[1] += 1;
                }
                1
            }
            55..=64 => {
                world.env.consume_all();
                2
            }
            65..=74 => {
                for p in &mut world.price {
                    let step = (*p / 400) * (rng.below(3) as i64 - 1);
                    *p = (*p + step).clamp(PX * 98 / 100, PX * 102 / 100) / 100 * 100;
                }
                world.tick();
                3
            }
            75..=82 => {
                world.checkpoint();
                4
            }
            83..=90 => {
                let amount = 1 + rng.below(3_000_000_000);
                if world.env.request_withdrawal(&trader, amount).is_ok() {
                    counts[5] += 1;
                }
                5
            }
            91..=96 => {
                world.pay(i);
                6
            }
            _ => {
                world.reset();
                7
            }
        };
        counts[kind] += usize::from(!matches!(kind, 0 | 1 | 5));
        // Keep prices fresh so health checks see a live board.
        if rng.below(4) == 0 {
            world.tick();
        }
        world.check(step);
    }
    // Finally everyone can be paid what the books owe them.
    world.checkpoint();
    for i in 0..world.traders.len() {
        world.pay(i);
    }
    world.check(STEPS);
    counts[8] = world
        .traders
        .iter()
        .map(|t| world.env.get::<Receipt>(&receipt(&t.pubkey())).paid_total as usize)
        .sum();
    counts
}

#[test]
fn vault_covers_every_claim_across_random_histories() {
    for seed in [1u64, 7, 42, 1234, 0xE0_u64] {
        let counts = run(seed);
        println!(
            "seed {seed}: deposits {} orders {} consumes {} price moves {} checkpoints {} withdraw requests {} pays {} resets {} total paid {}",
            counts[0], counts[1], counts[2], counts[3], counts[4], counts[5], counts[6], counts[7], counts[8]
        );
        assert!(
            counts[1] > 20 && counts[4] > 5 && counts[7] > 0,
            "the walk exercised the paths: {counts:?}"
        );
    }
}
