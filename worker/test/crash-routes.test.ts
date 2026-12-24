import { SELF } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import type { Env } from "../src/env";
import sites from "../src/generated/sites.json";
import { handle } from "../src/index";
import { CRASH_SITES, crashFixture, fixture } from "./helpers";

const CRASH_URL = "https://drift.example/v1/crash";
const REPORT_URL = "https://drift.example/v1/report";

function post(url: string, body: unknown, headers: Record<string, string> = {}): Request {
  return new Request(url, {
    method: "POST",
    headers: { "content-type": "application/json", "cf-connecting-ip": "203.0.113.9", ...headers },
    body: typeof body === "string" ? body : JSON.stringify(body),
  });
}

const allow: RateLimit = { limit: async () => ({ success: true }) };
const deny: RateLimit = { limit: async () => ({ success: false }) };

function fakeEnv(patch: Partial<Env> = {}, crash: () => Promise<unknown> = async () => ({ issue: 1, held: false })) {
  const crashed: unknown[] = [];
  const reported: unknown[] = [];
  const names: string[] = [];
  const env = {
    ISSUES: {
      idFromName: (name: string) => {
        names.push(name);
        return {};
      },
      get: () => ({
        report: async (r: unknown) => {
          reported.push(r);
          return { issue: 1, held: false };
        },
        reportCrash: async (r: unknown) => {
          crashed.push(r);
          return crash();
        },
      }),
    },
    RL_INSTALL: allow,
    RL_IP: allow,
    ACCEPT_REPORTS: "true",
    MIN_APP_VERSION: "0.0.0-0",
    NEW_ISSUES_PER_DAY: "10",
    ACCEPT_CRASHES: "true",
    MIN_CRASH_VERSION: "0.0.0-0",
    NEW_CRASH_ISSUES_PER_DAY: "10",
    REPO: "owner/repo",
    GITHUB_APP_ID: "",
    GITHUB_INSTALLATION_ID: "",
    GITHUB_APP_PRIVATE_KEY: "",
    ...patch,
  } as unknown as Env;
  return { env, crashed, reported, names };
}

const send = (req: Request, env: Env) => handle(req, env, CRASH_SITES);

