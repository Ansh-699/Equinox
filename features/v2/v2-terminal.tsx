"use client";

/**
 * The v2 terminal in the same chrome as the v1 terminal (features/trading): market bar, chart,
 * animated order book, ticket and account column. The chart and book are v1's components fed
 * with v2 data: candles from the Equinox Index history, depth and fills from the rollup.
 */
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { address } from "@solana/kit";
import { Check, ChevronDown } from "lucide-react";
import * as v2 from "@/clients/equinox-v2/src";
import type { PriceSlot } from "@/clients/equinox-v2/src";
import { openWalletDrawer, TopBar } from "@/components/layout/top-bar";
import { useAppAuth } from "@/components/app-providers";
import { usePrivyIdentity } from "@/components/privy-identity-context";
import { MarketIcon } from "@/components/ui/market-icon";
import { InfoTip } from "@/components/ui/primitives";
import { Spinner } from "@/components/ui/spinner";
import { OrderBookDisplay, useNumericTint } from "@/features/trading/order-book";
import { ChartView } from "@/features/trading/price-chart";
import { TxToasts, type TxToast } from "@/features/trading/tx-toasts";
import { RESOLUTIONS } from "@/features/trading/use-candles";
import type { V3Book } from "@/features/trading/use-v3-book";
import { requestTestFunds } from "@/lib/faucet-client";
import { marketPair } from "@/lib/v3-markets";
import { explorerTx, V2_CONFIG, type V2Market } from "./config";
import { rollup } from "./chain";
import {
  accountSummary, ASK, BID, bookSide, candlesFromPoints, initialMarginBps, formatShares, formatUsd, lotsFromShares, marketStatus, myOrders, orderProblem, positionViews, priceFromUsd, priceUsd,
  shortAddress, sharesOf, usd, windowStats, type Level,
} from "./model";
import { useActions, useBase, useIndexHistory, useRollup, type LogEntry } from "./use-v2";
import { useSession } from "./session";
import { v2Signer } from "./signer";

const SLIPPAGE_BPS = 100n;
const LOW_SOL_LAMPORTS = 15_000_000n;
/** The index history is one sample a minute for up to two days: the four shortest intervals. */
const INTERVALS = RESOLUTIONS.slice(0, 4);

const FOCUS = "focus-visible:outline focus-visible:outline-1 focus-visible:outline-[var(--t-up)]";
const INPUT = `tnum h-[44px] w-full rounded-[4px] border border-[var(--t-border-strong)] bg-[var(--t-surface)] px-[10px] pr-14 text-[16px] text-[var(--t-text)] placeholder:text-[var(--t-text-3)] sm:h-[34px] sm:text-[14px] ${FOCUS}`;
const SUFFIX = "pointer-events-none absolute right-[10px] top-1/2 -translate-y-1/2 text-[12px] text-[var(--t-text-3)]";
const LABEL = "text-[13px] text-[var(--t-text-2)]";
const ROW = "flex h-[22px] items-center justify-between border-b border-[var(--t-surface-2)] last:border-b-0";
const CHIP = `tnum h-[36px] rounded-[4px] border border-[var(--t-border-strong)] bg-[var(--t-surface)] text-[12px] text-[var(--t-text-2)] hover:text-[var(--t-text)] sm:h-[26px] ${FOCUS}`;
const BUTTON = `inline-flex h-[34px] items-center justify-center whitespace-nowrap rounded-[4px] border border-[var(--t-border-strong)] bg-[var(--t-surface)] px-3 text-[13px] font-medium text-[var(--t-text)] transition-colors hover:bg-[var(--t-surface-3)] disabled:cursor-not-allowed disabled:opacity-50 ${FOCUS}`;
const BUTTON_SMALL = `inline-flex h-[26px] items-center justify-center whitespace-nowrap rounded-[4px] border border-[var(--t-border-strong)] bg-[var(--t-surface)] px-2.5 text-[12px] font-medium text-[var(--t-text)] transition-colors hover:bg-[var(--t-surface-3)] disabled:cursor-not-allowed disabled:opacity-50 ${FOCUS}`;
const BUTTON_PRIMARY = `inline-flex h-[38px] w-full items-center justify-center gap-2 rounded-[6px] bg-[var(--t-up-3)] px-4 text-[14px] font-semibold text-[var(--t-on-fill)] transition-colors hover:bg-[var(--t-up-2)] disabled:cursor-not-allowed disabled:bg-[var(--t-surface-3)] disabled:text-[var(--t-text-2)] ${FOCUS}`;
const BUTTON_DANGER = `inline-flex h-[26px] items-center justify-center rounded-[4px] border border-[var(--t-down)] px-2.5 text-[12px] font-medium text-[var(--t-down)] transition-colors hover:bg-[var(--t-down-soft)] disabled:cursor-not-allowed disabled:opacity-50 ${FOCUS}`;
const SECTION_TITLE = "text-[11px] font-semibold uppercase tracking-[0.08em] text-[var(--t-text-2)]";

type Kind = "market" | "limit" | "post";
type Status = ReturnType<typeof marketStatus>;
type Actions = ReturnType<typeof useActions>;
type Session = ReturnType<typeof useSession>;

