"use client";

import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { address } from "@solana/kit";
import * as v2 from "@/clients/equinox-v2/src";
import type { PriceSlot } from "@/clients/equinox-v2/src";
import { openWalletDrawer, TopBar } from "@/components/layout/top-bar";
import { useAppAuth } from "@/components/app-providers";
import { usePrivyIdentity } from "@/components/privy-identity-context";
import { Badge, BUTTON_DANGER, BUTTON_PRIMARY, BUTTON_SECONDARY, Card, EmptyState, FOCUS_RING, InfoTip, SegmentedTabs, StatTile, type Tone } from "@/components/ui/primitives";
import { explorerTx, V2_CONFIG } from "./config";
import { rollup } from "./chain";
import {
  accountSummary, ASK, BID, bookSide, initialMarginBps, formatShares, formatUsd, lotsFromShares, marketStatus, myOrders, orderProblem, positionViews, priceFromUsd, priceUsd,
  shortAddress, sharesOf, topOfBook, usd, type Level,
} from "./model";
import { useActions, useBase, useRollup, type LogEntry } from "./use-v2";
import { useSession } from "./session";
import { v2Signer } from "./signer";
import { requestTestFunds } from "@/lib/faucet-client";

const SLIPPAGE_BPS = 100n;
const LOW_SOL_LAMPORTS = 15_000_000n;
const INPUT = "h-[38px] w-full rounded-[6px] border border-[var(--t-border-strong)] bg-[var(--t-surface)] px-3 pr-14 text-[13px] text-[var(--t-text)] tnum placeholder:text-[var(--t-text-3)] focus-visible:outline focus-visible:outline-2 focus-visible:outline-[var(--t-up)]";
const LABEL = "text-[10.5px] font-medium uppercase tracking-[0.06em] text-[var(--t-text-3)]";
const SMALL_BUTTON = `inline-flex h-[30px] items-center justify-center whitespace-nowrap rounded-[6px] border border-[var(--t-border-strong)] bg-[var(--t-surface)] px-3 text-[12px] font-medium text-[var(--t-text)] transition-colors hover:bg-[var(--t-surface-3)] disabled:cursor-not-allowed disabled:opacity-50 ${FOCUS_RING}`;
const CHIP = "h-[26px] rounded-[6px] border border-[var(--t-border-strong)] bg-[var(--t-surface)] text-[11.5px] text-[var(--t-text-2)] hover:text-[var(--t-text)]";

type Kind = "market" | "limit" | "post";

const STATUS_TONE: Record<ReturnType<typeof marketStatus>["state"], Tone> = { open: "up", "reduce-only": "warn", locked: "warn", halted: "down", "no-price": "muted" };

