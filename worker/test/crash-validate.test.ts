import { describe, expect, it } from "vitest";
import codes from "../../api/crash/codes.json";
import { COMMANDS, validateCrash } from "../src/crash/validate";
import { CRASH_INVALID, CRASH_SETTINGS, CRASH_SITES, CRASH_VALID, bytes, crashFixture } from "./helpers";

const JSON_TYPE = "application/json";
const check = (value: unknown, settings = CRASH_SETTINGS) => validateCrash(bytes(value), JSON_TYPE, settings, CRASH_SITES);

describe("crash contract fixtures", () => {
  it("finds the fixtures", () => {
    expect(CRASH_VALID.map(([n]) => n).sort()).toEqual(["freeze", "panic", "panic_crate", "panic_dependency"]);
    expect(CRASH_INVALID.map(([n]) => n).sort()).toEqual([
      "bad_enum",
      "bad_install",
      "bad_line",
      "bad_site",
      "bad_trail",
      "bad_type",
      "bad_v",
      "bad_version",
      "extra_field",
      "field_of_other_kind",
      "missing_field",
    ]);
  });

  it.each(CRASH_VALID)("accepts valid/%s", (_name, report) => {
    expect(check(report)).toEqual({ ok: true, report });
  });

  it.each(CRASH_INVALID)("rejects invalid/%s for that rule", (name, report) => {
    expect(check(report)).toEqual({ ok: false, status: 400, rule: name });
  });
});

describe("codes.json", () => {
  it("is sorted and unique, in the contract format", () => {
    expect(codes.v).toBe(1);
    expect(codes.commands).toEqual([...new Set(codes.commands)].sort());
    expect(COMMANDS.size).toBe(codes.commands.length);
  });
});

describe("transport checks", () => {
  it("refuses a body over 4 KiB", () => {
    expect(check({ ...crashFixture("panic"), pad: "x".repeat(5000) })).toMatchObject({ rule: "too_large" });
  });

  it("needs a JSON content type, parameters allowed", () => {
    const r = bytes(crashFixture("panic"));
    expect(validateCrash(r, "text/plain", CRASH_SETTINGS, CRASH_SITES)).toMatchObject({ rule: "content_type" });
    expect(validateCrash(r, null, CRASH_SETTINGS, CRASH_SITES)).toMatchObject({ rule: "content_type" });
    expect(validateCrash(r, "application/json; charset=utf-8", CRASH_SETTINGS, CRASH_SITES)).toMatchObject({ ok: true });
  });

  it("refuses what is not one JSON object", () => {
    for (const body of ["{", "[]", "null", "1", '"x"']) {
      expect(check(body)).toMatchObject({ rule: "not_json" });
    }
  });
});

