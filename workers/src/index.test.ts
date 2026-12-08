import { SELF, applyD1Migrations, env } from 'cloudflare:test';
import { beforeAll, expect, it, vi } from 'vitest';
import worker, { fetchExecutionStatus, fetchV3MarketSnapshot, runIngestionTick, runKeeperOrchestrationTick } from './index';
import { eventLogLine } from './test-event-fixtures';
import { getBase58Decoder, getBase58Encoder } from '@solana/kit';
import { EQUINOX_PROGRAM_ID } from '../../clients/equinox/src/constants';

const bindings = env as Env & { TEST_MIGRATIONS: Parameters<typeof applyD1Migrations>[1] };
beforeAll(async () => { await applyD1Migrations(bindings.DB!, bindings.TEST_MIGRATIONS); });

const token = 'test-only-ingestion';
function request(path: string, body: unknown): Request {
  return new Request(`https://equinox.test${path}`, {
    method: 'POST',
    headers: { Authorization: `Bearer ${token}`, 'content-type': 'application/json' },
    body: JSON.stringify(body),
  });
}

function base64(bytes: Uint8Array): string {
  let binary = '';
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary);
}

function v3FixtureAccounts(coreAddress: string): Uint8Array[] {
  const parent = getBase58Encoder().encode(coreAddress);
  const core = new Uint8Array(4_096); core.set(new TextEncoder().encode('STKMK003')); new DataView(core.buffer).setUint16(8, 3, true); core[10] = 1; core[11] = 1; core[371] = 2;
  core.set(parent, 12); core.set(parent, 44);
  const books = Array.from({ length: 18 }, (_, flat) => { const page = new Uint8Array(10_184); page.set(new TextEncoder().encode('STKBK003')); const view = new DataView(page.buffer); view.setUint16(8, 3, true); page[10] = Math.floor(flat / 9); page[11] = flat % 9; page.set(parent, 12); if (page[11] === 0) { view.setUint32(44, 0xffff_ffff, true); view.setUint32(48, 0xffff_ffff, true); } return page; });
  const seats = Array.from({ length: 4 }, (_, shard) => { const bytes = new Uint8Array(8_236); bytes.set(new TextEncoder().encode('STKST003')); const view = new DataView(bytes.buffer); view.setUint16(8, 3, true); bytes[10] = shard; bytes.set(parent, 12); return bytes; });
  const events = Array.from({ length: 4 }, (_, shard) => { const bytes = new Uint8Array(3_244); bytes.set(new TextEncoder().encode('STKEV003')); const view = new DataView(bytes.buffer); view.setUint16(8, 3, true); bytes[10] = shard; bytes.set(parent, 12); return bytes; });
  return [core, ...books, ...seats, ...events];
}

it('fetchV3MarketSnapshot performs one atomic 27-account read and preserves its finalized slot', async () => {
  const coreAddress = getBase58Decoder().decode(new Uint8Array(32).fill(7));
  const accounts = v3FixtureAccounts(coreAddress);
  const requests: { method: string; addresses: unknown[] }[] = [];
  const fetcher = vi.fn(async (_input: unknown, init?: RequestInit) => {
    const body = JSON.parse(String(init?.body)) as { method: string; params: [string[]] };
    requests.push({ method: body.method, addresses: body.params[0] });
    return Response.json({ jsonrpc: '2.0', id: 1, result: { context: { slot: 77 }, value: accounts.map((bytes) => ({ data: [base64(bytes), 'base64'], owner: EQUINOX_PROGRAM_ID, lamports: 1 })) } });
  }) as unknown as typeof fetch;
  const aggregate = await fetchV3MarketSnapshot({ SOLANA_RPC_URL: 'https://l1.fixture.test' } as unknown as Env, coreAddress, 'l1', fetcher);
  expect(aggregate).toMatchObject({ asOfSlot: 77, completeBook: true, completeExecutionState: true });
  expect(requests).toHaveLength(1);
  expect(requests[0]).toMatchObject({ method: 'getMultipleAccounts' });
  expect(requests[0].addresses).toHaveLength(27);
});

