import { runInDurableObject } from "cloudflare:test";
import { env } from "cloudflare:workers";
import { describe, expect, it } from "vitest";
import { body, installsLabel, keyOf, marker, parseKey, title } from "../src/body";
import type { IssueApi, IssueRef, IssueState } from "../src/github";
import { EDIT_EVERY_MS, utcDay, type Issues } from "../src/issues";
import { REGISTRY } from "../src/registry";
import type { Report } from "../src/validate";
import { fixture } from "./helpers";

class FakeGitHub implements IssueApi {
  issues = new Map<number, { title: string; body: string; state: "open" | "closed" }>();
  creates = 0;
  edits = 0;
  delayMs = 0;
  loseNextCreate = false;
  private next = 1;

  async createIssue(t: string, b: string): Promise<number> {
    this.creates++;
    if (this.delayMs) await new Promise((r) => setTimeout(r, this.delayMs));
    const n = this.next++;
    this.issues.set(n, { title: t, body: b, state: "open" });
    if (this.loseNextCreate) {
      this.loseNextCreate = false;
      throw new Error("answer lost");
    }
    return n;
  }

  async updateIssue(n: number, b: string): Promise<IssueState> {
    this.edits++;
    const issue = this.issues.get(n)!;
    issue.body = b;
    return { state: issue.state, state_reason: null, labels: [] };
  }

  async listRecentIssues(): Promise<IssueRef[]> {
    return [...this.issues].reverse().map(([number, i]) => ({ number, body: i.body, state: i.state }));
  }
}

const T0 = Date.parse("2026-12-04T10:00:00Z");

