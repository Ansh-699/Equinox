<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="public/brand/equinox-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="public/brand/equinox-light.png">
    <img src="public/brand/equinox-light.png" alt="Equinox logo" width="160">
  </picture>
</p>

<h1 align="center">Equinox</h1>

<p align="center">
  Perpetual futures on tokenized assets at rollup speed.<br>
  Orders match in a <b>MagicBlock</b> Ephemeral Rollup, prices are verified on <b>Solana</b>, and USDC never leaves the Solana vault.
</p>

<p align="center">
  <a href="https://equinox.ansht.workers.dev"><b>Open the app</b> <sup>↗</sup></a> ·
  <a href="https://equinox.ansht.workers.dev/v2"><b>Trade on v2</b> <sup>↗</sup></a> ·
  <a href="https://equinox-docs.ansht.workers.dev/"><b>Demo and docs</b> <sup>↗</sup></a> ·
  <a href="docs/architecture.md">Architecture <sup>→</sup></a> ·
  <a href="docs/status/current.md">Devnet status <sup>→</sup></a>
</p>

<p align="center">
  <img alt="Solana devnet" src="https://img.shields.io/badge/Solana-devnet-9945FF">
  <img alt="MagicBlock Ephemeral Rollup" src="https://img.shields.io/badge/MagicBlock-Ephemeral%20Rollup-111">
  <img alt="Pyth" src="https://img.shields.io/badge/Pyth-Lazer-7142CF">
  <img alt="PreStocks" src="https://img.shields.io/badge/PreStocks-pre--IPO-5A4FCF">
  <img alt="Meteora" src="https://img.shields.io/badge/Meteora-DBC%20%C2%B7%20DAMM%20v2-F54B00">
</p>

## v2: one vault, cross margin (built 1 to 8 Dec 2026)