it('routes a registered sequenced event through D1 indexing and rejects a sequence gap', async () => {
  const market = {
    symbol: 'TEST-PERP', instrumentId: 'instrument-test', marketIndex: 500,
    marketPda: 'market-test', vaultPda: 'vault-test', status: 'active',
    oracleFeedId: 'unverified-fixture', sessionPolicy: 'regular',
  };
  expect((await SELF.fetch(request('/v1/ingest/market', market))).status).toBe(202);
  const event = { id: 'event-test-1', symbol: market.symbol, kind: 'fill', payload: { quantity: '1' }, sequence: 1, domain: 'er', slot: 4, observedAt: 100 };
  expect((await SELF.fetch(request('/v1/ingest/market-event', event))).status).toBe(202);
  const gap = await SELF.fetch(request('/v1/ingest/market-event', { ...event, id: 'event-test-3', sequence: 3 }));
  expect(gap.status).toBe(409);
  expect(await gap.json()).toEqual({ error: 'sequence_gap', expected: 2 });
  const cursor = await bindings.DB!.prepare('SELECT sequence FROM indexer_cursors WHERE market_pda=? AND domain=?').bind('market-test', 'er').first<{ sequence: number }>();
  expect(cursor?.sequence).toBe(1);
});

it('runIngestionTick polls a registered market, decodes a real custody log, and ingests it through the durable pipeline', async () => {
  const market = {
    symbol: 'TICK-PERP', instrumentId: 'instrument-tick', marketIndex: 501,
    marketPda: 'tick-market', vaultPda: 'tick-vault', status: 'active',
    oracleFeedId: 'unverified-fixture', sessionPolicy: 'regular',
  };
  expect((await SELF.fetch(request('/v1/ingest/market', market))).status).toBe(202);

  const marketHex = 'ee'.repeat(32);
  const fetcher = vi.fn(async (_input: unknown, init?: RequestInit) => {
    const body = JSON.parse(String(init!.body)) as { method: string; id: number; params: unknown[] };
    if (body.method === 'getSignaturesForAddress') {
      const address = body.params[0];
      const result = address === market.marketPda ? [{ signature: 'tick-sig-1', slot: 10, err: null }] : [];
      return Response.json({ jsonrpc: '2.0', id: body.id, result });
    }
    if (body.method === 'getTransaction') {
      return Response.json({
        jsonrpc: '2.0', id: body.id,
        result: {
          slot: 10,
          transaction: { signatures: ['tick-sig-1'] },
          meta: { err: null, logMessages: [eventLogLine(400, 1, marketHex)] },
        },
      });
    }
    throw new Error(`unexpected RPC method ${body.method}`);
  }) as unknown as typeof fetch;

  const result = await runIngestionTick(
    { ...bindings, SOLANA_RPC_URL: 'https://l1.fixture.test' } as unknown as Env,
    fetcher,
  );
  // marketsPolled reflects every registered market (this D1 database is
  // shared with other tests in this file), but only this one has any new
  // signature in the fixture fetcher above.
  expect(result.marketsPolled).toBeGreaterThanOrEqual(1);
  expect(result.eventsIngested).toBe(1);
  const cursor = await bindings.DB!.prepare('SELECT sequence FROM indexer_cursors WHERE market_pda=? AND domain=?').bind('tick-market', 'l1').first<{ sequence: number }>();
  expect(cursor?.sequence).toBe(1);

  // A second tick with the same (already-processed) signature must not
  // re-ingest it.
  const again = await runIngestionTick({ ...bindings, SOLANA_RPC_URL: 'https://l1.fixture.test' } as unknown as Env, fetcher);
  expect(again.eventsIngested).toBe(0);
});

it('runIngestionTick is a no-op when no RPC endpoint is configured, rather than throwing', async () => {
  const result = await runIngestionTick({ ...bindings, SOLANA_RPC_URL: undefined } as unknown as Env);
  expect(result).toEqual({ marketsPolled: 0, eventsIngested: 0 });
});

