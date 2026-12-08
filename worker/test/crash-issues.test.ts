import { runInDurableObject } from "cloudflare:test";
import { env } from "cloudflare:workers";
import { describe, expect, it } from "vitest";
import { crashBody, crashKey, crashLabels, crashMarker, crashTitle, emptyFacets, fixedIn, parseCrashKey } from "../src/crash/body";
import type { FreezeReport, PanicReport } from "../src/crash/validate";
import type { IssueApi, IssueRef, IssueState, LabelSpec } from "../src/github";
import { EDIT_EVERY_MS, utcDay, type Issues } from "../src/issues";
import { crashFixture } from "./helpers";

interface Fake {
  title: string;
  body: string;
  labels: string[];
  state: "open" | "closed";
  state_reason: string | null;
}

/** The maintainer's side is `issues`: close one, label one. The answer of an edit shows it. */
class FakeGitHub implements IssueApi {
  issues = new Map<number, Fake>();
  creates = 0;
  edits = 0;
  loseNextCreate = false;
  private next = 1;

  async createIssue(title: string, body: string, labels: LabelSpec[]): Promise<number> {
    this.creates++;
    const n = this.next++;
    this.issues.set(n, { title, body, labels: labels.map((l) => l.name), state: "open", state_reason: null });
    if (this.loseNextCreate) {
      this.loseNextCreate = false;
      throw new Error("answer lost");
    }
    return n;
  }

  async updateIssue(n: number, body: string): Promise<IssueState> {
    this.edits++;
    const issue = this.issues.get(n)!;
    issue.body = body;
    return { state: issue.state, state_reason: issue.state_reason, labels: issue.labels };
  }

  async listRecentIssues(label: string): Promise<IssueRef[]> {
    return [...this.issues]
      .reverse()
      .filter(([, i]) => i.labels.includes(label))
      .map(([number, i]) => ({ number, body: i.body, state: i.state }));
  }

  close(n: number, reason: string, ...labels: string[]): void {
    const issue = this.issues.get(n)!;
    issue.state = "closed";
    issue.state_reason = reason;
    issue.labels.push(...labels);
  }
}

const T0 = Date.parse("2026-12-08T10:00:00Z");
const SITE = "crates/ironteams/src/backend/outbox.rs";

function panic(install = 1, patch: Partial<PanicReport> = {}): PanicReport {
  return {
    ...(crashFixture("panic") as unknown as PanicReport),
    install: install.toString(16).padStart(32, "0"),
    app_version: "0.3.1",
    ...patch,
  };
}

function freeze(install = 1, patch: Partial<FreezeReport> = {}): FreezeReport {
  return {
    ...(crashFixture("freeze") as unknown as FreezeReport),
    install: install.toString(16).padStart(32, "0"),
    ...patch,
  };
}

async function withObject(fn: (o: Issues, gh: FakeGitHub, clock: { t: number }) => Promise<void>) {
  const stub = env.ISSUES.get(env.ISSUES.idFromName(crypto.randomUUID()));
  await runInDurableObject(stub, async (o: Issues) => {
    const gh = new FakeGitHub();
    const clock = { t: T0 };
    o.github = gh;
    o.now = () => clock.t;
    await fn(o, gh, clock);
  });
}

