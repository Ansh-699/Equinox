/**
 * equinox-v2 keeper: one loop against the rollup endpoint that posts
 * prices, consumes fills, cranks funding, liquidates and runs checkpoints.
 * Every decision is in `decide.ts`; this file only reads accounts, builds
 * transactions and records what landed.
 *
 *   node services/keeper-v2/src/keeper.ts            # decide and log only
 *   node services/keeper-v2/src/keeper.ts --send     # sign and send
 *
 * Environment: see README.md.
 */
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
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
  type Address,
  type Instruction,
  type KeyPairSigner,
} from "@solana/kit";
import * as v2 from "../../../clients/equinox-v2/src/index.ts";
import {
  checkpointDecision,
  checkpointUsers,
  fundingDue,
  liquidationCandidates,
  makersToConsume,
  nextPost,
  openMarkets,
  type IndexQuote,
  type ReporterConfig,
} from "./decide.ts";
import { Status } from "./status.ts";

type MarketConfig = { index: number; symbol: string } & ReporterConfig;

export type Config = {
  rpcUrl: string;
  rollup?: v2.Rollup;
  indexUrl?: string;
  markets: MarketConfig[];
  tickMs: number;
  fundingIntervalSeconds: number;
  cadenceSeconds: number;
  notionalAtRisk: bigint;
  statusPort: number;
  send: boolean;
};

export function configFromEnv(env: NodeJS.ProcessEnv, argv: string[]): Config {
  return {
    rpcUrl: env.ER_RPC_URL ?? "http://127.0.0.1:7799",
    rollup: env.VALIDATOR ? { validator: address(env.VALIDATOR) } : undefined,
    indexUrl: env.INDEX_URL,
    markets: JSON.parse(env.MARKETS_JSON ?? "[]"),
    tickMs: Number(env.TICK_MS ?? 1_000),
    fundingIntervalSeconds: Number(env.FUNDING_INTERVAL_SECONDS ?? 60),
    cadenceSeconds: Number(env.CHECKPOINT_CADENCE_SECONDS ?? 1_800),
    notionalAtRisk: BigInt(env.CHECKPOINT_NOTIONAL_AT_RISK ?? 1_000_000_000_000),
    statusPort: Number(env.STATUS_PORT ?? 8787),
    send: argv.includes("--send"),
  };
}

type Rpc = ReturnType<typeof createSolanaRpc>;
const now = () => Math.floor(Date.now() / 1000);

async function fetchBytes(rpc: Rpc, accounts: Address[]): Promise<(Uint8Array | null)[]> {
  const out: (Uint8Array | null)[] = [];
  for (let i = 0; i < accounts.length; i += 100) {
    const { value } = await rpc.getMultipleAccounts(accounts.slice(i, i + 100), { encoding: "base64" }).send();
    for (const account of value) out.push(account ? new Uint8Array(Buffer.from(account.data[0], "base64")) : null);
  }
  return out;
}

/** Every user account the endpoint holds for the program. */
async function fetchUsers(rpc: Rpc): Promise<v2.UserAccount[]> {
  const accounts = await rpc
    .getProgramAccounts(v2.PROGRAM_ID, { encoding: "base64", filters: [{ dataSize: BigInt(v2.SIZES.UserAccount) }] })
    .send();
  return accounts.map((a) => v2.decodeUserAccount(new Uint8Array(Buffer.from(a.account.data[0], "base64"))));
}

export async function snapshot(rpc: Rpc) {
  const [exchangeBytes, boardBytes, checkpointBytes] = await fetchBytes(rpc, [
    await v2.exchangePda(), await v2.priceBoardPda(), await v2.checkpointPda(),
  ]);
  if (!exchangeBytes || !boardBytes || !checkpointBytes) throw new Error("exchange, board or checkpoint missing on this endpoint");
  const exchange = v2.decodeExchange(exchangeBytes);
  const indexes = openMarkets(exchange);
  const marketBytes = await fetchBytes(rpc, await Promise.all(indexes.map(v2.marketPda)));
  const ringBytes = await fetchBytes(rpc, await Promise.all(indexes.map(v2.ringPda)));
  return {
    exchange,
    board: v2.decodePriceBoard(boardBytes),
    checkpoint: v2.decodeCheckpoint(checkpointBytes),
    indexes,
    markets: marketBytes.map((b) => v2.decodeMarket(b!)),
    rings: ringBytes.map((b) => (b ? v2.decodeFillRing(b) : null)),
    users: await fetchUsers(rpc),
  };
}

export class Keeper {
  readonly status = new Status(now());
  private failedLiquidations = new Map<Address, number>();

  readonly config: Config;
  readonly rpc: Rpc;
  readonly signer: KeyPairSigner;
  readonly fetchQuote: (symbol: string) => Promise<IndexQuote>;

  constructor(config: Config, rpc: Rpc, signer: KeyPairSigner, fetchQuote: (symbol: string) => Promise<IndexQuote>) {
    this.config = config;
    this.rpc = rpc;
    this.signer = signer;
    this.fetchQuote = fetchQuote;
  }

