# Equinox v2 runbook

Every script in `scripts/v2/` prints what it would send and sends nothing
unless given `--send`. Run each command once without `--send`, read the
output, then repeat it with `--send`. Common options: `--l1 devnet|localnet|<url>`,
`--er er-devnet|er-local|<url>`, `--keypair <path>` (default
`~/.config/solana/id.json`), `--validator <rollup identity>` (rollup mode;
without it everything runs in local mode).

The devnet rollup used below is `https://devnet-as.magicblock.app`; its
identity is whatever `getIdentity` returns there
(`MAS1Dt9qreoRMQ14YQuhg8UTZMMzDdKhmkZMECCzk57` on 2026-12-03):

```sh
curl -s https://devnet-as.magicblock.app -H 'content-type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"getIdentity"}'
```

## Deploy

```sh
npm run build:equinox-v2                      # target/deploy/equinox_v2.so
node scripts/v2/deploy.mjs --l1 devnet        # size, rent, payer balance, the exact command
node scripts/v2/deploy.mjs --l1 devnet --send
```

The program keypair stays outside the repository at
`~/.config/solana/equinox-v2-program.json`; the program id is
`CyMyBKkjLAxMQ83keByHf1K8WFWf8DvR2qLmFKCjuyNZ`. The 179,952-byte build locks
0.464 SOL on devnet and 0.915 SOL on mainnet (cost.md). A first deploy also
holds a write buffer of about the same size until it completes; a failed
deploy leaves it to recover with `solana program close --buffers`.

## Initialise the exchange

`InitExchange` is first-come, so run this straight after the deploy:

```sh
node scripts/v2/init-exchange.mjs --l1 devnet --mint <USDC mint> \
  --validator MAS1Dt9qreoRMQ14YQuhg8UTZMMzDdKhmkZMECCzk57 \
  --keeper <keeper key> --reporter <reporter key> --send
```

This sends `InitExchange`, `InitSingletons` (creates and delegates the
checkpoint and the price board), `SetRoles`, and `OpenFund` for insurance
and the LP vault. The LP strategy is set later with `SetLpConfig`.

The script can be run again after a failure: every step whose account
already exists is skipped. The public devnet RPC rate-limits (HTTP 429) a
burst like this; `--l1 https://rpc.magicblock.app/devnet` did not.

**Then fund the commit fee payer.** The `Checkpoint` PDA pays for commits
and starts with only its rent in the rollup, so the first charge (a
withdrawal's 6,000-lamport action fee, later the per-commit fee) is refused
with `InsufficientFundsForRent`:

```sh
node scripts/v2/fund-payer.mjs --l1 devnet --sol 0.05 --send
```

Watch the payer's rollup balance (cost.md, "Running cost: commits") and top
it up before it nears its rent plus a day's fees.

## List a market

1. Describe it in a JSON file like `scripts/v2/markets.example.json` (the four
   devnet markets are in `markets.devnet.json`)
   (`index`, `symbol`, `tick`, `lot`, `imrBps`, `mmrBps`, `maxLeverage`,
   `maxOpenInterest`; `0` means no cap).
2. Create it on L1 (it is delegated in the same transaction):
   ```sh
   node scripts/v2/list-markets.mjs --markets markets.json --validator <identity> --send
   ```
3. Check the delegation, read-only. Every line must say `delegated` and
   `present`; the rollup clones an account on first use, so give it a few
   seconds:
   ```sh
   node scripts/v2/delegate.mjs --markets markets.json
   ```
   There is no separate delegate step: the program delegates each account
   when it creates it.
4. Create its book in the rollup (8 pages and a fill ring, sponsored by the
   market) and set it active:
   ```sh
   node scripts/v2/init-books.mjs --markets markets.json --send
   ```
5. Add it to the keeper's `MARKETS_JSON` and restart the keeper.

## Run the keeper

See `services/keeper-v2/README.md`. Devnet:

```sh
ER_RPC_URL=https://devnet-as.magicblock.app VALIDATOR=<identity> \
KEEPER_KEYPAIR=<keeper keypair> INDEX_URL=<index service URL> \
MARKETS_JSON='[{"index":0,"symbol":"SOL-PERP","scale":1000000,"maxQuoteAgeSeconds":5}]' \
node services/keeper-v2/src/keeper.ts --send
curl -s 127.0.0.1:8787/status    # 200 while prices land, 503 after 30 s without one
```

The keeper's own wallet also needs an opened user account
(`OpenAccount`) to receive liquidation rewards.

## Checkpoint

The keeper checkpoints on its own: when something changed and a
withdrawal waits, every `CHECKPOINT_CADENCE_SECONDS` while anything
changed, or when the unchecked notional passes
`CHECKPOINT_NOTIONAL_AT_RISK`. Pick the cadence from the commit-fee table
in cost.md; the default is 30 minutes.

To force one now, run the keeper once with a zero cadence and stop it after
`/status` shows a fresh `finishCheckpoint`:

```sh
CHECKPOINT_CADENCE_SECONDS=0 ... node services/keeper-v2/src/keeper.ts --send
```

A checkpoint found half done (begun, not finished) is resumed: the keeper
sends `CheckpointUser` for the accounts still owed and then finishes.
Checkpoints refuse to begin while fills are unconsumed; the keeper consumes
them first.

## Recover from a rollup reset

Signs: the rollup's slot goes backwards (`spike-ephemeral.mjs --check`
says so), accounts read older than what the keeper last saw, or book
pages are missing.