it('fetchExecutionStatus reconciles from real transports, persists, and publishes to the Durable Object', async () => {
  const market = {
    symbol: 'EXEC-PERP', instrumentId: 'instrument-exec', marketIndex: 900,
    marketPda: 'exec-market', vaultPda: 'exec-vault', status: 'active',
    oracleFeedId: 'unverified-fixture', sessionPolicy: 'regular',
  };
  expect((await SELF.fetch(request('/v1/ingest/market', market))).status).toBe(202);

  const marketBytes = new Uint8Array(500);
  marketBytes[329] = 1; // DelegationStatus::Delegated
  let binary = ''; for (const b of marketBytes) binary += String.fromCharCode(b);
  const accountResponse = Response.json({ jsonrpc: '2.0', id: 1, result: { context: { slot: 10 }, value: { data: [btoa(binary), 'base64'], owner: 'prog', lamports: 1 } } });
  const fetcher = vi.fn(async () => accountResponse.clone()) as unknown as typeof fetch;

  const stream = env.MARKET_STREAM!.getByName('EXEC-PERP');
  const result = await fetchExecutionStatus({ ...bindings, SOLANA_RPC_URL: 'https://l1.fixture.test' } as unknown as Env, 'EXEC-PERP', stream, fetcher);
  expect(result).not.toBe('not_found');
  expect(result).not.toBeUndefined();
  expect((result as { status: string }).status).toBe('er_active');
  expect((result as { withdrawalDisplaySafe: boolean }).withdrawalDisplaySafe).toBe(false);

  const persisted = await bindings.DB!.prepare('SELECT status FROM execution_status WHERE market_pda=?').bind('exec-market').first<{ status: string }>();
  expect(persisted?.status).toBe('er_active');
});

it('fetchExecutionStatus reports undefined without an RPC endpoint configured, and not_found for an unregistered market', async () => {
  expect(await fetchExecutionStatus({ ...bindings, SOLANA_RPC_URL: undefined } as unknown as Env, 'EXEC-PERP', env.MARKET_STREAM!.getByName('x'))).toBeUndefined();
  const fetcher = vi.fn() as unknown as typeof fetch;
  expect(await fetchExecutionStatus({ ...bindings, SOLANA_RPC_URL: 'https://l1.fixture.test' } as unknown as Env, 'NOPE-PERP', env.MARKET_STREAM!.getByName('x'), fetcher)).toBe('not_found');
});

it('reports keeper health (leases, due dead letters, and job configuration), and requires authorization', async () => {
  const unauthorized = await SELF.fetch(new Request('https://equinox.test/v1/health/keepers'));
  expect(unauthorized.status).toBe(401);
  const response = await SELF.fetch(new Request('https://equinox.test/v1/health/keepers', { headers: { Authorization: `Bearer ${token}` } }));
  expect(response.status).toBe(200);
  const body = await response.json<{ deadLetters: { due: number }; leases: unknown[]; keeperConfiguration: { pyth: string; signer: string; magicRouter: string } }>();
  expect(typeof body.deadLetters.due).toBe('number');
  expect(Array.isArray(body.leases)).toBe(true);
  expect(body.keeperConfiguration.signer).toBe('configuration_blocked');
});

it('runKeeperOrchestrationTick is a no-op when no RPC endpoint is configured, rather than throwing', async () => {
  const result = await runKeeperOrchestrationTick({ ...bindings, SOLANA_RPC_URL: undefined } as unknown as Env);
  expect(result.ran).toBe(false);
});

it('runKeeperOrchestrationTick discovers a registered market and produces a summary without a keeper signer configured', async () => {
  await bindings.DB!.prepare(
    `INSERT INTO markets (symbol, instrument_id, market_index, market_pda, vault_pda, status, oracle_feed_id, session_policy, updated_at)
     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(symbol) DO UPDATE SET market_pda=excluded.market_pda`,
  ).bind('ORCH-PERP', 'instrument-orch', 9001, 'orch-market-pda', 'orch-vault', 'active', 'feed-orch', 'regular', Date.now()).run();

  const fetcher = vi.fn(async (_input: unknown, init?: RequestInit) => {
    const body = JSON.parse(String((init as RequestInit).body)) as { id: number; method: string };
    if (body.method === 'getMultipleAccounts') return Response.json({ jsonrpc: '2.0', id: body.id, result: { context: { slot: 1 }, value: [null] } });
    throw new Error(`unexpected RPC method ${body.method}`);
  }) as unknown as typeof fetch;

  // A devnet-recognized endpoint: the devnet-only guard must not block the
  // orchestration tick in this scenario (no signer configured -> observation-only).
  const result = await runKeeperOrchestrationTick({ ...bindings, SOLANA_RPC_URL: 'http://localhost:8899' } as unknown as Env, fetcher);
  expect(result.ran).toBe(true);
  // The fixture market's account can't be decoded (mock returns null), so
  // it's excluded from results and recorded as a discovery error instead
  // -- one broken market must never throw out of the scheduled tick.
  expect(result.summary?.discoveryErrors.some((e) => e.marketPda === 'orch-market-pda')).toBe(true);
});

