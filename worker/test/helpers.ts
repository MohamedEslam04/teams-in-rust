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

// The crash contract fixtures (api/crash/fixtures/).
const crashValid = import.meta.glob<Record<string, unknown>>("../../api/crash/fixtures/valid/*.json", {
  eager: true,
  import: "default",
});
const crashInvalid = import.meta.glob<Record<string, unknown>>("../../api/crash/fixtures/invalid/*.json", {
  eager: true,
  import: "default",
});

export const CRASH_VALID: Array<[string, Record<string, unknown>]> = Object.entries(crashValid).map(([p, v]) => [
  stem(p),
  v,
]);
export const CRASH_INVALID: Array<[string, Record<string, unknown>]> = Object.entries(crashInvalid).map(([p, v]) => [
  stem(p),
  v,
]);

export const CRASH_SETTINGS = { ACCEPT_CRASHES: "true", MIN_CRASH_VERSION: "0.0.0-0" };

/** A small site list, so no test depends on the generated worker/src/generated/sites.json. */
export const CRASH_SITES: ReadonlySet<string> = new Set([
  "crates/ironteams/src/backend/outbox.rs",
  "crates/ironteams/src/backend/trail.rs",
  "crates/ironteams/src/main.rs",
  "dep:euclid-0.22.14",
]);

export function crashFixture(name: string): Record<string, unknown> {
  const found = CRASH_VALID.find(([n]) => n === name) ?? CRASH_INVALID.find(([n]) => n === name);
  if (!found) throw new Error(`no crash fixture ${name}`);
  return structuredClone(found[1]);
}
