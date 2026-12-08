// POST /v1/report and POST /v1/crash (§3, docs/designs/crash-reports.md). Everything else
// answers 404.
import { keyOf } from "./body";
import { crashKey } from "./crash/body";
import { validateCrash, type CrashReport } from "./crash/validate";
import type { Env } from "./env";
import sitesList from "./generated/sites.json";
import { MAX_BODY_BYTES, validate, type Report } from "./validate";

export { Issues } from "./issues";

/** The panic sites the build knows (`scripts/crash-sites.sh`). */
const SITES: ReadonlySet<string> = new Set(sitesList);

function json(status: number, value: unknown, headers: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json", ...headers },
  });
}

/** The Worker logs only the key (when there is one) and the answer code. */
function log(status: number, key?: string): void {
  console.log(JSON.stringify(key ? { key, status } : { status }));
}

/** True when the binding exists and refused the request. A missing binding skips the check. */
async function limited(binding: RateLimit | undefined, key: string): Promise<boolean> {
  if (!binding) return false;
  const { success } = await binding.limit({ key });
  return !success;
}

type Verdict<R> =
  | { ok: true; report: R }
  | { ok: false; status: 400; rule: string }
  | { ok: false; status: 403 };

/** What differs between the two routes. */
interface Route<R extends { install: string }> {
  validate(bytes: ArrayBuffer, contentType: string | null): Verdict<R>;
  key(report: R): string;
  /** Put before the install id and the IP in the rate-limit keys, so each route counts alone. */
  limitPrefix: string;
  record(report: R): Promise<unknown>;
}

async function receive<R extends { install: string }>(request: Request, route: Route<R>, env: Env): Promise<Response> {
  const declared = Number(request.headers.get("content-length") ?? "0");
  if (declared > MAX_BODY_BYTES) {
    log(400);
    return json(400, { error: "invalid", rule: "too_large" });
  }
  const bytes = await request.arrayBuffer();
  const verdict = route.validate(bytes, request.headers.get("content-type"));
  if (!verdict.ok) {
    log(verdict.status);
    return verdict.status === 400
      ? json(400, { error: "invalid", rule: verdict.rule })
      : json(403, { stop: true });
  }

  const report = verdict.report;
  const key = route.key(report);
  const ip = request.headers.get("cf-connecting-ip");
  if (
    (await limited(env.RL_INSTALL, route.limitPrefix + report.install)) ||
    (ip !== null && (await limited(env.RL_IP, route.limitPrefix + ip)))
  ) {
    log(429, key);
    return json(429, { error: "rate_limited" }, { "retry-after": "60" });
  }

  try {
    await route.record(report);
  } catch {
    log(503, key);
    return json(503, { error: "unavailable" });
  }
  log(202, key);
  return json(202, { accepted: true });
}

/** `sites` is replaced in tests. */
export async function handle(request: Request, env: Env, sites: ReadonlySet<string> = SITES): Promise<Response> {
  const path = new URL(request.url).pathname;
  if (request.method === "POST" && path === "/v1/report") {
    return receive<Report>(
      request,
      {
        validate: (bytes, contentType) => validate(bytes, contentType, env),
        key: keyOf,
        limitPrefix: "",
        record: (report) => env.ISSUES.get(env.ISSUES.idFromName("global")).report(report),
      },
      env,
    );
  }
  if (request.method === "POST" && path === "/v1/crash") {
    return receive<CrashReport>(
      request,
      {
        validate: (bytes, contentType) => validateCrash(bytes, contentType, env, sites),
        key: crashKey,
        limitPrefix: "crash:",
        record: (report) => env.ISSUES.get(env.ISSUES.idFromName("crash")).reportCrash(report),
      },
      env,
    );
  }
  log(404);
  return json(404, { error: "not_found" });
}

export default {
  fetch(request, env) {
    return handle(request, env);
  },
} satisfies ExportedHandler<Env>;
