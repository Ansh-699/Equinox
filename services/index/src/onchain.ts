// Reads an Equinox oracle snapshot (128 bytes, programs/equinox/src/oracle_snapshot.rs)
// from Solana RPC, to show the index beside the price the program trades on.

export type Snapshot = { price: number; confidence: number; publishedAt: number; sequence: number; open: boolean; authenticated: boolean };

const SIZE = 128;
const DISCRIMINATOR = "STKORS03";
const OFFSET = { exponent: 49, price: 53, confidence: 61, publish: 69, sequence: 77, status: 86, authenticated: 87 } as const;

export function decodeSnapshot(bytes: Uint8Array): Snapshot | null {
  if (bytes.length !== SIZE || new TextDecoder().decode(bytes.subarray(0, 8)) !== DISCRIMINATOR) return null;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const exponent = view.getInt32(OFFSET.exponent, true);
  // Divide for negative exponents: 10 ** -5 is inexact (and differs between V8 versions), 10 ** 5 is not.
  const scaled = (raw: bigint) => (exponent < 0 ? Number(raw) / 10 ** -exponent : Number(raw) * 10 ** exponent);
  return {
    price: scaled(view.getBigInt64(OFFSET.price, true)),
    confidence: scaled(view.getBigUint64(OFFSET.confidence, true)),
    publishedAt: Number(view.getBigUint64(OFFSET.publish, true)),
    sequence: Number(view.getBigUint64(OFFSET.sequence, true)),
    open: bytes[OFFSET.status] === 0,
    authenticated: bytes[OFFSET.authenticated] === 1,
  };
}

export async function readSnapshot(rpcUrl: string, address: string, fetch = globalThis.fetch): Promise<Snapshot | null> {
  const response = await fetch(rpcUrl, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "getAccountInfo", params: [address, { encoding: "base64", commitment: "confirmed" }] }),
    signal: AbortSignal.timeout(10_000),
  });
  const body = (await response.json()) as { result?: { value?: { data: [string, string] } | null }; error?: { message: string } };
  if (body.error) throw new Error(`getAccountInfo: ${body.error.message}`);
  const data = body.result?.value?.data?.[0];
  return data ? decodeSnapshot(Buffer.from(data, "base64")) : null;
}
