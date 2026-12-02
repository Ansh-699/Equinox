#!/usr/bin/env bash
# Relists a V3 market whose accounts still exist and are delegated (SPACEX-PERP,
# dropped in dd41af3): names the current keeper as keeper (opcode 64) and
# reporter (opcode 66) on its core in the rollup, then runs one full commit
# signed by the market authority so the core on Solana carries the new reporter
# (ReportPriceV3 checks the reporter there). No new rent: the core pays the
# commit's 27 x 0.001 SOL from its rollup balance.
#
# Dry run by default: prints the core's current keys and the commands.
#   scripts/relist-market.sh SPACEX              # dry run
#   scripts/relist-market.sh SPACEX --execute    # signs with ~/.config/solana/id.json
# EQUINOX_KEEPER overrides the key (default: the live keeper).
set -euo pipefail
cd "$(dirname "$0")/.."
symbol="${1:?usage: scripts/relist-market.sh <SYMBOL> [--execute]}"
execute="${2:-}"
keeper="${EQUINOX_KEEPER:-WFgD69Q6KGaDPxJxMHeHazUG5Lp3G4ey9HA4gyVcgdN}"
state="${EQUINOX_STATE_DIR:-$HOME/.local/state/stockstream}/preipo-$(echo "$symbol" | tr A-Z a-z)-state.json"
[ -f "$state" ] || { echo "no lifecycle state at $state" >&2; exit 1; }

node --input-type=module - "$state" "$symbol-PERP" "$keeper" <<'JS'
import fs from "node:fs";
const ALPHABET = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
const base58 = (bytes) => {
  let n = BigInt(`0x${Buffer.from(bytes).toString("hex") || "0"}`), out = "";
  while (n > 0n) { out = ALPHABET[Number(n % 58n)] + out; n /= 58n; }
  return "1".repeat(bytes.findIndex((b) => b !== 0) === -1 ? bytes.length : bytes.findIndex((b) => b !== 0)) + out;
};
const [statePath, symbol, keeper] = process.argv.slice(2);
const state = JSON.parse(fs.readFileSync(statePath, "utf8"));
const market = JSON.parse(fs.readFileSync("config/equinox-deployment.json", "utf8")).markets.find((m) => m.symbol === symbol);
if (!market) throw new Error(`${symbol} is not in config/equinox-deployment.json: restore its block first`);
if (market.core !== state.core) throw new Error(`state core ${state.core} != config core ${market.core}`);
const rollup = process.env.MAGICBLOCK_RPC_URL ?? "https://devnet-as.magicblock.app";
const body = await (await fetch(rollup, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "getAccountInfo", params: [state.core, { encoding: "base64" }] }) })).json();
const value = body.result?.value;
if (!value) throw new Error(`core ${state.core} is not in the rollup (not delegated?)`);
const data = Buffer.from(value.data[0], "base64");
const at = (offset) => base58(data.subarray(offset, offset + 32));
console.log(JSON.stringify({ symbol, core: state.core, rollupSol: value.lamports / 1e9, keeper: at(1728), reporter: at(1760), commitPhase: data[372], wanted: keeper }));
JS

steps=(
  "node scripts/v3-set-keeper.mjs $keeper"
  "node scripts/v3-set-keeper.mjs reporter $keeper"
  "node scripts/v3-sharded-commit.mjs commit"
)
for step in "${steps[@]}"; do
  if [ "$execute" = "--execute" ]; then
    echo "+ $step"
    V3_LIFECYCLE_STATE_PATH="$state" $step
  else
    echo "would run: V3_LIFECYCLE_STATE_PATH=$state $step"
  fi
done
[ "$execute" = "--execute" ] || echo "dry run; add --execute to send"
