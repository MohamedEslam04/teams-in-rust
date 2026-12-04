// POST /v1/report (§3). Everything else answers 404.
import { keyOf } from "./body";
import type { Env } from "./env";
import { MAX_BODY_BYTES, validate } from "./validate";

export { Issues } from "./issues";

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

export async function handle(request: Request, env: Env): Promise<Response> {
  const url = new URL(request.url);
  if (url.pathname !== "/v1/report" || request.method !== "POST") {
    log(404);
    return json(404, { error: "not_found" });
  }

  const declared = Number(request.headers.get("content-length") ?? "0");
  if (declared > MAX_BODY_BYTES) {
    log(400);
    return json(400, { error: "invalid", rule: "too_large" });
  }
  const bytes = await request.arrayBuffer();
  const verdict = validate(bytes, request.headers.get("content-type"), env);
  if (!verdict.ok) {
    log(verdict.status);
    return verdict.status === 400
      ? json(400, { error: "invalid", rule: verdict.rule })
      : json(403, { stop: true });
  }

  const report = verdict.report;
  const key = keyOf(report);
  const ip = request.headers.get("cf-connecting-ip");
  if ((await limited(env.RL_INSTALL, report.install)) || (ip !== null && (await limited(env.RL_IP, ip)))) {
    log(429, key);
    return json(429, { error: "rate_limited" }, { "retry-after": "60" });
  }

  try {
    const stub = env.ISSUES.get(env.ISSUES.idFromName("global"));
    await stub.report(report);
  } catch {
    log(503, key);
    return json(503, { error: "unavailable" });
  }
  log(202, key);
  return json(202, { accepted: true });
}

export default {
  fetch(request, env) {
    return handle(request, env);
  },
} satisfies ExportedHandler<Env>;
