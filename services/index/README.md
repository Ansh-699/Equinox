# Equinox Index

One price per company, built from every issuer's token for that company.

SpaceX, Anthropic and OpenAI trade on chain through several tokenized-stock
and pre-IPO wrappers: xStocks, bStocks, Ondo, Robinhood, Backpack, Republic,
PreStocks, Tessera and others. Each one is a different legal claim with its own
liquidity, and any one of them can print a bad price. A perp that reads one of
them inherits that risk. Elsewhere, one bad print from a single source
liquidated 484 traders. Equinox delisted SPACEX-PERP in October because its
only source had no SpaceX token.

This service reads every issuer at once, drops the stale and the outliers, and
publishes one price with its spread, its age and the issuers it used. Equinox's
price reporter posts it on chain for SPACEX-PERP.

Built from 1 Dec 2026 for the Solana Foundation and CoinGecko hackathons. All
code under `services/index`, and its use in the market maker, the health check
and the trading terminal, was written in that window.

## How the index is computed

For each company, `baskets.json` lists a **listed** basket (tokens backed by
listed shares) and a **locked** basket (pre-IPO wrappers and claims on locked
shares), each with a weight cap, a quorum and a maximum source age.

1. Drop issuers with no price, or whose CoinGecko `last_updated_at` is older
   than the basket's `maxAgeS`.
2. Multiply by the issuer's `unit` (tokens per share).
3. Reject outliers: further from the median than 3 scaled median absolute
   deviations and more than 1% away.
4. Take the volume-weighted median, no issuer weighing more than `weightCap`.
5. Fewer issuers than `quorum` marks the index **degraded**.

Each result carries `price`, `spread` (half the range of the issuers used),
`confidence` (the spread clamped to 0.9% of the price, because the Equinox
program refuses a confidence above 1%), `asOf` (the oldest issuer used),
`degraded`, its reasons, and every issuer with its weight or the reason it was
dropped.

Anthropic's PreStocks token is a claim on locked shares that converts 1:1 when
the lockup ends, about 27 May 2027. It trades about 30% below the listed
tokens. The Anthropic index tracks the locked claim and ramps linearly to the
listed basket over the last 30 days (`conversion` in `baskets.json`). The
dashboard shows the discount.

OpenAI has five pre-IPO wrappers between about $743 and $1,031. That spread is
real disagreement about different claims, so the index publishes it instead of
averaging it away.

Unverified: CoinGecko shows an all-time high of $1,408 for Anthropic PreStocks
against about $76 now. That is either a unit change or a bad print, so its
`unit` is flagged in `baskets.json` and on the dashboard.

## How CoinGecko API is used

- One batched [`/simple/price`](https://docs.coingecko.com/reference/simple-price)
  call per poll for every token in every basket (25 ids), with
  `vs_currencies=usd`, `include_24hr_vol=true` and `include_last_updated_at=true`.
  `usd` is the price, `usd_24h_vol` weights the median, `last_updated_at`
  decides staleness and `asOf`.
- `/search` and the `tokenized-pre-ipo-stocks` category were used once to find
  the ids in `baskets.json`.
- Plans: no key uses `https://api.coingecko.com/api/v3/` (keyless, about 5
  calls a minute per IP). `COINGECKO_API_KEY` alone is a demo key, sent as the
  `x-cg-demo-api-key` header to the same base. `COINGECKO_PLAN=pro` sends it as
  `x-cg-pro-api-key` to `https://pro-api.coingecko.com/api/v3/`. The key only
  travels in its header and is never logged.
- Polling defaults keep each plan inside its quota: 60 s keyless, 300 s demo
  (8,640 calls in 30 days against 10,000), 30 s pro.
- 429 and 5xx responses are retried with exponential backoff, honouring
  `Retry-After`. On failure the last prices are kept, they age, and the index
  turns degraded when they pass `maxAgeS`.
- Every page and response that shows CoinGecko data carries
  "Data by CoinGecko API" linked to coingecko.com.

## How Solana is used

- Equinox is a perp exchange on Solana devnet with its order book in a
  MagicBlock rollup. Each market has a 128-byte oracle snapshot on Solana
  (`programs/equinox/src/oracle_snapshot.rs`) that every order and risk check
  reads.
- The market maker's reporter (`services/market-maker/src/reporter.rs`, source
  `index`) reads this service and posts the price with `ReportPriceV3`
  (opcode 67). The program caps each move at 0.5% plus 0.1% a second (10% at
  most) and refuses prices older than 10 s or with a confidence above 1%.
- The reporter stops posting when the index is degraded or its `asOf` is too
  old. It never re-stamps stale data as fresh, so the market goes quiet
  instead of trading on a dead source, and the health check alerts.
- `src/onchain.ts` reads each market's snapshot over Solana RPC
  (`getAccountInfo`), so the API and dashboard show the index against the
  price the program trades on.

## Run

Node 24 or later, no dependencies to install.

```sh
cd services/index
node --test "test/*.test.ts"        # unit and HTTP tests
node src/server.ts                  # http://127.0.0.1:8787
```

Configuration is in `.env.example` (every variable is optional). For a
service, `deploy/equinox-index.service` is a systemd unit, and
`deploy/Caddyfile.snippet` routes `/v1/index*` and `/index` on the market
maker's host to it, which is where the terminal looks
(`NEXT_PUBLIC_EQUINOX_INDEX_URL`).

## API

| Route | Returns |
|---|---|
| `GET /v1/index` | every company: price, spread, confidence, asOf, ageS, degraded, on-chain price |
| `GET /v1/index/:symbol` | one company (`SPACEX` or `SPACEX-PERP`), with both baskets and every issuer |
| `GET /v1/index/:symbol?inject=<id>:<factor>` | the same, with one token's price multiplied: a replayed bad print. The live index is untouched |
| `GET /v1/index/:symbol/history` | the last `INDEX_HISTORY` polls: index, spread, asOf, degraded, on-chain price |
| `GET /healthz` | 200 while CoinGecko answered within three polls, else 503 |
| `GET /`, `GET /index` | the dashboard |

Data by [CoinGecko API](https://www.coingecko.com/en/api).
