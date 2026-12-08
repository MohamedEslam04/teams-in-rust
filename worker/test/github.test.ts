import { beforeAll, describe, expect, it } from "vitest";
import { GitHub, appJwt, importPkcs8, type CachedToken, type TokenStore } from "../src/github";

let pem = "";
let publicKey: CryptoKey;

beforeAll(async () => {
  const pair = (await crypto.subtle.generateKey(
    { name: "RSASSA-PKCS1-v1_5", modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: "SHA-256" },
    true,
    ["sign", "verify"],
  )) as CryptoKeyPair;
  publicKey = pair.publicKey;
  const der = new Uint8Array((await crypto.subtle.exportKey("pkcs8", pair.privateKey)) as ArrayBuffer);
  const b64 = btoa(String.fromCharCode(...der));
  pem = `-----BEGIN PRIVATE KEY-----\n${b64.match(/.{1,64}/g)!.join("\n")}\n-----END PRIVATE KEY-----\n`;
});

const LABEL = "api-drift";
const SPEC = { name: LABEL, color: "d93f0b", description: "d" };
const NOW = Date.parse("2026-12-04T10:00:00Z");

interface Call {
  method: string;
  url: string;
  auth: string | null;
  body: unknown;
}

function fakeFetch(routes: (c: Call) => Response | undefined) {
  const calls: Call[] = [];
  let tokens = 0;
  const fn = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const call: Call = {
      method: init?.method ?? "GET",
      url: String(input),
      auth: new Headers(init?.headers).get("authorization"),
      body: init?.body ? JSON.parse(String(init.body)) : undefined,
    };
    calls.push(call);
    if (call.url.endsWith("/access_tokens")) {
      tokens++;
      return Response.json({ token: `tok${tokens}`, expires_at: new Date(NOW + 3600_000).toISOString() }, { status: 201 });
    }
    return routes(call) ?? new Response("not mocked", { status: 500 });
  }) as typeof fetch;
  return { fn, calls, tokenCount: () => tokens };
}

function memoryStore(): TokenStore & { value?: CachedToken } {
  const s: TokenStore & { value?: CachedToken } = {
    get: async () => s.value,
    put: async (t) => {
      s.value = t;
    },
  };
  return s;
}

const secrets = () => ({
  GITHUB_APP_ID: "12345",
  GITHUB_INSTALLATION_ID: "678",
  GITHUB_APP_PRIVATE_KEY: pem,
  REPO: "owner/repo",
});

describe("App JWT", () => {
  it("is an RS256 JWT for the App that verifies with its public key", async () => {
    const jwt = await appJwt("12345", pem, NOW);
    const [h, p, s] = jwt.split(".") as [string, string, string];
    const dec = (x: string) => JSON.parse(atob(x.replace(/-/g, "+").replace(/_/g, "/")));
    expect(dec(h)).toEqual({ alg: "RS256", typ: "JWT" });
    const claims = dec(p);
    expect(claims.iss).toBe("12345");
    expect(claims.exp - claims.iat).toBeLessThanOrEqual(600);
    const sig = Uint8Array.from(atob(s.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));
    const ok = await crypto.subtle.verify("RSASSA-PKCS1-v1_5", publicKey, sig, new TextEncoder().encode(`${h}.${p}`));
    expect(ok).toBe(true);
  });

  it("refuses a PKCS#1 key with the conversion hint", async () => {
    await expect(importPkcs8("-----BEGIN RSA PRIVATE KEY-----\nAAAA\n-----END RSA PRIVATE KEY-----")).rejects.toThrow(
      /openssl pkcs8/,
    );
  });
});

describe("installation token", () => {
  it("is cached in memory and in storage until 5 minutes before it expires", async () => {
    const f = fakeFetch(() => undefined);
    const store = memoryStore();
    let now = NOW;
    const gh = new GitHub(secrets(), store, f.fn, () => now);
    expect(await gh.token()).toBe("tok1");
    expect(await gh.token()).toBe("tok1");
    expect(f.tokenCount()).toBe(1);
    expect(f.calls[0]!.url).toBe("https://api.github.com/app/installations/678/access_tokens");
    expect(f.calls[0]!.auth).toMatch(/^Bearer ey/);

    // A new object instance (memory lost) reads storage.
    const again = new GitHub(secrets(), store, f.fn, () => now);
    expect(await again.token()).toBe("tok1");
    expect(f.tokenCount()).toBe(1);

    now = NOW + 3600_000 - 5 * 60_000 + 1;
    expect(await gh.token()).toBe("tok2");
    expect(store.value!.token).toBe("tok2");
  });
});

