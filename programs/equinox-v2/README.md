# equinox-v2

The v2 on-chain engine core: one USDC vault, one cross-margin account per
user, order books that live only in the MagicBlock rollup, and payouts
bounded by a global checkpoint. Pinocchio, `no_std`, no allocator.

This crate is part 1 of the v2 engine. Liquidation, insurance and bad debt,
funding, the LP vault, trading sessions, close paths, the TS client, the v2
crank and devnet scripts are part 2 (see the end of this file).

## Build and test

```sh
# from the repository root
cargo build-sbf --manifest-path programs/equinox-v2/Cargo.toml \
  --features bpf-entrypoint --sbf-out-dir target/deploy
cargo test -p equinox-v2 --lib --test encodings                 # host tests
cargo test -p equinox-v2 --features runtime-tests               # LiteSVM, needs the .so
cargo test -p equinox-v2 --features runtime-tests --test runtime_orders -- --nocapture  # prints CU
```

The program id comes from `build.rs`: `EQUINOX_V2_PROGRAM_ID` (base58) if
set, else the devnet id `CyMyBKkjLAxMQ83keByHf1K8WFWf8DvR2qLmFKCjuyNZ`, whose
keypair lives outside the repository.

## Modes

`Exchange.validator` picks the mode at `InitExchange`:

* **rollup** (validator set): user accounts, tickets, markets, the price
  board and the checkpoint are delegated to that validator when created;
  book pages and fill rings are MagicBlock ephemeral accounts sponsored by
  their market; checkpoints and withdrawals commit through the Magic
  program.
* **local** (validator zero): nothing is delegated, books are ordinary
  program accounts and nothing is committed. Every instruction runs the same
  checks. The LiteSVM tests use this mode.

## Accounts

All program accounts start with `disc [8], version u8 (1), bump u8` and are
checked for owner, discriminator, version, length and canonical PDA (bump
stored at byte 9) on every use. Reads of L1 copies of delegated accounts
also accept the delegation program as owner.

| Account | Seeds | Size | Where |
| --- | --- | --- | --- |
| `Exchange` | `"exchange"` | 424 | L1 only; read in the rollup |
| vault (SPL token account) | `"vault"` | 165 | L1, authority `"vault-authority"` |
| `Receipt` | `"receipt", owner` | 96 | L1 only, never delegated |
| `UserAccount` | `"user", owner` | 640 | delegated |
| `WithdrawTicket` | `"ticket", owner` | 80 | delegated, committed on every request |
| `Checkpoint` | `"checkpoint"` | 80 | delegated; also the fee payer for commits |
| `PriceBoard` | `"prices"` | 3,088 | delegated; 64 slots of 48 bytes |
| `Market` | `"market", index u16 LE` | 256 | delegated; sponsors its book accounts |
| book page | `"book", market, side u8, page u8` | 10,184 | rollup only (ephemeral) |
| fill ring | `"fills", market` | 9,920 | rollup only (ephemeral) |

Field-level layouts are in `src/state.rs` (`repr(C)`, sizes asserted at
compile time). Notable fields:

* `Receipt`: `deposited_total` (raised by every L1 deposit),
  `paid_total` (raised by every payout).
* `UserAccount`: `collateral i64`, `credited_deposits`,
  `withdraw_debited_total`, and the checkpoint record `ckpt_id`,
  `ckpt_limit`, `ckpt_deposits`, then 8 `Position` slots of 64 bytes
  (`market u16, flags, book_epoch u32, open_orders u32, base i64, entry i64,
  reserved_margin i64, funding_index i64 (part 2), ckpt_seen u64`).
* `Market`: `mode` (0 active, 1 reduce-only, 2 halted), `checkpoint_lock`,
  `book_kind`, `index`, `book_epoch`, `needs_count`, `ckpt_remaining`,
  initial/maintenance margin bps, `max_leverage`, tick, lot, open-interest
  cap and both sides, `order_sequence`, `events_pushed`, `events_consumed`,
  `fees_accrued`, `last_trade_price`, 64 bytes reserved for funding.
* Book node (88 bytes): leaf `{tag, side, key_hi, key_lo (sequence),
  quantity, client_order_id, owner [32], reserve, price}`; 115 nodes per
  page, 4 pages per side, handles side-global, allocator in page 0.
* `FillEvent` (88 bytes): maker, price, quantity, reserve released, client
  id, sequence, book epoch, maker side, order done; ring of 112.

Units: price is quote atoms per lot, quantity is lots, fees in bps of
notional (`|qty| * price`).

## Opcodes

First data byte. Integers are little-endian. `(s)` signer, `(w)` writable.

