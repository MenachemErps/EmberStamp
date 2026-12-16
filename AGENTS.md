# Notes for agents and contributors

## What this is
Emberstamp reads the date stamp on scanned film prints (Windows desktop app). Rust engine in
`crates/ember-core`, Tauri 2 backend in `app/src-tauri`, Material 3 frontend (Lit + `@material/web`)
in `app/src`. The README's *Project layout* lists every module.

## Rules of the road
* **Keep the layers apart.** `ember-core` has no UI, no network, no Tauri. `app/src-tauri/src/commands`
  only unpacks arguments and calls `services`; slow work goes through `commands::blocking` (never on
  the UI thread). The frontend talks to Rust **only** through `app/src/services/api.ts` - and
  `app/src/services/finder-api.ts` for the stamp finder, which is kept in its own file (same rules).
* **Types cross the bridge in camelCase.** When a Rust struct in `model.rs`, `state.rs` or
  `services/settings_store.rs` changes, update `app/src/services/types.ts` in the same commit (the
  finder's own types live in `finder-api.ts` next to `services/finder_teach.rs`).
* **Material 3.** Colours come only from `--md-sys-color-*` (set by `theme/theme.ts` from the seed);
  type, shape and motion from `theme/tokens.css` and `theme/shared-styles.ts`. Use Material Web
  components where one exists; custom pieces (nav rail, stage) follow the M3 specs.
* **Lit without decorators.** Declare reactive fields with `static properties` + `declare` and set
  them in the constructor (`useDefineForClassFields` is off).
* **Honest status.** Say exactly what was done: written, pushed, CI passed, merged, released, tried on
  real scans. A green build is not "works on your photos".
* **Don't burn time re-testing on the user's personal scans.** Use the synthetic tests and unit tests;
  the user tries real batches and reports back.
* **No literal URLs in files.** The push tooling rewrites scheme-colon-slash-slash-host text to
  `<scrubbed-url-domain>`. Build URLs from parts (`services::ai::endpoint`, `tools/dev.mjs`) and
  check pushed files' blob SHAs against local ones.
* **`Corner::Custom` does not mean "you drew it".** The engine gives the boxes the finder located the same corner as boxes
  drawn in Review. To know whether the user drew a box, use `marks.jsonl` (`services/marks.rs`), as `services/training.rs`
  does; never the corner.
* **The built-in stamp finder is always the default.** A finder the user taught is optional, is only
  installed after it loads and runs (`finder::install_override`), and never replaces the built-in one
  for a photo it fails on. See `docs/FINDER.md`.

## Changing the engine
* Each step is one module (see `lib.rs`). Sizes are fractions of the print so any resolution works.
* Add or adjust a test in the same module, and keep `tests/synthetic_scans.rs` passing: it requires
  6/8 drawn scans read right and **no wrong date marked Read**. Never loosen that second rule.
* A reading is `Status::Ok` only via `engine::finish`; anything that adds doubt should push it to `Check`.

## CI (`.github/workflows/build.yml`)
* `engine` (Linux, `cargo test -p ember-core --release`) and `app` (Windows `tauri build`) run in
  parallel; `release` publishes `v0.1.<run>` from `main` only when both pass.
* Docs-only changes (`*.md`, `docs/`) skip the build.
* On a pull request a failing job **posts the error as a PR comment** - read it there.
* Work on a branch, open a PR, merge when green.
* `models/finder.onnx`, when committed, is used as the built-in finder instead of Will Pike's download.

## Local commands
```
cargo test -p ember-core --release
cd app && npm install && npm run icons && npm start
npm run typecheck        # frontend types (the Vite build itself does not type-check)
```
