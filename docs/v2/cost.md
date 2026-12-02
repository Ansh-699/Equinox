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
| Program deposit | 1.2964 (255,032 B) | **0.9150** (179,952 B) | before: `docs/research/mainnet-cost-teardown.md` on the index lane, d5dc698; after: measured binary, rent RPC |
| Accounts per market on L1 | 27 | **1** (`Market`, 256 B) | account lists |
| Market rent on L1 | 0.3849 | **0.0020** | before: same research doc; after: rent RPC |
| Book accounts per market | on L1, inside the 27 | 9 ephemeral, rollup only | design |
| Book rent | inside the 0.3849 | **0.0029**, refunded by `CloseBooks` | formula `(len + 60) * 32`: 8 × 10,184 B + 9,920 B = 2,941,824 lamports; refund unmeasured (spike a) |
| Delegations per market | 27 | **1** | account lists |
| Delegation deposit per market | 0.06 to 0.09, not refunded | about 0.0025, not refunded | per-account figure measured on v1 (0.0023 to 0.0028); unmeasured on v2 |
| Commits per checkpoint | 27 per market | 2 + markets + changed users | design; see below |
| Commit fees per day | 0.118 per market, measured on v1 at one checkpoint per 30 min | unmeasured; formula below | |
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

A checkpoint commits the board, the `Checkpoint`, every open market and
every account that changed since the last one. A withdrawal commits the
ticket once and runs one post-commit action. keeper-v2 starts a checkpoint
only when something changed and a withdrawal waits, the cadence passed, or
the unchecked notional crossed its threshold; an idle exchange commits
nothing.

Commit fee per day, at 0.001 SOL per committed account:

```
(2 + markets + changed users per checkpoint) * checkpoints per day * 0.001 SOL
+ withdrawals per day * 0.001 SOL (+ the action's fee, unmeasured)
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

## Latency and fees on a real rollup: unmeasured

* `scripts/v2/local-e2e.mjs` runs the whole flow on a local base validator
  plus a local MagicBlock ephemeral validator and records each step's
  latency and fee. It did not run here: ephemeral-validator 2.0.3
  (installed, `@magicblock-labs/ephemeral-validator`) exits with
  `LedgerAppender ... Disk quota exceeded` (exit 3) at start-up, because it
  needs more than the roughly 4 GB left under this machine's 6,272 MiB
  per-user `/tmp` quota, and its burst also killed the base validator's
  RocksDB. The root disk had 2.8 GB free and `/dev/shm` is RAM with swap
  already full, so neither was used. Smaller `[engine.ledger] size-limit`
  and `[engine.blockstore] superblock` settings did not help. On a machine
  with about 8 GB free it should run as written (runbook, "Local rollup").
* For scale only: from this machine the median `getSlot` round trip was
  0.238 s to `devnet-as.magicblock.app` and 0.229 s to
  `api.devnet.solana.com` (5 calls each, 2026-12-03). That is network
  distance, not transaction latency.
