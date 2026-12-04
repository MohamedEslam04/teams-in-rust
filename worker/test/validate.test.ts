import { describe, expect, it } from "vitest";
import { findPii } from "../src/patterns";
import { REGISTRY } from "../src/registry";
import {
  ACCOUNT_KINDS,
  CHANGES,
  KIND_NAMES,
  OS_VALUES,
  compareSemver,
  isKindSet,
  validate,
} from "../src/validate";
import { INVALID, SETTINGS, VALID, bytes, fixture } from "./helpers";

const JSON_TYPE = "application/json";

describe("contract fixtures", () => {
  it("finds the fixtures", () => {
    expect(VALID.map(([n]) => n).sort()).toEqual(["kind_changed", "missing", "unknown_enum_value"]);
    expect(INVALID.length).toBeGreaterThanOrEqual(9);
  });

  it.each(VALID)("accepts valid/%s", (_name, report) => {
    const v = validate(bytes(report), JSON_TYPE, SETTINGS);
    expect(v).toEqual({ ok: true, report });
  });

  it.each(INVALID)("rejects invalid/%s for that rule", (name, report) => {
    expect(validate(bytes(report), JSON_TYPE, SETTINGS)).toEqual({ ok: false, status: 400, rule: name });
  });
});

describe("transport checks", () => {
  it("refuses a body over 4 KiB", () => {
    const big = { ...fixture("missing"), pad: "x".repeat(5000) };
    expect(validate(bytes(big), JSON_TYPE, SETTINGS)).toMatchObject({ status: 400, rule: "too_large" });
  });

  it("needs a JSON content type, parameters allowed", () => {
    const r = bytes(fixture("missing"));
    expect(validate(r, "text/plain", SETTINGS)).toMatchObject({ rule: "content_type" });
    expect(validate(r, null, SETTINGS)).toMatchObject({ rule: "content_type" });
    expect(validate(r, "application/json; charset=utf-8", SETTINGS)).toMatchObject({ ok: true });
  });

  it("refuses what is not one JSON object", () => {
    for (const body of ["{", "[]", "null", "1", '"x"']) {
      expect(validate(bytes(body), JSON_TYPE, SETTINGS)).toMatchObject({ rule: "not_json" });
    }
  });
});

describe("exact values", () => {
  const check = (patch: Record<string, unknown>, base = "missing") =>
    validate(bytes({ ...fixture(base), ...patch }), JSON_TYPE, SETTINGS);

  it("checks types and the version field", () => {
    expect(check({ v: "1" })).toMatchObject({ rule: "bad_type" });
    expect(check({ os: 1 })).toMatchObject({ rule: "bad_type" });
    expect(check({ v: 2 })).toMatchObject({ rule: "bad_v" });
  });

  it("checks every enum", () => {
    expect(check({ account_kind: "guest" })).toMatchObject({ rule: "bad_enum" });
    expect(check({ change: "added" })).toMatchObject({ rule: "bad_enum" });
    for (const os of OS_VALUES) expect(check({ os })).toMatchObject({ ok: true });
    for (const account_kind of ACCOUNT_KINDS) expect(check({ account_kind })).toMatchObject({ ok: true });
  });

  it("checks the app version format", () => {
    for (const app_version of ["0.2.7", "1.0.0-beta.8", "10.20.30-rc.1"]) {
      expect(check({ app_version })).toMatchObject({ ok: true });
    }
    for (const app_version of ["v0.2.7", "0.2", "0.2.7-", "0.2.7+build", "0.2.7 "]) {
      expect(check({ app_version })).toMatchObject({ rule: "bad_version" });
    }
  });

  it("needs from and to for kind_changed, as kind sets", () => {
    const base = "kind_changed";
    const { from: _f, ...noFrom } = fixture(base);
    expect(validate(bytes(noFrom), JSON_TYPE, SETTINGS)).toMatchObject({ rule: "missing_field" });
    expect(check({ from: "text" }, base)).toMatchObject({ rule: "bad_kind" });
    expect(check({ from: "number|null" }, base)).toMatchObject({ rule: "bad_kind" });
    expect(check({ from: "null|null" }, base)).toMatchObject({ rule: "bad_kind" });
    expect(check({ from: "" }, base)).toMatchObject({ rule: "bad_kind" });
    expect(check({ from: "null|bool|number|string|array|object" }, base)).toMatchObject({ ok: true });
    expect(check({ to: "none" }, base)).toMatchObject({ ok: true });
  });

  it("accepts every reads and enums path of every observed endpoint", () => {
    for (const [endpoint, ep] of REGISTRY) {
      for (const path of [...ep.reads, ...ep.enums]) {
        expect(check({ endpoint, path }), `${endpoint} ${path}`).toMatchObject({ ok: true });
      }
    }
  });
});

describe("PII patterns over every allowed value", () => {
  it("lets every closed-set string through", () => {
    const allowed: string[] = [...OS_VALUES, ...ACCOUNT_KINDS, ...CHANGES, ...KIND_NAMES, "none"];
    for (const [endpoint, ep] of REGISTRY) allowed.push(endpoint, ...ep.reads, ...ep.enums);
    for (const value of allowed) expect(findPii(value), value).toBeNull();
  });

  it("knows a kind set when it sees one", () => {
    expect(isKindSet("null|number")).toBe(true);
    expect(isKindSet("number|null")).toBe(false);
  });
});

describe("kill switch", () => {
  const r = () => bytes(fixture("missing"));

  it("answers stop when reports are not accepted", () => {
    expect(validate(r(), JSON_TYPE, { ...SETTINGS, ACCEPT_REPORTS: "false" })).toEqual({
      ok: false,
      status: 403,
      reason: "not_accepting",
    });
  });

  it("answers stop below MIN_APP_VERSION, pre-releases lower", () => {
    const report = (app_version: string) => bytes({ ...fixture("missing"), app_version });
    const min = { ...SETTINGS, MIN_APP_VERSION: "0.2.7" };
    expect(validate(report("0.2.6"), JSON_TYPE, min)).toMatchObject({ status: 403, reason: "old_version" });
    expect(validate(report("0.2.7-beta.1"), JSON_TYPE, min)).toMatchObject({ status: 403 });
    expect(validate(report("0.2.7"), JSON_TYPE, min)).toMatchObject({ ok: true });
    expect(validate(report("0.10.0"), JSON_TYPE, min)).toMatchObject({ ok: true });
  });

  it("checks the report before the switch", () => {
    const bad = bytes(fixture("bad_install"));
    expect(validate(bad, JSON_TYPE, { ...SETTINGS, ACCEPT_REPORTS: "false" })).toMatchObject({ status: 400 });
  });
});

describe("semver order", () => {
  it("follows semver.org", () => {
    const sorted = ["0.0.0-0", "0.0.0-fixture", "0.0.0", "1.0.0-alpha", "1.0.0-alpha.1", "1.0.0-alpha.beta", "1.0.0-beta.2", "1.0.0-beta.11", "1.0.0-rc.1", "1.0.0", "1.2.0", "1.10.0"];
    const shuffled = [...sorted].reverse();
    expect(shuffled.sort(compareSemver)).toEqual(sorted);
  });
});