describe("POST /v1/crash", () => {
  it("202 for a valid report, passed to the crash Durable Object", async () => {
    const { env, crashed, reported, names } = fakeEnv();
    const res = await send(post(CRASH_URL, crashFixture("panic")), env);
    expect(res.status).toBe(202);
    expect(await res.json()).toEqual({ accepted: true });
    expect(crashed).toEqual([crashFixture("panic")]);
    expect(reported).toEqual([]);
    expect(names).toEqual(["crash"]);
  });

  it("400 for an invalid report, with the rule", async () => {
    const { env, crashed } = fakeEnv();
    const res = await send(post(CRASH_URL, crashFixture("bad_site")), env);
    expect(res.status).toBe(400);
    expect(await res.json()).toEqual({ error: "invalid", rule: "bad_site" });
    expect(crashed).toEqual([]);
  });

  it("400 for a declared body over 4 KiB, before reading it", async () => {
    const { env } = fakeEnv();
    const res = await send(post(CRASH_URL, crashFixture("panic"), { "content-length": "5000" }), env);
    expect(res.status).toBe(400);
    expect(await res.json()).toEqual({ error: "invalid", rule: "too_large" });
  });

  it("400 for a content type that is not JSON", async () => {
    const { env } = fakeEnv();
    const res = await send(post(CRASH_URL, crashFixture("panic"), { "content-type": "text/plain" }), env);
    expect(await res.json()).toEqual({ error: "invalid", rule: "content_type" });
  });

  it('403 {"stop": true} when ACCEPT_CRASHES is not true, and drift is not affected', async () => {
    const { env, crashed } = fakeEnv({ ACCEPT_CRASHES: "false" });
    const res = await send(post(CRASH_URL, crashFixture("panic")), env);
    expect(res.status).toBe(403);
    expect(await res.json()).toEqual({ stop: true });
    expect(crashed).toEqual([]);
    expect((await send(post(REPORT_URL, fixture("missing")), env)).status).toBe(202);
  });

  it('403 {"stop": true} below MIN_CRASH_VERSION', async () => {
    const { env } = fakeEnv({ MIN_CRASH_VERSION: "0.3.0" });
    const res = await send(post(CRASH_URL, { ...crashFixture("panic"), app_version: "0.2.9" }), env);
    expect(res.status).toBe(403);
    expect(await res.json()).toEqual({ stop: true });
  });

  it("429 when the install id is over its crash limit, using the crash: prefix", async () => {
    const keys: string[] = [];
    const seen: RateLimit = {
      limit: async ({ key }) => {
        keys.push(key);
        return { success: false };
      },
    };
    const { env, crashed } = fakeEnv({ RL_INSTALL: seen });
    const res = await send(post(CRASH_URL, crashFixture("panic")), env);
    expect(res.status).toBe(429);
    expect(res.headers.get("retry-after")).toBe("60");
    expect(await res.json()).toEqual({ error: "rate_limited" });
    expect(keys).toEqual([`crash:${crashFixture("panic").install}`]);
    expect(crashed).toEqual([]);
  });

  it("429 when the IP is over its crash limit, using the crash: prefix", async () => {
    const keys: string[] = [];
    const seen: RateLimit = {
      limit: async ({ key }) => {
        keys.push(key);
        return { success: false };
      },
    };
    const { env } = fakeEnv({ RL_IP: seen });
    expect((await send(post(CRASH_URL, crashFixture("panic")), env)).status).toBe(429);
    expect(keys).toEqual(["crash:203.0.113.9"]);
  });

  it("a full crash: rate-limit key leaves /v1/report at 202", async () => {
    // One binding whose counters are per key: only the crash: keys are full.
    const crashFull: RateLimit = { limit: async ({ key }) => ({ success: !key.startsWith("crash:") }) };
    const { env, reported } = fakeEnv({ RL_INSTALL: crashFull, RL_IP: crashFull });
    expect((await send(post(CRASH_URL, crashFixture("panic")), env)).status).toBe(429);
    const drift = await send(post(REPORT_URL, fixture("missing")), env);
    expect(drift.status).toBe(202);
    expect(reported).toEqual([fixture("missing")]);
  });

  it("skips a rate limit whose binding is missing", async () => {
    const { env } = fakeEnv({ RL_INSTALL: undefined, RL_IP: undefined });
    expect((await send(post(CRASH_URL, crashFixture("panic")), env)).status).toBe(202);
  });

  it("503 when the Durable Object fails", async () => {
    const { env } = fakeEnv({}, async () => {
      throw new Error("GitHub down");
    });
    const res = await send(post(CRASH_URL, crashFixture("panic")), env);
    expect(res.status).toBe(503);
    expect(await res.json()).toEqual({ error: "unavailable" });
  });

  it("404 for a GET", async () => {
    const { env } = fakeEnv();
    expect((await send(new Request(CRASH_URL), env)).status).toBe(404);
  });
});

describe("deployed shape (real bindings and the generated site list)", () => {
  it("answers 400 through the Worker itself for a site that never existed", async () => {
    const res = await SELF.fetch(CRASH_URL, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(crashFixture("bad_site")),
    });
    expect(res.status).toBe(400);
    expect(await res.json()).toEqual({ error: "invalid", rule: "bad_site" });
  });

  it("has a generated site list that holds the file of the valid panic fixture", () => {
    // scripts/crash-sites.sh writes it from the git history; the valid fixture's file exists there.
    expect(sites).toContain(crashFixture("panic").site);
    expect(sites).not.toContain(crashFixture("bad_site").site);
    expect(sites.every((p) => /^crates\/[^/]+\/src\/.+\.rs$/.test(p) || /^third_party\/.+\.rs$/.test(p) || /^dep:[A-Za-z0-9_.+-]+$/.test(p))).toBe(true);
    expect(sites).toContain("dep:euclid-0.22.14");
    expect([...sites]).toEqual([...sites].sort());
  });
});