  /** Signs and sends one transaction; records it under `job`. Logs only without `--send`. */
  async submit(job: string, instructions: Instruction[]): Promise<boolean> {
    if (!this.config.send) {
      console.log(`[dry-run] ${job}: ${instructions.length} instruction(s)`);
      return false;
    }
    try {
      const { value: blockhash } = await this.rpc.getLatestBlockhash().send();
      const message = pipe(
        createTransactionMessage({ version: 0 }),
        (m) => setTransactionMessageFeePayerSigner(this.signer, m),
        (m) => setTransactionMessageLifetimeUsingBlockhash(blockhash, m),
        (m) => appendTransactionMessageInstructions(instructions, m),
      );
      const tx = await signTransactionMessageWithSigners(message);
      // The rollup has no preflight worth waiting for.
      await this.rpc.sendTransaction(getBase64EncodedWireTransaction(tx), { encoding: "base64", skipPreflight: true }).send();
      const signature = getSignatureFromTransaction(tx);
      for (let i = 0; i < 30; i++) {
        const { value } = await this.rpc.getSignatureStatuses([signature]).send();
        const status = value[0];
        if (status?.err) throw new Error(JSON.stringify(status.err, (_, v) => (typeof v === "bigint" ? v.toString() : v)));
        if (status?.confirmationStatus) {
          this.status.landed(job, signature, now());
          return true;
        }
        await new Promise((r) => setTimeout(r, 200));
      }
      throw new Error(`not confirmed: ${signature}`);
    } catch (error) {
      this.status.failed(job, String(error));
      console.error(`${job} failed: ${error}`);
      return false;
    }
  }

  async tick() {
    const s = await snapshot(this.rpc);
    const t = now();
    const consume = async (position: number) => {
      const ring = s.rings[position];
      if (!ring || ring.events.length === 0) return [];
      return [await v2.ix.consumeEvents({ index: s.indexes[position], max: 8, makers: makersToConsume(ring, 8) })];
    };

    // Prices first: everything else reads them.
    if (this.config.indexUrl) {
      for (const m of this.config.markets) {
        try {
          const decision = nextPost(await this.fetchQuote(m.symbol), s.board.slots[m.index], t, m);
          if (!decision.post) continue;
          await this.submit("postPrice", [await v2.ix.postPrice({ reporter: this.signer.address, index: m.index, ...decision })]);
        } catch (error) {
          this.status.failed("postPrice", String(error));
        }
      }
    }

    for (const [position, index] of s.indexes.entries()) {
      const pending = await consume(position);
      if (pending.length) await this.submit("consumeEvents", pending);
      if (fundingDue(s.markets[position], s.board.slots[index], t, this.config.fundingIntervalSeconds)) {
        // Fills are consumed in the same transaction: funding refuses while they wait.
        await this.submit("updateFunding", [...pending, await v2.ix.updateFunding({ index })]);
      }
    }

    // Accounts that refused recently (NotLiquidatable at the median) rest a minute.
    const skip = new Set([...this.failedLiquidations].filter(([, at]) => t - at < 60).map(([owner]) => owner));
    for (const { owner, markets } of liquidationCandidates(s.users, s.board, t, skip)) {
      const index = markets[0];
      const ok = await this.submit("liquidate", [
        ...(await consume(s.indexes.indexOf(index))),
        await v2.ix.liquidate({ liquidator: this.signer.address, target: owner, index, withLp: true }),
      ]);
      if (!ok) this.failedLiquidations.set(owner, t);
    }

    const decision = checkpointDecision({
      checkpoint: s.checkpoint, markets: s.markets, users: s.users, board: s.board, now: t,
      policy: { cadenceSeconds: this.config.cadenceSeconds, notionalAtRisk: this.config.notionalAtRisk },
    });
    if (decision.action === "idle") return;
    let pendingId = s.checkpoint.pendingId;
    if (decision.action === "run") {
      if (!(await this.submit("beginCheckpoint", [await v2.ix.beginCheckpoint({ keeper: this.signer.address, indexes: s.indexes })]))) return;
      pendingId = v2.decodeCheckpoint((await fetchBytes(this.rpc, [await v2.checkpointPda()]))[0]!).pendingId;
    }
    for (const user of checkpointUsers(s.exchange, s.users, pendingId)) {
      await this.submit("checkpointUser", [await v2.ix.checkpointUser({ ...user, rollup: this.config.rollup })]);
    }
    await this.submit("finishCheckpoint", [
      await v2.ix.finishCheckpoint({ keeper: this.signer.address, indexes: s.indexes, rollup: this.config.rollup }),
    ]);
  }
}

async function main() {
  const config = configFromEnv(process.env, process.argv);
  const path = process.env.KEEPER_KEYPAIR ?? `${process.env.HOME}/.config/solana/id.json`;
  const signer = await createKeyPairSignerFromBytes(new Uint8Array(JSON.parse(readFileSync(path, "utf8"))));
  const fetchQuote = async (symbol: string): Promise<IndexQuote> => {
    const response = await fetch(`${config.indexUrl}/v1/index/${encodeURIComponent(symbol)}`, { signal: AbortSignal.timeout(2_000) });
    if (!response.ok) throw new Error(`index ${symbol}: HTTP ${response.status}`);
    return (await response.json()) as IndexQuote;
  };
  const keeper = new Keeper(config, createSolanaRpc(config.rpcUrl), signer, fetchQuote);
  createServer((req, res) => {
    const report = keeper.status.report(now(), 30, config.indexUrl ? ["postPrice"] : []);
    res.writeHead(req.url === "/status" ? (report.healthy ? 200 : 503) : 404, { "content-type": "application/json" });
    res.end(req.url === "/status" ? JSON.stringify(report) : "{}");
  }).listen(config.statusPort, "127.0.0.1");
  console.log(`keeper ${signer.address} on ${config.rpcUrl}, ${config.send ? "sending" : "dry run"}, status :${config.statusPort}/status`);
  for (;;) {
    try {
      await keeper.tick();
    } catch (error) {
      keeper.status.failed("tick", String(error));
      console.error(`tick failed: ${error}`);
    }
    await new Promise((r) => setTimeout(r, config.tickMs));
  }
}

if (import.meta.url === `file://${process.argv[1]}`) void main();
