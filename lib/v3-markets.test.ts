import { describe, expect, it } from "vitest";
import { indexDashboardUrl, priceSourceLabel, V3_MARKETS, type V3Market } from "./v3-markets";

const market = (oracle: V3Market["oracle"]): V3Market => ({ symbol: "X-PERP", name: "X", kind: "pre-ipo", core: "", oracleSnapshot: "", lookupTable: "", oracle });

describe("price source", () => {
  it("names every oracle kind", () => {
    expect(priceSourceLabel(market({ kind: "pyth", feedId: 1 }))).toBe("Pyth price");
    expect(priceSourceLabel(market({ kind: "prestocks", token: "OPENAI", feedId: 2 }))).toBe("PreStocks price");
    expect(priceSourceLabel(market({ kind: "index", symbol: "SPACEX", feedId: 3 }))).toBe("Equinox Index");
    expect(priceSourceLabel(market({ kind: "meteora", pool: "p", feedId: 4 }))).toBe("Meteora pool price");
  });

  it("links index-priced markets to the dashboard, and nothing else", () => {
    expect(indexDashboardUrl(market({ kind: "index", symbol: "SPACEX", feedId: 3 }), "https://api.example")).toBe("https://api.example/index?symbol=SPACEX");
    expect(indexDashboardUrl(market({ kind: "index", symbol: "SPACEX", feedId: 3 }), "")).toBeNull();
    expect(indexDashboardUrl(market({ kind: "prestocks", token: "OPENAI", feedId: 2 }), "https://api.example")).toBeNull();
  });

  it("keeps SPACEX-PERP out of the v1 list until it is relisted", () => {
    // Its keeper and reporter key was lost, so its price is frozen; revert this commit after
    // scripts/relist-market.sh SPACEX --execute to list it again (priced by the Equinox Index).
    expect(V3_MARKETS.map((m) => m.symbol)).toEqual(["TSLA-PERP", "OPENAI-PERP", "ANTHROPIC-PERP"]);
  });
});
