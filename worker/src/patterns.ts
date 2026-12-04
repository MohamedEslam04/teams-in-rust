// The second privacy layer (§3 check 4): values that must never be inside a report string.
//
// The email pattern is the design's `[^\s@]+@[^\s@]+\.[^\s@]+`, except that the part before the
// `@` may not contain `"`, `[` or `]`. Without that, the quoted shape path `["@odata.nextLink"]`
// (which the design requires to pass) would match as `["` @ `odata.nextLink"]`.
export const PII_PATTERNS: ReadonlyArray<{ name: string; re: RegExp }> = [
  { name: "email", re: /[^\s@"[\]]+@[^\s@]+\.[^\s@]+/ },
  { name: "jwt", re: /eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+/ },
  { name: "guid", re: /[0-9a-fA-F]{8}-([0-9a-fA-F]{4}-){3}[0-9a-fA-F]{12}/ },
  { name: "phone", re: /\+?\d[\d ()-]{7,}\d/ },
];

/** The name of the first pattern found anywhere inside `value`, or `null`. */
export function findPii(value: string): string | null {
  for (const { name, re } of PII_PATTERNS) {
    if (re.test(value)) return name;
  }
  return null;
}
