// The crash issue: key, title, labels, marker and body (docs/designs/crash-reports.md, "Issue
// text"), plus the `facets` the Durable Object keeps for a key beyond the shared counts. No text
// from any install ever goes into an issue: every value here comes from a closed list, except the file inside a `dep:` crate or `std:` site, which
// validate.ts limits to lowercase path characters.
import type { IssueState, LabelSpec } from "../github";
import { VERSION_RE, compareSemver } from "../validate";
import { installsLabel } from "../body";
import { DEPENDENCY, type CrashReport } from "./validate";

export function crashKey(r: CrashReport): string {
  return r.kind === "panic" ? `crash:panic:${r.site}` : `crash:freeze:${r.side}`;
}

/** The kind and the rest of a key (the site, or the side). */
export function parseCrashKey(key: string): { kind: string; target: string } {
  const [, kind = "", ...target] = key.split(":");
  return { kind, target: target.join(":") };
}

export function crashMarker(key: string, gen: number): string {
  return `<!-- crash-key: ${key} gen: ${gen} -->`;
}

export function crashTitle(key: string): string {
  const { kind, target } = parseCrashKey(key);
  if (kind === "panic") return `crash: panic in ${target}`;
  return `crash: freeze of the ${target === "ui" ? "UI thread" : "async runtime"}`;
}

const CRASH: LabelSpec = {
  name: "crash",
  color: "b60205",
  description: "A crash or freeze reported by an installed app",
};
const PANIC: LabelSpec = { name: "crash:panic", color: "d93f0b", description: "A Rust panic" };
const FREEZE: LabelSpec = {
  name: "crash:freeze",
  color: "fbca04",
  description: "The UI thread or the async runtime did not run for 20 seconds or more",
};

/** The labels of a crash issue; the first one is the one the marker recovery lists by. */
export function crashLabels(key: string): LabelSpec[] {
  return [CRASH, parseCrashKey(key).kind === "panic" ? PANIC : FREEZE];
}

/** What a key keeps beyond installs, versions and account kinds. */
export interface Facets {
  os: string[];
  arch: string[];
  /** The lines seen (panics), up to LINES_CAP. */
  lines: number[];
  fatal: number;
  nonfatal: number;
  /** Reports per freeze bucket. */
  buckets: Record<string, number>;
  /** Reports per trail (names joined with `,`), not per install; empty trails are not kept. */
  trails: Record<string, number>;
  /** From the highest `fixed-in-<semver>` label, read from the last edit's answer. */
  fixed_in: string | null;
  /** Why the issue is closed, read from the last edit's answer. */
  state_reason: string | null;
}

export function emptyFacets(): Facets {
  return {
    os: [],
    arch: [],
    lines: [],
    fatal: 0,
    nonfatal: 0,
    buckets: {},
    trails: {},
    fixed_in: null,
    state_reason: null,
  };
}

const LINES_CAP = 20;
/** Distinct trails kept per key; a new one is not kept past this. */
const TRAILS_CAP = 100;
/** The trails shown in the body, and the installs a key needs before any is shown. */
const TRAILS_SHOWN = 3;
const TRAILS_MIN_INSTALLS = 3;

const sortedAdd = (list: string[], v: string) => (list.includes(v) ? list : [...list, v].sort());

/** Counts one report into the facets of its key. */
export function tally(f: Facets, r: CrashReport): Facets {
  const next: Facets = {
    ...f,
    os: sortedAdd(f.os, r.os),
    arch: sortedAdd(f.arch, r.arch),
    buckets: { ...f.buckets },
    trails: { ...f.trails },
  };
  if (r.kind === "panic") {
    if (!next.lines.includes(r.line) && next.lines.length < LINES_CAP) {
      next.lines = [...next.lines, r.line].sort((a, b) => a - b);
    }
    if (r.fatal) next.fatal++;
    else next.nonfatal++;
  } else {
    next.buckets[r.bucket] = (next.buckets[r.bucket] ?? 0) + 1;
  }
  const trail = r.trail.join(",");
  if (trail !== "" && (trail in next.trails || Object.keys(next.trails).length < TRAILS_CAP)) {
    next.trails[trail] = (next.trails[trail] ?? 0) + 1;
  }
  return next;
}

