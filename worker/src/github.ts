// GitHub access through a GitHub App with Issues read and write on one repository (§3).
// The Worker signs an App JWT (RS256, PKCS#8 key, WebCrypto) and trades it for an installation
// token, cached until 5 minutes before it expires.

const API = "https://api.github.com";
const REFRESH_BEFORE_MS = 5 * 60 * 1000;

export interface AppSecrets {
  GITHUB_APP_ID: string;
  GITHUB_INSTALLATION_ID: string;
  GITHUB_APP_PRIVATE_KEY: string;
  REPO: string;
}

export interface CachedToken {
  token: string;
  /** Milliseconds since the epoch. */
  expires: number;
}

/** Where the installation token is kept between requests (the Durable Object's storage). */
export interface TokenStore {
  get(): Promise<CachedToken | undefined>;
  put(token: CachedToken): Promise<void>;
}

export interface IssueRef {
  number: number;
  body: string;
  state: "open" | "closed";
}

export interface LabelSpec {
  name: string;
  color: string;
  description: string;
}

/** What an edit answers with: the issue's state, why it is closed, and its labels. */
export interface IssueState {
  state: "open" | "closed";
  state_reason: string | null;
  labels: string[];
}

/** What the Issues object needs from GitHub. Tests replace it with a fake. */
export interface IssueApi {
  /** Creates the issue with these labels, creating the ones the repository does not have. */
  createIssue(title: string, body: string, labels: LabelSpec[]): Promise<number>;
  /** Replaces the body and returns the issue as GitHub now has it (no second request). */
  updateIssue(issue: number, body: string): Promise<IssueState>;
  /** Recent issues with the label, newest first, read directly (not through search). */
  listRecentIssues(label: string): Promise<IssueRef[]>;
}

export class GitHubError extends Error {
  constructor(
    readonly status: number,
    what: string,
  ) {
    super(`GitHub ${what}: ${status}`);
  }
}

