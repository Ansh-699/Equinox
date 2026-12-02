# equinox-v2 TypeScript client

In-repo client for [`programs/equinox-v2`](../../programs/equinox-v2/README.md),
built on `@solana/kit`: PDA helpers, account decoders and one async
instruction builder per opcode. The keeper (`services/keeper-v2`) and the
deploy scripts (`scripts/v2`) use it.

| File | Contents |
| --- | --- |
| `src/constants.ts` | program ids, seeds, opcodes, enums, error names |
| `src/pda.ts` | every PDA, the fund owners, ATAs, delegation and fee-vault PDAs |
| `src/accounts.ts` | decoders for Exchange, UserAccount, Market, PriceBoard, Checkpoint, LpConfig, TradingSession, fill ring |
| `src/instructions.ts` | builders for opcodes 0-31; pass `rollup: { validator }` for the delegation or commit tails |
| `fixtures/v2.json` | generated from Rust, see below |

```ts
import { ix, userPda, decodeUserAccount } from "@/clients/equinox-v2/src";
const place = await ix.placeOrder({ signer, index: 0, side: 0, kind: 0, stp: 0, price: 1_000_000n, quantity: 5n, clientOrderId: 1n });
```

## Fixtures

`programs/equinox-v2/tests/abi_fixtures.rs` runs every instruction against
the program in LiteSVM, records each one as sent, and writes the layouts,
PDAs, live account bytes and those instructions to `fixtures/v2.json`.
`src/client.test.ts` rebuilds every recorded instruction and decodes every
sample, so a layout or wire change in Rust fails here until both sides
agree.

```sh
npm run generate:equinox-v2-fixtures   # after a Rust layout or wire change
npm run check:equinox-v2-fixtures      # fails if the committed file is stale
npx vitest run clients/equinox-v2
```

Fixtures come from local mode, so the rollup tails are checked against the
PDAs in the fixture rather than a recorded rollup transaction.
