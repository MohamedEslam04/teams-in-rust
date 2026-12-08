// Checks 1 to 5 of §3, as a pure function: size, content type and parse; the exact field set;
// the exact values; the PII patterns (patterns.ts); the kill switch. Rate limits (check 6) need
// the bindings and live in index.ts.
import { findPii } from "./patterns";
import { ALL_OPERATIONS, REGISTRY } from "./registry";

export const MAX_BODY_BYTES = 4096;

/** A report that passed every check (G2). */
export interface Report {
  v: 1;
  install: string;
  app_version: string;
  os: "linux" | "windows" | "macos";
  account_kind: "work" | "personal";
  endpoint: string;
  path: string;
  change: "missing" | "kind_changed" | "unknown_enum_value";
  from?: string;
  to?: string;
}

/**
 * Why a report was refused. The rule names of invalid reports match the file names under
 * api/reports/fixtures/invalid/.
 */
export type Rule =
  | "too_large"
  | "content_type"
  | "not_json"
  | "extra_field"
  | "missing_field"
  | "bad_type"
  | "bad_v"
  | "bad_install"
  | "bad_version"
  | "bad_enum"
  | "bad_kind"
  | "from_without_kind_changed"
  | "unknown_endpoint"
  | "unobserved_endpoint"
  | "path_not_in_reads"
  | "pii";

export type Verdict =
  | { ok: true; report: Report }
  | { ok: false; status: 400; rule: Rule }
  | { ok: false; status: 403; reason: "not_accepting" | "old_version" };

export interface Settings {
  ACCEPT_REPORTS: string;
  MIN_APP_VERSION: string;
}

const REQUIRED = ["v", "install", "app_version", "os", "account_kind", "endpoint", "path", "change"];
const OPTIONAL = ["from", "to"];
const ALLOWED = new Set([...REQUIRED, ...OPTIONAL]);

export const OS_VALUES: readonly string[] = ["linux", "windows", "macos"];
export const ACCOUNT_KINDS: readonly string[] = ["work", "personal"];
export const CHANGES: readonly string[] = ["missing", "kind_changed", "unknown_enum_value"];
/** `teams_proto::drift::ValueKind`, in the order a kind set is written. */
export const KIND_NAMES: readonly string[] = ["null", "bool", "number", "string", "array", "object"];

export const INSTALL_RE = /^[0-9a-f]{32}$/;
export const VERSION_RE = /^\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?$/;

/** A kind set as `Kinds`' Display writes it: names in order, joined with `|`, or `none`. */
export function isKindSet(value: string): boolean {
  if (value === "none") return true;
  let last = -1;
  for (const name of value.split("|")) {
    const i = KIND_NAMES.indexOf(name);
    if (i <= last) return false;
    last = i;
  }
  return true;
}

function bad(rule: Rule): Verdict {
  return { ok: false, status: 400, rule };
}

export function validate(
  body: ArrayBuffer | Uint8Array,
  contentType: string | null,
  settings: Settings,
): Verdict {
  // 1. Size, content type, JSON.
  if (body.byteLength > MAX_BODY_BYTES) return bad("too_large");
  const mime = (contentType ?? "").split(";")[0]!.trim().toLowerCase();
  if (mime !== "application/json") return bad("content_type");
  let parsed: unknown;
  try {
    parsed = JSON.parse(new TextDecoder("utf-8", { fatal: true, ignoreBOM: false }).decode(body));
  } catch {
    return bad("not_json");
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return bad("not_json");
  const r = parsed as Record<string, unknown>;

  // 2. The exact field set.
  const keys = Object.keys(r);
  if (keys.some((k) => !ALLOWED.has(k))) return bad("extra_field");
  if (REQUIRED.some((k) => !(k in r))) return bad("missing_field");
  for (const k of keys) {
    if (k === "v" ? typeof r[k] !== "number" : typeof r[k] !== "string") return bad("bad_type");
  }
  const s = r as Record<string, string>;

  // 3. Exact values.
  if (r.v !== 1) return bad("bad_v");
  if (!INSTALL_RE.test(s.install!)) return bad("bad_install");
  if (!VERSION_RE.test(s.app_version!)) return bad("bad_version");
  if (!OS_VALUES.includes(s.os!) || !ACCOUNT_KINDS.includes(s.account_kind!) || !CHANGES.includes(s.change!)) {
    return bad("bad_enum");
  }
  const hasFrom = "from" in r;
  const hasTo = "to" in r;
  if (s.change === "kind_changed") {
    if (!hasFrom || !hasTo) return bad("missing_field");
    if (!isKindSet(s.from!) || !isKindSet(s.to!)) return bad("bad_kind");
  } else if (hasFrom || hasTo) {
    return bad("from_without_kind_changed");
  }
  const endpoint = REGISTRY.get(s.endpoint!);
  if (!endpoint) return bad(ALL_OPERATIONS.has(s.endpoint!) ? "unobserved_endpoint" : "unknown_endpoint");
  if (!endpoint.reads.has(s.path!) && !endpoint.enums.has(s.path!)) return bad("path_not_in_reads");

  // 4. PII patterns, inside every string except `install` and `app_version`.
  for (const k of keys) {
    if (k === "v" || k === "install" || k === "app_version") continue;
    if (findPii(s[k]!)) return bad("pii");
  }

  // 5. Kill switch.
  if (settings.ACCEPT_REPORTS !== "true") return { ok: false, status: 403, reason: "not_accepting" };
  if (compareSemver(s.app_version!, settings.MIN_APP_VERSION) < 0) {
    return { ok: false, status: 403, reason: "old_version" };
  }

  return { ok: true, report: r as unknown as Report };
}

/** Semver order: numeric core, then a pre-release sorts below its release (semver.org §11). */
export function compareSemver(a: string, b: string): number {
  const split = (v: string) => {
    const dash = v.indexOf("-");
    const core = (dash < 0 ? v : v.slice(0, dash)).split(".").map(Number);
    const pre = dash < 0 ? [] : v.slice(dash + 1).split(".");
    return { core, pre };
  };
  const x = split(a);
  const y = split(b);
  for (let i = 0; i < 3; i++) {
    const d = (x.core[i] ?? 0) - (y.core[i] ?? 0);
    if (d !== 0) return Math.sign(d);
  }
  if (x.pre.length === 0 && y.pre.length === 0) return 0;
  if (x.pre.length === 0) return 1;
  if (y.pre.length === 0) return -1;
  for (let i = 0; i < Math.max(x.pre.length, y.pre.length); i++) {
    const p = x.pre[i];
    const q = y.pre[i];
    if (p === undefined) return -1;
    if (q === undefined) return 1;
    const pn = /^\d+$/.test(p);
    const qn = /^\d+$/.test(q);
    if (pn && qn) {
      const d = Number(p) - Number(q);
      if (d !== 0) return Math.sign(d);
    } else if (pn !== qn) {
      return pn ? -1 : 1;
    } else if (p !== q) {
      return p < q ? -1 : 1;
    }
  }
  return 0;
}
