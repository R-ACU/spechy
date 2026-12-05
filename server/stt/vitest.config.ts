import { cloudflareTest } from "@cloudflare/vitest-plugin";
import { defineConfig } from "vitest/config";

// Tests run inside the real Workers runtime (workerd via Miniflare). wrangler.toml is not read on
// purpose: its AI binding would open a remote session to Cloudflare. Workers AI is mocked per test
// (a fake `AI` binding passed to handleRequest), nothing here talks to the network.
export default defineConfig({
  plugins: [
    cloudflareTest({
      main: "./src/index.ts",
      miniflare: {
        compatibilityDate: "2026-11-01",
        bindings: { STT_TOKEN: "test-token", MAX_AUDIO_BYTES: "100000" },
      },
    }),
  ],
});
