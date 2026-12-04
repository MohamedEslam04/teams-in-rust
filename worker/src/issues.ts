// The `Issues` Durable Object: one global, SQLite-backed instance (D4) that maps each
// (endpoint, change, path) key to one GitHub issue, keeps the counts, the daily budget and the
// edit schedule (§3).
import { DurableObject } from "cloudflare:workers";
import { body, keyOf, marker, parseKey, title } from "./body";
import type { Env } from "./env";
import { GitHub, LABEL, type CachedToken, type IssueApi } from "./github";
import { compareSemver, type Report } from "./validate";

export const EDIT_EVERY_MS = 10 * 60 * 1000;
/** Distinct installs are counted up to here; the body shows "500+" past 500. */
const INSTALLS_CAP = 501;
/** The app versions shown in the body: the newest ones. */
const VERSIONS_CAP = 20;

export interface Outcome {
  /** The issue the key points at after this report, if any. */
  issue: number | null;
  /** The report was counted but no issue could be opened today (daily cap). */
  held: boolean;
}

type Row = {
  key: string;
  issue: number | null;
  gen: number;
  state: "none" | "open" | "closed";
  installs: number;
  versions: string;
  kinds: string;
  first_seen: string;
  last_day: string;
  last_edit: number;
  body_hash: string;
  pending: string | null;
  prev: number | null;
};

interface Pending {
  gen: number;
  started_at: number;
}

export function utcDay(ms: number): string {
  return new Date(ms).toISOString().slice(0, 10);
}