describe("issues", () => {
  it("creates the label when it is missing, once", async () => {
    const f = fakeFetch((c) => {
      if (c.url.endsWith(`/labels/${LABEL}`)) return new Response("", { status: 404 });
      if (c.url.endsWith("/labels") && c.method === "POST") return Response.json({}, { status: 201 });
      if (c.url.endsWith("/issues") && c.method === "POST") return Response.json({ number: 7 }, { status: 201 });
      return undefined;
    });
    const gh = new GitHub(secrets(), memoryStore(), f.fn, () => NOW);
    expect(await gh.createIssue("t", "b", [SPEC])).toBe(7);
    expect(await gh.createIssue("t", "b", [SPEC])).toBe(7);
    const labelPosts = f.calls.filter((c) => c.url.endsWith("/repos/owner/repo/labels"));
    expect(labelPosts.length).toBe(1);
    expect((labelPosts[0]!.body as { name: string }).name).toBe(LABEL);
    const create = f.calls.find((c) => c.url.endsWith("/repos/owner/repo/issues"))!;
    expect(create.body).toEqual({ title: "t", body: "b", labels: [LABEL] });
    expect(create.auth).toBe("Bearer tok1");
  });

  it("does not create a label that exists", async () => {
    const f = fakeFetch((c) => {
      if (c.url.endsWith(`/labels/${LABEL}`)) return Response.json({ name: LABEL });
      if (c.url.endsWith("/issues")) return Response.json({ number: 1 }, { status: 201 });
      return undefined;
    });
    const gh = new GitHub(secrets(), memoryStore(), f.fn, () => NOW);
    await gh.createIssue("t", "b", [SPEC]);
    expect(f.calls.some((c) => c.method === "POST" && c.url.endsWith("/labels"))).toBe(false);
  });

  it("returns the state from an edit and lists labelled issues newest first", async () => {
    const f = fakeFetch((c) => {
      if (c.method === "PATCH") {
        return Response.json({ state: "closed", state_reason: "not_planned", labels: [{ name: "crash" }, "fixed-in-1.0.0"] });
      }
      if (c.url.includes("/issues?")) return Response.json([{ number: 3, body: null, state: "open" }]);
      return undefined;
    });
    const gh = new GitHub(secrets(), memoryStore(), f.fn, () => NOW);
    // The state, the reason and the labels all come from the PATCH answer: no other request.
    expect(await gh.updateIssue(3, "x")).toEqual({
      state: "closed",
      state_reason: "not_planned",
      labels: ["crash", "fixed-in-1.0.0"],
    });
    expect(f.calls.filter((c) => c.method !== "POST").map((c) => c.method)).toEqual(["PATCH"]);
    expect(await gh.listRecentIssues(LABEL)).toEqual([{ number: 3, body: "", state: "open" }]);
    const list = f.calls.find((c) => c.url.includes("/issues?"))!;
    expect(list.url).toContain("labels=api-drift");
    expect(list.url).toContain("sort=created");
    expect(list.url).toContain("direction=desc");
    expect(list.url).toContain("state=all");
  });

  it("creates each missing label once and sends the names, a colon encoded in the lookup", async () => {
    const f = fakeFetch((c) => {
      if (c.url.endsWith("/labels/crash")) return Response.json({ name: "crash" });
      if (c.url.endsWith("/labels/crash%3Apanic")) return new Response("", { status: 404 });
      if (c.url.endsWith("/labels") && c.method === "POST") return Response.json({}, { status: 201 });
      if (c.url.endsWith("/issues") && c.method === "POST") return Response.json({ number: 9 }, { status: 201 });
      return undefined;
    });
    const gh = new GitHub(secrets(), memoryStore(), f.fn, () => NOW);
    const labels = [
      { name: "crash", color: "b60205", description: "c" },
      { name: "crash:panic", color: "d93f0b", description: "p" },
    ];
    expect(await gh.createIssue("t", "b", labels)).toBe(9);
    expect(await gh.createIssue("t", "b", labels)).toBe(9);
    const posts = f.calls.filter((c) => c.method === "POST" && c.url.endsWith("/repos/owner/repo/labels"));
    expect(posts.map((c) => c.body)).toEqual([{ name: "crash:panic", color: "d93f0b", description: "p" }]);
    const create = f.calls.find((c) => c.method === "POST" && c.url.endsWith("/repos/owner/repo/issues"))!;
    expect((create.body as { labels: string[] }).labels).toEqual(["crash", "crash:panic"]);
  });

  it("throws on a failed create", async () => {
    const f = fakeFetch((c) => {
      if (c.url.endsWith(`/labels/${LABEL}`)) return Response.json({ name: LABEL });
      return new Response("", { status: 502 });
    });
    const gh = new GitHub(secrets(), memoryStore(), f.fn, () => NOW);
    await expect(gh.createIssue("t", "b", [SPEC])).rejects.toThrow(/502/);
  });
});