export function V2Terminal() {
  const auth = useAppAuth();
  const identity = usePrivyIdentity();
  // The chosen wallet is read from at once and signs its own transactions (see ./signer).
  const owner = auth.walletAddress;
  const signer = useMemo(() => v2Signer(owner, identity), [owner, identity]);
  const signingReady = signer.address !== null;
  const [marketIndex, setMarketIndex] = useState(1);
  const market = V2_CONFIG.markets.find((m) => m.index === marketIndex) ?? V2_CONFIG.markets[0];
  const rollupState = useRollup(market.index, owner);
  const baseState = useBase(owner);
  const data = rollupState.data;
  const base = baseState.data;
  const refreshAll = useCallback(() => { void rollupState.refresh(); void baseState.refresh(); }, [rollupState, baseState]);
  const actions = useActions(signer, refreshAll);
  const [now, setNow] = useState(() => Math.floor(Date.now() / 1000));
  useEffect(() => { const timer = setInterval(() => setNow(Math.floor(Date.now() / 1000)), 1000); return () => clearInterval(timer); }, []);
  const session = useSession(owner, now, actions);

  const slot = data?.slots.get(market.index);
  const status = marketStatus(data?.market?.mode ?? 0, data?.market?.checkpointLock ?? 0, slot, now);
  const epoch = data?.market?.bookEpoch ?? 0;
  const asks = useMemo(() => bookSide(data?.pages ?? [], ASK, epoch, owner ?? undefined), [data?.pages, epoch, owner]);
  const bids = useMemo(() => bookSide(data?.pages ?? [], BID, epoch, owner ?? undefined), [data?.pages, epoch, owner]);
  const summary = useMemo(() => accountSummary(data?.user ?? null, base?.receipt ?? null, data?.ticket ?? null, data?.slots ?? new Map()), [data, base?.receipt]);
  const positions = useMemo(() => positionViews(data?.user ?? null, data?.slots ?? new Map()), [data]);
  const orders = useMemo(() => (owner ? myOrders(data?.pages ?? [], epoch, owner) : []), [data?.pages, epoch, owner]);
  const myPosition = positions.find((p) => p.market === market.index)?.base ?? 0n;
  const available = summary.free + summary.pendingDeposit;
  const writes = V2_CONFIG.writes && signingReady;

  return (
    <div className="min-h-screen bg-[var(--t-bg)] text-[var(--t-text)]">
      <TopBar active="v2" auth={auth} />
      <main className="mx-auto grid max-w-[1280px] gap-4 p-4 lg:grid-cols-[minmax(0,1fr)_340px]">
        <div className="flex min-w-0 flex-col gap-4">
          <div className="flex flex-wrap items-center gap-2 text-[12px] text-[var(--t-text-2)]">
            <Badge tone="warn">v2 · devnet</Badge>
            <span>One vault, cross-margin accounts, an order book that lives in a MagicBlock rollup. Test funds only.</span>
          </div>
          <MarketHeader marketIndex={marketIndex} onSelect={setMarketIndex} slot={slot} lastTrade={data?.market?.lastTradePrice ?? 0n} scale={market.scale}
            oi={data?.market ? [data.market.openInterestLong, data.market.openInterestShort] : null} premiumBps={data?.market?.fundingPremiumBps ?? null} status={status} loading={!data} />
          {rollupState.error ? <p role="alert" className="rounded-[8px] border border-[var(--t-down)] p-3 text-[12px] text-[var(--t-down)]">Cannot read the rollup: {rollupState.error}</p> : null}
          <AccountPanel auth={auth} owner={owner} signingReady={signingReady} base={base} summary={summary} hasRollupAccount={data?.user != null} actions={actions} writes={writes} available={available} />
          <div className="grid gap-4 xl:grid-cols-[280px_minmax(0,1fr)]">
            <BookCard asks={asks} bids={bids} scale={market.scale} loading={!data} onPick={(price) => window.dispatchEvent(new CustomEvent("eqv2:price", { detail: price }))} />
            <Tabs positions={positions} orders={orders} market={market.index} scale={market.scale} actions={actions} session={session} owner={owner} writes={writes}
              asks={asks} bids={bids} />
          </div>
        </div>
        <aside className="flex flex-col gap-4">
          <TicketCard market={market} owner={owner} status={status.state} signingReady={signingReady} slot={slot} tick={data?.market?.tickSize ?? 100n} lot={data?.market?.lotSize ?? 1n}
            asks={asks} bids={bids} available={available} position={myPosition} actions={actions} session={session} writes={writes} auth={auth} />
        </aside>
      </main>
    </div>
  );
}

function MarketHeader({ marketIndex, onSelect, slot, lastTrade, scale, oi, premiumBps, status, loading }: {
  marketIndex: number; onSelect: (index: number) => void; slot: PriceSlot | undefined; lastTrade: bigint; scale: number;
  oi: [bigint, bigint] | null; premiumBps: bigint | null; status: ReturnType<typeof marketStatus>; loading: boolean;
}) {
  return (
    <div className="flex flex-col gap-3">
      <SegmentedTabs label="Market" value={String(marketIndex) as string} onChange={(id) => onSelect(Number(id))}
        tabs={V2_CONFIG.markets.map((m) => ({ id: String(m.index), label: m.name }))} />
      <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
        <StatTile label="Index price" loading={loading} size="lg" value={slot && slot.price > 0n ? formatUsd(priceUsd(slot.price, scale)) : "—"} hint={<Badge tone={STATUS_TONE[status.state]} dot>{status.label}</Badge>} />
        <StatTile label="Last trade" loading={loading} value={lastTrade > 0n ? formatUsd(priceUsd(lastTrade, scale)) : "—"} />
        <StatTile label="Open interest" loading={loading} value={oi ? `${formatShares(sharesOf(oi[0], scale))} long` : "—"} hint={oi ? `${formatShares(sharesOf(oi[1], scale))} short` : undefined} />
        <StatTile label="Funding / 8h" loading={loading} value={premiumBps === null ? "—" : `${(Number(premiumBps) / 100).toFixed(2)}%`}
          hint={premiumBps === null || premiumBps === 0n ? "no premium" : premiumBps > 0n ? "longs pay shorts" : "shorts pay longs"} />
      </div>
    </div>
  );
}