function b64url(bytes: Uint8Array | string): string {
  const raw = typeof bytes === "string" ? bytes : String.fromCharCode(...bytes);
  return btoa(raw).replace(/=+$/, "").replace(/\+/g, "-").replace(/\//g, "_");
}

/** Imports a PKCS#8 PEM key for RS256. A PKCS#1 key (`BEGIN RSA PRIVATE KEY`) is refused. */
export async function importPkcs8(pem: string): Promise<CryptoKey> {
  if (pem.includes("BEGIN RSA PRIVATE KEY")) {
    throw new Error("GITHUB_APP_PRIVATE_KEY is PKCS#1: convert it with openssl pkcs8 (worker/README.md)");
  }
  const body = pem.replace(/-----(BEGIN|END) PRIVATE KEY-----/g, "").replace(/\s+/g, "");
  const der = Uint8Array.from(atob(body), (c) => c.charCodeAt(0));
  return crypto.subtle.importKey("pkcs8", der, { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" }, false, ["sign"]);
}

/** The App JWT: valid from a minute ago for 9 minutes (GitHub allows at most 10). */
export async function appJwt(appId: string, pem: string, nowMs: number): Promise<string> {
  const now = Math.floor(nowMs / 1000);
  const header = b64url(JSON.stringify({ alg: "RS256", typ: "JWT" }));
  const payload = b64url(JSON.stringify({ iat: now - 60, exp: now + 540, iss: appId }));
  const key = await importPkcs8(pem);
  const data = new TextEncoder().encode(`${header}.${payload}`);
  const sig = new Uint8Array(await crypto.subtle.sign("RSASSA-PKCS1-v1_5", key, data));
  return `${header}.${payload}.${b64url(sig)}`;
}

export class GitHub implements IssueApi {
  private memory: CachedToken | undefined;
  private readonly labelsReady = new Set<string>();

  constructor(
    private readonly secrets: AppSecrets,
    private readonly store: TokenStore,
    private readonly fetchFn: typeof fetch = (input, init) => fetch(input, init),
    private readonly now: () => number = Date.now,
  ) {}

  /** The installation token, from memory, then storage, then GitHub. */
  async token(): Promise<string> {
    const fresh = (t: CachedToken | undefined) => t && t.expires - REFRESH_BEFORE_MS > this.now();
    if (fresh(this.memory)) return this.memory!.token;
    const stored = await this.store.get();
    if (fresh(stored)) {
      this.memory = stored;
      return stored!.token;
    }
    const jwt = await appJwt(this.secrets.GITHUB_APP_ID, this.secrets.GITHUB_APP_PRIVATE_KEY, this.now());
    const res = await this.fetchFn(`${API}/app/installations/${this.secrets.GITHUB_INSTALLATION_ID}/access_tokens`, {
      method: "POST",
      headers: this.headers(jwt),
    });
    if (!res.ok) throw new GitHubError(res.status, "installation token");
    const json = (await res.json()) as { token: string; expires_at: string };
    const token = { token: json.token, expires: Date.parse(json.expires_at) };
    this.memory = token;
    await this.store.put(token);
    return token.token;
  }

  private headers(bearer: string): Record<string, string> {
    return {
      accept: "application/vnd.github+json",
      authorization: `Bearer ${bearer}`,
      "user-agent": "ironteams-drift-worker",
      "x-github-api-version": "2022-11-28",
    };
  }

  private async call(method: string, path: string, what: string, body?: unknown): Promise<Response> {
    const headers = this.headers(await this.token());
    if (body !== undefined) headers["content-type"] = "application/json";
    return this.fetchFn(`${API}/repos/${this.secrets.REPO}${path}`, {
      method,
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  }

  /** Creates the label when the repository does not have it, once per name. */
  async ensureLabel(name: string, color: string, description: string): Promise<void> {
    if (this.labelsReady.has(name)) return;
    const res = await this.call("GET", `/labels/${encodeURIComponent(name)}`, "label");
    if (res.status === 404) {
      const made = await this.call("POST", "/labels", "create label", { name, color, description });
      // 422: another request created it in the meantime.
      if (!made.ok && made.status !== 422) throw new GitHubError(made.status, "create label");
    } else if (!res.ok) {
      throw new GitHubError(res.status, "label");
    }
    this.labelsReady.add(name);
  }

  async createIssue(title: string, body: string, labels: LabelSpec[]): Promise<number> {
    for (const l of labels) await this.ensureLabel(l.name, l.color, l.description);
    const names = labels.map((l) => l.name);
    const res = await this.call("POST", "/issues", "create issue", { title, body, labels: names });
    if (!res.ok) throw new GitHubError(res.status, "create issue");
    return ((await res.json()) as { number: number }).number;
  }

  async updateIssue(issue: number, body: string): Promise<IssueState> {
    const res = await this.call("PATCH", `/issues/${issue}`, "update issue", { body });
    if (!res.ok) throw new GitHubError(res.status, "update issue");
    const json = (await res.json()) as {
      state: "open" | "closed";
      state_reason?: string | null;
      labels?: Array<string | { name?: string }>;
    };
    const labels = (json.labels ?? []).map((l) => (typeof l === "string" ? l : (l.name ?? "")));
    return { state: json.state, state_reason: json.state_reason ?? null, labels };
  }

  async listRecentIssues(label: string): Promise<IssueRef[]> {
    const q = `labels=${encodeURIComponent(label)}&state=all&sort=created&direction=desc&per_page=50`;
    const res = await this.call("GET", `/issues?${q}`, "list issues");
    if (!res.ok) throw new GitHubError(res.status, "list issues");
    const items = (await res.json()) as Array<{ number: number; body: string | null; state: "open" | "closed" }>;
    return items.map((i) => ({ number: i.number, body: i.body ?? "", state: i.state }));
  }
}