describe("presence and values", () => {
  it("never accepts null or an empty string", () => {
    expect(check({ ...crashFixture("panic"), site: null })).toMatchObject({ rule: "bad_type" });
    expect(check({ ...crashFixture("panic"), os: "" })).toMatchObject({ rule: "bad_enum" });
    expect(check({ ...crashFixture("panic"), site: "" })).toMatchObject({ rule: "bad_site" });
    expect(check({ ...crashFixture("freeze"), bucket: "" })).toMatchObject({ rule: "bad_enum" });
    expect(check({ ...crashFixture("panic"), trail: null })).toMatchObject({ rule: "bad_type" });
  });

  it("needs the fields of its own kind", () => {
    const panic = crashFixture("panic");
    for (const k of ["site", "line", "fatal"]) {
      const { [k]: _gone, ...rest } = panic;
      expect(check(rest)).toMatchObject({ rule: "missing_field" });
    }
    const freeze = crashFixture("freeze");
    for (const k of ["side", "bucket"]) {
      const { [k]: _gone, ...rest } = freeze;
      expect(check(rest)).toMatchObject({ rule: "missing_field" });
    }
  });

  it("refuses the other kind's fields on either kind", () => {
    expect(check({ ...crashFixture("freeze"), site: "<dependency>" })).toMatchObject({ rule: "field_of_other_kind" });
    expect(check({ ...crashFixture("freeze"), fatal: false })).toMatchObject({ rule: "field_of_other_kind" });
  });

  it("checks every enum", () => {
    for (const patch of [{ arch: "arm" }, { account_kind: "admin" }, { kind: "oom" }]) {
      expect(check({ ...crashFixture("panic"), ...patch })).toMatchObject({ rule: "bad_enum" });
    }
    expect(check({ ...crashFixture("freeze"), side: "gpu" })).toMatchObject({ rule: "bad_enum" });
    expect(check({ ...crashFixture("freeze"), bucket: "2h" })).toMatchObject({ rule: "bad_enum" });
  });

  it("accepts a site from the list and <dependency>, nothing else", () => {
    expect(check({ ...crashFixture("panic"), site: "crates/ironteams/src/main.rs" })).toMatchObject({ ok: true });
    expect(check({ ...crashFixture("panic"), site: "<dependency>" })).toMatchObject({ ok: true });
    for (const site of ["../etc/passwd", "/home/me/main.rs", "crates/ironteams/src/other.rs", "<Dependency>"]) {
      expect(check({ ...crashFixture("panic"), site })).toMatchObject({ rule: "bad_site" });
    }
  });

  it("accepts a file of a listed crate or of the standard library, in a plain shape", () => {
    for (const site of ["dep:euclid-0.22.14/src/point.rs", "dep:euclid-0.22.14/lib.rs", "std:library/core/src/option.rs"]) {
      expect(check({ ...crashFixture("panic"), site })).toMatchObject({ ok: true });
    }
    for (const site of [
      "dep:euclid-0.22.15/src/point.rs",
      "dep:euclid-0.22.14",
      "dep:euclid-0.22.14/",
      "dep:euclid-0.22.14/../x.rs",
      "dep:euclid-0.22.14/src/a b.rs",
      "dep:euclid-0.22.14/src/point.rs\n@someone",
      `dep:euclid-0.22.14/${"a".repeat(130)}.rs`,
      "std:library/proc_macro/src/lib.rs",
      "std:library/core/src/../x.rs",
    ]) {
      expect(check({ ...crashFixture("panic"), site })).toMatchObject({ rule: "bad_site" });
    }
  });

  it("takes a line from 1 to 999999, an integer", () => {
    for (const line of [1, 999_999]) expect(check({ ...crashFixture("panic"), line })).toMatchObject({ ok: true });
    for (const line of [0, -3, 1_000_000, 1.5]) {
      expect(check({ ...crashFixture("panic"), line })).toMatchObject({ rule: "bad_line" });
    }
  });

  it("takes a trail of at most 20 listed names, repeats allowed", () => {
    expect(check({ ...crashFixture("panic"), trail: Array(20).fill("Send") })).toMatchObject({ ok: true });
    expect(check({ ...crashFixture("panic"), trail: Array(21).fill("Send") })).toMatchObject({ rule: "bad_trail" });
    expect(check({ ...crashFixture("panic"), trail: [3] })).toMatchObject({ rule: "bad_trail" });
    expect(check({ ...crashFixture("panic"), trail: [] })).toMatchObject({ ok: true });
  });

  it("takes the install id and version formats of the drift route", () => {
    expect(check({ ...crashFixture("panic"), app_version: "0.3.0-beta.1" })).toMatchObject({ ok: true });
    expect(check({ ...crashFixture("panic"), install: "x".repeat(32) })).toMatchObject({ rule: "bad_install" });
    expect(check({ ...crashFixture("panic"), app_version: "v0.3.0" })).toMatchObject({ rule: "bad_version" });
  });
});

describe("kill switch", () => {
  it("refuses everything unless ACCEPT_CRASHES is true", () => {
    expect(check(crashFixture("panic"), { ...CRASH_SETTINGS, ACCEPT_CRASHES: "false" })).toEqual({
      ok: false,
      status: 403,
      reason: "not_accepting",
    });
    expect(check(crashFixture("panic"), { ...CRASH_SETTINGS, ACCEPT_CRASHES: "" })).toMatchObject({ status: 403 });
  });

  it("refuses a version below MIN_CRASH_VERSION", () => {
    const settings = { ...CRASH_SETTINGS, MIN_CRASH_VERSION: "0.3.0" };
    expect(check({ ...crashFixture("panic"), app_version: "0.2.9" }, settings)).toMatchObject({
      status: 403,
      reason: "old_version",
    });
    expect(check({ ...crashFixture("panic"), app_version: "0.3.0" }, settings)).toMatchObject({ ok: true });
  });

  it("checks the report before the switch, so an invalid one is still 400", () => {
    expect(check(crashFixture("bad_enum"), { ...CRASH_SETTINGS, ACCEPT_CRASHES: "false" })).toMatchObject({
      status: 400,
    });
  });
});
