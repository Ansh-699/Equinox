import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

import { PROGRAM_ERRORS, programError } from "./errors.ts";

describe("program errors", () => {
  it("lists exactly the codes of programs/equinox-v2/src/error.rs", () => {
    const source = readFileSync(new URL("../../../programs/equinox-v2/src/error.rs", import.meta.url), "utf8");
    const rust = [...source.matchAll(/^\s+(\w+) = 0x([0-9A-Fa-f]+),/gm)].map((m) => [Number.parseInt(m[2], 16), m[1]]);
    expect(rust.length).toBeGreaterThan(30);
    expect(Object.entries(PROGRAM_ERRORS).map(([code, e]) => [Number(code), e.name])).toEqual(rust);
  });

  it("reads the code from a transaction error", () => {
    expect(programError({ InstructionError: [0, { Custom: 0x7016 }] })?.name).toBe("InsufficientMargin");
    expect(programError('{"InstructionError":[0,{"Custom":28685}]}')?.name).toBe("InvalidPrice");
  });

  it("reads the code from a program log line", () => {
    expect(programError("Program X failed: custom program error: 0x7013")?.name).toBe("PostOnlyWouldCross");
  });

  it("returns null for other failures and unknown codes", () => {
    expect(programError(null)).toBeNull();
    expect(programError("blockhash not found")).toBeNull();
    expect(programError({ InstructionError: [0, { Custom: 5 }] })).toBeNull();
  });
});