describe("crash reports in the Issues object", () => {
  it("makes one issue for many reports of one file, with its title, labels and marker", async () => {
    await withObject(async (o, gh) => {
      const outs = await Promise.all([1, 2, 3].map((i) => o.reportCrash(panic(i, { line: 200 + i }))));
      expect(outs.every((x) => x.issue === 1 && !x.held)).toBe(true);
      expect(gh.creates).toBe(1);
      const issue = gh.issues.get(1)!;
      expect(issue.title).toBe(`crash: panic in ${SITE}`);
      expect(issue.labels).toEqual(["crash", "crash:panic"]);
      expect(issue.body.startsWith(crashMarker(`crash:panic:${SITE}`, 1))).toBe(true);
      expect(o.row(`crash:panic:${SITE}`)!.installs).toBe(3);
    });
  });

  it("keys a panic by file and a freeze by side, with no line or version", () => {
    expect(crashKey(panic(1, { line: 5, app_version: "9.9.9" }))).toBe(`crash:panic:${SITE}`);
    expect(crashKey(freeze(1, { side: "runtime", bucket: "killed" }))).toBe("crash:freeze:runtime");
    expect(parseCrashKey("crash:panic:a:b.rs")).toEqual({ kind: "panic", target: "a:b.rs" });
    expect(crashTitle("crash:freeze:ui")).toBe("crash: freeze of the UI thread");
    expect(crashTitle("crash:freeze:runtime")).toBe("crash: freeze of the async runtime");
    expect(crashLabels("crash:freeze:ui").map((l) => l.name)).toEqual(["crash", "crash:freeze"]);
  });

  it("opens a freeze issue and counts its buckets", async () => {
    await withObject(async (o, gh) => {
      await o.reportCrash(freeze(1, { bucket: "20-60s" }));
      await o.reportCrash(freeze(2, { bucket: "killed" }));
      const f = o.facets("crash:freeze:ui");
      expect(f.buckets).toEqual({ "20-60s": 1, killed: 1 });
      expect(gh.issues.get(1)!.title).toBe("crash: freeze of the UI thread");
      expect(gh.issues.get(1)!.labels).toEqual(["crash", "crash:freeze"]);
    });
  });

  it("lets a non-fatal panic only count, until a fatal one opens the issue", async () => {
    await withObject(async (o, gh) => {
      const out = await o.reportCrash(panic(1, { fatal: false }));
      expect(out).toEqual({ issue: null, held: false });
      expect(gh.creates).toBe(0);
      expect(o.budgetUsed(utcDay(T0))).toBe(0);
      const key = `crash:panic:${SITE}`;
      expect(o.row(key)!.installs).toBe(1);

      expect(await o.reportCrash(panic(2, { fatal: true }))).toEqual({ issue: 1, held: false });
      const f = o.facets(key);
      expect([f.fatal, f.nonfatal]).toEqual([1, 1]);
      expect(gh.issues.get(1)!.body).toContain("| Installs | 2 |");
    });
  });

  it("keeps the lines, systems, architectures and account kinds seen", async () => {
    await withObject(async (o, gh, clock) => {
      await o.reportCrash(panic(1, { line: 30, os: "linux", arch: "x86_64", account_kind: "work" }));
      await o.reportCrash(panic(2, { line: 10, os: "windows", arch: "aarch64", account_kind: "guest" }));
      await o.reportCrash(panic(3, { line: 10, app_version: "0.3.0" }));
      clock.t += EDIT_EVERY_MS;
      await o.reportCrash(panic(4, { line: 11 }));
      const body = gh.issues.get(1)!.body;
      expect(body).toContain("| Lines seen | 10, 11, 30 |");
      expect(body).toContain("| Systems | linux, windows |");
      expect(body).toContain("| Architectures | aarch64, x86_64 |");
      expect(body).toContain("| Account kinds | guest, work |");
      expect(body).toContain("| App versions | 0.3.0, 0.3.1 |");
    });
  });

  it("holds new issues past NEW_CRASH_ISSUES_PER_DAY and opens them the next day", async () => {
    await withObject(async (o, gh, clock) => {
      const at = (n: number) => panic(1, { site: `crates/ironteams/src/f${n}.rs` });
      const outs = [];
      for (let n = 0; n < 11; n++) outs.push(await o.reportCrash(at(n)));
      expect(gh.creates).toBe(10);
      expect(outs[10]).toEqual({ issue: null, held: true });
      expect(o.row("crash:panic:crates/ironteams/src/f10.rs")!.installs).toBe(1);

      clock.t += 24 * 3600 * 1000;
      const next = await o.reportCrash(panic(2, { site: "crates/ironteams/src/f10.rs" }));
      expect(next.held).toBe(false);
      expect(gh.creates).toBe(11);
    });
  });

  it("recovers a lost create answer through the marker, listing by the crash label", async () => {
    await withObject(async (o, gh) => {
      gh.loseNextCreate = true;
      await expect(o.reportCrash(panic(1))).rejects.toThrow();
      expect(o.budgetUsed(utcDay(T0))).toBe(1);
      expect(await o.reportCrash(panic(1))).toEqual({ issue: 1, held: false });
      expect(gh.creates).toBe(1);
      expect(o.budgetUsed(utcDay(T0))).toBe(1);
    });
  });

  it("edits the body only when it changed and at most every 10 minutes", async () => {
    await withObject(async (o, gh, clock) => {
      await o.reportCrash(panic(1));
      clock.t += 60_000;
      await o.reportCrash(panic(2));
      expect(gh.edits).toBe(0);
      clock.t = T0 + EDIT_EVERY_MS;
      await o.reportCrash(panic(2));
      expect(gh.edits).toBe(1);
      expect(gh.issues.get(1)!.body).toContain("| Installs | 2 |");
      // A repeat from a known install still moves the counts, but not within 10 minutes of an edit.
      clock.t += 60_000;
      await o.reportCrash(panic(1));
      expect(gh.edits).toBe(1);
      clock.t += EDIT_EVERY_MS;
      await o.reportCrash(panic(1));
      expect(gh.edits).toBe(2);
      expect(gh.issues.get(1)!.body).toContain("| Reports where the app closed | 5 |");
    });
  });

  describe("a closed issue", () => {
    it("below fixed-in-X only counts; at or above X opens a regression linked to it", async () => {
      await withObject(async (o, gh, clock) => {
        await o.reportCrash(panic(1, { app_version: "0.3.1" }));
        gh.close(1, "completed", "fixed-in-0.3.2", "fixed-in-0.3.10", "fixed-in-banana");

        // The next edit's answer tells the Worker it is closed and what it is labelled.
        clock.t += EDIT_EVERY_MS;
        expect(await o.reportCrash(panic(2, { app_version: "0.3.1" }))).toEqual({ issue: 1, held: false });
        const key = `crash:panic:${SITE}`;
        expect(o.row(key)!.state).toBe("closed");
        expect(o.facets(key).fixed_in).toBe("0.3.10");

        // Older than the highest label (0.3.10): counts only, as does a later report from 0.3.9.
        clock.t += EDIT_EVERY_MS;
        expect(await o.reportCrash(panic(3, { app_version: "0.3.9" }))).toEqual({ issue: 1, held: false });
        expect(gh.creates).toBe(1);
        expect(o.row(key)!.installs).toBe(3);

        const out = await o.reportCrash(panic(4, { app_version: "0.3.10" }));
        expect(out).toEqual({ issue: 2, held: false });
        const regression = gh.issues.get(2)!;
        expect(regression.body).toContain(crashMarker(key, 2));
        expect(regression.body).toContain("#1");
        const row = o.row(key)!;
        expect([row.issue, row.gen, row.state, row.prev]).toEqual([2, 2, "open", 1]);
        // The new issue has no labels yet: the old fixed-in does not apply to it.
        expect(o.facets(key).fixed_in).toBeNull();

        clock.t += EDIT_EVERY_MS;
        await o.reportCrash(panic(5));
        expect(gh.creates).toBe(2);
      });
    });

    it("closed as not planned only counts, whatever the version", async () => {
      await withObject(async (o, gh, clock) => {
        await o.reportCrash(panic(1));
        gh.close(1, "not_planned");
        clock.t += EDIT_EVERY_MS;
        await o.reportCrash(panic(2));
        clock.t += EDIT_EVERY_MS;
        expect(await o.reportCrash(panic(3, { app_version: "9.0.0" }))).toEqual({ issue: 1, held: false });
        expect(gh.creates).toBe(1);
        expect(o.row(`crash:panic:${SITE}`)!.installs).toBe(3);
      });
    });

    it("closed as a duplicate only counts", async () => {
      await withObject(async (o, gh, clock) => {
        await o.reportCrash(panic(1));
        gh.close(1, "duplicate");
        clock.t += EDIT_EVERY_MS;
        await o.reportCrash(panic(2));
        await o.reportCrash(panic(3, { app_version: "9.0.0" }));
        expect(gh.creates).toBe(1);
      });
    });

    it("closed as completed without a fixed-in label opens a regression", async () => {
      await withObject(async (o, gh, clock) => {
        await o.reportCrash(panic(1));
        gh.close(1, "completed");
        clock.t += EDIT_EVERY_MS;
        expect(await o.reportCrash(panic(2))).toEqual({ issue: 2, held: false });
        expect(gh.creates).toBe(2);
      });
    });

    it("a non-fatal panic never opens a regression", async () => {
      await withObject(async (o, gh, clock) => {
        await o.reportCrash(panic(1));
        gh.close(1, "completed", "fixed-in-0.3.2");
        clock.t += EDIT_EVERY_MS;
        await o.reportCrash(panic(2, { app_version: "0.3.1" }));
        expect(await o.reportCrash(panic(3, { app_version: "0.3.3", fatal: false }))).toEqual({ issue: 1, held: false });
        expect(gh.creates).toBe(1);
        expect(await o.reportCrash(panic(4, { app_version: "0.3.3", fatal: true }))).toEqual({ issue: 2, held: false });
      });
    });

    it("a freeze at a fixed version opens a regression too", async () => {
      await withObject(async (o, gh, clock) => {
        await o.reportCrash(freeze(1, { bucket: "20-60s" }));
        gh.close(1, "completed", "fixed-in-0.3.2");
        clock.t += EDIT_EVERY_MS;
        await o.reportCrash(freeze(2, { bucket: "1-5m" }));
        expect(await o.reportCrash(freeze(3, { app_version: "0.3.5" }))).toEqual({ issue: 2, held: false });
      });
    });
  });
});

