// The checks of POST /v1/crash (docs/designs/crash-reports.md, "Wire contract"), as a pure
// function: size, content type and parse; the exact field set; the exact values and the closed
// lists (commands, sites); the kill switch. Rate limits need the bindings and live in index.ts.
// There is no PII pattern check: no field is free text (the file of a `dep:` or `std:` site is
// the one value outside a closed list, limited to lowercase path characters).
import codes from "../../../api/crash/codes.json";
import { INSTALL_RE, MAX_BODY_BYTES, VERSION_RE, compareSemver } from "../validate";

interface Common {
  v: 1;
  install: string;
  app_version: string;
  os: "linux" | "windows" | "macos";
  arch: "x86_64" | "aarch64";
  account_kind: "work" | "personal" | "guest";
  /** Names of the last commands, from api/crash/codes.json. */
  trail: string[];
}

export interface PanicReport extends Common {
  kind: "panic";
  /** A path from the repository root, `dep:…`, `std:…` or `<dependency>`. */
  site: string;
  line: number;
  fatal: boolean;
}

export interface FreezeReport extends Common {
  kind: "freeze";
  side: "ui" | "runtime";
  bucket: "20-60s" | "1-5m" | "over-5m" | "killed" | "unknown";
}

export type CrashReport = PanicReport | FreezeReport;

/** Why a report was refused. The names of invalid reports match api/crash/fixtures/invalid/. */
export type CrashRule =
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
  | "field_of_other_kind"
  | "bad_site"
  | "bad_line"
  | "bad_trail";

export type CrashVerdict =
  | { ok: true; report: CrashReport }
  | { ok: false; status: 400; rule: CrashRule }
  | { ok: false; status: 403; reason: "not_accepting" | "old_version" };

export interface CrashSettings {
  ACCEPT_CRASHES: string;
  MIN_CRASH_VERSION: string;
}

export const DEPENDENCY = "<dependency>";
export const MAX_TRAIL = 20;
export const MAX_LINE = 999_999;

/** A short relative `.rs` path of lowercase names (`plain_file` in the app's report.rs). */
const PLAIN_FILE = /^(?=.{1,120}$)(?:[a-z0-9_]+\/)*[a-z0-9_]+\.rs$/;
const STD_SITE = /^std:library\/(?:core|alloc|std)\/src\/(.*)$/;

/**
 * A workspace file or `dep:<crate>-<version>` from the list; for a `dep:` site the list names the
 * crate and the file inside it has to be plain.
 */
function knownSite(site: string, sites: ReadonlySet<string>): boolean {
  if (site === DEPENDENCY) return true;
  const std = STD_SITE.exec(site);
  if (std) return PLAIN_FILE.test(std[1]!);
  if (!site.startsWith("dep:")) return sites.has(site);
  const slash = site.indexOf("/");
  return slash > 0 && sites.has(site.slice(0, slash)) && PLAIN_FILE.test(site.slice(slash + 1));
}

const COMMON = ["v", "install", "app_version", "os", "arch", "account_kind", "kind", "trail"];
const PANIC_ONLY = ["site", "line", "fatal"];
const FREEZE_ONLY = ["side", "bucket"];
const ALLOWED = new Set([...COMMON, ...PANIC_ONLY, ...FREEZE_ONLY]);

export const OS_VALUES: readonly string[] = ["linux", "windows", "macos"];
export const ARCHES: readonly string[] = ["x86_64", "aarch64"];
export const ACCOUNT_KINDS: readonly string[] = ["work", "personal", "guest"];
export const KINDS: readonly string[] = ["panic", "freeze"];
export const SIDES: readonly string[] = ["ui", "runtime"];
export const BUCKETS: readonly string[] = ["20-60s", "1-5m", "over-5m", "killed", "unknown"];

/** The names a trail may hold. */
export const COMMANDS: ReadonlySet<string> = new Set(codes.commands);

function bad(rule: CrashRule): CrashVerdict {
  return { ok: false, status: 400, rule };
}

/**
 * `sites` is the list `scripts/crash-sites.sh` writes (worker/src/generated/sites.json); the
 * caller passes it in so that tests can use a small list.
 */
export function validateCrash(
  body: ArrayBuffer | Uint8Array,
  contentType: string | null,
  settings: CrashSettings,
  sites: ReadonlySet<string>,
): CrashVerdict {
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

  // 2. The exact field set, for the fields every kind has. A null or an empty string is never a
  // value: null is the wrong type, "" fails the value checks below.
  if (Object.keys(r).some((k) => !ALLOWED.has(k))) return bad("extra_field");
  if (COMMON.some((k) => !(k in r))) return bad("missing_field");
  if (typeof r.v !== "number" || !Array.isArray(r.trail)) return bad("bad_type");
  for (const k of ["install", "app_version", "os", "arch", "account_kind", "kind"]) {
    if (typeof r[k] !== "string") return bad("bad_type");
  }

  // 3. Exact values.
  if (r.v !== 1) return bad("bad_v");
  const s = r as Record<string, string>;
  if (!INSTALL_RE.test(s.install!)) return bad("bad_install");
  if (!VERSION_RE.test(s.app_version!)) return bad("bad_version");
  if (
    !OS_VALUES.includes(s.os!) ||
    !ARCHES.includes(s.arch!) ||
    !ACCOUNT_KINDS.includes(s.account_kind!) ||
    !KINDS.includes(s.kind!)
  ) {
    return bad("bad_enum");
  }

  // 4. The fields of the kind: all of them, and none of the other kind's.
  const own = s.kind === "panic" ? PANIC_ONLY : FREEZE_ONLY;
  const other = s.kind === "panic" ? FREEZE_ONLY : PANIC_ONLY;
  if (other.some((k) => k in r)) return bad("field_of_other_kind");
  if (own.some((k) => !(k in r))) return bad("missing_field");
  if (s.kind === "panic") {
    if (typeof r.site !== "string" || typeof r.line !== "number" || typeof r.fatal !== "boolean") {
      return bad("bad_type");
    }
    if (!knownSite(r.site, sites)) return bad("bad_site");
    if (!Number.isInteger(r.line) || r.line < 1 || r.line > MAX_LINE) return bad("bad_line");
  } else {
    if (typeof r.side !== "string" || typeof r.bucket !== "string") return bad("bad_type");
    if (!SIDES.includes(r.side) || !BUCKETS.includes(r.bucket)) return bad("bad_enum");
  }
  const trail = r.trail as unknown[];
  if (trail.length > MAX_TRAIL || trail.some((n) => typeof n !== "string" || !COMMANDS.has(n))) {
    return bad("bad_trail");
  }

  // 5. Kill switch.
  if (settings.ACCEPT_CRASHES !== "true") return { ok: false, status: 403, reason: "not_accepting" };
  if (compareSemver(s.app_version!, settings.MIN_CRASH_VERSION) < 0) {
    return { ok: false, status: 403, reason: "old_version" };
  }

  return { ok: true, report: r as unknown as CrashReport };
}
