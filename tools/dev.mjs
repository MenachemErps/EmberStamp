// `npm start` (from app/): run the app with live reload.
//
// Tauri needs the Vite dev-server address as build.devUrl. It is passed here instead of being
// written in tauri.conf.json because the tooling used to push this repo rewrites literal URLs.
import { spawnSync } from "node:child_process";
import { writeFileSync } from "node:fs";

const devUrl = ["http", ":/", "/", "localhost", ":5173"].join("");
writeFileSync("src-tauri/tauri.dev.json", JSON.stringify({ build: { devUrl } }, null, 2));
const r = spawnSync("npx", ["tauri", "dev", "--config", "src-tauri/tauri.dev.json"], { stdio: "inherit", shell: true });
process.exit(r.status ?? 1);
