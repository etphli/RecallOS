// Builds the desktop UI in browser mode into site/demo/. Without the Tauri shell it
// always opens the fictional sample workspace, so nothing private can ship here.
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import path from "node:path";

const site = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const desktop = path.join(site, "..", "apps", "desktop");
execFileSync("npx", ["vite", "build", "--outDir", path.join(site, "demo"), "--emptyOutDir"], { cwd: desktop, stdio: "inherit" });
console.log("Demo written to site/demo/");
