# Equinox market maker

An always-on Rust service for the V3 markets listed in
[`config/equinox-deployment.json`](../../config/equinox-deployment.json).
It replaced a Cloudflare Durable Object that could not sustain the quoting
tick rate. The service runs market-making, optional keeper jobs, and price
reporters for PreStocks-, Meteora- or Equinox Index-priced markets in one process.

For each market with funded maker and taker seats, a tick:
- reads the maker's own resting orders from the rollup book;
- replaces only the rungs that drifted, with an atomic `ReplaceOrder`, so a level is never empty;
- re-sizes two settled rungs, so the book keeps moving;
- has a taker seat cross the touch with 1–2 lots, so fills print.

Every transaction is timed from send to the rollup's `signatureSubscribe`
"processed" push. The bot pauses when that market's price session is closed:
the program refuses new orders then. With `MM_KEEPER_KEYPAIR` set, the
same process also commits shards, updates funding, scans liquidations, and
posts reporter prices where the manifest calls for them.

## Where to run it

In **Singapore**, next to the `devnet-as` validator. Latency is dominated by
the network: about 4 ms from Singapore versus about 80 ms from India.

- DigitalOcean: `SGP1`.
- Azure: `Southeast Asia`.

The smallest VM is enough: 1 vCPU and 1 GB RAM.

## Build and test

```bash
cargo test                                   # quote logic + byte parity with clients/equinox
cargo build --release                        # target/release/equinox-market-maker
# or, from the repository root:
docker build -f services/market-maker/Dockerfile -t stockstream-mm .
```

`tests/fixtures/encoding.json` comes from the TypeScript client. Regenerate it
after an ABI change with
`npx tsx services/market-maker/tests/fixtures/generate.mts`.

## Deploy on a VM (systemd)

```bash
# 1. Binary and a service user
sudo install -m 755 target/release/equinox-market-maker /usr/local/bin/
sudo useradd --system --no-create-home stockstream

# 2. Keys (the bots' own keypairs; never the market authority) and config
sudo install -d -m 750 -o root -g equinox /etc/stockstream
sudo install -m 640 -o root -g equinox mm-maker.json mm-taker.json /etc/stockstream/
sudo install -m 600 deploy/mm.env.example /etc/stockstream/mm.env   # then edit MM_REGION etc.

# 3. Service
sudo install -m 644 deploy/stockstream-mm.service /etc/systemd/system/
sudo systemctl daemon-reload && sudo systemctl enable --now stockstream-mm
journalctl -u stockstream-mm -f
curl -s localhost:8080/v1/mm/status | head -c 300
```

With Docker instead (the image runs as uid 10001, which must be able to read the keys):

```bash
sudo chown 10001 /etc/stockstream/mm-maker.json /etc/stockstream/mm-taker.json
sudo chmod 751 /etc/stockstream   # let uid 10001 reach the key files
docker run -d --restart=always --name stockstream-mm -p 127.0.0.1:8080:8080 \
  -v /etc/stockstream:/etc/stockstream:ro --env-file /etc/stockstream/mm.env \
  -e MM_STATUS_ADDR=0.0.0.0:8080 stockstream-mm
```

## Status for the terminal (HTTPS)

The terminal receives completed transactions from `/v1/mm/stream` (SSE)
and polls `/v1/mm/status` every five seconds for backfill. Serve the
service over HTTPS and point the frontend at it directly; proxying each
browser through the Worker would spend Worker requests.

1. Install Caddy.
2. Copy `deploy/Caddyfile` to `/etc/caddy/Caddyfile` and replace the host with
   `<vm-ip-with-dashes>.sslip.io`, for example `203-0-113-5.sslip.io`. It
   resolves to the VM, so there's no domain to buy, and Caddy gets a Let's
   Encrypt certificate automatically.
3. Open ports 80 and 443 (keep 8080 closed).
4. Set the frontend build variable, then redeploy:
   ```
   NEXT_PUBLIC_MM_STATUS_URL=https://203-0-113-5.sslip.io/v1/mm/status
   ```
5. Optional: set the Worker variable `MM_STATUS_URL` to the same URL, so
   `GET /v1/mm/status` on the market API keeps working as a fallback.

## Configuration

