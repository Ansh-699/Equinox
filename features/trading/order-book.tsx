"use client";

import { memo, useEffect, useMemo, useRef, useState } from "react";
import { ArrowDown, ArrowUp } from "lucide-react";
import type { V3Book } from "./use-v3-book";
import { Spinner } from "@/components/ui/spinner";

// Every level the book holds (it scrolls): capping it once hid a trader's own
// far-from-mid order behind twenty market-maker rungs.
const DEPTH = 100;
const SKELETON_ROWS = 16;

/** Placeholder ladder while the first read is in flight: the real book's exact
 * structure (asks, mid row, bids, pressure bar) with depth bars that deepen
 * away from the mid, under one shimmer. */
function BookSkeleton() {
  const rows = (side: "ask" | "bid") => Array.from({ length: SKELETON_ROWS }, (_, i) => {
    // Distance from the mid: asks render top-down toward it, bids away from it.
    const depth = side === "ask" ? SKELETON_ROWS - 1 - i : i;
    return (
      <div key={`${side}${i}`} className="relative grid h-5 shrink-0 grid-cols-3 items-center border-b border-[var(--t-border)]/40 px-3">
        <span aria-hidden className={`absolute inset-y-0 right-0 ${side === "ask" ? "bg-[var(--t-book-ask)]" : "bg-[var(--t-book-bid)]"} opacity-[0.10]`} style={{ width: `${Math.min(96, 8 + depth * 6 + ((i * 7) % 5))}%` }} />
        <span className={`relative h-2 w-[52px] rounded-sm ${side === "ask" ? "bg-[var(--t-down)]/25" : "bg-[var(--t-up)]/25"}`} />
        <span className="relative ml-auto h-2 rounded-sm bg-[var(--t-surface-3)]" style={{ width: `${18 + ((i * 5) % 3) * 6}px` }} />
        <span className="relative ml-auto h-2 w-9 rounded-sm bg-[var(--t-surface-3)]" />
      </div>
    );
  });
  return (
    <div role="status" aria-label="Loading the live order book" className="book-shimmer relative flex min-h-0 flex-1 flex-col">
      <div className="flex min-h-0 flex-1 flex-col justify-end overflow-hidden">{rows("ask")}</div>
      <div className="flex h-[34px] shrink-0 items-center gap-2 border-y border-[var(--t-border)] px-3">
        <span className="h-4 w-[72px] rounded-sm bg-[var(--t-surface-3)]" />
        <span className="flex items-center gap-1.5 whitespace-nowrap text-[11px] text-[var(--t-text-3)]"><Spinner className="h-3 w-3" /> Syncing the rollup book…</span>
        <span className="ml-auto h-2 w-[64px] rounded-sm bg-[var(--t-surface-3)]" />
      </div>
      <div className="flex min-h-0 flex-1 flex-col justify-start overflow-hidden">{rows("bid")}</div>
      <div className="flex h-8 shrink-0 items-center gap-2 border-t border-[var(--t-border)] px-3">
        <span className="h-2 w-12 rounded-sm bg-[var(--t-up)]/25" />
        <span className="h-1 flex-1 rounded bg-[var(--t-surface-3)]" />
        <span className="h-2 w-12 rounded-sm bg-[var(--t-down)]/25" />
      </div>
    </div>
  );
}

/** Order book (SlipStream ladder) over the live V3 book pages: Book/Trades
 * tabs, cumulative depth bars, mid/spread and buy/sell pressure. */
const CLOSED_HINT = "TSLA trades in the US session (pre-market 4:00 ET through after-hours 20:00 ET). The program refuses orders while Pyth reports the market closed; quotes return when it reopens.";