| # | Name | Where | Accounts | Data |
| --- | --- | --- | --- | --- |
| 0 | InitExchange | L1 | admin (s,w), exchange (w), vault_authority, vault (w), mint, token_program, system | taker_fee u16, maker_fee u16, validator [32] |
| 1 | SetRoles | L1 | admin (s), exchange (w) | new_admin [32] (zero keeps), guardian [32], reporter0 [32], reporter1 [32], keeper [32], taker_fee u16, maker_fee u16 |
| 2 | SetPause | L1 | admin or guardian (s), exchange (w) | flags u8 (1 deposits, 2 trading, 4 withdrawals); guardian can only add |
| 3 | InitSingletons | L1 | admin (s,w), exchange, checkpoint (w), price_board (w), system, + 2 delegation tails in rollup mode | |
| 4 | OpenAccount | L1 | owner (s,w), exchange, receipt (w), user (w), ticket (w), system, + 2 delegation tails in rollup mode | |
| 5 | Deposit | L1 | owner (s), exchange, receipt (w), owner_token (w), vault (w), token_program | amount u64 |
| 6 | ListMarket | L1 | admin (s,w), exchange (w), market (w), system, + 1 delegation tail in rollup mode | tick u64, lot u64, imr u16, mmr u16, max_leverage u16, max_open_interest u64 |
| 7 | SetMarket | rollup | admin (s), exchange, market (w), price_board (w) | mode u8, imr u16, mmr u16, max_leverage u16, max_open_interest u64 |
| 8 | CreateBook | rollup | payer (s,w), exchange, market (w), target (w), system, magic_vault, magic_program | kind u8 (0 page, 1 ring), side u8, page u8 |
| 9 | ReinitBook | rollup | keeper (s), exchange, market (w), price_board (w) | |
| 10 | PostPrice | rollup | reporter (s), exchange, price_board (w), market | price i64, confidence u64, publish_time i64 |
| 11 | PlaceOrder | rollup | owner (s), exchange, user (w), receipt, ticket, market (w), price_board, ring (w), bid pages (w) x4, ask pages (w) x4 | side u8, kind u8 (0 limit, 1 IOC, 2 post-only), self_trade u8 (0 abort, 1 cancel-provide, 2 decrement-take), price i64, quantity u64, client_order_id u64 |
| 12 | CancelOrder | rollup | owner (s), exchange, user (w), receipt, ticket, market (w), pages of that side (w) x4 | side u8, sequence u64, price i64 |
| 13 | ConsumeEvents | rollup | exchange, market (w), ring (w), maker users (w)... | max u8 |
| 14 | BeginCheckpoint | rollup | keeper (s), exchange, checkpoint (w), every market (w) in index order | |
| 15 | CheckpointUser | rollup | checkpoint (w), exchange, price_board, user (w), receipt, ticket, one market (w) per occupied slot in slot order, + magic_context, fee_vault, magic_program in rollup mode | |
| 16 | FinishCheckpoint | rollup | keeper (s), exchange, checkpoint (w), price_board (w), every market (w), + magic_context, fee_vault, magic_program in rollup mode | |
| 17 | RequestWithdrawal | rollup | owner (s), exchange, user (w), receipt, ticket (w), price_board, checkpoint (w), owner_token, + magic_context, fee_vault, magic_program in rollup mode | amount u64 |
| 18 | PayWithdrawal | L1 | exchange, receipt (w), user, ticket, checkpoint, vault (w), vault_authority, owner_token (w), token_program, (trailing accounts ignored) | |
| 19-31 | reserved for part 2 | | | |

A delegation tail is `[buffer, delegation_record, delegation_metadata,
delegation_program, this_program]` for the account being created.
"Keeper" means the configured keeper or the admin. The fee vault is
`["magic-fee-vault", validator]` under the delegation program.

## Flows

**Deposit.** One L1 transaction moves USDC into the vault and raises
`receipt.deposited_total`. The next rollup touch of the account (order,
cancel, withdrawal request, checkpoint record) credits
`deposited_total - credited_deposits`.

**Trading.** `PlaceOrder` credits deposits, re-debits any withdrawal the
ticket has and the account does not, voids reservations from an older book
epoch, then matches against the opposite side best-first, up to 8 fills.
Each taker fill settles into the taker at once (PnL and fee into
collateral); each maker fill shrinks the resting leaf and appends a
`FillEvent`. A limit or post-only remainder rests with
`reserve = remaining * price * initial margin`. Afterwards the account must
pass initial margin (cross-margin over every slot, priced from the board,
reservations included) unless the order only reduced the position and
nothing rested. `ConsumeEvents` applies maker fills in order.

**Prices.** Reporters post `price, confidence, publish_time` into the board.
Rejected: non-positive price, confidence above 1% of price, publish time not
after the last or more than 2 s ahead, and a move above
`min(0.5% + 0.1% * seconds since the last post, 10%)`. A price older than
10 s is stale: its market only accepts orders that reduce a position, and
holders cannot request withdrawals.

