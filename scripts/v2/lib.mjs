// Shared plumbing for the equinox-v2 scripts. Every script is a dry run
// unless given --send: it prints what it would send and reads nothing but
// public state. Nothing here deploys or spends unless the user asks.
import { readFileSync } from "node:fs";
import { homedir } from "node:os";
import {
  address,
  appendTransactionMessageInstructions,
  createKeyPairSignerFromBytes,
  createSolanaRpc,
  createTransactionMessage,
  getBase64EncodedWireTransaction,
  getSignatureFromTransaction,
  pipe,
  setTransactionMessageFeePayerSigner,
  setTransactionMessageLifetimeUsingBlockhash,
  signTransactionMessageWithSigners,
} from "@solana/kit";

export * as v2 from "../../clients/equinox-v2/src/index.ts";

const CLUSTERS = {
  devnet: "https://api.devnet.solana.com",
  localnet: "http://127.0.0.1:8899",
  "er-devnet": "https://devnet-as.magicblock.app",
  "er-local": "http://127.0.0.1:7799",
};

/** `--name value` and `--flag` options, with env fallbacks. */
export function options(spec = {}) {
  const argv = process.argv.slice(2);
  const get = (name) => {
    const i = argv.indexOf(`--${name}`);
    return i >= 0 && argv[i + 1] && !argv[i + 1].startsWith("--") ? argv[i + 1] : undefined;
  };
  const has = (name) => argv.includes(`--${name}`);
  const resolve = (v) => CLUSTERS[v] ?? v;
  const o = {
    send: has("send"),
    l1: resolve(get("l1") ?? process.env.L1_RPC_URL ?? "devnet"),
    er: resolve(get("er") ?? process.env.ER_RPC_URL ?? "er-devnet"),
    keypair: (get("keypair") ?? process.env.KEYPAIR ?? `${homedir()}/.config/solana/id.json`).replace(/^~/, homedir()),
    validator: get("validator") ?? process.env.VALIDATOR,
    get,
    has,
  };
  for (const [name, fallback] of Object.entries(spec)) o[name] = get(name) ?? fallback;
  return o;
}

export async function loadSigner(path) {
  return createKeyPairSignerFromBytes(new Uint8Array(JSON.parse(readFileSync(path, "utf8"))));
}

export const rpcFor = (url) => createSolanaRpc(url);
export const rollupOf = (o) => (o.validator ? { validator: address(o.validator) } : undefined);

/** Attaches signer objects to the accounts they sign for. */
function attach(instruction, signers) {
  const byAddress = new Map(signers.map((s) => [s.address, s]));
  return {
    ...instruction,
    accounts: instruction.accounts.map((a) => (a.role >= 2 && byAddress.has(a.address) ? { ...a, signer: byAddress.get(a.address) } : a)),
  };
}

const json = (v) => JSON.stringify(v, (_, x) => (typeof x === "bigint" ? x.toString() : x));

/**
 * Sends one transaction paid by `payer` (plus `extra` signers), or prints it
 * in a dry run. Returns `{ signature, ms, fee }` once confirmed: `ms` is
 * send to confirmed as seen by this client, `fee` the lamports the ledger
 * charged (null if the endpoint does not say).
 */
export async function send(o, rpc, label, instructions, payer, extra = []) {
  if (!o.send) {
    console.log(`[dry-run] ${label}`);
    for (const ix of instructions) {
      console.log(`  program ${ix.programAddress}, ${ix.accounts.length} accounts, data ${Buffer.from(ix.data ?? []).toString("hex").slice(0, 80)}`);
    }
    return null;
  }
  const signers = [payer, ...extra];
  const { value: blockhash } = await rpc.getLatestBlockhash().send();
  const message = pipe(
    createTransactionMessage({ version: 0 }),
    (m) => setTransactionMessageFeePayerSigner(payer, m),
    (m) => setTransactionMessageLifetimeUsingBlockhash(blockhash, m),
    (m) => appendTransactionMessageInstructions(instructions.map((ix) => attach(ix, signers)), m),
  );
  const tx = await signTransactionMessageWithSigners(message);
  const signature = getSignatureFromTransaction(tx);
  const started = performance.now();
  await rpc.sendTransaction(getBase64EncodedWireTransaction(tx), { encoding: "base64", skipPreflight: true }).send();
  for (let i = 0; i < 300; i++) {
    const { value } = await rpc.getSignatureStatuses([signature]).send();
    const status = value[0];
    if (status?.err) {
      const logs = await transactionLogs(rpc, signature);
      throw new Error(`${label} failed: ${json(status.err)}\n${logs.join("\n")}`);
    }
    if (status?.confirmationStatus === "confirmed" || status?.confirmationStatus === "finalized") {
      const ms = Math.round(performance.now() - started);
      const fee = await transactionFee(rpc, signature);
      console.log(`${label}: ${signature} in ${ms} ms, fee ${fee ?? "unknown"}`);
      return { signature, ms, fee: fee === null ? null : Number(fee) };
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error(`${label}: not confirmed after 30 s (${signature})`);
}

async function fetchTx(rpc, signature) {
  for (let i = 0; i < 20; i++) {
    try {
      const tx = await rpc.getTransaction(signature, { encoding: "json", maxSupportedTransactionVersion: 0, commitment: "confirmed" }).send();
      if (tx) return tx;
    } catch {
      return null;
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  return null;
}

async function transactionFee(rpc, signature) {
  const tx = await fetchTx(rpc, signature);
  return tx?.meta?.fee ?? null;
}

async function transactionLogs(rpc, signature) {
  const tx = await fetchTx(rpc, signature);
  return tx?.meta?.logMessages ?? [];
}

export async function accountBytes(rpc, account) {
  const { value } = await rpc.getAccountInfo(account, { encoding: "base64" }).send();
  return value ? { owner: value.owner, lamports: value.lamports, data: new Uint8Array(Buffer.from(value.data[0], "base64")) } : null;
}

export function loadJson(path) {
  return JSON.parse(readFileSync(path, "utf8"));
}

export function banner(o, what) {
  console.log(`${what}\n  L1 ${o.l1}\n  ER ${o.er}\n  mode ${o.validator ? `rollup (validator ${o.validator})` : "local (no delegation)"}\n  ${o.send ? "SENDING" : "dry run: pass --send to sign and send"}`);
}
