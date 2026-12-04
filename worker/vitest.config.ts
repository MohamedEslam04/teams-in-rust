import { cloudflareTest } from "@cloudflare/vitest-plugin";
import { defineConfig } from "vitest/config";

export default defineConfig({
  plugins: [cloudflareTest({ wrangler: { configPath: "./wrangler.toml" } })],
  // The tests read the shared report fixtures and api/openapi.json from the repository root.
  server: { fs: { allow: [".."] } },
});