**Spread rule.** Allowed leverage falls linearly with confidence:
`leverage = max(1, max_leverage * (100 - confidence_bps) / 100)` where
`confidence_bps = confidence * 10000 / price` (at most 100). The initial
margin is `max(market imr, ceil(10000 / leverage))` bps.

**Checkpoint.** `BeginCheckpoint` requires every market's ring to be empty,
locks matching and cancels, and sets each market's `ckpt_remaining` to the
number of its slots that changed or hold a position. Anyone then sends
`CheckpointUser` for each such account: it writes `ckpt_id`,
`ckpt_limit = withdraw_debited_total + free collateral` (signed; free is
`min(equity - initial margin, collateral)`, and only its negative part
counts while a held price is stale) and `ckpt_deposits`, and commits the
account. `FinishCheckpoint` requires every `ckpt_remaining` to be zero,
unlocks, and commits the board, each market and the `Checkpoint` last.
Checkpoint ids and book epochs carry the clock so neither repeats after a
rollup reset.

**Withdrawal.** `RequestWithdrawal` needs only the wallet signature: it
checks health after the debit, debits collateral, raises
`ticket.requested_total` and `withdraw_debited_total`, and commits the
ticket with a post-commit action that calls `PayWithdrawal` on L1 (escrow
`["balance", checkpoint, 255]` under the delegation program, authority the
checkpoint PDA, 120,000 CU). `PayWithdrawal` is permissionless and
re-callable. It pays

```
min(ticket.requested_total, user.ckpt_limit + receipt.deposited_total - user.ckpt_deposits)
  - receipt.paid_total
```

into the owner's associated token account only, and refuses while the
user's committed `ckpt_id` is above the committed `Checkpoint.complete_id`.

## Invariants

1. Only `Deposit` and `PayWithdrawal` move USDC. Nothing about a balance
   depends on book pages or the ring except through the epoch rule.
2. A payout never exceeds what the last complete checkpoint vouched for plus
   deposits since, and `paid_total <= requested_total`.
3. Conservation: vault = sum over users of (unpaid requested withdrawals +
   collateral + uncredited deposits - undebited tickets + unrealised PnL)
   + fees accrued. `runtime_property.rs` checks this, and that no user's
   claim goes negative, after every step of seeded random histories with
   resets.
4. After a reset the ticket (committed with every request) re-debits
   withdrawals the restored account forgot, before anything else runs.
5. A new book epoch voids every reservation and resting order made under
   older ones; `ReinitBook` refuses while maker fills are unconsumed.

## Measurements (LiteSVM, local mode)

| Instruction | CU |
| --- | --- |
| PlaceOrder resting, no fill | 6,999 |
| PlaceOrder, 1 fill | 8,252 |
| PlaceOrder, 2 fills | 10,465 |
| PlaceOrder, 4 fills | 15,090 |
| ConsumeEvents, 1 event | 1,911 |
| ConsumeEvents, 8 events | 9,297 |
| PayWithdrawal | 4,223 and 5,723 in two runs (the owner's ATA bump search varies with the key) |
| FinishCheckpoint, 1 market | 1,186 |

Local mode makes no Magic program CPIs, so `CheckpointUser`,
`FinishCheckpoint` and `RequestWithdrawal` cost more in the rollup; that is
not measured here. Release binary: 119,056 bytes
(`target/deploy/equinox_v2.so`).

## Known gaps and assumptions

* Commits are assumed to land on L1 in the order they were scheduled within
  a checkpoint, with `Checkpoint` last. If a reset drops a checkpoint after
  some user records landed, those users carry a newer state than the
  markets they traded with (their counterparties are rolled back). The
  payout cap still bounds each user by its own record, but the books of the
  two sides can disagree until part 2 adds a reconciliation path.
* Whether ephemeral accounts survive a rollup restart is unknown; the epoch
  rule makes either outcome safe for balances, at the cost of resting
  orders.
* What MagicBlock does with a post-commit action that fails (for example an
  unfunded escrow) is unknown; `PayWithdrawal` can always be sent again by
  anyone.
* `commit_frequency_ms` is `u32::MAX`: the program commits explicitly.
* `InitExchange` is first-come: deploy and initialise in one script.
* Negative collateral (bad debt) is possible from price moves; nothing
  liquidates yet.

## Part 2 adds

* Liquidation at maintenance margin, insurance fund (`Exchange.insurance_balance`)
  and bad-debt socialisation.
* Funding (`Market._funding_reserved`, `Position.funding_index`).
* LP vault, trading sessions, close paths and the undelegate callback
  (delegation program discriminator `[196, 28, 41, 206, 48, 37, 51, 167]`).
* The withdrawal fee (`Exchange.withdraw_fee`) charged to cover the L1
  action.
* TS client, v2 crank (consume events, checkpoints, price posts), devnet
  scripts.
* Opcodes 19-31.