function BookCard({ asks, bids, scale, loading, onPick }: { asks: Level[]; bids: Level[]; scale: number; loading: boolean; onPick: (price: bigint) => void }) {
  const depth = 8;
  const shownAsks = asks.slice(0, depth).reverse();
  const shownBids = bids.slice(0, depth);
  const max = [...shownAsks, ...shownBids].reduce((m, l) => (l.quantity > m ? l.quantity : m), 1n);
  const top = topOfBook(bids, asks);
  const row = (level: Level, side: "ask" | "bid") => (
    <button key={`${side}${level.price}`} type="button" onClick={() => onPick(level.price)} data-testid={`book-${side}`}
      className="relative flex w-full items-center justify-between px-3 py-[3px] text-[12px] hover:bg-[var(--t-surface-3)]">
      <span aria-hidden className={`absolute inset-y-0 right-0 ${side === "ask" ? "bg-[var(--t-down-soft)]" : "bg-[var(--t-up-soft)]"}`} style={{ width: `${Number((level.quantity * 100n) / max)}%` }} />
      <span className={`tnum relative ${side === "ask" ? "text-[var(--t-down)]" : "text-[var(--t-up)]"}`}>{priceUsd(level.price, scale).toFixed(2)}</span>
      <span className="tnum relative text-[var(--t-text)]">{level.mine > 0n ? "• " : ""}{formatShares(sharesOf(level.quantity, scale))}</span>
    </button>
  );
  return (
    <Card title="Order book" className="flex min-w-0 flex-col" bodyClassName="flex flex-1 flex-col p-0" action={<span className="text-[11px] text-[var(--t-text-3)]">price · shares</span>}>
      {loading ? <p className="p-4 text-[12px] text-[var(--t-text-2)]">Loading the book…</p> : shownAsks.length === 0 && shownBids.length === 0 ? (
        <EmptyState title="The book is empty">Orders rest here as soon as someone posts one. A limit order starts the book.</EmptyState>
      ) : (
        <div className="flex flex-1 flex-col py-2">
          {/* Asks rest on the spread from above and bids from below, so a thin book stays centred. */}
          <div className="flex flex-1 flex-col justify-end">{shownAsks.map((l) => row(l, "ask"))}</div>
          <div className="tnum my-1 flex justify-between border-y border-[var(--t-border)] px-3 py-1 text-[11.5px] text-[var(--t-text-2)]">
            <span>Spread</span><span>{top.spread === null ? "—" : formatUsd(priceUsd(top.spread, scale))}</span>
          </div>
          <div className="flex-1">{shownBids.map((l) => row(l, "bid"))}</div>
        </div>
      )}
    </Card>
  );
}

type Actions = ReturnType<typeof useActions>;
type Session = ReturnType<typeof useSession>;

