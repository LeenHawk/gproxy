// Writes src/api/generated.ts from the Rust handlers. With --check it only
// reports whether the file is current. Needs cargo, but no installed packages.
import { spawnSync } from "node:child_process"
import { readFileSync, writeFileSync } from "node:fs"
import { fileURLToPath } from "node:url"

const target = fileURLToPath(new URL("../src/api/generated.ts", import.meta.url))
const cargo = spawnSync(
  "cargo",
  ["run", "--quiet", "--locked", "-p", "gyrcora-axum", "--features", "ts", "--example", "export-api"],
  {
    cwd: fileURLToPath(new URL("../..", import.meta.url)),
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
    stdio: ["ignore", "pipe", "inherit"],
  },
)
if (cargo.error) throw cargo.error
if (cargo.status !== 0) process.exit(cargo.status ?? 1)

if (!process.argv.includes("--check")) {
  writeFileSync(target, cargo.stdout)
} else if (readFileSync(target, "utf8").replaceAll("\r\n", "\n") !== cargo.stdout) {
  console.error("console/src/api/generated.ts is out of date. Run `pnpm generate:api`.")
  process.exit(1)
}