1. Stop the keeper and the market maker.
2. See what survived, read-only:
   ```sh
   node scripts/v2/delegate.mjs --markets markets.json
   node scripts/v2/spike-ephemeral.mjs --check --markets markets.json
   ```
3. Move every market to a new book epoch and recreate missing pages, with
   the keeper key. `ReinitBook` voids every order and reservation from
   older epochs; it refuses while maker fills are unconsumed, in which case
   start the keeper for one tick first.
   ```sh
   node scripts/v2/init-books.mjs --markets markets.json --reinit --keypair <keeper keypair> --send
   ```
   `SetMarket` at the end of that script needs the admin key: rerun without
   `--reinit` as the admin if the keeper is not the admin.
4. Start the keeper. It resumes or starts a checkpoint; each account's first
   rollup touch re-debits withdrawals its committed ticket has.
5. Withdrawals whose L1 payout did not happen can be paid by anyone,
   once per ticket:
   ```sh
   node scripts/v2/pay-withdrawal.mjs --owner <wallet> --mint <mint> --send
   ```
6. Known limit (architecture.md): if the reset dropped a checkpoint after
   some user records landed, those users hold newer state than their
   counterparties. Payouts stay capped per user; reconcile by hand before
   reopening.

## Close a v2 market or account

Market (admin key):

```sh
node scripts/v2/close.mjs mode <index> 3 --markets markets.json --send   # Closing: no new orders
#   ...positions go to zero; the keeper checkpoints...
node scripts/v2/spike-ephemeral.mjs --refund --index <index> --validator <identity> --send
#   CloseBooks: pages and ring close, their sponsorship returns to the market,
#   the market is committed and undelegated; prints the refund
node scripts/v2/close.mjs market <index> --send                          # L1: the market's rent back
```

`close.mjs books <index>` is the same `CloseBooks` without the refund
report.

Account (trader key; flat, no orders, nothing owed):

```sh
node scripts/v2/close.mjs release --validator <identity> --send   # rollup: commit and undelegate
node scripts/v2/close.mjs account --mint <mint> --send            # L1: uncredited deposits and all rent back
```

## Close the v1 markets

v1 markets are closed with the index lane's teardown opcodes 68 to 72 and
its script `scripts/v3-teardown.ts` (branch `overhaul/v2-index`; bundle it
as its header says). Per market, with `V3_LIFECYCLE_STATE_PATH` pointing at
the market's state file:

```sh
node v3-teardown.mjs ledger                 # SOL held before
node v3-teardown.mjs mode 1 --rollup        # close-only: reduce-only orders, withdrawals continue
#   ...traders close and withdraw...
node v3-teardown.mjs mode 2 --rollup        # halted
node v3-teardown.mjs settle                 # settle flat seats, losers first
node scripts/v3-sharded-commit.mjs undelegate   # back to L1 (burns the delegation deposit)
node v3-teardown.mjs fees all
node v3-teardown.mjs insurance all
node v3-teardown.mjs close-market           # closes the market; vault leftovers and rent to the authority
node v3-teardown.mjs close-receipts <trader keypair>   # each trader, for their receipts
node v3-teardown.mjs close-lookup           # twice: deactivate, then close after cool-down
node v3-teardown.mjs ledger                 # SOL held after
```

Then point traders at v2: they deposit again there. Nothing migrates
balances between v1 and v2 on chain.

## Spikes (devnet, spend SOL, user-run)

