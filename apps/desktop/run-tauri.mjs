import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const desktopDir = path.dirname(fileURLToPath(import.meta.url));
const tauriCli = path.join(desktopDir, "ui", "node_modules", "@tauri-apps", "cli", "tauri.js");
const args = process.argv.slice(2);

const result = spawnSync(process.execPath, [tauriCli, ...args], {
  cwd: desktopDir,
  stdio: "inherit",
});

if (result.error) {
  console.error(result.error.message);
  process.exit(1);
}

process.exit(result.status ?? 1);
