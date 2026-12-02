// Frontend unit tests: bundles every tests/*.test.ts with esbuild (comes with Vite) into a temp
// folder and runs them on node:test. No test framework needed.
import { build } from "esbuild";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const dir = join(import.meta.dirname, "..", "tests");
const files = readdirSync(dir).filter((f) => f.endsWith(".test.ts"));
const out = mkdtempSync(join(tmpdir(), "spechy-tests-"));
try {
  await build({
    entryPoints: files.map((f) => join(dir, f)),
    outdir: out,
    bundle: true,
    platform: "node",
    format: "esm",
    outExtension: { ".js": ".mjs" },
    define: { "import.meta.env.DEV": "false" },
    logLevel: "warning",
  });
  const run = spawnSync(process.execPath, ["--test", ...readdirSync(out).map((f) => join(out, f))], { stdio: "inherit" });
  process.exitCode = run.status ?? 1;
} finally {
  rmSync(out, { recursive: true, force: true });
}
