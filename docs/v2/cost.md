# Equinox v2 cost: before and after

"Before" is the v1 (v3-engine) mainnet build. "After" is `programs/equinox-v2`
at this commit. Every number says where it came from. **Unmeasured** means
nobody has run it yet; the formula is given so the run can check it.

Rent prices were read on 2026-12-03 with `getMinimumBalanceForRentExemption`
(read-only): mainnet charges 5,080 lamports per byte including the 128-byte
header, devnet 2,575.

## Summary (mainnet SOL)

| | Before (v1) | After (v2) | Source |
| --- | --- | --- | --- |
| Program deposit | 1.2964 (255,032 B) | **0.9176** (180,448 B) | before: `docs/research/mainnet-cost-teardown.md` on the index lane, d5dc698; after: measured binary, rent RPC |
| Accounts per market on L1 | 27 | **1** (`Market`, 256 B) | account lists |
| Market rent on L1 | 0.3849 | **0.0020** | before: same research doc; after: rent RPC |
| Book accounts per market | on L1, inside the 27 | 9 ephemeral, rollup only | design |
| Book rent | inside the 0.3849 | **0.0029**, refunded by `CloseBooks` | formula `(len + 60) * 32`: 8 × 10,184 B + 9,920 B = 2,941,824 lamports; refund unmeasured (spike a) |
| Delegations per market | 27 | **1** | account lists |
| Delegation deposit per market | 0.06 to 0.09, not refunded | about 0.0025, not refunded | per-account figure measured on v1 (0.0023 to 0.0028); unmeasured on v2 |
| Commits per checkpoint | 27 per market | 2 + markets + changed users | design; see below |
| Commit fees per day | 0.118 per market, measured on v1 at one checkpoint per 30 min | commits sponsored so far, 6,000 lamports per withdrawal action (measured on devnet); formula below | |
| Can a market be closed for its rent? | only after the teardown opcodes (68 to 72) | yes: `CloseBooks` + `CloseMarket` | |

## One-off setup (mainnet, rent RPC)

| Account | Bytes | SOL | Comes back? |
| --- | --- | --- | --- |
| `Exchange` | 424 | 0.00280 | no close path |
| USDC vault | 165 | 0.00149 | no close path |
| `PriceBoard` (delegated) | 3,600 | 0.01894 | no close path |
| `Checkpoint` (delegated) | 80 | 0.00106 | no close path |
| `LpConfig` | 576 | 0.00358 | no close path |
| insurance, LP vault (user accounts, delegated) | 2 × 640 | 0.00780 | no close path |
| **Total** | | **0.0357** | plus about 0.0025 delegation deposit for each of the 4 delegated accounts (unmeasured on v2) |

## Per trader (mainnet, rent RPC)

| Account | Bytes | SOL |
| --- | --- | --- |
| `UserAccount` (delegated) | 640 | 0.00390 |
| `Receipt` | 96 | 0.00114 |
| `WithdrawTicket` (delegated) | 80 | 0.00106 |
| **Total rent** | | **0.0061**, all returned by `ReleaseAccount` + `CloseAccount` |
| Delegation deposits | 2 accounts | about 0.005, sunk (unmeasured on v2) |
| `TradingSession` (optional) | 104 | 0.00118, returned by `CloseSession` |

v1 has two 84-byte receipts per trader per market, closed only by the
teardown opcode 72; v2 has one receipt per trader for every market.

## Running cost: commits

MagicBlock charges per committed account. With a delegated fee payer the
first 25 commits per account are free, then each committed account costs
1,000,000 lamports (0.001 SOL). That figure is measured: on Dec 2 2026 every
one of v1's 27 keeper commits per cycle charged its market core exactly
1,000,000 lamports in the rollup, and nothing else charged it between
cycles. The pinned `magicblock-delegation-program-api` crate still carries a
100,000-lamport constant; the validator does not charge that. v2's
`Checkpoint` PDA is the fee payer.

