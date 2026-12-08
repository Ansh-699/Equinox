# Mainnet: deploy for the least SOL, tear down for the most back

Researched 2026-10-28. Four researchers plus my own checks against Agave and MagicBlock source, live mainnet RPC and devnet accounts.

## Answer

| | SOL today (5,080 lamports/byte) | Comes back on teardown? |
|---|---|---|
| Program (realistic v3 build, ~302 KB) | 1.535 | Yes, all but 0.0008 |
| Market accounts, 27 per market | 1.203 each | Only after we add a close instruction. Today: never |
| MagicBlock delegation deposit | 0.06–0.09 per market, per delegation | No, MagicBlock's session fee takes all of it |
| Commit fees | ~0.13 per market per day | No |
| Deploy transaction fees | ~0.002 | No |

Rent only moves money in and out of a deposit. Commit fees are the real cost. Three markets at today's cadence burn about 0.4 SOL a day, which is more than the program deposit every four days.

**To spend the least:**
1. Ship the v3-only build.
2. Add the teardown instructions *before* mainnet, because they cannot be added after the program is closed.
3. Commit only the accounts that changed.
4. Consider fewer book pages.
5. Deploy after rent steps 3–5 if they land in time, or deploy now and re-upload once they land to collect the difference.

**To get the most back:** pause, empty and undelegate each market. Close its accounts and vault through the program, and only then close the program. Never deploy with `--final`.

## Brief

- **Question:** how do we deploy Equinox to mainnet for the least SOL, and tear it down later recovering the most?
- **Decision it informs:**
  - deploy method, flags and timing;
  - the program changes needed before mainnet;
  - the teardown runbook.
- **Constraints:**
  - keep the upgrade authority;
  - no safety regressions;
  - V3 markets of 27 accounts delegated to MagicBlock.
- **Answered when:** every deposit and fee has a figure and a "refundable?" answer, and the deploy and teardown steps are concrete.

## Findings

### 1. Program deposit is fully refundable, except a 0.0008 SOL stub (VERIFIED)

- **Two accounts.** A deploy creates a 36-byte Program account (0.00083 SOL) and ProgramData, which is a 45-byte header plus the code.
  - `Close` returns every ProgramData lamport to a recipient you name.
  - It never touches the Program account, which stays as a tombstone, and the program ID can never be reused.
  - Sources: Agave loader source, read locally (4.2.2) and on master; the CLI warning text. [S1][S2]
- **`--final` locks it forever.** It sets the authority to none, and `Close` then fails with `Immutable`. [S1]
- **One copy, not two.** The CLI checks the payer for the buffer rent plus fees, and the deploy instruction refunds the buffer before it funds ProgramData. So the peak need is about one copy of the rent. [S1][S2]
  - Disputed: one researcher said 2x. The source says 1x.
- **Fees are tiny.** Each write transaction carries `PACKET_DATA_SIZE - 1` minus overhead, about 1 KB. A 302 KB program needs about 300 transactions × 5,000 lamports, roughly 0.0015 SOL plus any priority fee. [S2]
- **Implication:** deploy cost is a deposit, not a spend. Keep the authority, ideally on a hardware wallet or a multisig.
- **Would change this:** SIMD-0432 ("Reclaim Closed Program", in review, inactive) would also refund the stub and free the ID. [S3]

### 2. Rent cuts are recoverable by re-uploading (VERIFIED)

- **Upgrade refunds the excess.** It sets ProgramData to the current rent minimum and sends the rest to a spill account. [S1]
  - Re-uploading the same binary after a cut costs about 0.0015 SOL in fees and returns the difference.
  - Disputed: one researcher said the excess comes back only on close. The source shows upgrade returns it.
- **Market accounts keep their old balance.** Each step leaves them over-funded, and the excess comes back only when the program moves it, by a close or a sweep instruction. [S4][S5]
- **Mainnet status, read 2026-10-28:**
  - Steps 1 (6,333) and 2 (5,080) are active.
  - Steps 3 (2,575), 4 (1,322) and 5 (696) are inactive.
  - SIMD-0438 (revert to 6,960) exists and is inactive.