async function sha256(text: string): Promise<string> {
  const d = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return [...new Uint8Array(d)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

export class Issues extends DurableObject<Env> {
  private readonly sql: SqlStorage;
  private chain: Promise<unknown> = Promise.resolve();
  /** Replaced in tests. */
  github: IssueApi;
  now: () => number = () => Date.now();

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    this.sql = ctx.storage.sql;
    this.sql.exec(`CREATE TABLE IF NOT EXISTS keys(
      key TEXT PRIMARY KEY, issue INTEGER, gen INTEGER NOT NULL, state TEXT NOT NULL,
      installs INTEGER NOT NULL, versions TEXT NOT NULL, kinds TEXT NOT NULL,
      first_seen TEXT NOT NULL, last_day TEXT NOT NULL, last_edit INTEGER NOT NULL,
      body_hash TEXT NOT NULL, pending TEXT, prev INTEGER)`);
    // Hashed install ids, only to count distinct installs per key (capped).
    this.sql.exec(`CREATE TABLE IF NOT EXISTS seen(key TEXT NOT NULL, install TEXT NOT NULL,
      PRIMARY KEY(key, install))`);
    this.sql.exec(`CREATE TABLE IF NOT EXISTS budget(day TEXT PRIMARY KEY, used INTEGER NOT NULL)`);
    const storage = ctx.storage;
    this.github = new GitHub(env, {
      get: () => storage.get<CachedToken>("github_token"),
      put: (t) => storage.put("github_token", t),
    });
  }

  /** Records one valid report. Requests run one at a time, even across GitHub calls. */
  report(r: Report): Promise<Outcome> {
    const run = this.chain.then(() => this.handle(r));
    this.chain = run.catch(() => undefined);
    return run;
  }

  /** The stored row of a key (tests and debugging). */
  row(key: string): Row | null {
    const rows = this.sql.exec<Row>("SELECT * FROM keys WHERE key = ?", key).toArray();
    return (rows[0] as Row | undefined) ?? null;
  }

  budgetUsed(day: string): number {
    const r = this.sql.exec<{ used: number }>("SELECT used FROM budget WHERE day = ?", day).toArray()[0];
    return r?.used ?? 0;
  }

  private async handle(r: Report): Promise<Outcome> {
    const now = this.now();
    const day = utcDay(now);
    const key = keyOf(r);
    await this.count(key, r, day);
    let row = this.row(key)!;
    if (row.issue === null || row.state === "closed") return this.open(row, now, day);

    const text = await this.render(row, row.gen, row.prev);
    if (text.hash !== row.body_hash && now - row.last_edit >= EDIT_EVERY_MS) {
      let state: "open" | "closed";
      try {
        state = await this.github.updateIssue(row.issue, text.body);
      } catch {
        // The edit is retried with a later report; the counts are kept.
        return { issue: row.issue, held: false };
      }
      this.sql.exec(
        "UPDATE keys SET last_edit = ?, body_hash = ?, state = ? WHERE key = ?",
        now,
        text.hash,
        state,
        key,
      );
      if (state === "closed") {
        row = this.row(key)!;
        return this.open(row, now, day);
      }
    }
    return { issue: row.issue, held: false };
  }

  /** Updates the counts of a key, creating its row on the first report. */
  private async count(key: string, r: Report, day: string): Promise<void> {
    if (!this.row(key)) {
      this.sql.exec(
        `INSERT INTO keys(key, issue, gen, state, installs, versions, kinds, first_seen, last_day,
          last_edit, body_hash, pending, prev) VALUES (?, NULL, 1, 'none', 0, '[]', '[]', ?, ?, 0, '', NULL, NULL)`,
        key,
        day,
        day,
      );
    }
    const row = this.row(key)!;
    if (row.installs < INSTALLS_CAP) {
      this.sql.exec("INSERT OR IGNORE INTO seen(key, install) VALUES (?, ?)", key, await sha256(r.install));
    }
    const installs = this.sql
      .exec<{ n: number }>("SELECT COUNT(*) AS n FROM seen WHERE key = ?", key)
      .one().n;
    const versions = [...new Set([...(JSON.parse(row.versions) as string[]), r.app_version])]
      .sort(compareSemver)
      .slice(-VERSIONS_CAP);
    const kinds = [...new Set([...(JSON.parse(row.kinds) as string[]), r.account_kind])].sort();
    this.sql.exec(
      "UPDATE keys SET installs = ?, versions = ?, kinds = ?, last_day = ? WHERE key = ?",
      installs,
      JSON.stringify(versions),
      JSON.stringify(kinds),
      day,
      key,
    );
  }

  /** Takes one slot of today's budget of new issues. Earlier days are dropped lazily. */
  private takeSlot(day: string): boolean {
    this.sql.exec("DELETE FROM budget WHERE day <> ?", day);
    const limit = Number.parseInt(this.env.NEW_ISSUES_PER_DAY, 10);
    const used = this.budgetUsed(day);
    if (!(used < (Number.isFinite(limit) ? limit : 10))) return false;
    this.sql.exec(
      "INSERT INTO budget(day, used) VALUES (?, 1) ON CONFLICT(day) DO UPDATE SET used = used + 1",
      day,
    );
    return true;
  }

  /**
   * Opens the key's issue: the first one (no issue yet) or a regression issue (the last one is
   * closed), with the marker protocol: slot, pending, create, record; a lost answer is found
   * again through the marker on the next attempt.
   */
  private async open(row: Row, now: number, day: string): Promise<Outcome> {
    const gen = row.issue === null ? row.gen : row.gen + 1;
    const prev = row.issue === null ? row.prev : row.issue;
    const pending = row.pending ? (JSON.parse(row.pending) as Pending) : null;

    if (pending && pending.gen === gen) {
      const tag = marker(row.key, gen);
      const found = (await this.github.listRecentIssues(LABEL)).find((i) => i.body.includes(tag));
      if (found) {
        this.record(row.key, found.number, gen, prev, now, await sha256(found.body), found.state);
        return { issue: found.number, held: false };
      }
    } else {
      if (!this.takeSlot(day)) return { issue: row.issue, held: true };
      const p: Pending = { gen, started_at: now };
      this.sql.exec("UPDATE keys SET pending = ? WHERE key = ?", JSON.stringify(p), row.key);
    }

    const text = await this.render(row, gen, prev);
    // A failure here leaves `pending` set: the next attempt looks for the marker first.
    const issue = await this.github.createIssue(title(parseKey(row.key)), text.body);
    this.record(row.key, issue, gen, prev, now, text.hash, "open");
    return { issue, held: false };
  }

  private record(
    key: string,
    issue: number,
    gen: number,
    prev: number | null,
    now: number,
    hash: string,
    state: "open" | "closed",
  ): void {
    this.sql.exec(
      `UPDATE keys SET issue = ?, gen = ?, prev = ?, state = ?, pending = NULL, last_edit = ?,
        body_hash = ? WHERE key = ?`,
      issue,
      gen,
      prev,
      state,
      now,
      hash,
      key,
    );
  }

  private async render(row: Row, gen: number, prev: number | null): Promise<{ body: string; hash: string }> {
    const text = body({
      ...parseKey(row.key),
      key: row.key,
      gen,
      prev,
      accountKinds: JSON.parse(row.kinds) as string[],
      versions: JSON.parse(row.versions) as string[],
      installs: row.installs,
      firstSeen: row.first_seen,
      lastSeen: row.last_day,
    });
    return { body: text, hash: await sha256(text) };
  }
}
