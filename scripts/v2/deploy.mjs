// Deploys target/deploy/equinox_v2.so under the program keypair kept
// outside the repository. Dry run: prints the command, the binary size and
// the rent the program data account will lock, from read-only RPC.
//
//   node scripts/v2/deploy.mjs [--l1 devnet] [--program-keypair path] [--send]
import { spawnSync } from "node:child_process";
import { existsSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { banner, options, rpcFor, loadSigner } from "./lib.mjs";

const o = options({ "program-keypair": `${homedir()}/.config/solana/equinox-v2-program.json`, so: "target/deploy/equinox_v2.so" });
banner(o, "equinox-v2 deploy");
if (!existsSync(o.so)) throw new Error(`${o.so} missing: npm run build:equinox-v2`);
const size = statSync(o.so).size;
const rpc = rpcFor(o.l1);
// Upgradeable loader: program data = 45-byte header + the ELF.
const rent = await rpc.getMinimumBalanceForRentExemption(BigInt(size + 45)).send();
const payer = await loadSigner(o.keypair);
const { value: balance } = await rpc.getBalance(payer.address).send();
const program = (await loadSigner(o["program-keypair"])).address;
const { value: existing } = await rpc.getAccountInfo(program, { encoding: "base64" }).send();
console.log(`  program ${program} (${existing ? "already deployed: this upgrades it" : "not deployed yet"})\n  binary ${size} bytes, program data rent ${Number(rent) / 1e9} SOL\n  payer ${payer.address} holds ${Number(balance) / 1e9} SOL`);
const command = ["program", "deploy", o.so, "--program-id", o["program-keypair"], "--url", o.l1, "--keypair", o.keypair];
console.log(`  solana ${command.join(" ")}`);
console.log("  a first deploy also holds a write buffer of about the same rent until it completes");
if (o.send) {
  const r = spawnSync("solana", command, { stdio: "inherit" });
  process.exit(r.status ?? 1);
}