it('e2e test mode bypasses Privy verification for the exact sentinel token, but never for a real-looking one', async () => {
  const relaySession = (bearer: string) => new Request('https://equinox.test/v1/relay/session', {
    method: 'POST',
    headers: {
      authorization: `Bearer ${bearer}`,
      'x-equinox-relayer-service-token': 'test-only-relayer-service-token',
      'content-type': 'application/json',
    },
    body: JSON.stringify({
      transactionBase64: 'not-a-real-transaction',
      sessionSignerAddress: '11111111111111111111111111111111111111111',
      ownerWallet: '11111111111111111111111111111111111111111',
      expectedMarket: '11111111111111111111111111111111111111111',
    }),
  });

  // The sentinel token skips Privy entirely and reaches real shape
  // validation, which then rejects the garbage transaction -- proof the
  // bypass only ever substitutes the identity check, never the rest of
  // the authoritative chain.
  const bypassed = await SELF.fetch(relaySession('e2e-test-token'));
  expect(bypassed.status).toBe(400);
  expect(await bypassed.json()).toEqual({ error: 'malformed transaction' });

  // Any other bearer value (not the exact sentinel) must still require
  // real Privy configuration, even with E2E_TEST_MODE=1 set -- the bypass
  // is gated on the literal token match, not just the env flag.
  const notBypassed = await SELF.fetch(relaySession('some-other-token'));
  expect(notBypassed.status).toBe(503);
  expect(await notBypassed.json()).toEqual({ error: 'privy_unconfigured' });
});

it("operator mint refuses callers without the operator bearer token", async () => {
    const { default: worker } = await import("./index");
    const response = await worker.handle(new Request("https://api.test/v1/operator/mint", { method: "POST", body: JSON.stringify({ wallet: "x", tokens: "1" }) }), { INGESTION_TOKEN: "secret" } as unknown as Env);
    expect(response.status).toBe(401);
});

const route = (env: Partial<Env>, path: string, init: RequestInit = {}) =>
  import("./index").then(({ default: worker }) => worker.handle(new Request(`https://api.test${path}`, init), env as Env));
const bearer = { authorization: "Bearer secret" };

it("production serves neither the faucet nor the operator mint, even to the operator", async () => {
  const production = { ...bindings, ENVIRONMENT: "production", INGESTION_TOKEN: "secret" } as Env;
  const body = JSON.stringify({ wallet: "x", tokens: "1" });
  expect((await route(production, "/v1/faucet", { method: "POST", body })).status).toBe(404);
  expect((await route(production, "/v1/operator/mint", { method: "POST", body, headers: bearer })).status).toBe(404);
  // Outside production the operator route is still reachable (it refuses a bad body, not the route).
  const development = { ...bindings, ENVIRONMENT: "development", INGESTION_TOKEN: "secret" } as Env;
  expect((await route(development, "/v1/operator/mint", { method: "POST", body: "{}", headers: bearer })).status).toBe(400);
});

it("the env-presence diagnostic needs the operator bearer token", async () => {
  const withToken = { ...bindings, INGESTION_TOKEN: "secret" } as Env;
  expect((await route(withToken, "/debug/env-presence")).status).toBe(401);
  expect((await route(withToken, "/debug/env-presence", { headers: bearer })).status).toBe(200);
});

it("launch registration is rate limited per caller", async () => {
  const open = { ...bindings, SOLANA_RPC_URL: "https://rpc.test" } as Env;
  const post = () => route(open, "/v1/launches", { method: "POST", body: "{}", headers: { "cf-connecting-ip": "203.0.113.9" } });
  for (let i = 0; i < 10; i++) expect((await post()).status).toBe(400);
  expect((await post()).status).toBe(429);
});

