# Repository guidelines

## Scope and architecture

GoldPrice contains a Tauri 2 / Vue desktop client with synthetic local fixtures. Keep native access in `src/runtime.js`, accounting in `src-tauri/src/model.rs`, and validated atomic writes in `src-tauri/src/desktop_state.rs`.

- `src/`: manager, bubble, charts, warehouse, notifications and optional AI UI.
- `src-tauri/src/`: window lifecycle, tray, platform integration and persistence.
- `src-tauri/src/ai/`: bounded analysis orchestration, facts, policy and structured parsing.
- `docs/`: user, architecture and deployment documentation.
- `scripts/`: checks, versioning and experimental Windows 7 builds.

## Public-source boundary

Never commit real service endpoints, credentials, signing material, personal files, user state, logs, generated market data, dependency directories, downloaded runtimes or build outputs. Keep `src/config.js`, `.env`, and `tauri.*.local.json` ignored. Track dependency lockfiles and sanitized examples. Preserve third-party licenses and attribution.

The public build has no configured updater, signing public key, production backend or AI credentials. Do not introduce a production default. Configure deployments using ignored local overrides documented in `docs/updater-release.md`.

## Development

```powershell
npm ci
Copy-Item src/config.example.js src/config.js
npm run dev
```

Use Node.js 22+, Rust stable, Windows C++ build tools and WebView2. Modern Windows is the primary target; experimental Windows 7 support uses separate scripts and is not upstream Tauri support.

## Boundaries to preserve

- `/fields` -> `/stream` -> manager snapshot -> bubble render.
- Chart HTTP requests continue through Tauri HTTP.
- Warehouse writes remain validated, backed up and atomic; keep the net-investment cost model.
- Never delete legacy WebView or warehouse data during migration.
- Bubble settings propagate through existing events and resize handling.
- Only the official Tauri updater verifies/installs configured updates. No separate announcement APIs.
- Update notes scroll inside their fixed block; avoid nested modal scrolling.
- AI is opt-in and uses the user's endpoint/model. Never make paid calls in tests.
- Keep networking off the UI thread and model text out of HTML rendering.

## Style and logging

Use native Vite ES modules, explicit imports/exports, Vue/TDesign patterns and DOM event binding. Use two-space indentation in JS/Vue/HTML/CSS, `cargo fmt` for Rust and platform conventions for auxiliary scripts. Prefer `appendClientLog` / `append_client_log` with structured module/event names; never log secrets or noisy per-tick output.

## Validation

```powershell
npm run frontend:build
cargo fmt --manifest-path src-tauri/Cargo.toml --check
npm run check
npm test
node --test scripts/tests/*.test.mjs
python scripts/check-public-source.py
```

Desktop/runtime changes also require `npm run dev` and relevant smoke checks: startup/EULA/theme/navigation, SSE reconnect, bubble refresh, warehouse accounting, chart ranges, disabled/configured updater state, ticket flow and AI cancellation/partial results. Use isolated data directories and local fixtures.

## Collaboration

Keep commits focused and describe behavior plus validation. `main` is the sole maintained upstream branch; submit changes through a fork and pull request. No generated co-author trailers. See `CONTRIBUTING.md` and `SECURITY.md`.

Collectors, scraping programs, private service implementations and real deployment APIs are intentionally excluded. Document generic integration requirements without importing private backend code.