/** `own` holds "bid:price" / "ask:price" keys of the viewer's resting orders. */
export function OrderBookDisplay({ book, symbol, onPickPrice, marketClosed = false, own }: { book: V3Book; symbol: string; onPickPrice?: (price: number) => void; marketClosed?: boolean; own?: ReadonlySet<string> }) {
  const { bids, asks, trades, status, updatedAt, domain } = book;
  const [tab, setTab] = useState<"book" | "trades">("book");

  const { askRows, bidRows, maxCum, mid, spread, buyPct } = useMemo(() => {
    const cumulate = (levels: { price: number; size: number }[]) => {
      let total = 0;
      const rows = levels.slice(0, DEPTH).map((l) => ({ ...l, total: (total += l.size) }));
      return { rows, total };
    };
    const { rows: askRows, total: askTotal } = cumulate(asks);
    const { rows: bidRows, total: bidTotal } = cumulate(bids);
    const mid = bids.length && asks.length ? (bids[0].price + asks[0].price) / 2 : bids[0]?.price ?? asks[0]?.price ?? null;
    const spread = bids.length && asks.length ? asks[0].price - bids[0].price : null;
    const buyPct = bidTotal + askTotal > 0 ? (bidTotal / (bidTotal + askTotal)) * 100 : 50;
    return { askRows, bidRows, maxCum: Math.max(askTotal, bidTotal, 0.0001), mid, spread, buyPct };
  }, [bids, asks]);
  const empty = bids.length === 0 && asks.length === 0;
  const sellPct = 100 - buyPct;

  return (
    <div className="flex h-full flex-col overflow-hidden bg-[var(--t-bg)]">
      <div className="tk-head justify-between">
        <div role="tablist" aria-label="Order book" className="flex items-stretch gap-4">
          <button type="button" role="tab" aria-selected={tab === "book"} aria-controls="book-panel" className="tk-tab" onClick={() => setTab("book")}>Book</button>
          <button type="button" role="tab" aria-selected={tab === "trades"} aria-controls="trades-panel" className="tk-tab" onClick={() => setTab("trades")}>Trades</button>
        </div>
        <span className="text-[11px] text-[var(--t-text-3)]">{symbol}</span>
      </div>

      <div className="flex h-8 shrink-0 items-center gap-1.5 border-b border-[var(--t-border)] px-3">
        <span className="tk-chip">{domain === "er" ? "MagicBlock rollup" : "Solana L1"}</span>
        <span className="tk-chip">Price-time priority</span>
      </div>

      {status === "stale" && updatedAt !== null && (
        <div role="status" className="shrink-0 border-b border-[var(--t-warn)]/30 bg-[var(--t-warn)]/10 px-3 py-1 text-[11px] font-medium text-[var(--t-warn)]">
          Not updating — last read at {new Date(updatedAt).toLocaleTimeString()}
        </div>
      )}

      {tab === "book" ? (
        <div id="book-panel" role="tabpanel" aria-label="Order book" className="flex min-h-0 flex-1 flex-col">
          <div className="grid shrink-0 grid-cols-3 px-3 py-1.5 text-[11px] text-[var(--t-text-3)]">
            <span>Price (USD)</span>
            <span className="text-right">Size (shares)</span>
            <span className="text-right">Total</span>
          </div>
          <div className="flex min-h-0 flex-1 flex-col">
            {empty && status === "loading" ? (
              <BookSkeleton />
            ) : empty ? (
              <div className="flex flex-1 flex-col items-center justify-center gap-1 px-4 text-center">
                <span className="text-[12px] text-[var(--t-text)]">
                  {status === "loading" ? "Loading the book…" : status === "unavailable" ? "Can't reach the order book" : status === "stale" ? "Book not updating" : marketClosed ? "Market closed" : "No resting orders"}
                </span>
                <span className="max-w-[34ch] text-[11px] leading-relaxed text-[var(--t-text-2)]">
                  {marketClosed && status !== "unavailable"
                    ? CLOSED_HINT
                    : status === "unavailable"
                    ? "The live book is unavailable. Retrying the market feed."
                    : status === "empty"
                      ? domain === "er" ? "The book decoded cleanly but nobody is quoting." : "Orders match in the MagicBlock rollup; the book fills once the market is delegated."
                      : ""}
                </span>
              </div>
            ) : (
              <>
                <div className="slim-scroll flex min-h-0 flex-1 flex-col-reverse overflow-y-auto">
                  {askRows.map((l, slot) => <Row key={`a-${slot}`} {...l} slot={slot} pct={Math.min(100, Math.sqrt(l.total / maxCum) * 100)} side="ask" onPick={onPickPrice} mine={own?.has(`ask:${l.price}`) ?? false} />)}
                </div>
                <MidRow mid={mid} spread={spread} />
                <div className="slim-scroll flex min-h-0 flex-1 flex-col justify-start overflow-y-auto">
                  {bidRows.map((l, slot) => <Row key={`b-${slot}`} {...l} slot={slot} pct={Math.min(100, Math.sqrt(l.total / maxCum) * 100)} side="bid" onPick={onPickPrice} mine={own?.has(`bid:${l.price}`) ?? false} />)}
                </div>
              </>
            )}
          </div>
        </div>
      ) : (
        <div id="trades-panel" role="tabpanel" aria-label="Recent trades" className="flex min-h-0 flex-1 flex-col">
          <div className="grid shrink-0 grid-cols-3 px-3 py-1.5 text-[11px] text-[var(--t-text-3)]">
            <span>Price (USD)</span>
            <span className="text-right">Size (shares)</span>
            <span className="text-right">Time</span>
          </div>
          <div className="slim-scroll min-h-0 flex-1 overflow-y-auto">
            {trades.length === 0 ? (
              <div className="flex h-full items-center justify-center gap-2 text-[12px] text-[var(--t-text-2)]">
                {status === "loading" ? <><Spinner /> Loading trades…</> : status === "unavailable" ? "Can't reach the order book" : "No trades yet"}
              </div>
            ) : (
              trades.map((t, i) => {
                const up = i + 1 < trades.length ? t.price >= trades[i + 1].price : true;
                return (
                  <div key={t.sequence} className="grid h-5 grid-cols-3 items-center px-3 text-[12px] hover:bg-[var(--t-surface-3)]">
                    <span className={`tnum ${up ? "text-[var(--t-up)]" : "text-[var(--t-down)]"}`}>{t.price.toFixed(2)}</span>
                    <span className="tnum text-right text-[var(--t-text)]">{fmtAmt(t.size)}</span>
                    <span className="tnum text-right text-[var(--t-text-2)]">{t.time ? CLOCK.format(t.time * 1000) : "—"}</span>
                  </div>
                );
              })
            )}
          </div>
        </div>
      )}

      {!empty && (
        <div role="img" aria-label={`Resting depth: ${buyPct.toFixed(0)}% bids, ${sellPct.toFixed(0)}% asks`} className="flex h-8 shrink-0 items-center gap-2 border-t border-[var(--t-border)] px-3">
          <span className="tnum shrink-0 text-[11px] text-[var(--t-up)]">Buy {buyPct.toFixed(0)}%</span>
          <div aria-hidden className="flex h-1 flex-1 overflow-hidden rounded-[4px] bg-[var(--t-surface)]">
            <div className="h-full bg-[var(--t-up)]" style={{ width: `${buyPct}%` }} />
            <div className="h-full flex-1 bg-[var(--t-down)]" />
          </div>
          <span className="tnum shrink-0 text-[11px] text-[var(--t-down)]">{sellPct.toFixed(0)}% Sell</span>
        </div>
      )}
    </div>
  );
}

