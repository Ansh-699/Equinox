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

  it("lists SPACEX-PERP priced by the index, after OPENAI as the market API indexes it", () => {
    const spacex = V3_MARKETS.find((m) => m.symbol === "SPACEX-PERP");
    expect(spacex?.oracle).toMatchObject({ kind: "index", symbol: "SPACEX" });
    expect(V3_MARKETS.map((m) => m.symbol).indexOf("SPACEX-PERP")).toBe(2);
  });
});