A second exchange program runs beside the original one and is live at
[`/v2`](https://equinox.ansht.workers.dev/v2). It keeps one USDC vault for the
whole exchange and one cross-margin account per trader across every market,
and its order book exists only in the rollup. Design, measured cost and the
runbook are in [`docs/v2`](docs/v2/architecture.md).

| | v1 (`/trade`) | v2 (`/v2`) |
|---|---|---|
| **Margin** | isolated, one seat per market | one account margins all four markets |
| **Smallest order** | one whole share | 0.01 share |
| **Accounts committed to Solana** | 27 per market per commit | 7 per checkpoint of the whole exchange with one active trader |
| **Wallet prompts per order** | none after one signed message (in-app trading key) | none after one approval (a session key that can place and cancel, never withdraw) |
| **Markets** | TSLA, OPENAI, ANTHROPIC | OpenAI, Anthropic, SpaceX, Tesla, all priced by the Equinox Index |

Measured on the live site on 8 Dec 2026 with a brand-new wallet
(`SITE=https://equinox.ansht.workers.dev/v2 node scripts/e2e/v2.mts`):

| Step | Time |
|---|---|
| Test funds from the faucet | under 4 s |
| Open the trading account, then deposit (Solana) | 0.9 s each |
| Market order filled in the rollup, from a browser in India | 0.16 s |
| The same kind of order from a server beside the rollup | 5 to 35 ms |
| Order and cancel with one-click trading | 0.17 s and 0.15 s, no wallet prompt |
| Withdrawal requested, then paid on Solana | 0.3 s, then about 5 s |
| Whole journey, new wallet to paid withdrawal | 22.7 s |

A commit costs 0.001 SOL per account after its first 25 (measured); the
numbers and how they were taken are in [`docs/v2/cost.md`](docs/v2/cost.md).

## At a glance

The rest of this page describes v1, which keeps running unchanged.

| | |
|---|---|
| **Order lands in a rollup block** | 10 ms blocks; median 8 ms, 99% under 20 ms (measured at the market maker, beside the rollup) |
| **Click to order visible in the book** (from India) | ~180 ms; the round trip is ~120 ms, almost all network |
| **Settled on Solana L1** | at the next keeper commit, every 6 hours (trading pauses ~1.2 s), or with a withdrawal; a rollup confirmation is not L1 finality |
| **Wallet prompts** | one, to derive the trading key; everything after signs silently |
| **Markets** | TSLA-PERP (Pyth) · OPENAI-, ANTHROPIC-PERP (PreStocks). SPACEX-PERP is hidden on v1 until its relist and trades on v2 |
| **Accounts delegated per market** | 27: core, 18 book pages, 4 seat shards, 4 event shards |
| **Rollup cost** | ~90k CU per requote, ~53k CU per taker order |

## What you can do

| | |
|---|---|
| **Trade** | Market and limit perp orders (IOC, post-only, reduce-only) on a live price-time order book, with isolated margin per market and one-click close. |
| **Pre-IPO** | Trade OpenAI and Anthropic perps priced from PreStocks tokens, or buy a basket (e.g. *AI labs*) in one click. |
| **Launch** | Create stock-themed tokens on Meteora Dynamic Bonding Curves priced in USDC, trade them on the Pulse board, and graduate them to DAMM v2. A graduated pool can price a new perp. |
| **Account** | Connect a Solana wallet or Privy, claim test funds, deposit, watch positions and every rollup transaction live, and withdraw to your wallet. |

## How it works

```mermaid
flowchart LR
  APP["Equinox app<br/>trading key signs"] -- "orders<br/>10 ms blocks" --> ER["MagicBlock rollup<br/>order books, seats,<br/>matching, risk"]
  ER -- "commits" --> L1["Solana<br/>Equinox program,<br/>USDC vault,<br/>oracle snapshots"]
  APP -- "deposits,<br/>withdrawals" --> L1
  MM["Market maker<br/>quotes, keeper,<br/>reporter"] -- "quotes" --> ER
  MM -- "price posts" --> L1
  PRE["PreStocks"] --> MM
  IDX["Equinox Index<br/>CoinGecko, every issuer"] --> MM
  MET["Meteora pools"] --> MM
  PYTH["Pyth Lazer"] --> API["Market API"]
  API -- "verified price" --> L1
```

- **Fast path in the rollup.** Each market's 27 execution accounts are delegated to MagicBlock, so placing, cancelling and matching orders, margin checks, funding and liquidation run in 10 ms rollup blocks.
- **Safe state on Solana.** The USDC vault and the verified price snapshots never leave L1. The keeper commits the rollup's state back to Solana every 6 hours (trading pauses ~1.2 s); a withdrawal commits its own seat shard.
- **Custody by receipt.** Money moves in through an inbox (deposit 60 on L1, claim 61 in the rollup) and out through an outbox (risk-checked request 62 in the rollup, claim 63 on L1 that pays only the seat owner).
- **Two price paths, one snapshot.** TSLA uses Ed25519-verified Pyth Lazer updates. Pre-IPO and launched tokens use a named reporter bounded by the program to 0.5% + 0.1% per second (max 10%) per post.
- **One price from every issuer.** The [Equinox Index](services/index/README.md) reads every issuer's token for a company from CoinGecko, drops stale and outlying prints, and publishes a capped volume-weighted median with its spread and age. SPACEX-PERP is priced by it; the reporter stops instead of posting a degraded or stale index.

### Built from 1 Dec 2026

For the Solana Foundation and CoinGecko hackathons:

- **The v2 exchange** (`programs/equinox-v2`, 108 tests including a seeded solvency property test): one vault, cross-margin accounts, a rollup-only book, a global checkpoint, withdrawals requested in the rollup and paid on Solana, a two-sided funding crank, partial liquidation with insurance, an LP vault and scoped trading sessions. With it: the TypeScript client (`clients/equinox-v2`), the crank (`services/keeper-v2`), the terminal at `/v2` with one-click trading, the v2 faucet in the market API, and the live check `scripts/e2e/v2.mts`.
- **The Equinox Index** service and dashboard (`services/index`), the reporter's index source, the maker standing down while a price walks in or its source is stale, the terminal's source label and index spread.
- **Operations**: a keeper that remembers its last commit across restarts and commits every 6 hours instead of 30 minutes (the measured burn was 27 x 0.001 SOL per market per commit), a status that reports what landed instead of `running: true`, and health alerts.

Market halt, close-only and teardown (opcodes 68 to 73) were written in October on another branch and only ported in this window; they are not part of the hackathon entry.

### One order, end to end

```mermaid
sequenceDiagram
  actor T as Trader
  participant A as Equinox app
  participant R as MagicBlock rollup
  participant M as Market maker
  T->>A: Place order
  A->>A: sign with the trading key (local, no popup)
  A->>R: sendTransaction
  R->>R: fresh price? margin? match price-time, write fills
  R-->>A: executed in a 10 ms block
  R-->>A: websocket push (zstd): book and seat
  A-->>T: toast with time and explorer link
  M->>R: requote in place
```

The [docs site](https://equinox-docs.ansht.workers.dev) walks through every flow with diagrams: onboarding, the market account layout, order states, pricing, funding and liquidation, commits, withdrawals, baskets, the launchpad, the market-maker service and the trust model.

## Sponsors and integrations

| | Role in Equinox | What users get |
|---|---|---|
| **MagicBlock** | Runs each market's delegated order book, seats and events in an Ephemeral Rollup; commits back to Solana. | Millisecond orders and a live book. |
| **Pyth** | Signed TSLA equity price, verified on L1 before it updates the snapshot. | TSLA perp pricing with session-aware order checks. |
| **PreStocks** | Token and issuer-mark data; its tokens anchor the two reporter-priced perps (OpenAI, Anthropic). | Pre-IPO perps, price comparisons, baskets. |
| **Meteora** | Dynamic Bonding Curves for launches, DAMM v2 pools after graduation. | Launch and trade a token; a graduated pool can price a perp. |
| **Privy** | Sign-in and wallet path alongside Solana wallet adapters. | Wallet access that authorizes the trading key. |

## Quick start

Requires Node **24.10+** and npm **11.19+**.

```bash
npm install
npm run dev          # http://localhost:3000
```

The UI renders without credentials; sign-in and trading need the values in [`.env.example`](.env.example) in an untracked `.env.local`. Never put a private RPC key or server secret in a `NEXT_PUBLIC_` variable. Local development talks to the **devnet** deployment; it doesn't start a validator or a rollup.

### First devnet trade

On v2: open [`/v2`](https://equinox.ansht.workers.dev/v2) with a Solana wallet on devnet, press **Get test funds**, **Open trading account** and **Deposit**, then trade; **Enable** under the order button turns on one-click trading.

On v1:

1. Open [`/trade`](https://equinox.ansht.workers.dev/trade) and connect a wallet.
2. Press **Start trading**: sign once to derive the trading key; the app claims test funds, opens your seat and deposits.
3. Choose a side and size and place the order. Watch it land in the book and in the live transaction feed.
4. Close from the position card, or withdraw test USDC back to your wallet.

## Commands

```bash
npm run dev              # Next.js development server
npm run lint             # ESLint
npm test                 # unit tests (frontend, client)
npm run test:browser     # Playwright browser suite
npm run check:secrets    # scan tracked files and bundles for secret patterns
npm run build:vinext     # production build for Cloudflare Workers
npm run deploy:vinext    # REBUILDS, then deploys the app; to ship a build you checked, see docs/v2/runbook.md
npx wrangler deploy --config docs-site/wrangler.jsonc   # deploy the docs site
```

| Check | Command |
|---|---|
| Market API tests | `cd workers && npx vitest run` |
| Program tests (needs `target/deploy/equinox.so`) | `cargo test --manifest-path programs/equinox/Cargo.toml` |
| Market-maker tests | `cd services/market-maker && cargo test` |
| Script tests | `node --test scripts/*.test.mjs` |
| Index service tests | `cd services/index && node --test "test/*.test.ts"` |
| Live end-to-end against production | `npx tsx scripts/e2e/{onboarding,deposit,far-order,close-position,preipo,basket}.mts` |
| The same for v2 (new wallet, faucet to paid withdrawal) | `SITE=https://equinox.ansht.workers.dev/v2 node scripts/e2e/v2.mts` |
| v2 program tests (needs `target/deploy/equinox_v2.so`) | `cargo test -p equinox-v2 --features runtime-tests` |

## Repository map

| Path | Owns |
|---|---|
| [`app/`, `features/`, `components/`, `lib/`](app/README.md) | Next.js routes, terminal UI, landing page, wallet and trading flows. |
| [`programs/equinox/`](programs/equinox/README.md) | Pinocchio Solana program: markets, matching, risk, custody, rollup lifecycle. |
| [`clients/equinox/`](clients/equinox/README.md) | TypeScript instruction builders, PDA derivation, decoders, ABI fixtures. |
| [`programs/equinox-v2/`](programs/equinox-v2/README.md) | The v2 program: one vault, cross-margin accounts, rollup-only book, checkpoints, funding, liquidation, LP vault, sessions. |
| `clients/equinox-v2/`, `services/keeper-v2/`, `features/v2/` | The v2 client, its crank (prices, fills, funding, liquidations, checkpoints) and the `/v2` terminal. |
| [`workers/`](workers/README.md) | Market API on Cloudflare Workers and D1: oracle refresh, candles, status, faucet, launches. |
| [`services/market-maker/`](services/market-maker/README.md) | Rust service: quoting, price reporters, keeper jobs, candles, transaction stream. |
| [`services/index/`](services/index/README.md) | Equinox Index: one price per company from every issuer's token (CoinGecko), API and dashboard. |
| [`docs-site/`](docs-site/public/index.html) | The docs website with end-to-end diagrams (static, its own Worker). |
| [`config/`](config/equinox-deployment.json) | Devnet deployment manifest: the source of truth for markets and addresses. |
| [`scripts/`](scripts/list-market.sh) | Operator tooling: list markets, name keepers and reporters, end-to-end checks. |
| [`docs/`](docs/README.md) | Architecture, operations and current devnet status. |

## Devnet deployment

| | |
|---|---|
| Equinox program | `8Ucdsd3ejSEFFTpUivfK84eZv2q6aAe83A9zwSBcxFZ` |
| Equinox v2 program | `CyMyBKkjLAxMQ83keByHf1K8WFWf8DvR2qLmFKCjuyNZ` (keeper-v2 and its quote bot run on the same VM as the market maker) |
| Rollup | MagicBlock `devnet-as` (Singapore) |
| App · docs · market API | [equinox.ansht.workers.dev](https://equinox.ansht.workers.dev) · [equinox-docs.ansht.workers.dev](https://equinox-docs.ansht.workers.dev) · Cloudflare Workers |
| Market-maker service | Azure VM, Singapore (~2 ms from the rollup) |
| Market cores, oracle snapshots, USDC mint | [`config/equinox-deployment.json`](config/equinox-deployment.json) |

New markets go into the manifest (via [`scripts/list-market.sh`](scripts/list-market.sh)), never into hard-coded selectors; the app and the service both read it.