const STATUS_TONE: Record<Status["state"], "up" | "down" | undefined> = { open: "up", "reduce-only": "down", locked: "down", halted: "down", "no-price": undefined };
const baseOf = (market: V2Market) => market.symbol.replace("-PERP", "");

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
  const history = useIndexHistory(market.symbol);
  const [interval, setIntervalIndex] = useState(1);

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

  // The index price the rollup trades on, appended to the history so the last candle is live.
  const indexPrice = slot && slot.price > 0n ? priceUsd(slot.price, market.scale) : null;
  const publishTime = slot ? Number(slot.publishTime) : 0;
  const points = useMemo(() => {
    const last = history.points[history.points.length - 1];
    return indexPrice !== null && last && publishTime > last.t ? [...history.points, { t: publishTime, price: indexPrice }] : history.points;
  }, [history.points, indexPrice, publishTime]);
  const candles = useMemo(() => candlesFromPoints(points, INTERVALS[interval].seconds), [points, interval]);
  const day = useMemo(() => windowStats(points), [points]);

  const fills = data?.fills;
  const book = useMemo<V3Book>(() => {
    const level = (l: Level) => ({ price: priceUsd(l.price, market.scale), size: sharesOf(l.quantity, market.scale) });
    return {
      bids: bids.map(level), asks: asks.map(level),
      trades: (fills ?? []).map((f) => ({ sequence: String(f.index), price: priceUsd(f.price, market.scale), size: sharesOf(f.quantity, market.scale), makerSeat: 0, takerSeat: 0, time: 0 })),
      positions: [], orders: [], domain: "er", updatedAt: null,
      status: fills === undefined ? "loading" : bids.length + asks.length === 0 ? "empty" : "live",
    };
  }, [bids, asks, fills, market.scale]);
  const own = useMemo(() => new Set([
    ...bids.filter((l) => l.mine > 0n).map((l) => `bid:${priceUsd(l.price, market.scale)}`),
    ...asks.filter((l) => l.mine > 0n).map((l) => `ask:${priceUsd(l.price, market.scale)}`),
  ]), [bids, asks, market.scale]);

  // Until the account is open and funded it sits above the ticket, so the next step is on screen.
  const setup = owner !== null && base != null && (!base.hasAccount || (summary.collateral === 0n && summary.pendingDeposit === 0n && positions.length === 0));
  const account = <Account auth={auth} owner={owner} signingReady={signingReady} base={base} summary={summary} hasRollupAccount={data?.user != null} actions={actions} writes={writes} available={available} />;

  // Every transaction shows as a toast while it is sent and for a few seconds after it lands.
  const toasts: TxToast[] = actions.log.filter((e) => e.status === "pending" || now * 1000 - e.at < 4_000).slice(0, 3).map((e) => ({
    id: e.id, ok: e.status !== "failed", pending: e.status === "pending", title: e.label,
    detail: e.status === "pending" ? `Sending to ${e.layer === "L1" ? "Solana" : "the rollup"}…` : e.status === "ok" ? `Confirmed in ${e.ms} ms ${e.layer === "L1" ? "on Solana" : "in the rollup"}` : e.error,
    href: e.signature ? explorerTx(e.signature, e.layer === "Rollup") : undefined,
  }));

  return (
    <div className="terminal flex min-h-screen flex-col xl:h-screen xl:overflow-hidden">
      <TopBar active="v2" auth={auth} />
      <MarketBar market={market} onSelect={setMarketIndex} price={indexPrice} day={day} status={status} loading={!data}
        lastTrade={data?.market && data.market.lastTradePrice > 0n ? priceUsd(data.market.lastTradePrice, market.scale) : null}
        openInterest={data?.market ? sharesOf(data.market.openInterestLong, market.scale) : null} premiumBps={data?.market?.fundingPremiumBps ?? null} />
      {rollupState.error ? <p role="alert" className="shrink-0 border-b border-[var(--t-down)]/40 bg-[var(--t-down)]/10 px-3 py-1.5 text-[12px] text-[var(--t-down)]">Cannot read the rollup: {rollupState.error}</p> : null}

      <main id="main-content" tabIndex={-1} className="flex min-h-0 flex-1 flex-col outline-none xl:flex-row">
        {/* Chart and the account tables. Owns the slack at xl; fixed height while stacked. */}
        <div className="tk-col order-2 flex min-h-0 min-w-0 flex-col xl:order-none xl:flex-1">
          <div className="h-[420px] shrink-0 overflow-hidden sm:h-[520px] xl:h-auto xl:min-h-0 xl:flex-1">
            <section className="market-panel h-full">
              <h1 className="sr-only">{market.symbol}</h1>
              <ChartView symbol={market.symbol} source="the Equinox Index" emptyHint="History builds from the index service, one sample a minute." candles={candles} error={history.error} loading={history.loading}
                resolutions={INTERVALS} resolutionIndex={interval} onResolution={setIntervalIndex} depth={book} />
            </section>
          </div>
          <Tables positions={positions} orders={orders} market={market.index} scale={market.scale} actions={actions} session={session} owner={owner} writes={writes} asks={asks} bids={bids} />
        </div>

        {/* Depth and the trades tape. */}
        <div className="tk-col order-3 flex h-[420px] w-full shrink-0 flex-col sm:h-[520px] xl:order-none xl:h-auto xl:w-[300px]">
          <OrderBookDisplay book={book} symbol={market.symbol} own={own} onPickPrice={(price) => window.dispatchEvent(new CustomEvent("eqv2:price", { detail: price }))} />
        </div>

        {/* Entry and the account. */}
        <div className="tk-col slim-scroll relative order-1 flex w-full shrink-0 flex-col xl:order-none xl:w-[340px] xl:overflow-y-auto">
          {setup ? account : null}
          <Ticket market={market} owner={owner} status={status.state} signingReady={signingReady} slot={slot} tick={data?.market?.tickSize ?? 100n} lot={data?.market?.lotSize ?? 1n}
            asks={asks} bids={bids} available={available} position={myPosition} actions={actions} session={session} writes={writes} />
          {setup ? null : account}
        </div>
      </main>

      <section aria-label="Equinox status" className="flex h-[32px] shrink-0 items-center gap-4 border-t border-[var(--t-border)] px-4 text-[12px] text-[var(--t-text-3)]">
        <span className="flex items-center gap-1.5">
          <span aria-hidden className={`h-1.5 w-1.5 rounded-full ${status.state === "open" ? "bg-[var(--t-up)]" : "bg-[var(--t-text-2)]"}`} />
          <span className={status.state === "open" ? "text-[var(--t-up)]" : "text-[var(--t-text-2)]"}>{status.state === "open" ? "Index price live in the rollup" : status.label}</span>
        </span>
        <span className="hidden sm:inline">Solana devnet · test funds</span>
        <span className="hidden md:inline">Wallet: <span className="text-[var(--t-text-2)]">{owner ? "signed in" : "signed out"}</span></span>
        <span className="hidden lg:inline">One vault · cross margin · book in a MagicBlock rollup</span>
        <div className="ml-auto hidden items-center gap-4 sm:flex">
          <a href="https://docs.magicblock.gg/" target="_blank" rel="noopener noreferrer" className="transition-colors hover:text-[var(--t-text)]">MagicBlock</a>
          <a href={`${V2_CONFIG.indexUrl}/index?symbol=${baseOf(market)}`} target="_blank" rel="noopener noreferrer" className="transition-colors hover:text-[var(--t-text)]">Equinox Index</a>
          <a href="https://github.com/Ansh-699/Equinox/tree/main/docs/v2" target="_blank" rel="noopener noreferrer" className="transition-colors hover:text-[var(--t-text)]">How v2 works</a>
        </div>
      </section>
      <TxToasts toasts={toasts} />
    </div>
  );
}