- **Timing:** "expected with Agave 4.4 in November 2026" per two secondary sources. Medium confidence, no date. [S4][S6]
- **Implication:** deploying now costs only the time the money is locked. Deploying after step 5 needs about 0.21 SOL for the program instead of 1.535.

### 3. No other loader or cheaper deploy path (VERIFIED)

- **Loader-v4 is dead.** Its feature gate is the placeholder `LoaderV4WasAbandoned1111…`. It is absent on chain, and Agave master has no v4 CLI or program. [S7][S3]
- **No deploy service saves SOL.** Rent is over 99.8% of the bill. [S2]
- **Inactive SIMDs that would help:**
  - 0433: upgrade resizes ProgramData to the code length and refunds the shrink;
  - 0684: allows prefunded ProgramData;
  - 0430: relaxed buffers.
- **Active:** SIMD-0431 makes an `ExtendProgram` add at least 10 KiB. [S3][S7]
- **Implication:** deploy with the default `--max-len` and no headroom. The CLI auto-extends on upgrade.

### 4. Market accounts can never come back today (VERIFIED, codebase)

- **No close path.**
  - No instruction closes the core, 18 book pages, 4 seat shards, 4 event shards, the oracle snapshot or the USDC vault token account.
  - `CLOSE_MARKET` only pauses a market, and only on the legacy layout.
  - The two 84-byte deposit and withdrawal receipts each trader opens per market are never closed either: about 0.001 SOL each, paid by the trader.
- **Ownership blocks recovery.** Only the owning program can debit an account or reassign it, and only once its data is zeroed. [S8]
  - A closed program cannot run, so closing it first strands every market deposit permanently. That is inference from runtime rules; no postmortem was found. [S8][S1]
- **Precedent:**
  - OpenBook v2 `close_market` requires an admin signature, an expired market, zero deposits and fees, and an empty book and event heap, then closes 4 accounts to a chosen destination.
  - Mango v4's version works only on test groups. [S9]
- **Implication:** these instructions must ship in the first mainnet build:
  - `CloseV3Market`;
  - vault close;
  - oracle-snapshot close;
  - receipt close for traders;
  - optionally `SweepExcessRent`, for early recovery after rent cuts.
- **Prerequisites:** close needs an empty market. That in turn needs the missing v3 pause, close-only and fee/insurance withdrawal instructions.

### 5. How to close safely (VERIFIED)

- **Order.** Credit the recipient, set lamports to 0, zero or resize the data to 0, then assign the account to the System Program.
  - Assign works only if the program owns the account, it is writable, and its data is zeroed or empty. [S8]
  - Pinocchio's `close()` zeroes owner, lamports and length. The caller must move the lamports first. [S10]
- **Recipient check.** Pinocchio does not check that the recipient differs from the account; Anchor and SPL Token do. Closing an account into itself burns its lamports, so add the check. [S10][S11]
- **Revival.** Reassigning to the System Program with length 0 makes a same-transaction refund harmless. Only checking lamports is not enough. [S12][S11]
- **Vault.** SPL Token `CloseAccount` needs a zero balance and the vault PDA signing. Token-2022 with a transfer fee also needs withheld fees harvested. Mainnet USDC is classic SPL. [S13]

### 6. MagicBlock: deposits are spent and commits are the running cost (VERIFIED)

