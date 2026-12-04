// The reportable endpoints, built at build time from api/openapi.json (§2).
import openapi from "../../api/openapi.json";

export interface Endpoint {
  method: string;
  /** The path template, for example `/v1/users/ME/conversations`. */
  path: string;
  reads: ReadonlySet<string>;
  enums: ReadonlySet<string>;
  /** The baseline response schema (the 200 answer). */
  schema: unknown;
  /** The protocol notes link. */
  doc: string | null;
  /** The parser files (`x-parser`). */
  parser: readonly string[];
}

interface Operation {
  operationId?: string;
  responses?: Record<string, { content?: Record<string, { schema?: unknown }> }>;
  externalDocs?: { url?: string };
  "x-observed"?: boolean;
  "x-reads"?: string[];
  "x-enums"?: Record<string, string[]>;
  "x-parser"?: string[];
}

const METHODS = ["get", "put", "post", "delete", "patch", "head", "options"];

function build(doc: { paths: Record<string, Record<string, unknown>> }) {
  const observed = new Map<string, Endpoint>();
  const all = new Set<string>();
  for (const [path, item] of Object.entries(doc.paths)) {
    for (const [method, raw] of Object.entries(item)) {
      if (!METHODS.includes(method)) continue;
      const op = raw as Operation;
      if (!op.operationId) continue;
      all.add(op.operationId);
      if (op["x-observed"] !== true) continue;
      observed.set(op.operationId, {
        method: method.toUpperCase(),
        path,
        reads: new Set(op["x-reads"] ?? []),
        enums: new Set(Object.keys(op["x-enums"] ?? {})),
        schema: op.responses?.["200"]?.content?.["application/json"]?.schema ?? {},
        doc: op.externalDocs?.url ?? null,
        parser: op["x-parser"] ?? [],
      });
    }
  }
  return { observed, all };
}

const built = build(openapi as unknown as { paths: Record<string, Record<string, unknown>> });

/** Endpoints with `x-observed: true`, by operation id. Only these are reportable. */
export const REGISTRY: ReadonlyMap<string, Endpoint> = built.observed;
/** Every operation id in api/openapi.json, observed or not. */
export const ALL_OPERATIONS: ReadonlySet<string> = built.all;

/** Splits a `reads` path into steps: a field name, `<key>` or `[]` (endpoints.rs `parse_read_path`). */
export function pathSteps(path: string): string[] {
  const steps: string[] = [];
  let rest = path;
  while (rest.length > 0) {
    if (rest.startsWith('["')) {
      const end = rest.indexOf('"]');
      if (end < 0) return steps;
      steps.push(rest.slice(2, end));
      rest = rest.slice(end + 2);
    } else if (rest.startsWith("[]")) {
      steps.push("[]");
      rest = rest.slice(2);
    } else if (rest.startsWith("<key>")) {
      steps.push("<key>");
      rest = rest.slice(5);
    } else if (rest.startsWith(".")) {
      rest = rest.slice(1);
    } else {
      const m = /^[^.[\]<>"]+/.exec(rest);
      if (!m) return steps;
      steps.push(m[0]);
      rest = rest.slice(m[0].length);
    }
  }
  return steps;
}

/** The baseline schema at `path`, or `null` when the baseline has nothing there. */
export function schemaAt(schema: unknown, path: string): unknown {
  let node = schema as Record<string, unknown> | undefined;
  for (const step of pathSteps(path)) {
    if (!node || typeof node !== "object") return null;
    if (step === "[]") node = node.items as Record<string, unknown> | undefined;
    else if (step === "<key>") node = node.additionalProperties as Record<string, unknown> | undefined;
    else node = (node.properties as Record<string, Record<string, unknown>> | undefined)?.[step];
  }
  return node ?? null;
}
