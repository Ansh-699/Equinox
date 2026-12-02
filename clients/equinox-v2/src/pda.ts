/** PDA derivations, matching `programs/equinox-v2/src/state.rs`. */
import { getAddressEncoder, getProgramDerivedAddress, type Address, type ReadonlyUint8Array } from "@solana/kit";
import {
  ATA_PROGRAM_ID,
  DELEGATION_PROGRAM_ID,
  FUND_INSURANCE,
  PROGRAM_ID,
  SEEDS,
  TOKEN_PROGRAM_ID,
} from "./constants.ts";

const text = new TextEncoder();
const key = (a: Address) => getAddressEncoder().encode(a);
const u16 = (n: number) => new Uint8Array([n & 0xff, n >> 8]);

async function pda(seeds: (string | ReadonlyUint8Array)[], program: Address = PROGRAM_ID): Promise<Address> {
  const bytes = seeds.map((s) => (typeof s === "string" ? text.encode(s) : s));
  return (await getProgramDerivedAddress({ programAddress: program, seeds: bytes }))[0];
}

export const exchangePda = () => pda([SEEDS.exchange]);
export const vaultPda = () => pda([SEEDS.vault]);
export const vaultAuthorityPda = () => pda([SEEDS.vaultAuthority]);
export const checkpointPda = () => pda([SEEDS.checkpoint]);
export const priceBoardPda = () => pda([SEEDS.priceBoard]);
export const lpConfigPda = () => pda([SEEDS.lpConfig]);
export const receiptPda = (owner: Address) => pda([SEEDS.receipt, key(owner)]);
export const userPda = (owner: Address) => pda([SEEDS.user, key(owner)]);
export const ticketPda = (owner: Address) => pda([SEEDS.ticket, key(owner)]);
export const sessionPda = (owner: Address, sessionKey: Address) => pda([SEEDS.session, key(owner), key(sessionKey)]);
export const marketPda = (index: number) => pda([SEEDS.market, u16(index)]);

export async function bookPagePda(index: number, side: number, page: number): Promise<Address> {
  return pda([SEEDS.book, key(await marketPda(index)), new Uint8Array([side]), new Uint8Array([page])]);
}

export async function ringPda(index: number): Promise<Address> {
  return pda([SEEDS.ring, key(await marketPda(index))]);
}

/** Owner key of the insurance fund (kind 0) or the LP vault (kind 1): an off-curve PDA. */
export const fundOwner = (kind: number) => pda([kind === FUND_INSURANCE ? SEEDS.insurance : SEEDS.lpVault]);

export const ataPda = (owner: Address, mint: Address) =>
  pda([key(owner), key(TOKEN_PROGRAM_ID), key(mint)], ATA_PROGRAM_ID);

/** `["magic-fee-vault", validator]` under the delegation program. */
export const feeVaultPda = (validator: Address) => pda(["magic-fee-vault", key(validator)], DELEGATION_PROGRAM_ID);

export async function delegationPdas(account: Address) {
  return {
    buffer: await pda(["buffer", key(account)]),
    record: await pda(["delegation", key(account)], DELEGATION_PROGRAM_ID),
    metadata: await pda(["delegation-metadata", key(account)], DELEGATION_PROGRAM_ID),
  };
}
