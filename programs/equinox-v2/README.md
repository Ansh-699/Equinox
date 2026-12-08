# equinox-v2

The v2 on-chain engine core: one USDC vault, one cross-margin account per
user, order books that live only in the MagicBlock rollup, and payouts
bounded by a global checkpoint. Pinocchio, `no_std`, no allocator.

On top of that core: two-sided funding, permissionless partial liquidation
with an insurance fund and bad-debt cover, an LP vault that backstops
liquidations, scoped trading sessions, and close paths for every account.
The TypeScript client is `clients/equinox-v2`, the crank is
`services/keeper-v2`, and deploy scripts are in `scripts/v2`. Design notes:
`docs/v2/`.

## Build and test

```sh
# from the repository root
cargo build-sbf --manifest-path programs/equinox-v2/Cargo.toml \
  --features bpf-entrypoint --sbf-out-dir target/deploy
cargo test -p equinox-v2 --lib --test encodings                 # host tests
cargo test -p equinox-v2 --features runtime-tests               # LiteSVM, needs the .so
cargo test -p equinox-v2 --features runtime-tests --test runtime_cu -- --nocapture  # prints the CU table
DLP_SO=path/to/dlp.so cargo test -p equinox-v2 --features runtime-tests --test runtime_rollup  # rollup-mode delegation against the real delegation program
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
| `PriceBoard` | `"prices"` | 3,600 | delegated; 64 slots of 56 bytes |
| `Market` | `"market", index u16 LE` | 256 | delegated; sponsors its book accounts |
| book page | `"book", market, side u8, page u8` | 10,184 | rollup only (ephemeral) |
| fill ring | `"fills", market` | 9,920 | rollup only (ephemeral) |
| `LpConfig` | `"lp-config"` | 576 | L1 only; read in the rollup |
| `TradingSession` | `"session", owner, key` | 104 | L1 only; read in the rollup |
| insurance / LP vault | `UserAccount` of owner `fund_owner(kind)` = PDA `"insurance"` / `"lp-vault"` | 640 | delegated like any user |

Field-level layouts are in `src/state.rs` (`repr(C)`, sizes asserted at
compile time). Notable fields:

* `Receipt`: `deposited_total` (raised by every L1 deposit),
  `paid_total` (raised by every payout).
* `UserAccount`: `collateral i64`, `credited_deposits`,
  `withdraw_debited_total`, and the checkpoint record `ckpt_id`,
  `ckpt_limit`, `ckpt_deposits`, then 8 `Position` slots of 64 bytes
  (`market u16, flags, book_epoch u32, open_orders u32, base i64, entry i64,
  reserved_margin i64, funding_index i64, ckpt_seen u64, open_lots u64`),
  then `lp_shares`, `lp_redeem_shares`, `lp_redeem_at` and `flags`
  (`USER_DIRTY`: collateral moved outside the slots, so the next checkpoint
  must include the account).
* `Market`: `mode` (0 active, 1 reduce-only, 2 halted, 3 closing), `checkpoint_lock`,
  `book_kind`, `index`, `book_epoch`, `needs_count`, `ckpt_remaining`,
  initial/maintenance margin bps, `max_leverage`, tick, lot, open-interest
  cap and both sides, `order_sequence`, `events_pushed`, `events_consumed`,
  `fees_accrued`, `last_trade_price`, `funding_index`,
  `funding_updated_at`, `funding_premium_bps`.
* `Exchange.closed_markets`: bit `i` set once market `i` is closed.
* `Checkpoint`: `dirty_users` (accounts flagged `USER_DIRTY`) and
  `dirty_remaining` (still owed by the running checkpoint).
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
| 19 | UpdateFunding | rollup, anyone | exchange, market (w), price_board (w), bid pages x4, ask pages x4 | |
| 20 | OpenFund | L1, admin | admin (s,w), exchange, receipt (w), user (w), ticket (w), system, + delegation tails | kind u8 (0 insurance, 1 LP vault) |
| 21 | Liquidate | rollup, anyone | liquidator (s), exchange, checkpoint (w), price_board, market (w), ring (w), target user (w), target receipt, target ticket, liquidator user (w), insurance user (w), bid pages (w) x4, ask pages (w) x4, [LP vault user (w)] | |
| 22 | SetLpConfig | L1, admin | admin (s,w), exchange, lp_config (w), system | strategy [32], band_bps u16 (<= 1000), redeem_delay i64, market u16 (0xFFFF none), max_position u64 |
| 23 | LpDeposit | rollup | owner (s), exchange, user (w), receipt, ticket, LP vault user (w), price_board, checkpoint (w) | amount u64 |
| 24 | LpRequestRedeem | rollup | owner (s), exchange, user (w), receipt, ticket | shares u64 |
| 25 | LpRedeem | rollup | owner (s), exchange, lp_config, user (w), receipt, ticket, LP vault user (w), price_board, checkpoint (w) | |
| 26 | OpenSession | L1 | owner (s,w), session (w), system | key [32], expires_at i64 (at most 7 days ahead), actions u8 (1 place, 2 cancel) |
| 27 | CloseSession | L1 | owner (s,w), session (w) | |
| 28 | ReleaseAccount | rollup | owner (s), exchange, user (w), receipt, ticket (w), checkpoint (w), + magic_context, fee_vault, magic_program in rollup mode | |
| 29 | CloseAccount | L1 | owner (s,w), exchange, receipt (w), user (w), ticket (w), vault (w), vault_authority, owner_token (w), token_program | |
| 30 | CloseBooks | rollup, admin | admin (s,w), exchange, market (w), price_board (w), checkpoint (w), magic_vault, bid pages (w) x4, ask pages (w) x4, ring (w), + magic_context, fee_vault, magic_program in rollup mode | |
| 31 | CloseMarket | L1, admin | admin (s,w), exchange (w), market (w) | |
| - | undelegate callback | L1, delegation program | account (w), buffer (s), payer (s,w), system | `[196, 28, 41, 206, 48, 37, 51, 167]` + borsh seeds |

`PlaceOrder` and `CancelOrder` take one optional account after the pages:
the `TradingSession` of `(owner, signer)` or the `LpConfig` when the
signer is not the owner. The user account is named by its own `owner`
field, so a session key or the LP strategy can trade it.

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

**Funding.** `UpdateFunding` prices the market at the median of book mid,
index and last trade, takes the premium over the index in bps, clamps it to
+-100 bps per 8 h, and moves `funding_index` by
`index * premium * elapsed / (10000 * 28800)` (elapsed capped at 1 h,
scaled by 1e6). Both directions: when the premium is negative, shorts pay.
Positions settle `base * (index_now - index_entry) / 1e6` into collateral
on every fill (payers round up, receivers down; the vault keeps the dust),
and health counts unsettled funding. It refuses while fills wait in the
ring, so both sides of a trade are funded from the same index.

**Liquidation.** Anyone may liquidate an account whose equity, with the
market at that median price, is below maintenance margin. Its orders in the
market are cancelled and half its position (at least one lot) is closed
against book orders within `index +- maintenance/2`; the rest goes to the
LP vault at the band edge if it was passed and the vault stays at initial
margin. The fee is 1% of closed notional at the index, capped at what the
account still holds, half to the liquidator and half to insurance. An
account left flat with negative collateral is covered by insurance, then by
the vault's free collateral; any rest stays as a visible deficit. There is
no auto-deleveraging.

**LP vault.** A program-owned user account whose owner is an off-curve PDA,
so it can never withdraw. Deposits mint shares at NAV (equity over issued
shares; 1:1 when none are issued) from the depositor's free collateral.
Redemptions wait `redeem_delay` after the request, need a fresh price, and
pay at most the vault's free collateral. The configured strategy key may
place and cancel for the vault only within `band_bps` of the index and
under each market's `max_position` (gross position plus resting lots, so a
resting reducing order at the cap is refused too; reduce with IOC).

**Sessions.** The wallet opens `["session", owner, key]` for up to 7 days
with place and/or cancel rights. The PDA binds both keys. Nothing else
accepts a session: withdrawals and LP moves check the owner's signature.

**Closing.** An account that is flat, empty, clean and fully paid is
released from the rollup (`ReleaseAccount`: commit and undelegate the user
account and ticket), then `CloseAccount` on L1 pays back deposits the
rollup never credited and closes receipt, user account and ticket to the
owner. A market is halted, checkpointed with zero open interest, then
`CloseBooks` raises the epoch, closes the pages and ring (ephemeral close
refunds the market's sponsorship) and undelegates the market, and
`CloseMarket` closes it on L1 and sets its bit in `closed_markets`.
Checkpoints skip closed markets, and a checkpoint drops a user's slot of a
closed market.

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

From `runtime_cu.rs` (`--nocapture`):

| Instruction | CU |
| --- | --- |
| Deposit | 1,773 |
| PlaceOrder, rests | 6,013 |
| PlaceOrder, 1 fill | 8,896 |
| PlaceOrder via session, rests | 7,752 |
| CancelOrder | 4,047 |
| ConsumeEvents, 1 event | 2,247 |
| UpdateFunding | 3,489 |
| Liquidate (2 lots into the book, 3 to the vault) | 21,225 |
| BeginCheckpoint, 1 market | 968 |
| CheckpointUser, 1 slot | 3,841 |
| FinishCheckpoint, 1 market | 1,199 |
| RequestWithdrawal | 3,628 |
| PayWithdrawal | 5,713 |
| LpDeposit | 3,952 |
| LpRequestRedeem | 1,236 |
| OpenSession | 3,251 |
| CloseSession | 379 |
| ReleaseAccount | 1,621 |
| CloseAccount, pays back a deposit | 3,918 |
| CloseBooks, 8 pages and the ring | 26,272 |
| CloseMarket | 597 |

Earlier `runtime_orders` figures (part 1): resting 6,999, fills 1/2/4 at
8,252 / 10,465 / 15,090, ConsumeEvents 8 events 9,297. PayWithdrawal varies
by about 1,500 CU with the owner's ATA bump search.

Local mode makes no Magic program CPIs, so everything that commits or
undelegates (`CheckpointUser`, `FinishCheckpoint`, `RequestWithdrawal`,
`ReleaseAccount`, `CloseBooks`) costs more in the rollup; that is
unmeasured. Release binary: 179,952 bytes (`target/deploy/equinox_v2.so`),
up from 119,056 for part 1.

## Known gaps and assumptions

* Commits are assumed to land on L1 in the order they were scheduled within
  a checkpoint, with `Checkpoint` last. If a reset drops a checkpoint after
  some user records landed, those users carry a newer state than the
  markets they traded with (their counterparties are rolled back). The
  payout cap still bounds each user by its own record, but the books of the
  two sides can disagree; there is no automatic reconciliation path.
* Whether ephemeral accounts survive a rollup restart is unknown; the epoch
  rule makes either outcome safe for balances, at the cost of resting
  orders.
* What MagicBlock does with a post-commit action that fails (for example an
  unfunded escrow) is unknown; `PayWithdrawal` can always be sent again by
  anyone.
* `commit_frequency_ms` is `u32::MAX`: the program commits explicitly.
* `InitExchange` is first-come: deploy and initialise in one script.
* Bad debt beyond insurance and the LP vault's free collateral stays on
  the account; there is no auto-deleveraging or socialised loss.
* `Exchange.withdraw_fee` and `insurance_balance` are reserved and unused:
  the L1 payout action is paid from the checkpoint escrow, and insurance is
  a user account.
* A released account cannot be delegated again: release is the first step
  of closing.
