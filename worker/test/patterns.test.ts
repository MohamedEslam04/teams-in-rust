import { describe, expect, it } from "vitest";
import { findPii } from "../src/patterns";

const EMBEDDED: Array<[string, string]> = [
  ["email", "conversations[].ada@contoso.com"],
  ["email", "x.y+tag@mail.example.org.z"],
  ["jwt", "path.eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl.rest"],
  ["guid", "chat 19a1b2c3d-1234-4abc-9def-0123456789ab tail"],
  ["guid", "A1B2C3D4-E5F6-4A7B-8C9D-0E1F2A3B4C5D"],
  ["phone", "call +1 (555) 123-4567 now"],
  ["phone", "x0123456789y"],
];

describe("PII patterns", () => {
  it.each(EMBEDDED)("catches a %s inside a string", (name, value) => {
    expect(findPii(value)).toBe(name);
  });

  it.each(["0.2.7", "1.0.0-beta.8", "10.20.30", "conversations[].lastMessage.composetime", '["@odata.nextLink"]', 'value[].["@odata.type"]', "teams[].channels[].id", "null|number"])(
    "lets %s through",
    (value) => {
      expect(findPii(value)).toBeNull();
    },
  );
});
