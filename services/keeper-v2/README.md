# keeper-v2

The crank for [`programs/equinox-v2`](../../programs/equinox-v2/README.md).
One loop against the rollup endpoint, each tick:

1. **Prices.** For each configured market, read `GET {INDEX_URL}/v1/index/:symbol`
   (only `price`, `confidence`, `asOf` and `degraded` are used) and post it
   with `PostPrice`, unless it is degraded, older than `maxQuoteAgeSeconds`
   or wider than 1%. A jump larger than the program's move cap
   (0.5% + 0.1%/s, at most 10%) is followed in capped steps.
2. **Fills.** `ConsumeEvents` for every market with unconsumed fills, passing
   the makers named in the ring.
3. **Funding.** `UpdateFunding` every `FUNDING_INTERVAL_SECONDS` while the
   price is fresh, with the pending fills consumed in the same transaction.
4. **Liquidations.** Accounts under maintenance at the index price, worst
   first, get `Liquidate` with the LP vault as backstop. The program triggers
   on the median of book mid, index and last trade, so an account it refuses
   rests for a minute.
5. **Checkpoint.** Begin when something changed and a withdrawal waits, the
   cadence (`CHECKPOINT_CADENCE_SECONDS`) passed, or the unchecked notional
   reached `CHECKPOINT_NOTIONAL_AT_RISK`; then `CheckpointUser` for every
   account that needs it (including slots of closed markets), then finish.
   A checkpoint found running is resumed.

`GET 127.0.0.1:$STATUS_PORT/status` reports, per job, the last landed
signature, its age in seconds, and failure counts; it answers 503 when the
price job has not landed in 30 s.

## Why TypeScript on node

It reuses `clients/equinox-v2` (decoders, PDAs, builders, all checked against
the Rust fixtures) and `@solana/kit`, both already in the repository, and
runs with node's built-in type stripping: no build step, no new crate, no
new dependency. The work is I/O-bound, so Rust would buy nothing here. All
decisions are pure functions in `src/decide.ts` with unit tests; the program
re-checks every one of them.

## Run

```sh
ER_RPC_URL=https://devnet-as.magicblock.app \
VALIDATOR=<rollup validator identity> \
KEEPER_KEYPAIR=~/.config/solana/equinox-v2-keeper.json \
INDEX_URL=http://127.0.0.1:8788 \
MARKETS_JSON='[{"index":0,"symbol":"SOL-PERP","scale":1000000,"maxQuoteAgeSeconds":5}]' \
node services/keeper-v2/src/keeper.ts          # decides and logs, sends nothing
# ...same with --send to sign and send
```

| Variable | Default | Meaning |
| --- | --- | --- |
| `ER_RPC_URL` | `http://127.0.0.1:7799` | rollup RPC |
| `VALIDATOR` | unset (local mode) | adds commit tails to checkpoint transactions |
| `KEEPER_KEYPAIR` | `~/.config/solana/id.json` | the exchange's keeper and a reporter; needs its own user account to receive liquidation rewards |
| `INDEX_URL` | unset (no price posts) | index service base URL |
| `MARKETS_JSON` | `[]` | `{index, symbol, scale, maxQuoteAgeSeconds}` per market; `scale` is quote atoms per lot at price 1.0 |
| `TICK_MS` | 1000 | loop period |
| `FUNDING_INTERVAL_SECONDS` | 60 | funding crank period |
| `CHECKPOINT_CADENCE_SECONDS` | 1800 | longest gap between checkpoints while anything changed; each checkpoint costs 0.001 SOL per committed account (docs/v2/cost.md) |
| `CHECKPOINT_NOTIONAL_AT_RISK` | 1e12 | unchecked notional (quote atoms) that forces a checkpoint |
| `STATUS_PORT` | 8787 | status endpoint |

`npx vitest run services/keeper-v2` runs the tests.

## Unverified

* That the rollup endpoint answers `getProgramAccounts` for delegated user
  accounts; the keeper finds users that way.
* Latency and fees against a real rollup: see `docs/v2/cost.md`.
