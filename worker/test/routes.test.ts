import { SELF } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import type { Env } from "../src/env";
import { handle } from "../src/index";
import { fixture } from "./helpers";

const URL_ = "https://drift.example/v1/report";

function post(body: unknown, headers: Record<string, string> = {}): Request {
  return new Request(URL_, {
    method: "POST",
    headers: { "content-type": "application/json", "cf-connecting-ip": "203.0.113.9", ...headers },
    body: typeof body === "string" ? body : JSON.stringify(body),
  });
}

const allow: RateLimit = { limit: async () => ({ success: true }) };
const deny: RateLimit = { limit: async () => ({ success: false }) };

function fakeEnv(patch: Partial<Env> = {}, report: () => Promise<unknown> = async () => ({ issue: 1, held: false })) {
  const reported: unknown[] = [];
  const env = {
    ISSUES: {
      idFromName: () => ({}),
      get: () => ({
        report: async (r: unknown) => {
          reported.push(r);
          return report();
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
  return { env, reported };
}

describe("POST /v1/report", () => {
  it("202 for a valid report, passed to the Issues object", async () => {
    const { env, reported } = fakeEnv();
    const res = await handle(post(fixture("missing")), env);
    expect(res.status).toBe(202);
    expect(reported).toEqual([fixture("missing")]);
  });

  it("400 for an invalid report, with the rule", async () => {
    const { env, reported } = fakeEnv();
    const res = await handle(post(fixture("bad_install")), env);
    expect(res.status).toBe(400);
    expect(await res.json()).toEqual({ error: "invalid", rule: "bad_install" });
    expect(reported).toEqual([]);
  });

  it("400 for a declared body over 4 KiB, before reading it", async () => {
    const { env } = fakeEnv();
    const res = await handle(post(fixture("missing"), { "content-length": "5000" }), env);
    expect(res.status).toBe(400);
  });

  it('403 {"stop": true} when ACCEPT_REPORTS is not true', async () => {
    const { env } = fakeEnv({ ACCEPT_REPORTS: "false" });
    const res = await handle(post(fixture("missing")), env);
    expect(res.status).toBe(403);
    expect(await res.json()).toEqual({ stop: true });
  });

  it('403 {"stop": true} below MIN_APP_VERSION', async () => {
    const { env } = fakeEnv({ MIN_APP_VERSION: "0.2.7" });
    const res = await handle(post({ ...fixture("missing"), app_version: "0.2.6" }), env);
    expect(res.status).toBe(403);
    expect(await res.json()).toEqual({ stop: true });
  });

  it("429 when the install id is over its limit", async () => {
    const { env, reported } = fakeEnv({ RL_INSTALL: deny });
    const res = await handle(post(fixture("missing")), env);
    expect(res.status).toBe(429);
    expect(reported).toEqual([]);
  });

  it("429 when the IP is over its limit", async () => {
    const keys: string[] = [];
    const ipDeny: RateLimit = {
      limit: async ({ key }) => {
        keys.push(key);
        return { success: false };
      },
    };
    const { env } = fakeEnv({ RL_IP: ipDeny });
    const res = await handle(post(fixture("missing")), env);
    expect(res.status).toBe(429);
    expect(keys).toEqual(["203.0.113.9"]);
  });

  it("skips a rate limit whose binding is missing", async () => {
    const { env } = fakeEnv({ RL_INSTALL: undefined, RL_IP: undefined });
    expect((await handle(post(fixture("missing")), env)).status).toBe(202);
  });

  it("503 when the Issues object fails", async () => {
    const { env } = fakeEnv({}, async () => {
      throw new Error("GitHub down");
    });
    expect((await handle(post(fixture("missing")), env)).status).toBe(503);
  });

  it("404 for every other route", async () => {
    const { env } = fakeEnv();
    expect((await handle(new Request("https://drift.example/v1/report"), env)).status).toBe(404);
    expect((await handle(new Request("https://drift.example/", { method: "POST" }), env)).status).toBe(404);
  });
});

describe("deployed shape (real bindings)", () => {
  it("answers 404 and 400 through the Worker itself", async () => {
    expect((await SELF.fetch("https://drift.example/")).status).toBe(404);
    const res = await SELF.fetch(URL_, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(fixture("path_not_in_reads")),
    });
    expect(res.status).toBe(400);
  });
});