describe("crash issue text", () => {
  const key = `crash:panic:${SITE}`;
  const input = (over: Partial<Parameters<typeof crashBody>[0]> = {}) => ({
    key,
    gen: 1,
    prev: null,
    accountKinds: ["work"],
    versions: ["0.3.1"],
    installs: 1,
    firstSeen: "2026-12-08",
    lastSeen: "2026-12-08",
    facets: { ...emptyFacets(), os: ["linux"], arch: ["x86_64"], lines: [212], fatal: 1, trails: { "SelectChat,Send": 4, "Calendar": 2 } },
    ...over,
  });

  it("shows the trails only once 3 installs reported, the 3 most common", () => {
    expect(crashBody(input({ installs: 2 }))).not.toContain("SelectChat");
    const text = crashBody(
      input({
        installs: 3,
        facets: { ...input().facets, trails: { A: 1, B: 5, C: 4, D: 3 } },
      }),
    );
    expect(text).toContain("- `B` (5 reports)");
    expect(text).toContain("- `C` (4 reports)");
    expect(text).toContain("- `D` (3 reports)");
    expect(text).not.toContain("- `A`");
    expect(crashBody(input({ installs: 3 }))).toContain("`SelectChat` > `Send` (4 reports)");
  });

  it("explains how to mark a fix and how to give a log, and holds nothing from an install", () => {
    const text = crashBody(input());
    expect(text).toContain("fixed-in-");
    expect(text).toContain("use Settings > About > Report a problem in IronTeams and link the new issue here.");
    expect(text).toContain(`| Site | \`${SITE}\` |`);
    expect(text).toContain("| Reports where the app closed | 1 |");
  });

  it("links the closed issue in a regression", () => {
    expect(crashBody(input({ prev: 7, gen: 2 }))).toContain("after #7 was closed");
  });

  it("reads the highest fixed-in label and ignores the rest", () => {
    expect(fixedIn(["crash", "fixed-in-0.3.2", "fixed-in-0.10.0", "fixed-in-x"])).toBe("0.10.0");
    expect(fixedIn(["crash"])).toBeNull();
  });
});