it("the cron leaves ingestion off unless INGESTION=on (it cannot finish in a Free-plan cron's 10 ms of CPU)", async () => {
  const fetcher = vi.spyOn(globalThis, "fetch").mockRejectedValue(new Error("no network in this test"));
  await worker.scheduled({} as ScheduledController, { ...bindings, SOLANA_RPC_URL: "https://l1.fixture.test" } as Env);
  fetcher.mockRestore();
  const ingest = await bindings.DB!.prepare("SELECT COUNT(*) AS n FROM operation_keys WHERE key LIKE 'ingest:%'").first<{ n: number }>();
  expect(ingest?.n).toBe(0);
});

{
  const claim = async () => {
    const { faucetClaimMessage } = await import("./faucet");
    const pair = await crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"]) as CryptoKeyPair;
    const wallet = getBase58Decoder().decode(new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey) as ArrayBuffer));
    const message = faucetClaimMessage(wallet, Math.floor(Date.now() / 1000));
    const signature = btoa(String.fromCharCode(...new Uint8Array(await crypto.subtle.sign("Ed25519", pair.privateKey, new TextEncoder().encode(message)))));
    return { wallet, body: (program?: string) => JSON.stringify({ wallet, message, signature, program }) };
  };
  const v2env = { ...bindings, ENVIRONMENT: "development", SOLANA_RPC_URL: "https://api.devnet.solana.com", EQV2_COLLATERAL_MINT: "3kzur2BVbXMj1oqaebi5bxEYX3VnC4AsT68er2tWSMZi", EQV2_FAUCET_KEYPAIR_JSON: JSON.stringify(Array(32).fill(7)) } as Env;

  it("the v2 faucet is unavailable until its mint authority is configured", async () => {
    const { body } = await claim();
    const res = await route({ ...v2env, EQV2_FAUCET_KEYPAIR_JSON: undefined } as Env, "/v1/faucet", { method: "POST", body: body("v2") });
    expect(res.status).toBe(503);
  });

  it("the v2 faucet refuses a non-devnet RPC", async () => {
    const { body } = await claim();
    const res = await route({ ...v2env, SOLANA_RPC_URL: "https://api.mainnet-beta.solana.com" } as Env, "/v1/faucet", { method: "POST", body: body("v2") });
    expect(res.status).toBe(503);
  });

  it("mints the v2 test USDC with the v2 key, and gives SOL down to the v2 key's lower floor", async () => {
    const { getBase58Decoder: b58, getCompiledTransactionMessageDecoder, getTransactionDecoder } = await import("@solana/kit");
    const { LocalKeypairSigner } = await import("./signer");
    const v2Key = b58().decode(await new LocalKeypairSigner("t", v2env.EQV2_FAUCET_KEYPAIR_JSON!).publicKey());
    const { wallet, body } = await claim();
    let sent = "";
    vi.stubGlobal("fetch", async (_url: string, init: RequestInit) => {
      const { method, params } = JSON.parse(String(init.body)) as { method: string; params: unknown[] };
      // 0.1 SOL on the faucet key: a 0.05 gift leaves 0.05, above the v2 floor (0.02) and below v1's (0.2).
      const result = method === "getBalance" ? { context: { slot: 1 }, value: params[0] === v2Key ? 100_000_000 : 0 }
        : method === "getLatestBlockhash" ? { context: { slot: 1 }, value: { blockhash: "11111111111111111111111111111111", lastValidBlockHeight: 1_000 } }
        : method === "sendTransaction" ? ((sent = params[0] as string), "5".repeat(88))
        : method === "getSignatureStatuses" ? { context: { slot: 1 }, value: [{ slot: 1, confirmations: 1, err: null, confirmationStatus: "confirmed" }] }
        : null;
      return new Response(JSON.stringify({ jsonrpc: "2.0", id: 1, result }));
    });
    try {
      const res = await route(v2env, "/v1/faucet", { method: "POST", body: body("v2") });
      expect(res.status).toBe(200);
      expect(await res.json()).toMatchObject({ tokens: "1000000000", sol: true });
    } finally {
      vi.unstubAllGlobals();
    }
    const tx = getTransactionDecoder().decode(Uint8Array.from(atob(sent), (c) => c.charCodeAt(0)));
    const message = getCompiledTransactionMessageDecoder().decode(tx.messageBytes);
    const keys = message.staticAccounts;
    expect(keys[0]).toBe(v2Key); // the v2 key pays and signs
    const mintTo = message.instructions.find((i) => keys[i.programAddressIndex] === "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA" && i.data?.[0] === 7)!;
    expect(keys[mintTo.accountIndices![0]]).toBe(v2env.EQV2_COLLATERAL_MINT);
    expect(message.instructions.some((i) => keys[i.programAddressIndex] === "11111111111111111111111111111111" && keys[i.accountIndices![1]] === wallet)).toBe(true);
    expect(await bindings.DB!.prepare("SELECT 1 AS n FROM faucet_claims WHERE wallet = ?").bind(`v2:${wallet}`).first()).toEqual({ n: 1 });
  });

  it("sends USDC only when a SOL gift would take the faucet key below its floor, and answers RPC failures as JSON", async () => {
    const { getCompiledTransactionMessageDecoder, getTransactionDecoder } = await import("@solana/kit");
    const { wallet, body } = await claim();
    let sent = "";
    // 0.06 SOL: above the floor, but a 0.05 gift would leave 0.01.
    vi.stubGlobal("fetch", async (_url: string, init: RequestInit) => {
      const { method, params } = JSON.parse(String(init.body)) as { method: string; params: unknown[] };
      const result = method === "getBalance" ? { context: { slot: 1 }, value: params[0] === wallet ? 0 : 60_000_000 }
        : method === "getLatestBlockhash" ? { context: { slot: 1 }, value: { blockhash: "11111111111111111111111111111111", lastValidBlockHeight: 1_000 } }
        : method === "sendTransaction" ? ((sent = params[0] as string), "5".repeat(88))
        : { context: { slot: 1 }, value: [{ slot: 1, confirmations: 1, err: null, confirmationStatus: "confirmed" }] };
      return new Response(JSON.stringify({ jsonrpc: "2.0", id: 1, result }));
    });
    try {
      const res = await route(v2env, "/v1/faucet", { method: "POST", body: body("v2") });
      expect(res.status).toBe(200);
      expect(await res.json()).toMatchObject({ tokens: "1000000000", sol: false });
    } finally {
      vi.unstubAllGlobals();
    }
    const message = getCompiledTransactionMessageDecoder().decode(getTransactionDecoder().decode(Uint8Array.from(atob(sent), (c) => c.charCodeAt(0))).messageBytes);
    expect(message.instructions.map((i) => message.staticAccounts[i.programAddressIndex])).not.toContain("11111111111111111111111111111111");

    const other = await claim();
    vi.stubGlobal("fetch", async () => new Response("rate limited", { status: 429 }));
    try {
      const res = await route(v2env, "/v1/faucet", { method: "POST", body: other.body("v2") });
      expect(res.status).toBe(502);
      expect(await res.json()).toEqual({ error: "faucet rpc unavailable" });
    } finally {
      vi.unstubAllGlobals();
    }
    // A failed claim is not recorded, so the wallet can try again.
    expect(await bindings.DB!.prepare("SELECT 1 AS n FROM faucet_claims WHERE wallet = ?").bind(`v2:${other.wallet}`).first()).toBeNull();
  });

  it("counts v2 claims apart from v1 claims", async () => {
    const { wallet, body } = await claim();
    await bindings.DB!.prepare("INSERT INTO faucet_claims (wallet, claimed_at) VALUES (?, ?)").bind(`v2:${wallet}`, Date.now()).run();
    expect((await route(v2env, "/v1/faucet", { method: "POST", body: body("v2") })).status).toBe(429);

    const other = await claim();
    await bindings.DB!.prepare("INSERT INTO faucet_claims (wallet, claimed_at) VALUES (?, ?)").bind(other.wallet, Date.now()).run();
    // A v1 claim today does not use up the v2 one: it gets past the claim check to the (stubbed, failing) RPC.
    vi.stubGlobal("fetch", async () => { throw new Error("offline"); });
    try {
      const res = await route(v2env, "/v1/faucet", { method: "POST", body: other.body("v2") }).catch(() => null);
      expect(res?.status).not.toBe(429);
    } finally {
      vi.unstubAllGlobals();
    }
  });
}
