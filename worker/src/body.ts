// The issue title and body (§3 "Issue format"), with the hidden marker that lets a lost create
// answer be recovered.
import { REGISTRY, schemaAt } from "./registry";

export interface KeyParts {
  endpoint: string;
  change: string;
  path: string;
}

export function keyOf(p: KeyParts): string {
  return `drift:${p.endpoint}:${p.change}:${p.path}`;
}

/** The inverse of `keyOf`. The path is the rest, so a `:` inside it survives. */
export function parseKey(key: string): KeyParts {
  const [, endpoint = "", change = "", ...path] = key.split(":");
  return { endpoint, change, path: path.join(":") };
}

export function marker(key: string, gen: number): string {
  return `<!-- drift-key: ${key} gen: ${gen} -->`;
}

export function title(p: KeyParts): string {
  return `api-drift: ${p.endpoint} ${p.change} ${p.path}`;
}

export interface BodyInput extends KeyParts {
  key: string;
  gen: number;
  /** The closed issue this one is a regression of. */
  prev: number | null;
  accountKinds: string[];
  versions: string[];
  installs: number;
  firstSeen: string;
  lastSeen: string;
}

/** The installs count, shown as "500+" past 500. */
export function installsLabel(n: number): string {
  return n > 500 ? "500+" : String(n);
}

const cell = (s: string) => s.replace(/\|/g, "\\|");
const code = (s: string) => `\`${cell(s)}\``;

export function body(b: BodyInput): string {
  const ep = REGISTRY.get(b.endpoint);
  const lines: string[] = [marker(b.key, b.gen), ""];
  lines.push(
    b.prev === null
      ? "An installed IronTeams app confirmed a breaking change in an answer it reads."
      : `The same change came back after #${b.prev} was closed.`,
    "",
    "| | |",
    "| --- | --- |",
    `| Endpoint | ${code(b.endpoint)}${ep ? ` (${code(`${ep.method} ${ep.path}`)})` : ""} |`,
    `| Change | ${code(b.change)} |`,
    `| Path | ${code(b.path)} |`,
    `| Account kinds | ${b.accountKinds.map(cell).join(", ")} |`,
    `| App versions | ${b.versions.map(cell).join(", ")} |`,
    `| Installs | ${installsLabel(b.installs)} |`,
    `| First seen | ${b.firstSeen} |`,
    `| Last seen | ${b.lastSeen} |`,
    "",
  );
  if (ep) {
    const before = schemaAt(ep.schema, b.path);
    lines.push("Baseline schema at this path (before):", "", "```json", JSON.stringify(before, null, 2), "```", "");
    if (ep.doc) lines.push(`Protocol notes: ${ep.doc}`, "");
    if (ep.parser.length > 0) lines.push(`Parser: ${ep.parser.map((p) => code(p)).join(", ")}`, "");
  }
  lines.push("Reports hold only closed-set fields (docs/designs/api-drift-phases-2-4.md, G2).");
  return lines.join("\n");
}