- **Fees raised 10x on 2026-10-01** (PR #204). The session fee is now 3,000,000 lamports, and each commit after the first costs 1,000,000. Both come out of the delegation deposit, capped at the deposit. [S14][S15]
- **Undelegation takes the fee first.** It computes `min(session + commits, record + metadata lamports)` and refunds only the rest. [S16]
- **Measured on devnet:**
  - our 108 records (4 markets × 27) hold 1,137,920 lamports each;
  - metadata accounts hold 1.17–1.60M.
  - The deposit is about 2.3–2.8M lamports per account, below the 3M session fee, so the refund is 0.
  - That is 0.06–0.09 SOL lost per market for every delegate and undelegate cycle. [S16]
- **Live commit fees.**
  - With a delegated fee payer, each account's first 25 commits are free.
  - After that, every commit costs 1,000,000 lamports per committed account (measured on devnet, Dec 2 2026; the pinned crate's 100,000 constant is not what the validator charges).
  - At 27 accounts every 30 minutes that is 0.13 SOL per market per day, which matches our measured 0.118. [S17]
  - No source says unchanged accounts are skipped. A diff-commit proposal is open (issue #100, low confidence). [S18]
- **Ephemeral (ER-only) accounts:**
  - rent is `(len + 60) × 32` lamports, about 0.0003 SOL for a 10 KB page instead of 0.052;
  - they have no L1 account and never commit;
  - but whether they survive a validator restart is undocumented. [S19][S20]
- **Mainnet ERs** exist in Asia, the EU, the US and as a TEE. [S21]
- **Implication:**
  - every account we delegate costs about 0.0023–0.0028 SOL per session, which is sunk, plus 0.0048 SOL per day in commits;
  - fewer accounts and commits of only the dirty ones are the levers;
  - avoid undelegate and redelegate cycles.

### 7. Program size: what a real mainnet build weighs (measured)

| Build | Size | SOL today | SOL at step 5 |
|---|---|---|---|
| Current `main` | 582,848 | 2.962 | 0.406 |
| v3-only + this branch, opt 3 | 380,024 | 1.931 | 0.265 |
| v3-only + branch + safe settings, opt 3 | 337,816 | 1.717 | 0.235 |
| v3-only + branch + safe settings, opt "s" | 301,912 | 1.535 | 0.210 |

The safe settings are sBPF v3, no panic locations, and inline threshold 25. Opt "s" cost up to 70% more compute on session instructions in earlier tests, so measure compute on the v3 hot path before choosing it.

## What to do

### Before mainnet (program and keeper changes)

Items 1 and 2 are built on `exp/slim-place-order` (`src/teardown.rs`, opcodes 68–72):

| Opcode | Instruction | Where | Rules |
|---|---|---|---|
| 68 | `SetV3AdminMode` | Rollup or L1 | Market authority only. Admin mode 0 is open, 1 is close-only, 2 is halted. |
| 69 | `WithdrawV3ProtocolFees` | L1, after undelegation | See below. |
| 70 | `WithdrawV3Insurance` | L1, after undelegation | Same rules as 69, for the insurance ledger. |
| 71 | `CloseV3Market` | L1, after undelegation | See below. |
| 72 | `CloseV3Receipt` | L1 | Trader closes a deposit or payout receipt once the market is a tombstone. |

**Admin mode (68)** lives in its own core byte (1792). The oracle rewrites `mode` on every update, so it cannot be used for this.
- **Close-only** accepts only reduce-only orders. Cancels, liquidations and withdrawals continue.
- **Halted** blocks orders, liquidations, funding and both withdrawal paths. Cancels still work.

**Fee and insurance withdrawal (69, 70)** require:
- the market authority;
- a restored, committed and reconciled bundle;
- an amount no larger than the ledger;
- a vault that still covers every trader claim after the payout.

**`CloseV3Market` (71)** requires:
- the market authority;
- a `NotDelegated` or `Restored` core;
- zero trader liability, fees and insurance;
- empty books, no seat holding collateral, a position, reserved margin or orders;
- an empty vault.

It closes:
- the vault, by a PDA-signed `CloseAccount`;
- the oracle snapshot, which must be the market's own;
- all 26 child accounts, all to the authority.

The core becomes an 8-byte tombstone (`STKMKX03`) so the PDA can never host a market again. Old receipts are cumulative counters, and a fresh market at the same address would let them credit or pay out twice.

**Tests:**
- `tests/runtime_v3_teardown.rs`: 5 LiteSVM tests. One tries to regrow a funded tombstone and confirms it fails.
- 20 of 20 seeded bugs, one per guard, fail them.
- The place-order differential test still matches byte for byte.
- The full suite passes (35 targets, 383 tests).
- Program: 568,880 bytes, 16.5 KB more than without these instructions.

**Skipped:**
- **`SweepExcessRent`.** It needs an undelegated market, and undelegating burns the 0.06–0.09 SOL delegation deposit. Closing already returns the excess.

**Known limits:**
- **No forced settlement.** A trader who never closes a position or withdraws blocks `CloseV3Market`. A forced settlement instruction at the mark price would be needed.
- **Fee withdrawal needs an undelegated market.** So fees come out at teardown, or on a rare planned undelegation.
- **No clients yet.** The TypeScript client, keeper and runbook scripts do not call these instructions.

Still to do:

3. **Drop the legacy code** and keep this branch's `risk.rs` outlining: about 300–340 KB instead of 583 KB.
4. **Keeper commits only accounts whose bytes changed** since the last commit.
5. **Decide the book page count.**
   - 3 pages per side cuts a market from 27 to 15 accounts: deposit 0.574 instead of 1.203 SOL, and about 44% less in commit fees.
   - Capacity drops to 345 nodes per side.
   - This is a layout change across the program, keeper, Worker and web.

### Deploy

1. Build, then check the size and rent: `solana rent <len+45> --url mainnet-beta`.
2. Fund the payer with the program rent plus about 0.01 SOL.
3. Deploy:

   ```
   solana program deploy target/deploy/equinox.so \
     --program-id <program-keypair.json> \
     --upgrade-authority <authority> \
     --with-compute-unit-price <current priority fee> \
     --max-sign-attempts 1000 --use-rpc   # with a staked RPC
   ```

   - No `--final`, and no `--max-len` headroom.
4. If the deploy fails, nothing is lost. Recover the buffer with `solana-keygen recover` and the printed seed phrase, then resume with `--buffer`. Or refund it with `solana program close --buffers`. [S2][S6]
5. After rent steps 3–5 activate, re-upload the same binary to get the excess back through the spill account.
6. Create only the markets you will use. Each market costs:
   - 1.203 SOL of deposit;
   - 0.06–0.09 SOL of delegation deposit, which is sunk;
   - a commit-fee float topped up by the keeper.

### Teardown (in this order)

1. Set close-only: `SetV3AdminMode` with mode 1 (opcode 68), sent to the rollup. Let traders close positions and withdraw.
2. Commit and undelegate. The delegation deposit is consumed here, and the core's leftover commit float returns with the core.
3. Reconcile the vault, then withdraw protocol fees (69) and insurance (70) to the authority's token account.
4. `CloseV3Market` (71). This returns about 1.203 SOL per market plus the leftover float, and closes the vault and the oracle snapshot.
5. Traders reclaim their deposit and payout receipts (72).
6. Close the program: `solana program close <ID> --recipient <you> --bypass-warning`. This returns the whole ProgramData balance; the 0.0008 SOL stub stays.
7. Run `solana program show --buffers` and close any leftovers.

**Worked example, 3 markets, deployed today:**
- **Deposited:** about 5.34 SOL.
  - Program: 1.535.
  - Market accounts: 3.609.
  - Delegation deposits: 0.19.
  - Small accounts: about 0.01.
- **Back at teardown:** about 5.15 SOL plus the leftover float.
- **Spent:** commit fees for however long it ran, plus about 0.2 SOL fixed.

## Open questions

- **Rent step 3–5 dates.** Watch `solana feature status --url mainnet-beta` for `SIMD-0437-3`.
- **Mainnet delegation deposit size.** PR #204 adds legacy-rent sizing; devnet records show the current rate. Delegate one test account on mainnet and read the record and metadata lamports.
- **How many of the 27 accounts change per 30 minutes.** Diff consecutive commits on devnet. This sets the dirty-only saving.
- **Ephemeral account durability across a validator restart.** Ask MagicBlock or test on devnet before moving books ER-only.
- **Compute of opt "s" and inline-threshold builds on the v3 hot path.** Use `runtime_v3_place_diff.rs`.

## Sources

- [S1] Agave `programs/bpf_loader/src/lib.rs`, `Close`/`Upgrade`/`DeployWithMaxDataLen` (primary, 4.2.2 local + master 2026-10-28)
- [S2] Agave `cli/src/program.rs` (primary, master 2026-10-28): https://github.com/anza-xyz/agave/blob/master/cli/src/program.rs
- [S3] SIMD-0432 / 0433 / 0684 / 0430 proposals (primary, 2026): https://github.com/solana-foundation/solana-improvement-documents/tree/main/proposals
- [S4] Chainstack, rent reduction and reclaiming excess (secondary, 2026): https://docs.chainstack.com/docs/solana-rent-reduction-reclaim-excess-rent
- [S5] Raydium docs, rent and reclaimable rent (secondary, 2026): https://docs.raydium.io/solana-fundamentals/rent-and-reclaimable-rent
- [S6] Solana, reduced rent (primary, 2026): https://solana.com/upgrades/reduced-rent
- [S7] Live mainnet feature status and rent, `solana feature status` / `solana rent` (primary, read 2026-10-28)
- [S8] Agave `transaction-context/src/instruction_accounts.rs` (primary, 2026-10-20): https://github.com/anza-xyz/agave/blob/master/transaction-context/src/instruction_accounts.rs
- [S9] OpenBook v2 `close_market`, Mango v4 `perp_close_market` (primary, source): https://github.com/openbook-dex/openbook-v2 , https://github.com/blockworks-foundation/mango-v4
- [S10] Solana SDK `account-view` `close`/`close_unchecked` (primary, 2026-10-08): https://github.com/anza-xyz/solana-sdk/blob/master/account-view/src/lib.rs
- [S11] Anchor `lang/src/common.rs` close (primary, v1.2.1 2026-10-06): https://github.com/solana-foundation/anchor/blob/master/lang/src/common.rs
- [S12] Solana course, closing accounts (secondary): https://solana.com/developers/courses/program-security/closing-accounts
- [S13] SPL Token `process_close_account` (primary): https://github.com/solana-program/token/blob/main/program/src/processor.rs
- [S14] MagicBlock delegation-program `consts.rs` (primary, read 2026-10-28): https://github.com/magicblock-labs/delegation-program/blob/master/interface/src/legacy/consts.rs
- [S15] MagicBlock delegation-program PR #204, merged 2026-10-01 (primary): https://github.com/magicblock-labs/delegation-program/pull/204
- [S16] MagicBlock `undelegate.rs` fee settlement (primary) + devnet `getProgramAccounts` on the delegation program (measured 2026-10-28): https://github.com/magicblock-labs/delegation-program/blob/master/program/src/legacy/processor/fast/undelegate.rs
- [S17] MagicBlock fees and commit economics (primary docs): https://docs.magicblock.gg/pages/ephemeral-rollups-ers/introduction/fees-and-commit-economics
- [S18] delegation-program issue #100, CommitDiff (primary, status unknown): https://github.com/magicblock-labs/delegation-program/issues/100
- [S19] MagicBlock ephemeral accounts (primary docs): https://docs.magicblock.gg/pages/ephemeral-rollups-ers/introduction/ephemeral-accounts
- [S20] magicblock-validator `ephemeral_accounts/mod.rs` (primary): https://github.com/magicblock-labs/magicblock-validator/blob/master/programs/magicblock/src/ephemeral_accounts/mod.rs
- [S21] MagicBlock quickstart, mainnet endpoints (primary docs): https://docs.magicblock.gg/pages/ephemeral-rollups-ers/how-to-guide/quickstart