const BOOK_EASE = "cubic-bezier(0.16, 1, 0.3, 1)";
// Shared formatters: toLocaleString with options builds one per call, per row, per book update.
const WHOLE = new Intl.NumberFormat("en-US", { maximumFractionDigits: 0 });
const FRACTION = new Intl.NumberFormat("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 });
const CLOCK = new Intl.DateTimeFormat([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });

function tintNumber(element: HTMLElement | null, direction: "up" | "down", duration = 180) {
  if (!element || typeof element.animate !== "function") return;
  if (window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) return;
  element.getAnimations().forEach((animation) => animation.cancel());
  element.animate(
    [{ color: direction === "up" ? "var(--t-up)" : "var(--t-down)" }, { color: getComputedStyle(element).color }],
    { duration, easing: BOOK_EASE }
  );
}

export function useNumericTint(value: number, display: string) {
  const element = useRef<HTMLSpanElement>(null);
  const previous = useRef({ value, display });
  useEffect(() => {
    const before = previous.current;
    previous.current = { value, display };
    if (display !== before.display) tintNumber(element.current, value > before.value ? "up" : "down");
  }, [value, display]);
  return element;
}

function MidRow({ mid, spread }: { mid: number | null; spread: number | null }) {
  const [shown, setShown] = useState<"up" | "down" | null>(null);
  const prevMid = useRef<number | null>(null);
  const priceRef = useRef<HTMLSpanElement>(null);
  const rowRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const p = prevMid.current;
    prevMid.current = mid;
    if (p === null || mid === null || mid === p) return;
    const direction = mid > p ? "up" : "down";
    setShown(direction);
    if (window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) return;
    priceRef.current?.animate([{ opacity: 0.55 }, { opacity: 1 }], { duration: 200, easing: BOOK_EASE });
    rowRef.current?.animate(
      [{ backgroundColor: direction === "up" ? "color-mix(in srgb, var(--t-up) 13%, transparent)" : "color-mix(in srgb, var(--t-down) 13%, transparent)" }, { backgroundColor: "transparent" }],
      { duration: 320, easing: BOOK_EASE }
    );
  }, [mid]);

  return (
    <div ref={rowRef} className="relative h-[34px] shrink-0 flex items-baseline gap-2 px-3 border-y border-[var(--t-border)]">
      <span ref={priceRef} className={`relative text-[19px] font-bold tnum leading-[34px] ${shown === "up" ? "text-[var(--t-up)]" : shown === "down" ? "text-[var(--t-down)]" : "text-[var(--t-text)]"}`}>
        {mid !== null ? mid.toFixed(2) : "—"}
      </span>
      <span aria-hidden className={`inline-flex w-3 shrink-0 self-center ${shown === "up" ? "text-[var(--t-up)]" : "text-[var(--t-down)]"} ${shown && mid !== null ? "opacity-100" : "opacity-0"}`}>
        {shown === "down" ? <ArrowDown size={12} strokeWidth={2} /> : <ArrowUp size={12} strokeWidth={2} />}
      </span>
      <span className="text-[11px] text-[var(--t-text-3)]">mid</span>
      <span className="ml-auto text-[11px] text-[var(--t-text-2)] tnum">
        {spread !== null ? `spread ${spread.toFixed(2)}` : ""}
      </span>
    </div>
  );
}