function Stat({ label, value, tone }: { label: string; value: string; tone?: "up" | "down" }) {
  const color = tone === "up" ? "text-[var(--t-up)]" : tone === "down" ? "text-[var(--t-down)]" : "text-[var(--t-text)]";
  return (
    <div className="flex shrink-0 flex-col justify-center gap-0.5">
      <span className="text-[10.5px] leading-none text-[var(--t-text-3)]">{label}</span>
      <span className={`tnum text-[13px] font-medium leading-none ${color}`}>{value}</span>
    </div>
  );
}

function MarketPicker({ market, onSelect }: { market: V2Market; onSelect: (index: number) => void }) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const close = (event: MouseEvent | KeyboardEvent) => {
      if (event instanceof KeyboardEvent ? event.key === "Escape" : !ref.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", close);
    document.addEventListener("keydown", close);
    return () => { document.removeEventListener("mousedown", close); document.removeEventListener("keydown", close); };
  }, [open]);
  return (
    <div ref={ref} className="relative shrink-0">
      <button type="button" aria-haspopup="listbox" aria-expanded={open} aria-label={`Market: ${marketPair(market.symbol)} perpetual. Change market`} onClick={() => setOpen((v) => !v)}
        className="flex h-9 items-center gap-2 rounded-[6px] px-2 transition-colors hover:bg-[var(--t-surface-3)]">
        <MarketIcon symbol={market.symbol} size={28} />
        <span className="flex flex-col items-start leading-none">
          <span className="flex items-center gap-1.5 text-[16px] font-semibold tracking-tight text-[var(--t-text)]">
            {marketPair(market.symbol)}
            <span className="rounded bg-[var(--t-surface-3)] px-1 py-px text-[9.5px] font-semibold tracking-normal text-[var(--t-text-2)]">PERP</span>
          </span>
          <span className="mt-0.5 hidden text-[11px] text-[var(--t-text-3)] sm:inline">{market.name} perpetual · cross margin · settles in USDC</span>
        </span>
        <ChevronDown className={`h-4 w-4 text-[var(--t-text-2)] transition-transform ${open ? "rotate-180" : ""}`} strokeWidth={1.75} />
      </button>
      {open && (
        <ul role="listbox" aria-label="Markets" className="rise-in absolute left-0 top-[calc(100%+6px)] z-40 w-[280px] overflow-hidden rounded-[8px] border border-[var(--t-border)] bg-[var(--t-surface)] py-1 shadow-2xl">
          {V2_CONFIG.markets.map((m) => (
            <li key={m.symbol} role="option" aria-selected={m.index === market.index}>
              <button type="button" onClick={() => { onSelect(m.index); setOpen(false); }} className="flex w-full items-center gap-3 px-3 py-2 text-left transition-colors hover:bg-[var(--t-surface-3)]">
                <MarketIcon symbol={m.symbol} size={28} />
                <span className="flex flex-1 flex-col">
                  <span className="text-[13px] font-semibold text-[var(--t-text)]">{marketPair(m.symbol)} <span className="text-[10.5px] font-medium text-[var(--t-text-3)]">perp</span></span>
                  <span className="text-[11px] text-[var(--t-text-3)]">{m.name} · Equinox Index · cross margin</span>
                </span>
                {m.index === market.index ? <Check className="h-3.5 w-3.5 text-[var(--t-up)]" /> : <span className="w-3.5" />}
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** Full-width market header, as on the v1 terminal: picker, index price, its move and the market's facts. */
function MarketBar({ market, onSelect, price, day, status, loading, lastTrade, openInterest, premiumBps }: {
  market: V2Market; onSelect: (index: number) => void; price: number | null; day: ReturnType<typeof windowStats>; status: Status; loading: boolean;
  lastTrade: number | null; openInterest: number | null; premiumBps: bigint | null;
}) {
  const text = price === null ? "—" : price.toFixed(2);
  const priceRef = useNumericTint(price ?? 0, text);
  const up = day ? day.change >= 0 : null;
  const span = `${day?.hours ?? 24}h`;
  return (
    <section aria-label="Market summary" className="flex h-[56px] shrink-0 items-center gap-3 border-b border-[var(--t-border)] px-3 sm:gap-5">
      <MarketPicker market={market} onSelect={onSelect} />
      <div className="flex shrink-0 items-baseline gap-2.5">
        <span ref={priceRef} data-testid="index-price" className={`tnum text-[22px] font-semibold leading-none tracking-tight ${price === null ? "text-[var(--t-text-3)]" : up === null ? "text-[var(--t-text)]" : up ? "text-[var(--t-up)]" : "text-[var(--t-down)]"}`}>{text}</span>
        {day && up !== null && (
          <span className={`tnum hidden text-[12px] font-medium sm:inline ${up ? "text-[var(--t-up)]" : "text-[var(--t-down)]"}`}>
            {up ? "+" : "−"}${Math.abs(day.change).toFixed(2)} ({up ? "+" : "−"}{Math.abs(day.changePct).toFixed(2)}%)
          </span>
        )}
      </div>
      <div className="hidden h-7 w-px shrink-0 bg-[var(--t-border)] sm:block" />
      <div role="group" aria-label="Market stats" tabIndex={0} className="flex min-w-0 items-center gap-6 overflow-x-auto [scrollbar-width:none]">
        <Stat label={`${span} High`} value={day ? day.high.toFixed(2) : "—"} />
        <Stat label={`${span} Low`} value={day ? day.low.toFixed(2) : "—"} />
        <Stat label="Market" value={loading ? "—" : status.label} tone={loading ? undefined : STATUS_TONE[status.state]} />
        <Stat label="Last trade" value={lastTrade === null ? "—" : lastTrade.toFixed(2)} />
        <Stat label="Open interest" value={openInterest === null ? "—" : `${formatShares(openInterest)} shares`} />
        <Stat label="Funding / 8h" value={premiumBps === null ? "—" : `${(Number(premiumBps) / 100).toFixed(2)}%`} tone={premiumBps === null || premiumBps === 0n ? undefined : premiumBps > 0n ? "down" : "up"} />
        <div className="flex shrink-0 flex-col justify-center gap-0.5">
          <span className="text-[10.5px] leading-none text-[var(--t-text-3)]">Price source</span>
          <a href={`${V2_CONFIG.indexUrl}/index?symbol=${baseOf(market)}`} target="_blank" rel="noopener noreferrer" className="text-[13px] font-medium leading-none text-[var(--t-text)] underline decoration-[var(--t-text-3)] underline-offset-2">Equinox Index</a>
        </div>
        <a href="https://www.coingecko.com/en/api" target="_blank" rel="noopener noreferrer" className="shrink-0 text-[10.5px] leading-none text-[var(--t-text-3)] underline underline-offset-2">Data by CoinGecko API</a>
      </div>
      <span className="ml-auto hidden shrink-0 lg:block" title="One vault, cross-margin accounts, an order book that lives in a MagicBlock rollup. Test funds only."><span className="tk-chip">v2 · devnet</span></span>
    </section>
  );
}

function Ticket({ market, owner, status, signingReady, slot, tick, lot, asks, bids, available, position, actions, session, writes }: {
  market: V2Market; owner: string | null; status: Status["state"]; signingReady: boolean;
  slot: PriceSlot | undefined; tick: bigint; lot: bigint; asks: Level[]; bids: Level[]; available: bigint;
  position: bigint; actions: Actions; session: Session; writes: boolean;
}) {
  const [side, setSide] = useState<"buy" | "sell">("buy");
  const [kind, setKind] = useState<Kind>("market");
  const [price, setPrice] = useState("");
  const [size, setSize] = useState("");
  useEffect(() => {
    // A click on a book level: use its price, on a limit order.
    const pick = (event: Event) => { setPrice((event as CustomEvent<number>).detail.toFixed(2)); setKind((k) => (k === "market" ? "limit" : k)); };
    window.addEventListener("eqv2:price", pick);
    return () => window.removeEventListener("eqv2:price", pick);
  }, []);

  const isMarket = kind === "market";
  const sideCode = side === "buy" ? BID : ASK;
  const quantity = lotsFromShares(Number(size), market.scale, lot);
  // A market order is an immediate-or-cancel limit order priced through the far side of the book.
  const touch = side === "buy" ? asks[0]?.price : bids[0]?.price;
  const limit = isMarket
    ? touch === undefined ? null : side === "buy" ? ((touch + (touch * SLIPPAGE_BPS) / 10_000n + tick - 1n) / tick) * tick : ((touch - (touch * SLIPPAGE_BPS) / 10_000n) / tick) * tick
    : priceFromUsd(Number(price), market.scale, tick);
  const mark = slot && slot.price > 0n ? slot.price : null;
  const marginBps = slot ? initialMarginBps(slot) : 1000n;
  const problem = !owner ? null : isMarket && touch === undefined && status !== "no-price" ? "No resting orders to take; post a limit order instead."
    : orderProblem({ side: sideCode, price: limit, quantity, mark, imrBps: marginBps, free: available, position, status });
  // An unfinished form is not an error: the button says what is missing instead of a warning.
  const missing = problem !== null && problem.startsWith("Enter a ") ? problem.slice(0, -1) : null;
  const notional = limit && quantity ? usd(limit * quantity) : null;

  const submit = () => {
    if (!owner || !limit || !quantity) return;
    const code = isMarket ? v2.ORDER_IOC : kind === "post" ? v2.ORDER_POST_ONLY : v2.ORDER_LIMIT;
    void session.trade(`${side === "buy" ? "Buy" : "Sell"} ${size} ${market.name}`, async (who) => [
      await v2.ix.placeOrder({ ...who, index: market.index, side: sideCode, kind: code, stp: v2.STP_ABORT, price: limit, quantity, clientOrderId: BigInt(Date.now()) }),
    ]).then((ok) => { if (ok) setSize(""); });
  };
  const disabled = !writes || actions.busy || (owner !== null && problem !== null);
  const buyLabel = isMarket ? "Buy" : "Long";
  const sellLabel = isMarket ? "Sell" : "Short";

  return (
    <section aria-label="Place order" className="order-panel flex flex-col border-b border-[var(--t-border)] bg-[var(--t-bg)]">
      <div className="tk-head gap-4" role="tablist" aria-label="Order type">
        {([["market", "Market"], ["limit", "Limit"], ["post", "Post-only"]] as const).map(([id, label]) => (
          <button key={id} type="button" role="tab" aria-selected={kind === id} className="tk-tab" onClick={() => setKind(id)}>{label}</button>
        ))}
        <span className="ml-auto whitespace-nowrap text-[11px] text-[var(--t-text-3)]">Cross margin</span>
      </div>

      <div className="flex flex-col gap-3 p-3">
        <div className="grid grid-cols-2 gap-2" role="group" aria-label="Order direction">
          {(["buy", "sell"] as const).map((s) => {
            const on = side === s;
            const long = s === "buy";
            return (
              <button key={s} type="button" onClick={() => setSide(s)} aria-pressed={on}
                className={`flex h-[44px] items-center justify-center rounded-[4px] border text-[14px] font-medium transition-colors ${FOCUS} ${
                  on
                    ? long ? "border-[var(--t-up)] bg-[rgba(34,197,94,0.12)] text-[var(--t-up)]" : "border-[var(--t-down)] bg-[rgba(239,68,68,0.12)] text-[var(--t-down)]"
                    : "border-[var(--t-border-strong)] bg-[var(--t-surface)] text-[var(--t-text-2)] hover:text-[var(--t-text)]"
                }`}>
                <span className="flex flex-col items-center leading-tight">
                  <span>{long ? buyLabel : sellLabel}</span>
                  <span className="text-[10px] font-normal">{isMarket ? (long ? "takes the best ask now" : "hits the best bid now") : long ? "profits if price rises" : "profits if price falls"}</span>
                </span>
              </button>
            );
          })}
        </div>

        {isMarket ? (
          <div className="flex flex-col gap-1.5">
            <span className={LABEL}>Execution</span>
            <p className="text-[11.5px] text-[var(--t-text-3)]">
              {touch === undefined ? "Nothing to take on this side yet." : <>Crosses the book now as immediate-or-cancel: the best {side === "buy" ? "ask" : "bid"} is <span className="tnum">{priceUsd(touch, market.scale).toFixed(2)}</span>, and it goes at most 1% through it.</>}
            </p>
          </div>
        ) : (
          <div className="flex flex-col gap-1.5">
            <label htmlFor="v2-price" className={LABEL}>Limit price</label>
            <div className="relative">
              <input id="v2-price" type="number" step="0.01" inputMode="decimal" placeholder={mark ? priceUsd(mark, market.scale).toFixed(2) : "0.00"} value={price} onChange={(e) => setPrice(e.target.value)} className={INPUT} />
              <span className={SUFFIX}>USD</span>
            </div>
          </div>
        )}

        <div className="flex flex-col gap-1.5">
          <div className="flex items-baseline justify-between">
            <label htmlFor="v2-size" className={LABEL}>Size</label>
            <span className="tnum text-[11.5px] text-[var(--t-text-3)]">{owner ? `${usd(available).toFixed(2)} available` : "0.01 share minimum"}</span>
          </div>
          <div className="relative">
            <input id="v2-size" type="number" step="0.01" inputMode="decimal" placeholder="0.00" value={size} onChange={(e) => setSize(e.target.value)} className={INPUT} />
            <span className={SUFFIX}>shares</span>
          </div>
          <div className="grid grid-cols-4 gap-1">{["0.1", "0.5", "1", "5"].map((s) => <button key={s} type="button" className={CHIP} onClick={() => setSize(s)}>{s}</button>)}</div>
        </div>

        <div className="flex flex-col">
          <div className={ROW}><span className={LABEL}>{isMarket ? "Action" : "Direction"}</span><span className="text-[12px] text-[var(--t-text)]">{side === "buy" ? buyLabel : sellLabel}{kind === "post" ? " · post-only" : ""}</span></div>
          <div className={ROW}><span className={LABEL}>Size</span><span className="tnum text-[12px] text-[var(--t-text)]">{quantity ? `${formatShares(sharesOf(quantity, market.scale))} ${baseOf(market)}` : "—"}</span></div>
          <div className={ROW}><span className={LABEL}>Notional</span><span className="tnum text-[12px] text-[var(--t-text)]">{notional === null ? "—" : formatUsd(notional)}</span></div>
          <div className={ROW}><span className={LABEL}>Initial margin ({Number(marginBps) / 100}%)</span><span className="tnum text-[12px] text-[var(--t-text)]">{notional === null ? "—" : formatUsd((notional * Number(marginBps)) / 10_000)}</span></div>
          <div className={ROW}><span className={LABEL}>Available collateral</span><span className="tnum text-[12px] text-[var(--t-text)]">{owner ? formatUsd(usd(available)) : "—"}</span></div>
        </div>

        {problem && !missing ? <p role="status" className="text-[11.5px] text-[var(--t-warn)]">{problem}</p> : null}
        {!V2_CONFIG.writes ? <p className="text-[11.5px] text-[var(--t-text-2)]">Orders are switched off on this deployment.</p> : null}
        {V2_CONFIG.writes && owner && !signingReady ? <p className="text-[11.5px] text-[var(--t-text-2)]">Finishing sign-in…</p> : null}
        {owner ? (
          <button type="button" onClick={submit} disabled={disabled}
            className={`h-[38px] min-h-[38px] w-full rounded-[6px] text-[14px] font-semibold transition-colors ${FOCUS} ${
              disabled ? "cursor-not-allowed bg-[var(--t-surface-3)] text-[var(--t-text-2)]" : side === "buy" ? "bg-[var(--t-up-3)] text-[var(--t-on-fill)] hover:bg-[var(--t-up-2)]" : "bg-[var(--t-down-3)] text-[var(--t-on-fill)] hover:bg-[var(--t-down-2)]"
            }`}>
            {actions.busy ? <span className="inline-flex items-center justify-center gap-2"><Spinner className="h-4 w-4" /> Sending…</span> : missing ?? `${side === "buy" ? "Buy" : "Sell"} ${market.name}`}
          </button>
        ) : (
          <button type="button" className={BUTTON_PRIMARY} onClick={openWalletDrawer}>Sign in to trade</button>
        )}
        {owner && writes ? (
          <div className="flex items-center justify-between gap-2 border-t border-[var(--t-surface-2)] pt-2.5 text-[11.5px] leading-snug text-[var(--t-text-2)]" data-testid="session-control">
            {session.active && session.expiresAt
              ? <span className="flex items-center gap-1.5"><span aria-hidden className="h-1.5 w-1.5 shrink-0 animate-pulse rounded-full bg-[var(--t-up)]" />One-click trading on until {new Date(session.expiresAt * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}</span>
              : <span>One-click trading: approve once, then orders and cancels skip the wallet. It cannot withdraw.</span>}
            <button type="button" className={BUTTON_SMALL} disabled={actions.busy} onClick={() => void (session.active ? session.end() : session.start())}>{session.active ? "End" : "Enable"}</button>
          </div>
        ) : null}
      </div>
    </section>
  );
}

function Account({ auth, owner, signingReady, base, summary, hasRollupAccount, actions, writes, available }: {
  auth: ReturnType<typeof useAppAuth>; owner: string | null; signingReady: boolean; base: import("./chain").Base | null; summary: ReturnType<typeof accountSummary>;
  hasRollupAccount: boolean; actions: Actions; writes: boolean; available: bigint;
}) {
  const [deposit, setDeposit] = useState("");
  const [withdraw, setWithdraw] = useState("");
  const [faucet, setFaucet] = useState<{ busy: boolean; message: string | null }>({ busy: false, message: null });
  const frame = (body: ReactNode, action?: ReactNode) => (
    <section aria-label="Your account" className="flex flex-col border-b border-[var(--t-border)] bg-[var(--t-bg)]">
      <div className="tk-head justify-between"><h2 className={SECTION_TITLE}>Account</h2>{action}</div>
      <div className="flex flex-col gap-3 p-3">{body}</div>
    </section>
  );
  if (!owner) return frame(<>
    <p className="text-[12px] leading-relaxed text-[var(--t-text-2)]">Sign in with Phantom, Solflare or Backpack on devnet. A wallet is your account, and collateral stays in the program vault on Solana.</p>
    <button type="button" className={BUTTON} onClick={openWalletDrawer}>Sign in</button>
  </>);
  if (!base) return frame(<p className="flex items-center gap-2 text-[12px] text-[var(--t-text-2)]"><Spinner className="h-3.5 w-3.5" /> Reading your balances…</p>);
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
  // Label first, value second: the live checks read the second span of a tile.
  const tile = (label: string, value: string, hint: string, tone = "text-[var(--t-text)]") => (
    <div data-stat={label} className="flex min-w-0 flex-col gap-0.5 rounded-[4px] border border-[var(--t-border)] bg-[var(--t-surface)] px-2.5 py-2">
      <span className="text-[11px] leading-none text-[var(--t-text-3)]">{label}</span>
      <span className={`tnum truncate text-[15px] font-semibold leading-tight ${tone}`}>{value}</span>
      <span className="truncate text-[10.5px] leading-none text-[var(--t-text-3)]">{hint}</span>
    </div>
  );
  const getFunds = V2_CONFIG.faucet && writes ? (
    <button type="button" className={BUTTON_SMALL} disabled={faucet.busy} title="1,000 test USDC, and SOL for fees if you are low, once a day." onClick={() => void claim()}>{faucet.busy ? "Sending…" : "Get test funds"}</button>
  ) : undefined;
  const wallet = <>
    <div className="grid grid-cols-2 gap-2">
      {tile("Wallet USDC", formatUsd(usd(base.usdc)), "Test USDC in your wallet")}
      {tile("Wallet SOL", `${(Number(base.sol) / 1e9).toFixed(3)} SOL`, "For network fees")}
    </div>
    <p role="status" className={faucet.message ? "text-[11.5px] leading-relaxed text-[var(--t-text-2)]" : "sr-only"}>{faucet.message}</p>
  </>;
  if (!base.hasAccount) return frame(<>
    {wallet}
    <p className="text-[12px] leading-relaxed text-[var(--t-text-2)]">Open your trading account once. It costs about 0.01 SOL of rent and delegation deposits, most of it returned when you close the account.</p>
    {!signingReady ? <p className="text-[11.5px] text-[var(--t-text-2)]">Finishing sign-in…{auth.authError ? ` ${auth.authError}` : ""}</p> : null}
    {lowSol ? <p className="text-[11.5px] text-[var(--t-warn)]">You need about 0.015 devnet SOL. Press Get test funds, or use <a className="underline" href="https://faucet.solana.com" target="_blank" rel="noreferrer">faucet.solana.com</a>.</p> : null}
    <button type="button" className={BUTTON_PRIMARY} disabled={!writes || actions.busy || lowSol}
      onClick={() => void actions.run("Open trading account", "L1", async () => [await v2.ix.openAccount({ owner: address(owner), rollup })])}>
      {actions.busy ? "Opening…" : "Open trading account"}
    </button>
  </>, getFunds);
  const tooMuch = depositAtoms !== null && depositAtoms > base.usdc ? "That is more than your wallet holds."
    : withdrawAtoms !== null && withdrawAtoms > available ? "That is more than is available." : null;
  return frame(<>
    {wallet}
    <h3 className={`${SECTION_TITLE} mt-1`}>Trading account</h3>
    <div className="grid grid-cols-2 gap-2">
      {tile("Available", formatUsd(usd(available)), "Free to trade or withdraw")}
      {tile("Margin in use", formatUsd(usd(summary.margin)), "Positions and orders")}
      {tile("Collateral", formatUsd(usd(summary.collateral)), "In the vault on Solana")}
      {tile("Unrealised PnL", formatUsd(usd(summary.pnl)), "At the index price", summary.pnl > 0n ? "text-[var(--t-up)]" : summary.pnl < 0n ? "text-[var(--t-down)]" : undefined)}
      {tile("Withdrawn", formatUsd(usd(summary.paid)), "Paid to your wallet")}
      {summary.pendingDeposit > 0n ? tile("Deposit pending", formatUsd(usd(summary.pendingDeposit)), "Credited by your next order") : null}
      {summary.withdrawing > 0n ? tile("Payout pending", formatUsd(usd(summary.withdrawing)), "Paid at the next checkpoint") : null}
    </div>
    <div className="grid grid-cols-2 gap-2">
      <div className="flex min-w-0 flex-col gap-1.5">
        <label htmlFor="v2-deposit" className={LABEL}>Deposit (L1)</label>
        <div className="relative"><input id="v2-deposit" type="number" step="1" placeholder="0" value={deposit} onChange={(e) => setDeposit(e.target.value)} className={INPUT} /><span className={SUFFIX}>USDC</span></div>
        <button type="button" className={BUTTON} disabled={!writes || actions.busy || !depositAtoms || depositAtoms > base.usdc}
          onClick={() => void actions.run(`Deposit ${deposit} USDC`, "L1", async () => [await v2.ix.deposit({ owner: address(owner), mint, amount: depositAtoms! })]).then((ok) => ok && setDeposit(""))}>
          Deposit
        </button>
      </div>
      <div className="flex min-w-0 flex-col gap-1.5">
        <label htmlFor="v2-withdraw" className={LABEL}>Withdraw <InfoTip text="Debits your collateral in the rollup at once. The USDC arrives on L1 when the checkpoint that covers it commits, normally a few seconds." /></label>
        <div className="relative"><input id="v2-withdraw" type="number" step="1" placeholder="0" value={withdraw} onChange={(e) => setWithdraw(e.target.value)} className={INPUT} /><span className={SUFFIX}>USDC</span></div>
        <button type="button" className={BUTTON} disabled={!writes || actions.busy || !hasRollupAccount || !withdrawAtoms || withdrawAtoms > available}
          onClick={() => void actions.run(`Withdraw ${withdraw} USDC`, "Rollup", async () => [await v2.ix.requestWithdrawal({ owner: address(owner), mint, amount: withdrawAtoms!, rollup })]).then((ok) => ok && setWithdraw(""))}>
          Withdraw
        </button>
      </div>
    </div>
    {tooMuch ? <p className="text-[11.5px] text-[var(--t-warn)]">{tooMuch}</p> : null}
  </>, getFunds);
}

/** Positions, resting orders and the activity log, under the chart. */
function Tables({ positions, orders, market, scale, actions, session, owner, writes, asks, bids }: {
  positions: ReturnType<typeof positionViews>; orders: ReturnType<typeof myOrders>; market: number; scale: number; actions: Actions; session: Session; owner: string | null; writes: boolean;
  asks: Level[]; bids: Level[];
}) {
  const [tab, setTab] = useState<"positions" | "orders" | "activity">("positions");
  const cell = "px-3 py-1.5 text-[12px] tnum";
  const head = "sticky top-0 bg-[var(--t-bg)] px-3 py-1.5 text-left text-[11px] font-normal text-[var(--t-text-3)]";
  const empty = (text: string) => <p className="flex h-full min-h-[88px] items-center justify-center px-4 text-center text-[12px] text-[var(--t-text-2)]">{text}</p>;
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
  const tabs = [
    ["positions", `Positions${positions.length ? ` (${positions.length})` : ""}`],
    ["orders", `Open orders${orders.length ? ` (${orders.length})` : ""}`],
    ["activity", "Activity"],
  ] as const;
  return (
    <section aria-label="Your positions, orders and activity" className="flex shrink-0 flex-col border-t border-[var(--t-border)] xl:h-[248px]">
      <div className="tk-head gap-4" role="tablist" aria-label="Account tables">
        {tabs.map(([id, label]) => <button key={id} type="button" role="tab" aria-selected={tab === id} className="tk-tab" onClick={() => setTab(id)}>{label}</button>)}
      </div>
      <div className="slim-scroll max-h-[320px] min-h-0 flex-1 overflow-auto xl:max-h-none">
        {tab === "positions" ? (positions.length === 0 ? empty(owner ? "No open position. Buy or sell to open one." : "Sign in to see your positions.") : (
          <table className="w-full min-w-[560px]">
            <thead><tr>{["Market", "Size", "Entry", "Index", "PnL", ""].map((h) => <th key={h} className={head}>{h}</th>)}</tr></thead>
            <tbody>{positions.map((p) => {
              const s = V2_CONFIG.markets.find((m) => m.index === p.market)?.scale ?? scale;
              return (
                <tr key={p.market} className="rise-in border-t border-[var(--t-surface-2)]" data-testid="position-row">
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
        {tab === "orders" ? (orders.length === 0 ? empty("No resting orders. Limit orders you post show up here until they fill.") : (
          <table className="w-full min-w-[480px]">
            <thead><tr>{["Side", "Price", "Size", ""].map((h) => <th key={h} className={head}>{h}</th>)}</tr></thead>
            <tbody>{orders.map((o) => (
              <tr key={`${o.side}${o.sequence}`} className="rise-in border-t border-[var(--t-surface-2)]" data-testid="open-order-row">
                <td className={`${cell} ${o.side === BID ? "text-[var(--t-up)]" : "text-[var(--t-down)]"}`}>{o.side === BID ? "Buy" : "Sell"}</td>
                <td className={cell}>{formatUsd(priceUsd(o.price, scale))}</td>
                <td className={cell}>{formatShares(sharesOf(o.quantity, scale))}</td>
                <td className={`${cell} text-right`}><button type="button" className={BUTTON_DANGER} disabled={!writes || actions.busy}
                  onClick={() => owner && void session.trade("Cancel order", async (who) => [await v2.ix.cancelOrder({ ...who, index: market, side: o.side, sequence: o.sequence, price: o.price })])}>Cancel</button></td>
              </tr>
            ))}</tbody>
          </table>
        )) : null}
        {tab === "activity" ? (actions.log.length === 0 ? empty("Every transaction you send is listed here with how long it took.") : (
          <ul>{actions.log.map((e) => <ActivityRow key={e.id} entry={e} />)}</ul>
        )) : null}
      </div>
    </section>
  );
}

function ActivityRow({ entry }: { entry: LogEntry }) {
  const tone = entry.status === "ok" ? "text-[var(--t-up)]" : entry.status === "failed" ? "text-[var(--t-down)]" : "text-[var(--t-text-2)]";
  return (
    <li className="rise-in flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-[var(--t-surface-2)] px-3 py-1.5 text-[12px] last:border-b-0" data-testid="activity-row" data-status={entry.status}>
      <span className={`flex w-[58px] shrink-0 items-center gap-1.5 font-medium ${tone}`}>
        <span aria-hidden className={`h-1.5 w-1.5 rounded-full bg-current ${entry.status === "pending" ? "animate-pulse" : ""}`} />
        {entry.status === "pending" ? "Sending" : entry.status === "ok" ? "Done" : "Failed"}
      </span>
      <span className="font-medium text-[var(--t-text)]">{entry.label}</span>
      <span className="tk-chip">{entry.layer === "L1" ? "Solana" : "Rollup"}</span>
      {entry.ms !== undefined ? <span className="tnum text-[var(--t-text-2)]">{entry.ms} ms</span> : null}
      {entry.error ? <span className="text-[var(--t-down)]">{entry.error}</span> : null}
      {entry.signature ? <a className="tnum ml-auto text-[var(--t-text-2)] underline underline-offset-2 hover:text-[var(--t-text)]" href={explorerTx(entry.signature, entry.layer === "Rollup")} target="_blank" rel="noreferrer">{shortAddress(entry.signature)}</a> : null}
    </li>
  );
}