(a) Ephemeral books over time and restarts:

```sh
node scripts/v2/spike-ephemeral.mjs --record --markets markets.json --state ~/eqv2-books.json
# 24 h later, and again after any rollup restart:
node scripts/v2/spike-ephemeral.mjs --check  --markets markets.json --state ~/eqv2-books.json
```

The 10 MiB size ceiling is from the validator source; only a program can
create an ephemeral account, so it is not probed.

(b) A post-commit action that fails (a trader with an open delegated
account and free collateral, who closes their L1 token account first):

```sh
node scripts/v2/spike-failed-action.mjs --mint <mint> --amount 1000000 \
  --keypair <trader keypair> --validator <identity> [--sink <token account>] --send
```

It prints whether the commit landed although the payout failed (on devnet it
did land, 1.8 s later: the debit stands). Then recreate the token account and
send `pay-withdrawal.mjs`; that recovery worked.

An end-to-end run on devnet, with keeper-v2 running and the payer funded:

```sh
node scripts/v2/devnet-e2e.mjs --send --l1 https://rpc.magicblock.app/devnet
```

It needs the keypairs `eqv2-mint-authority`, `eqv2-alice` and `eqv2-bob`
under `~/.config/solana`, tops up their SOL and test USDC itself, trades one
market and withdraws, and writes each step's latency to `--out`.

## Local rollup

Both validators ship in the `@magicblock-labs/ephemeral-validator` npm
package (2.0.3 here):

```sh
mb-test-validator --reset --ledger /path/ledger \
  --bpf-program CyMyBKkjLAxMQ83keByHf1K8WFWf8DvR2qLmFKCjuyNZ target/deploy/equinox_v2.so
ephemeral-validator --remotes http://127.0.0.1:8899 --remotes ws://127.0.0.1:8900 -l 127.0.0.1:7799
node scripts/v2/local-e2e.mjs --send --out /tmp/equinox-v2-e2e.json
```

`local-e2e.mjs` creates a mint and two funded traders, lists a market,
trades, checkpoints and withdraws, and writes every step's latency and fee.
The ephemeral validator needs several GB of free disk at start-up (cost.md
explains the failed attempt on the dev machine).

## Trading app (`/v2`)

`app/v2/page.tsx` renders `features/v2/v2-terminal.tsx`: live book and account
from the rollup (1 s) and L1 (4 s), signed with the wallet the app already
uses. Endpoints and markets are in `features/v2/config.ts`.

- Orders and deposits are on everywhere except production builds. Set
  `NEXT_PUBLIC_EQV2_WRITES=true` at build time to enable them there.
- Margin estimates mirror `risk::initial_margin_bps`: the market rate, or
  1 / leverage, where leverage shrinks as the index confidence widens (up to
  1x at 1% of the price). Wide confidence therefore needs more free collateral.
- In-app faucet: `POST /v1/faucet` on the market API with `"program": "v2"`
  mints 1,000 v2 test USDC once a day per wallet (claims are counted apart from
  v1 as `v2:<wallet>`), plus 0.05 SOL to wallets under 0.02 SOL while the
  faucet key holds more than 0.2 SOL. To turn it on:
  `npx wrangler secret put EQV2_FAUCET_KEYPAIR_JSON` (the
  `eqv2-mint-authority` keypair, EEDijs5mSdfjwwtgpL3352V784SWv95JUNpwcevKo5h7;
  fund it with SOL for token-account rent), deploy the worker, then build the
  app with `NEXT_PUBLIC_EQV2_FAUCET=true` to show "Get test funds". Keep the
  flag off until the worker is deployed: an older worker ignores `program` and
  would send v1 USDC. Checked locally Dec 8 2026 against devnet: 1,000 USDC
  landed, the second claim got 429.
- Test funds: `node scripts/v2/fund-wallet.mjs --to <address> --sol 0.05 --usdc 1000 --send`.
- One-click trading (`features/v2/session.ts`): Enable sends OpenSession on L1
  (one wallet prompt, 24 h, place and cancel only). The key is generated
  non-extractable and lives in memory, so a reload ends it; the next Enable
  also closes the orphaned session and returns its rent. Measured on devnet
  Dec 8 2026: OpenSession 1.0 s, visible in the rollup about 2 s later, then
  PlaceOrder 0.33 s and CancelOrder 0.17 s signed by a key holding no lamports
  (fee 0).
