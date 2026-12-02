// PayWithdrawal on L1 for a committed ticket; anyone may send it, it pays
// only the owner's canonical token account and only once per ticket.
//
//   node scripts/v2/pay-withdrawal.mjs --owner <wallet> --mint <mint> [--send]
import { address } from "@solana/kit";
import { banner, loadSigner, options, rpcFor, send, v2 } from "./lib.mjs";

const o = options();
banner(o, "equinox-v2 pay withdrawal");
const payer = await loadSigner(o.keypair);
const ix = await v2.ix.payWithdrawal({ owner: address(o.get("owner")), mint: address(o.get("mint")) });
await send(o, rpcFor(o.l1), "PayWithdrawal", [ix], payer);