**The fee payer must hold lamports in the rollup.** `InitSingletons` leaves
the `Checkpoint` PDA with exactly its rent there (535,600 lamports on
devnet), and the rollup refuses any charge that would take it below that
(`InsufficientFundsForRent` on the payer's account index). The first
`RequestWithdrawal` on devnet hit exactly this. `scripts/v2/fund-payer.mjs`
tops the payer up through the ephemeral SPL token program on L1; 0.02 SOL
landed in the rollup 911 ms after the L1 transaction confirmed.

Measured on devnet on Dec 8 2026 (validator `MAS1Dt9q...`), payer balance
read before and after:

| Event | Payer balance change | Fee vault change |
| --- | --- | --- |
| one `RequestWithdrawal` (commit of the ticket + one post-commit action) | -6,000 lamports | +6,000 |
| a full checkpoint (begin, 2 changed users, finish) | 0 | 0 |

So at this stage the commits were sponsored (nothing charged) and the 6,000
lamports are the post-commit action.

**The 1,000,000-lamport charge starts after 25 commits of an account**,
measured on v2 on Dec 8 2026. 27 withdrawals of 0.01 USDC in a row by one
trader each committed the same ticket (which two earlier withdrawals had
already committed). The payer paid 6,000 lamports for each of the first 23,
then 1,006,000 for each of the last 4 (1,000,000 commit + 6,000 action): the
26th to 28th commits of that ticket. All 27 payouts reached L1
(requested = paid = 101.27 USDC). Four keeper checkpoints earlier the same
day (9 user commits) charged nothing.

What that means for v2's running cost, once each account is past its 25:

- every withdrawal costs the exchange 0.001006 SOL (commit + action);
- every checkpoint costs 0.001 SOL for each account it commits: the board,
  the `Checkpoint`, each open market and each changed user. With 4 markets
  and a quiet hour, that is about 0.006 SOL plus 0.001 per active trader.

The free 25 are per account, so a new trader's first withdrawals and the
first checkpoints after a market lists are free. Keep the payer funded with
`fund-payer.mjs`; after this run it held 16,343,600 lamports (about 16
charged commits).

A checkpoint commits the board, the `Checkpoint`, every open market and
every account that changed since the last one. A withdrawal commits the
ticket once and runs one post-commit action. keeper-v2 starts a checkpoint
only when something changed and a withdrawal waits, the cadence passed, or
the unchecked notional crossed its threshold; an idle exchange commits
nothing.

Commit fee per day, at 0.001 SOL per committed account:

```
(2 + markets + changed users per checkpoint) * checkpoints per day * 0.001 SOL
+ withdrawals per day * (0.001 SOL commit + 0.000006 SOL action)
```

| Cadence while busy | 1 market, 10 active users | 4 markets, 50 active users |
| --- | --- | --- |
| every 60 s | 13 x 1,440 x 0.001 = 18.7 SOL/day | 56 x 1,440 x 0.001 = 80.6 SOL/day |
| every 5 min | 3.7 SOL/day | 16.1 SOL/day |
| every 30 min (keeper default) | 0.62 SOL/day | 2.7 SOL/day |
| every 6 h | 0.052 SOL/day | 0.22 SOL/day |

The keeper defaults to 30 minutes. Withdrawals do not wait for the cadence,
because a pending withdrawal starts a checkpoint by itself, so a slower
cadence only widens how much profit waits for the next checkpoint. For
comparison, v1 at 30 minutes committed 27 accounts per market: 27 x 48 x
0.001 = 1.30 SOL per market per day, which matches the measured burn.

## Compute (measured, LiteSVM, local mode)

From `cargo test -p equinox-v2 --features runtime-tests --test runtime_cu -- --nocapture`.
Rollup mode adds the delegation and commit CPIs, which LiteSVM does not run.

| Instruction | CU |
| --- | --- |
| Deposit | 1,773 |
| PlaceOrder, rests | 6,013 |
| PlaceOrder, 1 fill | 8,896 |
| PlaceOrder via session key | 7,752 |
| CancelOrder | 4,047 |
| ConsumeEvents, 1 event | 2,247 |
| UpdateFunding | 3,489 |
| Liquidate | 21,225 |
| BeginCheckpoint / CheckpointUser / FinishCheckpoint | 968 / 3,841 / 1,199 |
| RequestWithdrawal / PayWithdrawal | 3,628 / 5,713 |
| LpDeposit / LpRequestRedeem | 3,952 / 1,236 |
| OpenSession / CloseSession | 3,251 / 379 |
| ReleaseAccount / CloseAccount | 1,621 / 3,918 |
| CloseBooks / CloseMarket | 26,272 / 597 |

## Latency and fees on the real devnet rollup (measured)

`scripts/v2/devnet-e2e.mjs` against the live exchange (program
`CyMyBKkj...`, rollup `devnet-as.magicblock.app`, validator `MAS1Dt9q...`),
two runs on Dec 8 2026 from this machine, L1 through `rpc.magicblock.app`.
Latency is send-to-confirmed. keeper-v2 ran alongside.

| Step | Where | Latency | Fee |
| --- | --- | --- | --- |
| OpenAccount (delegates 2 accounts) | L1 | 0.88 s | 5,000 |
| Account usable in the rollup after OpenAccount | ER | 0.08 to 0.27 s | |
| Deposit | L1 | 0.90 to 1.13 s | 5,000 |
| PlaceOrder, rests | ER | 0.17 to 0.53 s | 0 |
| PlaceOrder, fills | ER | 0.16 to 0.22 s | 0 |
| Maker's side of a fill (ConsumeEvents by keeper-v2) | ER | 2.7 to 3.8 s | 0 |
| RequestWithdrawal (commit + action) | ER | 0.15 to 0.16 s | 0 |
| Payout visible on L1 after the request | L1 | 1.1 to 1.5 s | 6,000 charged to the fee payer in the rollup |
| CreateBook, one page (rollup only) | ER | 0.17 to 0.22 s | 0 |
| ListMarket (delegates the market) | L1 | 1.1 to 1.2 s | 5,000 |

Everything in the rollup costs the user nothing. The taker's fill is
immediate; the maker's side waits for the next ConsumeEvents (the keeper's
tick, one second here), which is why it is the slowest rollup step.

## Spikes (devnet, Dec 8 2026)

* **(b) A failed post-commit action does not revert its commit.** Bob closed
  his L1 token account, requested a withdrawal, and the ticket still landed
  on L1 1.77 s later with the debit in place. Recovery as designed: recreate
  the token account and send `PayWithdrawal` (anyone can; it paid, 1,219 ms).
* **(a) Ephemeral books.** 4 markets x 8 pages + ring, 36 accounts of 10,184
  and 9,920 bytes, created in the rollup at 177 ms each with fee 0. The first
  recheck 0.1 h later found them all present and, on the market that
  traded, only the pages whose orders moved had changed. The 24 h recheck and
  the rollup-restart recheck are still to do
  (`spike-ephemeral.mjs --check --state ~/eqv2-books.json`).

## Local rollup: not run

`scripts/v2/local-e2e.mjs` is the same flow on a local base validator plus a
local MagicBlock ephemeral validator. It did not run here: ephemeral-validator
2.0.3 (`@magicblock-labs/ephemeral-validator`) exits with
`LedgerAppender ... Disk quota exceeded` (exit 3) at start-up, because it
needs more than the roughly 4 GB left under this machine's 6,272 MiB
per-user `/tmp` quota, and its burst also killed the base validator's
RocksDB. The devnet run above covers the same steps on the real validator.
