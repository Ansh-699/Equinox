import { describe, expect, it } from "vitest";
import { parseIndexQuote } from "./use-index-quote";

describe("parseIndexQuote", () => {
  it("reads the spread, age and degraded flag from the index service", () => {
    expect(parseIndexQuote({ price: 139.7, spreadPct: 0.13, ageS: 42, degraded: false })).toEqual({ spreadPct: 0.13, ageS: 42, degraded: false });
    expect(parseIndexQuote({ price: null, spreadPct: null, ageS: null, degraded: true })).toEqual({ spreadPct: null, ageS: null, degraded: true });
  });

  it("rejects anything else", () => {
    expect(parseIndexQuote(null)).toBeNull();
    expect(parseIndexQuote({ error: "unknown symbol" })).toBeNull();
    expect(parseIndexQuote({ spreadPct: "0.1", degraded: false })).toEqual({ spreadPct: null, ageS: null, degraded: false });
  });
});
