# Equinox status (2026-11-28)

The live state of the devnet deployment. The design is in
[`docs/architecture.md`](../architecture.md); earlier status history lives in
git (`git log -- docs/status`).

## Live on devnet

- **2026-12-08: v2 is live.** A second program,
  `CyMyBKkjLAxMQ83keByHf1K8WFWf8DvR2qLmFKCjuyNZ`, runs one vault with
  cross-margin accounts and a rollup-only book for four markets (OpenAI,
  Anthropic, SpaceX, Tesla, priced by the Equinox Index). The terminal is
  [`/v2`](https://equinox.ansht.workers.dev/v2); `equinox-keeper-v2` and
  `equinox-quote-bot-v2` run on the market-maker VM. A new wallet goes from
  the faucet to a withdrawal paid on Solana in 22.7 s
  (`scripts/e2e/v2.mts`, run against production). Design, measured cost and
  the runbook: [`docs/v2`](../v2/runbook.md). Everything below describes v1,
  which is unchanged.

- **2026-11-26 recovery.** The market-maker host died, taking the keeper key
  `7JuUhGG…` with it. The service runs on a new Azure host in
  `southeastasia` behind `api.ansht.in`. The market authority named a new
  keeper, `WFgD69Q6KGaDPxJxMHeHazUG5Lp3G4ey9HA4gyVcgdN`, on all three cores
  (opcode 64) and as reporter on OPENAI- and ANTHROPIC-PERP (opcode 66), and
  the market API got a new Pyth Pro key. All three markets quote, the reporters
  post and the keeper commits again.

- **Program** `8Ucdsd3ejSEFFTpUivfK84eZv2q6aAe83A9zwSBcxFZ`, deployed build
  recorded in `config/equinox-deployment.json`
  (`deployedArtifactSha256`). Rollup cost per order: replace ~90k CU, taker
  order ~53k CU.
- **Markets** (all delegated to MagicBlock `devnet-as`):
  TSLA-PERP (Pyth), OPENAI- and ANTHROPIC-PERP (PreStocks via the
  bounded reporter). Every market must also be registered with the market
  API (`scripts/preipo-market.sh` does it); otherwise the terminal cannot
  locate its book.
- **SPACEX-PERP is hidden from the v1 list** (Dec 8 2026) until its relist:
  revert the commit that removed its block from `config/equinox-deployment.json`,
  then it is priced by the Equinox
  Index (`services/index`, six issuers' SpaceX tokens on CoinGecko) through
  the reporter's `index` source. Its 27 accounts still exist and are
  delegated, and its core holds about 0.75 SOL in the rollup, but its keeper
  and reporter are still the lost key `7JuUhGG…`. `scripts/relist-market.sh
  SPACEX` (dry run by default) names `WFgD69…` on the core and runs one full
  commit; until then its price stays at the October snapshot.
- **Trading**: one wallet signature derives the in-app trading key; faucet,
  margin account, deposit (inbox 60/61), orders, position close and
  withdrawal (outbox 62/63) are then signed silently.
- **Market-maker service** (Singapore VM, `services/market-maker`): 20
  post-only rungs a side per market, keeper (commits, funding, liquidation
  scans) and the PreStocks/Meteora price reporter.
- **Launchpad**: Meteora DBC curves priced in USDC, Pulse view (new, final
  stretch, graduated), graduation to DAMM v2, perp listing via
  `scripts/list-market.sh … meteora`.
- **Frontend**: the order book streams zstd-compressed account pushes from
  the rollup (~100 KB/s per terminal) and renders at most every 50 ms;
  execution status comes from the market API (placed in
  `azure:southeastasia`).

## Operating note (2026-11-28)

The devnet keeper `WFgD69Q6KGaDPxJxMHeHazUG5Lp3G4ey9HA4gyVcgdN` pays Solana
fees and tops up each market core. MagicBlock then charges commit fees from
that core. A stale price and an empty book mean this key is empty, not that
the program is broken. The same outage happened on 27 Nov and cleared as soon
as the key was funded again.

Two different clocks:

- The program refuses a price older than 10 seconds (`V3_MAX_ORACLE_AGE_SECONDS`).
  OPENAI and ANTHROPIC are posted by the reporter and stay inside that window.
  TSLA uses Pyth. On a weekend Pyth's last print is the Friday close, the
  program rejects it, and the book stays empty until the US session reopens.
  That is the market calendar, not a failed keeper.
- The keeper's snapshot commit is the whole commit burn. Measured on 2 Dec in
  the rollup (`devnet-as`), sampling every core each minute from 18:53 to
  19:24 UTC: all three cores stayed flat until the 19:18 keeper cycle, then
  each dropped exactly 27,000,000 lamports. One cycle is 27 transactions (26
  child shards, then the core), each charging the core 0.001 SOL. Nothing
  else charged them, so the 30 second `commit_frequency_ms` set at delegation
  shows no cost here.

The burn is 0.027 SOL per market per keeper cycle, and the cycle interval
(`MM_COMMIT_EVERY_S`) is the only lever without a program upgrade: the core
cannot commit unless all 26 children are in the same snapshot
(`programs/equinox/src/magicblock.rs`). At 1800 s that is about 3.9 SOL/day
for three markets; at 21600 s (6 h, now the code default) about 0.32 SOL/day.
Slowing it does not slow withdrawals, which commit their own seat shard, and
does not touch prices, which the reporter and the Pyth refresh post directly.
The periodic commit is a recovery checkpoint for the rest of the rollup state.

The keeper also remembers when its last cycle landed (`MM_KEEPER_STATE_DIR`,
reported as `lastCommitLandedAt`), so a restart no longer commits again 20 s
later, which cost 0.027 SOL per market per restart.

This note used to blame a 30 s MagicBlock auto-commit and say not to change
`MM_COMMIT_EVERY_S`. The 2 Dec measurement shows that was wrong. For the
record, on 28 Nov at 14:16 UTC the keeper held 5.80 SOL and each core
received 0.3 SOL roughly every 5.5 hours at the 1800 s cadence.

- **Latency, measured (2026-11-28).** 554 market-maker transactions sampled from
  `/v1/mm/stream` over 100 s, from a bot about 2 ms from the rollup: send to the
  rollup's "processed" push p50 3 ms, p99 6 ms; send to the rollup block that holds it
  (10 ms slots) p50 8 ms, p90 17 ms, p99 20 ms, max 21 ms. A browser adds its own
  round trip: about 77 ms to the rollup RPC from India on a kept-alive connection, so a
  click to a confirmed order is roughly 110-130 ms. Those are rollup confirmations;
  settlement to Solana L1 happens at the next keeper commit (every 6 hours) or
  with the trader's own withdrawal, which commits its seat shard.

## Checks

| What | Command |
| --- | --- |
| Unit tests (frontend, client) | `npm test` |
| Market API tests | `cd workers && npx vitest run` |
| Program tests (needs `target/deploy/equinox.so`) | `cargo test --manifest-path programs/equinox/Cargo.toml` |
| Market-maker tests | `cd services/market-maker && cargo test` |
| Script tests | `node --test scripts/*.test.mjs` |
| Live end-to-end (production) | `npx tsx scripts/e2e/{onboarding,deposit,far-order,close-position,preipo,basket}.mts`, `SITE=…/launch npx tsx scripts/e2e/launch.mts` |
| Index service tests | `cd services/index && node --test "test/*.test.ts"` |
| Index against on-chain prices (live, read only; `TRADE=1` adds a SPACEX-PERP order) | `node scripts/e2e/index-market.mts` |
| /v2 with a new wallet: faucet, account, deposit, trade, one-click, withdraw (`FUND=script` skips the faucet) | `SITE=https://equinox.ansht.workers.dev/v2 node scripts/e2e/v2.mts` |
| Health check (read only) | `node scripts/health-check.mjs` |
| Deployed program matches the build | `node scripts/verify-deployment.mjs` |
| Full lifecycle (setup → delegate → trade → commit → restore → withdraw) | `scripts/v3-e2e-run.sh <state-name>`; evidence of the 2026-09-23 run: `devnet-e2e-lifecycle-20260923.json` |