function report(install = 1, patch: Partial<Report> = {}): Report {
  return { ...(fixture("missing") as unknown as Report), install: install.toString(16).padStart(32, "0"), ...patch };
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

describe("Issues object", () => {
  it("gives one issue for two concurrent first reports", async () => {
    await withObject(async (o, gh) => {
      gh.delayMs = 30;
      const [a, b] = await Promise.all([o.report(report(1)), o.report(report(2))]);
      expect(gh.creates).toBe(1);
      expect(a).toEqual({ issue: 1, held: false });
      expect(b).toEqual({ issue: 1, held: false });
      const row = o.row(keyOf(report()))!;
      expect(row.installs).toBe(2);
      const issue = gh.issues.get(1)!;
      expect(issue.title).toBe("api-drift: conversation_list missing conversations[].id");
      expect(issue.body).toContain(marker(keyOf(report()), 1));
    });
  });

  it("recovers a lost create answer through the marker", async () => {
    await withObject(async (o, gh) => {
      gh.loseNextCreate = true;
      await expect(o.report(report(1))).rejects.toThrow();
      expect(o.row(keyOf(report()))!.pending).not.toBeNull();
      expect(o.budgetUsed(utcDay(T0))).toBe(1);

      const out = await o.report(report(1));
      expect(out).toEqual({ issue: 1, held: false });
      expect(gh.creates).toBe(1);
      expect(o.row(keyOf(report()))!.pending).toBeNull();
      // The retry used the slot it already had.
      expect(o.budgetUsed(utcDay(T0))).toBe(1);
    });
  });

  it("retries the create when the marker is not found", async () => {
    await withObject(async (o, gh) => {
      const failing = gh.createIssue.bind(gh);
      let fail = true;
      gh.createIssue = async (t, b) => {
        if (fail) {
          fail = false;
          gh.creates++;
          throw new Error("502");
        }
        return failing(t, b);
      };
      await expect(o.report(report(1))).rejects.toThrow();
      expect(await o.report(report(1))).toEqual({ issue: 1, held: false });
      expect(gh.issues.size).toBe(1);
      expect(o.budgetUsed(utcDay(T0))).toBe(1);
    });
  });

  it("holds new issues past the daily budget and opens them the next day", async () => {
    await withObject(async (o, gh, clock) => {
      const ep = REGISTRY.get("conversation_list")!;
      const paths = [...ep.reads];
      const msg = REGISTRY.get("message_list")!;
      const keys = [
        ...paths.map((path) => ({ endpoint: "conversation_list", path })),
        ...[...msg.reads].map((path) => ({ endpoint: "message_list", path })),
      ].slice(0, 11);
      expect(keys.length).toBe(11);
      const outs = [];
      for (const k of keys) outs.push(await o.report(report(1, k)));
      expect(gh.creates).toBe(10);
      expect(outs[10]).toEqual({ issue: null, held: true });
      // The held key still counts.
      expect(o.row(keyOf({ ...keys[10]!, change: "missing" }))!.installs).toBe(1);
      expect(await o.report(report(2, keys[10]))).toEqual({ issue: null, held: true });

      clock.t += 24 * 3600 * 1000;
      const next = await o.report(report(3, keys[10]));
      expect(next.held).toBe(false);
      expect(gh.creates).toBe(11);
      expect(o.budgetUsed(utcDay(clock.t))).toBe(1);
      expect(gh.issues.get(next.issue!)!.body).toContain("| Installs | 3 |");
    });
  });

  it("edits the body only when it changed and at most every 10 minutes", async () => {
    await withObject(async (o, gh, clock) => {
      await o.report(report(1));
      clock.t += 60_000;
      await o.report(report(2));
      expect(gh.edits).toBe(0);

      clock.t = T0 + EDIT_EVERY_MS;
      await o.report(report(2));
      expect(gh.edits).toBe(1);
      expect(gh.issues.get(1)!.body).toContain("| Installs | 2 |");

      clock.t += EDIT_EVERY_MS * 3;
      await o.report(report(1));
      await o.report(report(2));
      expect(gh.edits).toBe(1);
    });
  });

  it("opens one regression issue when the issue was closed", async () => {
    await withObject(async (o, gh, clock) => {
      await o.report(report(1));
      gh.issues.get(1)!.state = "closed";
      clock.t += EDIT_EVERY_MS;
      const out = await o.report(report(2));
      expect(out).toEqual({ issue: 2, held: false });
      expect(gh.creates).toBe(2);
      const key = keyOf(report());
      const regression = gh.issues.get(2)!;
      expect(regression.body).toContain(marker(key, 2));
      expect(regression.body).toContain("#1");
      const row = o.row(key)!;
      expect([row.issue, row.gen, row.state, row.prev]).toEqual([2, 2, "open", 1]);

      clock.t += EDIT_EVERY_MS;
      await o.report(report(3));
      expect(gh.creates).toBe(2);
      expect(o.budgetUsed(utcDay(clock.t))).toBe(2);
    });
  });
});

describe("issue body", () => {
  it("round-trips the key, path colons included", () => {
    const parts = { endpoint: "presence_get", change: "unknown_enum_value", path: "[].presence.availability" };
    expect(parseKey(keyOf(parts))).toEqual(parts);
    expect(parseKey("drift:a:missing:x:y")).toEqual({ endpoint: "a", change: "missing", path: "x:y" });
    expect(title(parts)).toBe("api-drift: presence_get unknown_enum_value [].presence.availability");
  });

  it("shows the method, the baseline schema, the notes link and the parser", () => {
    const key = "drift:conversation_list:kind_changed:conversations[].lastMessage.composetime";
    const text = body({
      ...parseKey(key),
      key,
      gen: 1,
      prev: null,
      accountKinds: ["personal", "work"],
      versions: ["0.2.6", "0.2.7"],
      installs: 600,
      firstSeen: "2026-12-04",
      lastSeen: "2026-12-05",
    });
    expect(text.startsWith(marker(key, 1))).toBe(true);
    expect(text).toContain("`GET /v1/users/ME/conversations`");
    expect(text).toContain('"type": "string"');
    expect(text).toContain("docs/protocol.md#chat-service");
    expect(text).toContain("`crates/teams-proto/src/model.rs`");
    expect(text).toContain("| Installs | 500+ |");
    expect(text).toContain("| App versions | 0.2.6, 0.2.7 |");
  });

  it("counts installs up to 500", () => {
    expect(installsLabel(500)).toBe("500");
    expect(installsLabel(501)).toBe("500+");
  });
});
