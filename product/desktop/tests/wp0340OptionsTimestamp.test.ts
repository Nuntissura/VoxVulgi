import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import test from "node:test";
import ts from "typescript";

const source = readFileSync(new URL("../src/pages/OptionsPage.tsx", import.meta.url), "utf8");
const start = source.indexOf("function formatOptionsTimestamp(");
const end = source.indexOf("function formatCleanupBytes(", start);
assert.ok(start >= 0 && end > start);
const actualFunctions = source.slice(start, end);
const javascript = ts.transpileModule(actualFunctions, { compilerOptions: { target: ts.ScriptTarget.ES2022 } }).outputText;
class NoLocaleDate extends Date {
  toLocaleString(): never { throw new Error("Locale initialization forbidden in Options rendering"); }
  toLocaleTimeString(): never { throw new Error("Locale initialization forbidden in Options rendering"); }
}
const context = vm.createContext({ Date: NoLocaleDate });
vm.runInContext(javascript, context);
const format = (value: unknown) => context.formatOptionsTimestamp(value);
const auth = (value: unknown) => context.formatAuthCheckedAt(value);

test("actual Options timestamp formatter keeps instants explicit without locale initialization", () => {
  for (const [value, expected] of [
    [0, "1970-01-01 00:00:00 UTC"],
    [Date.UTC(2026, 9, 19, 4, 5, 6, 999), "2026-10-19 04:05:06 UTC"],
    [-1, "1969-12-31 23:59:59 UTC"],
  ] as const) assert.equal(format(value), expected);
});

test("actual formatter keeps missing, invalid, out-of-range and auth zero handling", () => {
  for (const value of [null, undefined, NaN, Infinity, -Infinity, 8.64e15 + 1, "123"]) assert.equal(format(value), "");
  assert.equal(auth(null), "");
  assert.equal(auth(0), "");
  assert.equal(auth(Date.UTC(2026, 9, 19)), "2026-10-19 00:00:00 UTC");
});

test("all seven Options locale timestamp callsites route through Intl-free formatter", () => {
  assert.doesNotMatch(source, /\.toLocale(?:String|TimeString)\s*\(|Intl\.DateTimeFormat/);
  for (const value of ["result.next_eligible_probe_at_ms", "subscriptionExport.last_export_at_ms", "capabilityReceipt.checkedAtMs", "youtubeProtectionStatus.state.next_eligible_probe_at_ms", "youtubeProtectionDemand.verified_at_ms", "transition.occurred_at_ms"])
    assert.ok(source.includes(`formatOptionsTimestamp(${value})`), value);
  assert.ok(source.includes("accepted the sign-in on ${formatAuthCheckedAt(authLastVerifiedAtMs)}"));
  assert.ok(source.includes("accepted the sign-in on ${formatAuthCheckedAt(igAuthLastVerifiedAtMs)}"));
});