const Row = memo(function Row({
  price,
  size,
  total,
  slot,
  pct,
  side,
  onPick,
  mine,
}: {
  price: number;
  size: number;
  total: number;
  slot: number;
  pct: number;
  side: "bid" | "ask";
  onPick?: (price: number) => void;
  mine: boolean;
}) {
  const priceText = price.toFixed(2);
  const sizeText = fmtAmt(size);
  const totalText = fmtAmt(total);
  const priceRef = useNumericTint(price, priceText);

  const rowRef = useRef<HTMLButtonElement>(null);
  const waveRef = useRef<HTMLSpanElement>(null);
  const previous = useRef({ price, size });
  const runningWave = useRef<Animation[]>([]);
  // A just-placed own order far from the mid: scroll its column (not the page) to it.
  const wasMine = useRef(mine);
  useEffect(() => {
    const row = rowRef.current;
    const column = row?.parentElement;
    if (mine && !wasMine.current && row && column) {
      const top = row.offsetTop - column.offsetTop;
      if (top < column.scrollTop || top + row.offsetHeight > column.scrollTop + column.clientHeight) {
        column.scrollTo({ top: top - column.clientHeight / 2, behavior: "smooth" });
      }
    }
    wasMine.current = mine;
  }, [mine]);
  useEffect(() => {
    // Only this level's own change waves: a total shifting because a level
    // nearer the mid changed is not news (and animated the whole ladder).
    const before = previous.current;
    previous.current = { price, size };
    if (price === before.price && size === before.size) return;
    if (window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) return;
    runningWave.current.forEach((animation) => animation.cancel());
    const delay = Math.min(slot * 25, 225);
    const timing: KeyframeAnimationOptions = { duration: 450, delay, easing: "ease-in-out" };
    runningWave.current = [
      rowRef.current?.animate([{ transform: "translateY(0)" }, { transform: "translateY(-3px)" }, { transform: "translateY(0)" }], timing),
      waveRef.current?.animate([{ opacity: 0 }, { opacity: 1 }, { opacity: 0 }], timing),
    ].filter((animation): animation is Animation => animation !== undefined);
  }, [price, size, slot]);
  return (
    <button
      type="button"
      ref={rowRef}
      className={`relative grid h-8 w-full shrink-0 grid-cols-3 items-center border-b border-[var(--t-border)]/40 px-3 py-0.5 text-left text-[12px] leading-tight last:border-b-0 sm:h-5 ${onPick ? "cursor-pointer hover:bg-[var(--t-surface-3)] focus-visible:outline focus-visible:outline-2 focus-visible:outline-[var(--t-up)]" : ""}`}
      onClick={onPick ? () => onPick(price) : undefined}
      disabled={!onPick}
      aria-label={`${side === "bid" ? "Bid" : "Ask"} ${priceText} dollars, ${sizeText} shares${onPick ? "; use this limit price" : ""}`}
      title={mine ? "Your order rests at this price" : onPick ? "Use this price" : undefined}
      data-mine={mine || undefined}
      data-testid={`book-${side}`}
    >
      <div
        aria-hidden
        className="absolute inset-y-0 right-0 w-full origin-right opacity-[0.22] dark:opacity-[0.26] will-change-transform motion-safe:transition-transform motion-safe:duration-[200ms] motion-safe:ease-[cubic-bezier(0.22,1,0.36,1)]"
        style={{
          transform: `scaleX(${pct / 100})`,
          backgroundColor: side === "bid" ? "var(--t-book-bid)" : "var(--t-book-ask)",
        }}
      />
      <span
        ref={waveRef}
        aria-hidden
        className="pointer-events-none absolute inset-y-0 left-0 w-1/3 opacity-0"
        style={{ background: `linear-gradient(to right, color-mix(in srgb, var(--t-book-${side === "bid" ? "bid" : "ask"}) 32%, transparent), transparent)` }}
      />
      <span ref={priceRef} className={`relative flex items-center gap-1 tnum ${side === "bid" ? "text-[var(--t-up)]" : "text-[var(--t-down)]"} ${mine ? "font-semibold" : ""}`}>
        {mine ? <span aria-label="Your order" className="h-1.5 w-1.5 shrink-0 rounded-full bg-[var(--t-accent,var(--t-text))]" /> : null}
        {priceText}
      </span>
      <span className="relative text-right tnum text-[var(--t-text)]">{sizeText}</span>
      <span className="relative text-right tnum text-[var(--t-text-2)]">{totalText}</span>
    </button>
  );
});

function fmtAmt(n: number): string {
  return (Number.isInteger(n) ? WHOLE : FRACTION).format(n);
}
