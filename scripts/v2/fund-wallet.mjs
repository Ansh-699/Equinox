// Sends devnet SOL and test USDC to a wallet so it can try the exchange. The
// SOL comes from --keypair (the deployer by default) and the USDC is minted
// by the collateral mint's authority, so only the exchange operator can run
// this: it is how a tester or the browser test gets funds.
//
//   node scripts/v2/fund-wallet.mjs --to <wallet> [--sol 0.05] [--usdc 1000]
//     [--mint-authority ~/.config/solana/eqv2-mint-authority.json] [--send]
import { homedir } from "node:os";
import { address } from "@solana/kit";
import { getTransferSolInstruction } from "@solana-program/system";
import { getCreateAssociatedTokenIdempotentInstruction, getMintToInstruction } from "@solana-program/token";
import { accountBytes, banner, loadSigner, options, rpcFor, send, v2 } from "./lib.mjs";

const o = options({ sol: "0.05", usdc: "1000", "mint-authority": `${homedir()}/.config/solana/eqv2-mint-authority.json` });
banner(o, "equinox-v2 fund a wallet");
const to = address(o.get("to") ?? (() => { throw new Error("--to <wallet> is required"); })());
const l1 = rpcFor(o.l1);
const payer = await loadSigner(o.keypair);
const minter = await loadSigner(o["mint-authority"]);
const mint = v2.decodeExchange((await accountBytes(l1, await v2.exchangePda())).data).collateralMint;
const ata = await v2.ataPda(to, mint);
const lamports = BigInt(Math.round(Number(o.sol) * 1e9));
const atoms = BigInt(Math.round(Number(o.usdc) * 1e6));

await send(o, l1, `fund ${to}: ${o.sol} SOL and ${o.usdc} test USDC`, [
  ...(lamports > 0n ? [getTransferSolInstruction({ source: payer, destination: to, amount: lamports })] : []),
  getCreateAssociatedTokenIdempotentInstruction({ payer, ata, owner: to, mint }),
  ...(atoms > 0n ? [getMintToInstruction({ mint, token: ata, mintAuthority: minter, amount: atoms })] : []),
], payer, [minter]);