function TicketCard({ market, owner, status, signingReady, slot, tick, lot, asks, bids, available, position, actions, session, writes, auth }: {
  market: (typeof V2_CONFIG.markets)[number]; owner: string | null; status: ReturnType<typeof marketStatus>["state"]; signingReady: boolean;
  slot: PriceSlot | undefined; tick: bigint; lot: bigint; asks: Level[]; bids: Level[]; available: bigint;
  position: bigint; actions: Actions; session: Session; writes: boolean; auth: ReturnType<typeof useAppAuth>;
}) {
  const [side, setSide] = useState<"buy" | "sell">("buy");
  const [kind, setKind] = useState<Kind>("market");
  const [price, setPrice] = useState("");
  const [size, setSize] = useState("");
  useEffect(() => {
    const pick = (event: Event) => setPrice(priceUsd((event as CustomEvent<bigint>).detail, market.scale).toFixed(2));
    window.addEventListener("eqv2:price", pick);
    return () => window.removeEventListener("eqv2:price", pick);
  }, [market.scale]);

  const sideCode = side === "buy" ? BID : ASK;
  const quantity = lotsFromShares(Number(size), market.scale, lot);
  // A market order is an immediate-or-cancel limit order priced through the far side of the book.
  const touch = side === "buy" ? asks[0]?.price : bids[0]?.price;
  const limit = kind === "market"
    ? touch === undefined ? null : side === "buy" ? ((touch + (touch * SLIPPAGE_BPS) / 10_000n + tick - 1n) / tick) * tick : ((touch - (touch * SLIPPAGE_BPS) / 10_000n) / tick) * tick
    : priceFromUsd(Number(price), market.scale, tick);
  const mark = slot && slot.price > 0n ? slot.price : null;
  const marginBps = slot ? initialMarginBps(slot) : 1000n;
  const problem = !owner ? null : kind === "market" && touch === undefined && status !== "no-price" ? "No resting orders to take; post a limit order instead."
    : orderProblem({ side: sideCode, price: limit, quantity, mark, imrBps: marginBps, free: available, position, status });
  // An unfinished form is not an error: the button says what is missing instead of a warning.
  const missing = problem !== null && problem.startsWith("Enter a ") ? problem.slice(0, -1) : null;
  const notional = limit && quantity ? usd(limit * quantity) : null;

  const submit = () => {
    if (!owner || !limit || !quantity) return;
    const code = kind === "market" ? v2.ORDER_IOC : kind === "post" ? v2.ORDER_POST_ONLY : v2.ORDER_LIMIT;
    void session.trade(`${side === "buy" ? "Buy" : "Sell"} ${size} ${market.name}`, async (who) => [
      await v2.ix.placeOrder({ ...who, index: market.index, side: sideCode, kind: code, stp: v2.STP_ABORT, price: limit, quantity, clientOrderId: BigInt(Date.now()) }),
    ]).then((ok) => { if (ok) setSize(""); });
  };
  const disabled = !writes || actions.busy || (owner !== null && problem !== null);

  return (
    <Card title="Place order" bodyClassName="flex flex-col gap-3 p-3">
      <SegmentedTabs label="Order type" value={kind} onChange={setKind} tabs={[{ id: "market", label: "Market" }, { id: "limit", label: "Limit" }, { id: "post", label: "Post-only" }]} />
      <div className="grid grid-cols-2 gap-2" role="group" aria-label="Order direction">
        {(["buy", "sell"] as const).map((s) => (
          <button key={s} type="button" aria-pressed={side === s} onClick={() => setSide(s)}
            className={`h-[38px] rounded-[6px] border text-[13px] font-medium ${side === s ? (s === "buy" ? "border-[var(--t-up)] bg-[var(--t-up-soft)] text-[var(--t-up)]" : "border-[var(--t-down)] bg-[var(--t-down-soft)] text-[var(--t-down)]") : "border-[var(--t-border-strong)] text-[var(--t-text-2)]"}`}>
            {s === "buy" ? "Buy / Long" : "Sell / Short"}
          </button>
        ))}
      </div>
      {kind === "market" ? (
        <p className="text-[11.5px] text-[var(--t-text-3)]">{touch === undefined ? "Nothing to take on this side yet." : <>Takes the best {side === "buy" ? "ask" : "bid"} at {formatUsd(priceUsd(touch, market.scale))}, up to 1% through it.</>}</p>
      ) : (
        <div className="flex flex-col gap-1.5">
          <label htmlFor="v2-price" className={LABEL}>Limit price</label>
          <div className="relative">
            <input id="v2-price" type="number" step="0.01" inputMode="decimal" placeholder={slot && slot.price > 0n ? priceUsd(slot.price, market.scale).toFixed(2) : "0.00"} value={price} onChange={(e) => setPrice(e.target.value)} className={INPUT} />
            <span className="pointer-events-none absolute inset-y-0 right-3 grid place-items-center text-[11px] text-[var(--t-text-3)]">USD</span>
          </div>
        </div>
      )}
      <div className="flex flex-col gap-1.5">
        <label htmlFor="v2-size" className={LABEL}>Size</label>
        <div className="relative">
          <input id="v2-size" type="number" step="0.01" inputMode="decimal" placeholder="0.00" value={size} onChange={(e) => setSize(e.target.value)} className={INPUT} />
          <span className="pointer-events-none absolute inset-y-0 right-3 grid place-items-center text-[11px] text-[var(--t-text-3)]">shares</span>
        </div>
        <div className="grid grid-cols-4 gap-1">{["0.1", "0.5", "1", "5"].map((s) => <button key={s} type="button" className={CHIP} onClick={() => setSize(s)}>{s}</button>)}</div>
      </div>
      <dl className="flex flex-col text-[12px]">
        {[
          ["Notional", notional === null ? "—" : formatUsd(notional)],
          [`Initial margin (${Number(marginBps) / 100}%)`, notional === null ? "—" : formatUsd((notional * Number(marginBps)) / 10_000)],
          ["Available", formatUsd(usd(available))],
        ].map(([k, v]) => <div key={k} className="flex items-baseline justify-between border-b border-[var(--t-border)] py-1.5 last:border-0"><dt className={LABEL}>{k}</dt><dd className="tnum">{v}</dd></div>)}
      </dl>
      {problem && !missing ? <p role="status" className="text-[11.5px] text-[var(--t-warn)]">{problem}</p> : null}
      {!V2_CONFIG.writes ? <p className="text-[11.5px] text-[var(--t-text-2)]">Orders are switched off on this deployment.</p> : null}
      {V2_CONFIG.writes && owner && !signingReady ? <p className="text-[11.5px] text-[var(--t-text-2)]">Finishing sign-in…</p> : null}
      {owner ? (
        <button type="button" onClick={submit} disabled={disabled}
          className={`h-[38px] w-full rounded-[6px] text-[14px] font-semibold disabled:cursor-not-allowed disabled:bg-[var(--t-surface-3)] disabled:text-[var(--t-text-2)] ${side === "buy" ? "bg-[var(--t-up-3)] text-[var(--t-on-fill)] hover:bg-[var(--t-up-2)]" : "bg-[var(--t-down-3)] text-[var(--t-on-fill)] hover:bg-[var(--t-down-2)]"}`}>
          {actions.busy ? "Sending…" : missing ?? `${side === "buy" ? "Buy" : "Sell"} ${market.name}`}
        </button>
      ) : (
        <button type="button" className={BUTTON_PRIMARY} onClick={openWalletDrawer}>Sign in to trade</button>
      )}
      {owner && writes ? (
        <div className="flex items-center justify-between gap-2 border-t border-[var(--t-border)] pt-2 text-[11.5px] text-[var(--t-text-2)]" data-testid="session-control">
          {session.active && session.expiresAt
            ? <span>One-click trading on until {new Date(session.expiresAt * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}</span>
            : <span>One-click trading: approve once, then orders and cancels skip the wallet. It cannot withdraw.</span>}
          <button type="button" className={BUTTON_SECONDARY} disabled={actions.busy} onClick={() => void (session.active ? session.end() : session.start())}>
            {session.active ? "End" : "Enable"}
          </button>
        </div>
      ) : null}
    </Card>
  );
}

function AccountPanel({ auth, owner, signingReady, base, summary, hasRollupAccount, actions, writes, available }: {
  auth: ReturnType<typeof useAppAuth>; owner: string | null; signingReady: boolean; base: import("./chain").Base | null; summary: ReturnType<typeof accountSummary>;
  hasRollupAccount: boolean; actions: Actions; writes: boolean; available: bigint;
}) {
  const [deposit, setDeposit] = useState("");
  const [withdraw, setWithdraw] = useState("");
  const [faucet, setFaucet] = useState<{ busy: boolean; message: string | null }>({ busy: false, message: null });
  const frame = (body: ReactNode, action?: ReactNode) => <Card title="Your account" bodyClassName="p-0" action={action}>{body}</Card>;
  if (!owner) return frame(
    <div className="flex flex-wrap items-center justify-between gap-3 p-4">
      <div className="min-w-0">
        <p className="text-[13px] font-semibold text-[var(--t-text)]">Sign in to trade</p>
        <p className="mt-0.5 text-[12px] text-[var(--t-text-2)]">A wallet is your account. Nothing is custodial.</p>
      </div>
      <button type="button" className={BUTTON_PRIMARY} onClick={openWalletDrawer}>Sign in</button>
    </div>,
  );
  if (!base) return frame(<p className="p-4 text-[12px] text-[var(--t-text-2)]">Reading your balances…</p>);
  const toAtoms = (text: string) => { const n = Number(text); return Number.isFinite(n) && n > 0 ? BigInt(Math.round(n * 1_000_000)) : null; };
  const depositAtoms = toAtoms(deposit);
  const withdrawAtoms = toAtoms(withdraw);
  const mint = address(base.mint);
  const lowSol = base.sol < LOW_SOL_LAMPORTS;
  const claim = async () => {
    setFaucet({ busy: true, message: null });
    const result = await requestTestFunds(auth, owner, "v2");
    setFaucet({ busy: false, message: result.message });
  };
  const stat = (label: string, value: string, hint?: string, look = "text-[15px] font-semibold text-[var(--t-text)]") => (
    <div data-stat={label} className="flex min-w-0 flex-col gap-1">
      <span className={LABEL}>{label}</span><span className={`tnum truncate ${look}`} title={hint}>{value}</span>
    </div>
  );
  const quiet = "text-[13px] font-medium text-[var(--t-text)]";
  const getFunds = V2_CONFIG.faucet && writes ? (
    <button type="button" className={SMALL_BUTTON} disabled={faucet.busy} title="1,000 test USDC, and SOL for fees if you are low, once a day." onClick={() => void claim()}>
      {faucet.busy ? "Sending…" : "Get test funds"}
    </button>
  ) : undefined;
  const faucetNote = <p role="status" className={faucet.message ? "text-[11.5px] leading-relaxed text-[var(--t-text-2)]" : "sr-only"}>{faucet.message}</p>;
  const split = "grid gap-x-6 gap-y-4 p-4 xl:grid-cols-[minmax(0,1fr)_320px]";
  const aside = "flex flex-col gap-2 xl:border-l xl:border-[var(--t-border)] xl:pl-6";
  if (!base.hasAccount) return frame(
    <div className={split}>
      <div className="flex min-w-0 flex-col gap-3">
        <div className="grid grid-cols-2 gap-4 sm:grid-cols-4">
          {stat("Wallet SOL", `${(Number(base.sol) / 1e9).toFixed(3)} SOL`)}
          {stat("Wallet USDC", formatUsd(usd(base.usdc)), "Test USDC in your wallet on Solana.")}
        </div>
        {faucetNote}
      </div>
      <div className={aside}>
        <p className="text-[12px] leading-relaxed text-[var(--t-text-2)]">Open your trading account once. It costs about 0.01 SOL of rent and delegation deposits, most of it returned when you close the account.</p>
        {!signingReady ? <p className="text-[11.5px] text-[var(--t-text-2)]">Finishing sign-in…{auth.authError ? ` ${auth.authError}` : ""}</p> : null}
        {lowSol ? <p className="text-[11.5px] text-[var(--t-warn)]">You need about 0.015 devnet SOL. Get some at <a className="underline" href="https://faucet.solana.com" target="_blank" rel="noreferrer">faucet.solana.com</a>.</p> : null}
        <button type="button" className={BUTTON_PRIMARY} disabled={!writes || actions.busy || lowSol}
          onClick={() => void actions.run("Open trading account", "L1", async () => [await v2.ix.openAccount({ owner: address(owner), rollup })])}>
          {actions.busy ? "Opening…" : "Open trading account"}
        </button>
      </div>
    </div>,
    getFunds,
  );
  const tooMuch = depositAtoms !== null && depositAtoms > base.usdc ? "That is more than your wallet holds."
    : withdrawAtoms !== null && withdrawAtoms > available ? "That is more than is available." : null;
  return frame(
    <div className={split}>
      <div className="flex min-w-0 flex-col gap-4">
        <div className="grid grid-cols-2 gap-4 sm:grid-cols-4">
          {stat("Collateral", formatUsd(usd(summary.collateral)))}
          {stat("Unrealised PnL", formatUsd(usd(summary.pnl)), undefined, `text-[15px] font-semibold ${summary.pnl > 0n ? "text-[var(--t-up)]" : summary.pnl < 0n ? "text-[var(--t-down)]" : "text-[var(--t-text)]"}`)}
          {stat("Margin in use", formatUsd(usd(summary.margin)))}
          {stat("Available", formatUsd(usd(available)), "Free to trade or withdraw.")}
        </div>
        <div className="grid grid-cols-2 gap-4 border-t border-[var(--t-border)] pt-4 sm:grid-cols-4">
          {stat("Wallet SOL", `${(Number(base.sol) / 1e9).toFixed(3)} SOL`, undefined, quiet)}
          {stat("Wallet USDC", formatUsd(usd(base.usdc)), "Test USDC in your wallet on Solana.", quiet)}
          {stat("Withdrawn", formatUsd(usd(summary.paid)), "Paid out to your wallet so far.", quiet)}
          {summary.pendingDeposit > 0n ? stat("Deposit pending", formatUsd(usd(summary.pendingDeposit)), "Deposited and not credited yet. Your next order or withdrawal credits it.", quiet) : null}
          {summary.withdrawing > 0n ? stat("Payout pending", formatUsd(usd(summary.withdrawing)), "Paid on L1 once the next checkpoint covers it.", quiet) : null}
        </div>
        {faucetNote}
      </div>
      <div className={aside}>
        <div className="grid grid-cols-2 gap-3">
          <div className="flex min-w-0 flex-col gap-1.5">
            <label htmlFor="v2-deposit" className={LABEL}>Deposit (L1)</label>
            <div className="relative"><input id="v2-deposit" type="number" step="1" placeholder="0" value={deposit} onChange={(e) => setDeposit(e.target.value)} className={INPUT} /><span className="pointer-events-none absolute inset-y-0 right-3 grid place-items-center text-[11px] text-[var(--t-text-3)]">USDC</span></div>
            <button type="button" className={BUTTON_SECONDARY} disabled={!writes || actions.busy || !depositAtoms || depositAtoms > base.usdc}
              onClick={() => void actions.run(`Deposit ${deposit} USDC`, "L1", async () => [await v2.ix.deposit({ owner: address(owner), mint, amount: depositAtoms! })]).then((ok) => ok && setDeposit(""))}>
              Deposit
            </button>
          </div>
          <div className="flex min-w-0 flex-col gap-1.5">
            <label htmlFor="v2-withdraw" className={LABEL}>Withdraw <InfoTip text="Debits your collateral in the rollup at once. The USDC arrives on L1 when the checkpoint that covers it commits, normally a few seconds." /></label>
            <div className="relative"><input id="v2-withdraw" type="number" step="1" placeholder="0" value={withdraw} onChange={(e) => setWithdraw(e.target.value)} className={INPUT} /><span className="pointer-events-none absolute inset-y-0 right-3 grid place-items-center text-[11px] text-[var(--t-text-3)]">USDC</span></div>
            <button type="button" className={BUTTON_SECONDARY} disabled={!writes || actions.busy || !hasRollupAccount || !withdrawAtoms || withdrawAtoms > available}
              onClick={() => void actions.run(`Withdraw ${withdraw} USDC`, "Rollup", async () => [await v2.ix.requestWithdrawal({ owner: address(owner), mint, amount: withdrawAtoms!, rollup })]).then((ok) => ok && setWithdraw(""))}>
              Withdraw
            </button>
          </div>
        </div>
        {tooMuch ? <p className="text-[11.5px] text-[var(--t-warn)]">{tooMuch}</p> : null}
      </div>
    </div>,
    getFunds,
  );
}

function Tabs({ positions, orders, market, scale, actions, session, owner, writes, asks, bids }: {
  positions: ReturnType<typeof positionViews>; orders: ReturnType<typeof myOrders>; market: number; scale: number; actions: Actions; session: Session; owner: string | null; writes: boolean;
  asks: Level[]; bids: Level[];
}) {
  const [tab, setTab] = useState<"positions" | "orders" | "activity">("positions");
  const cell = "px-3 py-2 text-[12px] tnum";
  const head = "px-3 py-2 text-[10.5px] font-medium uppercase tracking-[0.06em] text-[var(--t-text-3)] text-left";
  const nameOf = (index: number) => V2_CONFIG.markets.find((m) => m.index === index)?.name ?? `Market ${index}`;
  const close = (p: (typeof positions)[number]) => {
    if (!owner) return;
    const long = p.base > 0n;
    const touch = long ? bids[0]?.price : asks[0]?.price;
    if (touch === undefined) return;
    const through = long ? touch - (touch * SLIPPAGE_BPS) / 10_000n : touch + (touch * SLIPPAGE_BPS) / 10_000n;
    const price = (through / 100n) * 100n;
    const quantity = p.base < 0n ? -p.base : p.base;
    void session.trade(`Close ${nameOf(p.market)}`, async (who) => [
      await v2.ix.placeOrder({ ...who, index: p.market, side: long ? ASK : BID, kind: v2.ORDER_IOC, stp: v2.STP_ABORT, price, quantity, clientOrderId: BigInt(Date.now()) }),
    ]);
  };
  return (
    <Card className="min-w-0" bodyClassName="p-0" title={<SegmentedTabs label="Account tables" value={tab} onChange={setTab} className="w-full max-w-[420px]" tabs={[
      { id: "positions", label: `Positions${positions.length ? ` (${positions.length})` : ""}` },
      { id: "orders", label: `Open orders${orders.length ? ` (${orders.length})` : ""}` },
      { id: "activity", label: "Activity" },
    ]} />}>
      <div className="max-h-[360px] overflow-auto">
        {tab === "positions" ? (positions.length === 0 ? <EmptyState title="No open positions">Buy or sell to open one.</EmptyState> : (
          <table className="w-full min-w-[560px]">
            <thead><tr>{["Market", "Size", "Entry", "Index", "PnL", ""].map((h) => <th key={h} className={head}>{h}</th>)}</tr></thead>
            <tbody>{positions.map((p) => {
              const s = V2_CONFIG.markets.find((m) => m.index === p.market)?.scale ?? scale;
              return (
                <tr key={p.market} className="border-t border-[var(--t-border)]" data-testid="position-row">
                  <td className={cell}>{nameOf(p.market)}</td>
                  <td className={`${cell} ${p.base > 0n ? "text-[var(--t-up)]" : p.base < 0n ? "text-[var(--t-down)]" : ""}`}>{p.base === 0n ? "—" : `${p.base > 0n ? "Long" : "Short"} ${formatShares(Math.abs(sharesOf(p.base, s)))}`}</td>
                  <td className={cell}>{p.averagePrice === null ? "—" : formatUsd(priceUsd(p.averagePrice, s))}</td>
                  <td className={cell}>{p.mark === null ? "—" : formatUsd(priceUsd(p.mark, s))}</td>
                  <td className={`${cell} ${p.pnl > 0n ? "text-[var(--t-up)]" : p.pnl < 0n ? "text-[var(--t-down)]" : ""}`}>{formatUsd(usd(p.pnl))}</td>
                  <td className={`${cell} text-right`}>{p.base !== 0n ? <button type="button" className={BUTTON_DANGER} disabled={!writes || actions.busy || p.market !== market} title={p.market !== market ? "Select this market to close it" : undefined} onClick={() => close(p)}>Close</button> : null}</td>
                </tr>
              );
            })}</tbody>
          </table>
        )) : null}
        {tab === "orders" ? (orders.length === 0 ? <EmptyState title="No resting orders">Limit orders you post show up here until they fill.</EmptyState> : (
          <table className="w-full min-w-[480px]">
            <thead><tr>{["Side", "Price", "Size", ""].map((h) => <th key={h} className={head}>{h}</th>)}</tr></thead>
            <tbody>{orders.map((o) => (
              <tr key={`${o.side}${o.sequence}`} className="border-t border-[var(--t-border)]" data-testid="open-order-row">
                <td className={`${cell} ${o.side === BID ? "text-[var(--t-up)]" : "text-[var(--t-down)]"}`}>{o.side === BID ? "Buy" : "Sell"}</td>
                <td className={cell}>{formatUsd(priceUsd(o.price, scale))}</td>
                <td className={cell}>{formatShares(sharesOf(o.quantity, scale))}</td>
                <td className={`${cell} text-right`}><button type="button" className={BUTTON_DANGER} disabled={!writes || actions.busy}
                  onClick={() => owner && void session.trade("Cancel order", async (who) => [await v2.ix.cancelOrder({ ...who, index: market, side: o.side, sequence: o.sequence, price: o.price })])}>Cancel</button></td>
              </tr>
            ))}</tbody>
          </table>
        )) : null}
        {tab === "activity" ? (actions.log.length === 0 ? <EmptyState title="Nothing yet">Every transaction you send is listed here with how long it took.</EmptyState> : (
          <ul className="divide-y divide-[var(--t-border)]">{actions.log.map((e) => <ActivityRow key={e.id} entry={e} />)}</ul>
        )) : null}
      </div>
    </Card>
  );
}

function ActivityRow({ entry }: { entry: LogEntry }) {
  const tone: Tone = entry.status === "ok" ? "up" : entry.status === "failed" ? "down" : "muted";
  return (
    <li className="flex flex-wrap items-center gap-x-3 gap-y-1 px-3 py-2 text-[12px]" data-testid="activity-row" data-status={entry.status}>
      <Badge tone={tone} dot>{entry.status === "pending" ? "Sending" : entry.status === "ok" ? "Done" : "Failed"}</Badge>
      <span className="font-medium">{entry.label}</span>
      <Badge tone="neutral">{entry.layer}</Badge>
      {entry.ms !== undefined ? <span className="tnum text-[var(--t-text-2)]">{entry.ms} ms</span> : null}
      {entry.error ? <span className="text-[var(--t-down)]">{entry.error}</span> : null}
      {entry.signature ? <a className="ml-auto text-[var(--t-link)] underline" href={explorerTx(entry.signature, entry.layer === "Rollup")} target="_blank" rel="noreferrer">{shortAddress(entry.signature)}</a> : null}
    </li>
  );
}
