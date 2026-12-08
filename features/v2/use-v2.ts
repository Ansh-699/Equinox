"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import type { Instruction } from "@solana/kit";
import type { WalletBoundary } from "@/lib/execution-boundary";
import { er, execute, fetchBase, fetchRollup, l1, type Base, type Rollup } from "./chain";
import { V2_CONFIG } from "./config";
import type { IndexPoint } from "./model";

/**
 * Calls `read` now and every `intervalMs`. A change of `key` drops the old value; `refresh`
 * restarts the loop so the next read happens at once.
 */
function usePolled<T>(read: () => Promise<T>, intervalMs: number, key: string) {
  const [state, setState] = useState<{ key: string; value: T | null; error: string | null }>({ key, value: null, error: null });
  const [restart, setRestart] = useState(0);
  const readRef = useRef(read);
  useEffect(() => {
    readRef.current = read;
  });

  useEffect(() => {
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const loop = async () => {
      try {
        const value = await readRef.current();
        if (!cancelled) setState({ key, value, error: null });
      } catch (e) {
        const error = e instanceof Error ? e.message : String(e);
        if (!cancelled) setState((previous) => ({ key, value: previous.key === key ? previous.value : null, error }));
      }
      if (!cancelled) timer = setTimeout(loop, intervalMs);
    };
    void loop();
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [key, intervalMs, restart]);

  const refresh = useCallback(() => setRestart((n) => n + 1), []);
  return { data: state.key === key ? state.value : null, error: state.key === key ? state.error : null, refresh };
}

/** Prices, the book and the viewer's account, from the rollup once a second. */
export function useRollup(index: number, owner: string | null) {
  return usePolled<Rollup>(() => fetchRollup(index, owner), 1000, `${index}:${owner ?? ""}`);
}

/** Wallet balances and deposits on L1, every four seconds. */
export function useBase(owner: string | null) {
  return usePolled<Base | null>(async () => (owner ? fetchBase(owner) : null), 4000, owner ?? "");
}

export interface LogEntry {
  id: number;
  label: string;
  layer: "L1" | "Rollup";
  status: "pending" | "ok" | "failed";
  /** When the entry last changed, in ms. */
  at: number;
  ms?: number;
  signature?: string;
  error?: string;
}

export type SigningWallet = WalletBoundary & { address: string | null };

/** Runs transactions one at a time and keeps a log of what happened to each. */
export function useActions(wallet: SigningWallet, afterwards: () => void) {
  const [log, setLog] = useState<LogEntry[]>([]);
  const [busy, setBusy] = useState(false);
  const next = useRef(0);

  const run = useCallback(
    async (label: string, layer: LogEntry["layer"], build: () => Promise<Instruction[]>, via?: SigningWallet): Promise<boolean> => {
      const signer = via ?? wallet;
      const id = (next.current += 1);
      const update = (patch: Partial<LogEntry>) => setLog((entries) => entries.map((e) => (e.id === id ? { ...e, ...patch } : e)));
      if (!signer.address) {
        setLog((entries) => [{ id, label, layer, status: "failed" as const, at: Date.now(), error: "The wallet is not ready to sign yet. Finish signing in and try again." }, ...entries].slice(0, 30));
        return false;
      }
      setLog((entries) => [{ id, label, layer, status: "pending" as const, at: Date.now() }, ...entries].slice(0, 30));
      setBusy(true);
      try {
        const done = await execute(layer === "L1" ? l1 : er, { address: signer.address, signTransaction: signer.signTransaction }, await build());
        update({ status: "ok", at: Date.now(), ...done });
        return true;
      } catch (e) {
        update({ status: "failed", at: Date.now(), error: e instanceof Error ? e.message : String(e), signature: (e as { signature?: string }).signature });
        return false;
      } finally {
        setBusy(false);
        afterwards();
      }
    },
    [wallet, afterwards],
  );

  return { log, busy, run };
}

const NO_POINTS: IndexPoint[] = [];

/** The index service's history for a market (one sample a minute), refreshed every minute. */
export function useIndexHistory(symbol: string) {
  const [state, setState] = useState<{ symbol: string; points: IndexPoint[]; error: string | null } | null>(null);
  useEffect(() => {
    let alive = true;
    const load = async () => {
      try {
        const response = await fetch(`${V2_CONFIG.indexUrl}/v1/index/${symbol}/history`);
        if (!response.ok) throw new Error(`HTTP ${response.status}`);
        const body = await response.json() as { points?: IndexPoint[] };
        if (alive) setState({ symbol, points: (body.points ?? []).filter((point) => point.price > 0), error: null });
      } catch (reason) {
        // A failed refresh keeps the series already shown for this market.
        if (alive) setState((previous) => ({ symbol, points: previous?.symbol === symbol ? previous.points : NO_POINTS, error: reason instanceof Error ? reason.message : String(reason) }));
      }
    };
    void load();
    const timer = setInterval(() => void load(), 60_000);
    return () => { alive = false; clearInterval(timer); };
  }, [symbol]);
  const current = state?.symbol === symbol ? state : null;
  return { points: current?.points ?? NO_POINTS, error: current?.error ?? null, loading: !current };
}