| Variable | Default | |
|---|---|---|
| `MM_MAKER_KEYPAIR`, `MM_TAKER_KEYPAIR` | required | paths to solana-keygen JSON files; each key must already own a seat in the market |
| `MM_KEEPER_KEYPAIR` | unset | the core's keeper key; turns on commits, funding and liquidation (see Keeper) |
| `MM_COMMIT_EVERY_S`, `MM_FUNDING_EVERY_S` | `21600`, `3600` | each commit cycle costs the core 0.027 SOL in the rollup (27 x 0.001) |
| `MM_KEEPER_STATE_DIR` | `MM_DATA_DIR` (`/var/lib/stockstream`) | `keeper-<SYMBOL>.last-commit` holds the last landed commit, so a restart waits out the interval (status: `lastCommitLandedAt`) |
| `MM_CORE_MIN_SOL`, `MM_CORE_TOPUP_SOL` | `0.05`, `0.3` | top up a core's rollup balance (commit fees) from the keeper key |
| `EQUINOX_INDEX_URL`, `MM_INDEX_MAX_AGE_S` | `http://127.0.0.1:8787`, `600` | `index` markets read [`services/index`](../index) and stop posting while it is degraded or its `asOf` is older than the limit |
| `MAGICBLOCK_RPC_URL` | deployment `magicBlock.rpc` | rollup RPC and websocket |
| `MARKET_API_URL` | the Equinox Worker | permissionless Pyth snapshot refresh when the rollup price is older than 6 s |
| `MM_STATUS_ADDR` | `0.0.0.0:8080` | status server (`/v1/mm/status`, `/healthz`) |
| `MM_REGION` | unset | label shown in the terminal |
| `MM_TICK_MS` | `400` | pause between ticks |
| `EQUINOX_DEPLOYMENT` | compiled-in `config/equinox-deployment.json` | another market |

Stopping the service is safe: quotes expire on their own within 60 s.

## Keeper

With `MM_KEEPER_KEYPAIR` set, the same process also runs the market's keeper
jobs (`src/keeper.rs`), signed by a key the market authority names on the core:

```sh
node scripts/v3-set-keeper.mjs <keeper-pubkey>   # opcode 64; `clear` revokes it
```

The program lets that key fund, liquidate and commit-only snapshot, nothing
else (no custody, no risk settings, no undelegation). Fund it with ~1 devnet
SOL for rollup fees.

- **Commit** every `MM_COMMIT_EVERY_S`: the 26 child shards, then the core.
  Trading pauses while the snapshot is open (~1.4 s from Singapore), so the
  maker stands down. Commits are paid by the core through the validator's
  magic fee vault, which lifts MagicBlock's 10-commits-per-delegation cap.
  Every 10 minutes the service checks each core's rollup balance and, below
  `MM_CORE_MIN_SOL` (0.05), sends `MM_CORE_TOPUP_SOL` (0.3) from the keeper key
  (`src/topup.rs`); `node scripts/v3-topup-core.mjs 1` does it by hand.
  A failed commit closes its snapshot (opcode 65) so trading continues;
  `node scripts/v3-set-keeper.mjs abort-snapshot` does the same by hand.
- **Funding** every `MM_FUNDING_EVERY_S`: moves the accumulator by the book's
  premium over the oracle (the program only lets it rise and caps the step).
- **Liquidation** every 3 s: re-scores every seat with the program's own risk
  code (the `equinox` crate is a path dependency) and liquidates the ones
  under maintenance margin.

The status JSON reports `running` only while the maker has ticked in the last
30 s, and `healthy` with `healthReasons`: a reporter market whose last price
post landed on chain more than 120 s ago (or never, two minutes after start),
or whose source stopped. `scripts/health-check.mjs` checks the same from
outside, plus wallet balances, snapshot, source and commit ages; run it every
minute with `deploy/equinox-health.timer` and set `ALERT_WEBHOOK` (plain text,
an ntfy topic works) in `/etc/stockstream/health.env`.

The status JSON gains a `keeper` object (commits, last sequence, pause length,
funding steps, liquidations, errors).

## Reporter

Markets whose `oracle.kind` is `prestocks`, `meteora` or `index` get a price
reporter signed by the keeper key (opcode 67). An `index` market
(`{"kind": "index", "symbol": "SPACEX"}`, optional `url` and `maxAgeS`) reads
`GET /v1/index/SPACEX` and posts its price with the index's confidence clamped
to 0.9% of the price (the program refuses above 1%). It posts nothing while
the index is degraded or its `asOf` is too old: the reason is in the status as
`stopped`, and the on-chain price ages until the health check alerts.

The status `reporter` object reports `source`, `sourceAsOf` and `sourceAgeS`,
`indexSpread`, `onchainAgeS`, and `lastLandedAt` / `lastLandedSignature`: when
the on-chain snapshot last carried a post's publish time, which proves it
landed (`lastPostedAt` is only the attempt).

On reporter-priced markets the maker stands down (cancels its orders and
stops quoting) while the reporter's source is stopped, or while the on-chain
price is more than 0.5% from the reporter's target and is still being walked
in under the program's move cap: quotes at a price the market has already left
only get picked off. The reason is in the status as `markets.<SYMBOL>.standingDown`.
