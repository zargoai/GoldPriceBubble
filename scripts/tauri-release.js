const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

// Retain existing release-shell variable names while using Tauri 2 signing.
const env = { ...process.env };
const key = env.TAURI_SIGNING_PRIVATE_KEY || env.TAURI_PRIVATE_KEY;
if (!key) {
  process.stderr.write('Set TAURI_SIGNING_PRIVATE_KEY or TAURI_PRIVATE_KEY before a signed release build.\n');
  process.exit(1);
}
env.TAURI_SIGNING_PRIVATE_KEY = fs.existsSync(key) ? fs.readFileSync(key, 'utf8') : key;
env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD ??= env.TAURI_KEY_PASSWORD || '';
const cli = path.resolve(__dirname, '../node_modules/@tauri-apps/cli/tauri.js');
const result = spawnSync(process.execPath, [cli, 'build', ...process.argv.slice(2)], {
  cwd: path.resolve(__dirname, '..'), env, stdio: 'inherit', windowsHide: true,
});
if (result.error) process.stderr.write(`${result.error.message}\n`);
process.exit(result.status ?? 1);
