// The shared contract fixtures (api/reports/fixtures/), built by the app's real ProblemReport type.
const valid = import.meta.glob<Record<string, unknown>>("../../api/reports/fixtures/valid/*.json", {
  eager: true,
  import: "default",
});
const invalid = import.meta.glob<Record<string, unknown>>("../../api/reports/fixtures/invalid/*.json", {
  eager: true,
  import: "default",
});

const stem = (path: string) => path.split("/").pop()!.replace(/\.json$/, "");

export const VALID: Array<[string, Record<string, unknown>]> = Object.entries(valid).map(([p, v]) => [stem(p), v]);
export const INVALID: Array<[string, Record<string, unknown>]> = Object.entries(invalid).map(([p, v]) => [stem(p), v]);

export const SETTINGS = { ACCEPT_REPORTS: "true", MIN_APP_VERSION: "0.0.0-0" };

export function bytes(value: unknown): Uint8Array {
  return new TextEncoder().encode(typeof value === "string" ? value : JSON.stringify(value));
}

export function fixture(name: string): Record<string, unknown> {
  const found = VALID.find(([n]) => n === name) ?? INVALID.find(([n]) => n === name);
  if (!found) throw new Error(`no fixture ${name}`);
  return structuredClone(found[1]);
}