- Liquidity: `node scripts/v2/quote-bot.mjs --keypair ~/.config/solana/eqv2-alice.json --send`
  keeps a post-only bid and ask (`--notional` dollars each, `--spread-bps`) on every market.

### Browser test

Opt-in, runs against live devnet. Needs keeper-v2, the quote bot and the
operator keys above. Build or run the app with
`NEXT_PUBLIC_E2E_TEST_MODE=1 NEXT_PUBLIC_EQV2_WRITES=true` (use `next dev`;
the test-mode session bypass is off in production builds), then:

```sh
EQV2_APP_URL=http://127.0.0.1:4173 npx playwright test -c playwright.v2.config.ts
```

It uses test wallet 3, because wallets 0 to 2 become durable-nonce accounts in
the v1 specs and a nonce account cannot pay the System transfer that opens an
account.

## Production (devnet, since Dec 8 2026)

| Piece | Where | Notes |
| --- | --- | --- |
| Site (`/v2` and v1) | Cloudflare Worker `equinox` | built from `main`; see "Deploying the site" |
| Market API (faucet, v1 index) | Cloudflare Worker `stockstream-market-api` | `cd workers && npx wrangler deploy -c wrangler.jsonc --env ""` |
| keeper-v2, quote bot | `138.91.41.33`: `equinox-keeper-v2`, `equinox-quote-bot-v2` | code in `/opt/equinox-v2` (a `git archive`), status `curl 127.0.0.1:8791/status` |

GitHub's `Deploy` workflow skips itself until the repository has the three
Cloudflare secrets it names, so a push to `main` deploys nothing.

### Deploying the site

`vinext-cloudflare deploy` (`npm run deploy:vinext`) **rebuilds the app**
unless it is given `--skip-build`. A rebuild sees only what is in the
project directory at that moment: on Dec 8 one ran without the Privy app id
and without the `/v2` flags and shipped `/v2` read-only with Privy off. So:

1. The `/v2` flags live in `.env.production` (tracked). The Privy app id
   lives in the untracked `.env`/`.env.local` of the main checkout; a build
   in another worktree needs them linked in for the build.
2. Build, then check the build before it goes anywhere:
   `grep -o 'writes:[^,]*,faucet:[^,]*' dist/client/_next/static/chunks/v2-terminal-*.js`
   must print `writes:!0,faucet:!0`, and
   `grep -rl '{}.NEXT_PUBLIC_PRIVY_APP_ID' dist/client` must print nothing.
3. Upload exactly that build:
   `npx vinext-cloudflare deploy --config dist/server/wrangler.json --skip-build`.
4. `SITE=https://equinox.ansht.workers.dev/v2 node scripts/e2e/v2.mts`
   runs the whole flow with a new wallet (faucet, account, deposit, trade,
   one-click, withdrawal paid on L1).

Roll back with `npx wrangler rollback <version-id> --name equinox` (the
last v1-only version is `52dfdee0-5ac4-44ee-b5c0-479364b96bec`) or, for the
market API, `npx wrangler rollback <version-id> -c wrangler.jsonc --env ""`
in `workers/` (before the v2 faucet: `28afc763-cb5c-4c84-90d4-a803ba52d054`).

### Keeping it running

- **Commit fee payer.** With the quote bot running, the keeper checkpoints
  every 30 minutes and each checkpoint commits 7 accounts; past the free
  25 commits per account that is 0.007 SOL a checkpoint, about 0.34 SOL a
  day. If the `Checkpoint` PDA cannot pay, a checkpoint cannot finish and
  every market stays locked. Watch it with `node .scratch/payer.mjs`-style
  reads of the PDA's lamports in the rollup and top it up with
  `scripts/v2/fund-payer.mjs --sol <n> --send`. A longer
  `CHECKPOINT_CADENCE_SECONDS` in `/etc/stockstream/keeper-v2.env` cuts the
  burn in proportion.
- **v2 faucet key** `EEDijs5mSdfjwwtgpL3352V784SWv95JUNpwcevKo5h7`: each new
  wallet costs it about 0.0508 SOL; under 0.07 SOL it sends USDC only.
- **RPC.** The market API's `SOLANA_RPC_URL` is
  `https://rpc.magicblock.app/devnet`. `GET /v1/v3/markets/<core>?domain=l1`
  uses only that RPC and `?domain=er` only the rollup, which tells a
  rate-limited L1 RPC from a rollup problem (for a delegated market the
  `l1` answer is a 404 by design: its accounts belong to the delegation
  program there).