/** The highest version named by a `fixed-in-<semver>` label, or null. */
export function fixedIn(labels: readonly string[]): string | null {
  let best: string | null = null;
  for (const l of labels) {
    if (!l.startsWith("fixed-in-")) continue;
    const v = l.slice("fixed-in-".length);
    if (VERSION_RE.test(v) && (best === null || compareSemver(v, best) > 0)) best = v;
  }
  return best;
}

/** What the facets learn from the answer of an edit. */
export function learn(f: Facets, s: IssueState): Facets {
  return { ...f, fixed_in: fixedIn(s.labels), state_reason: s.state_reason };
}

/** A report that does not open an issue by itself: a panic of a run that ended cleanly. */
export function countOnly(r: CrashReport): boolean {
  return r.kind === "panic" && !r.fatal;
}

/**
 * Whether a closed issue only counts this report (it opens no regression issue): it was closed
 * as not planned or a duplicate, or it names a fix and the report is from an older version.
 */
export function closedRule(f: Facets, r: CrashReport): boolean {
  if (f.state_reason === "not_planned" || f.state_reason === "duplicate") return true;
  return f.fixed_in !== null && compareSemver(r.app_version, f.fixed_in) < 0;
}

export interface CrashBodyInput {
  key: string;
  gen: number;
  /** The closed issue this one is a regression of. */
  prev: number | null;
  accountKinds: string[];
  versions: string[];
  installs: number;
  firstSeen: string;
  lastSeen: string;
  facets: Facets;
}

const cell = (s: string) => s.replace(/\|/g, "\\|");
const code = (s: string) => `\`${cell(s)}\``;

export function crashBody(b: CrashBodyInput): string {
  const { kind, target } = parseCrashKey(b.key);
  const f = b.facets;
  const rows: Array<[string, string]> = [
    kind === "panic" ? ["Site", code(target)] : ["Side", target === "ui" ? "UI thread" : "Async runtime"],
    ["Installs", installsLabel(b.installs)],
    ["App versions", b.versions.map(cell).join(", ")],
    ["Systems", f.os.map(cell).join(", ")],
    ["Architectures", f.arch.map(cell).join(", ")],
    ["Account kinds", b.accountKinds.map(cell).join(", ")],
  ];
  if (kind === "panic") {
    rows.push(
      ["Lines seen", f.lines.map(String).join(", ")],
      ["Reports where the app closed", String(f.fatal)],
      ["Reports where the app kept running", String(f.nonfatal)],
    );
  } else {
    for (const [bucket, n] of Object.entries(f.buckets).sort(([a], [z]) => a.localeCompare(z))) {
      rows.push([`Freezes, ${bucket}`, String(n)]);
    }
  }
  rows.push(["First seen", b.firstSeen], ["Last seen", b.lastSeen]);

  const lines: string[] = [crashMarker(b.key, b.gen), ""];
  lines.push(
    b.prev === null
      ? kind === "panic"
        ? "An installed IronTeams app panicked in this file."
        : "An installed IronTeams app did not run this side for 20 seconds or more."
      : `The same problem came back after #${b.prev} was closed.`,
    "",
    "| | |",
    "| --- | --- |",
    ...rows.map(([k, v]) => `| ${k} | ${v} |`),
    "",
  );
  if (kind === "panic" && target === DEPENDENCY) {
    lines.push("`<dependency>` stands for code that is neither IronTeams, a crates.io crate nor the standard library.", "");
  }

  const trails = Object.entries(f.trails)
    .sort(([a, x], [z, y]) => y - x || a.localeCompare(z))
    .slice(0, TRAILS_SHOWN);
  if (b.installs >= TRAILS_MIN_INSTALLS && trails.length > 0) {
    lines.push("Most common last commands (names only, oldest first):", "");
    for (const [t, n] of trails) lines.push(`- ${t.split(",").map(code).join(" > ")} (${n} reports)`);
    lines.push("");
  }

  lines.push(
    "To mark a fix, add the label `fixed-in-<version>` (for example `fixed-in-0.3.2`) and close the issue. " +
      "Reports from older versions then only update these counts, and a report from that version or later " +
      "opens a new issue linked to this one. Close it as not planned to make every later report only count.",
    "",
    "If you have this problem, use Settings > About > Report a problem in IronTeams and link the new issue here.",
  );
  return lines.join("\n");
}
