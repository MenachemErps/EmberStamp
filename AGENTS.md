# Notes for agents and contributors

Read this whole file before you change anything. It says what RetroDate is, how it is put together, **why** it is put together that way, and what to keep in mind. The README is for users; this is for whoever builds. When this file and the code disagree, the code (especially each module's header comment) is right - then fix this file.

**The program used to be called Emberstamp** (renamed in December 2026). Section 5 says what kept the old name, what still recognises it, and why. Do not "finish the rename" by changing the things listed there without reading it.

## 0. The one-paragraph version

RetroDate is a Windows desktop program that reads the orange date stamp on scanned film prints and writes the real date into dated copies. An engine in Rust (`crates/ember-core`) finds the stamp and reads it with two readers (an older seven-segment template reader and a small trained network), a Tauri 2 backend (`app/src-tauri`, the Rust package `retrodate`) runs scans, the AI helper, saving and teaching, and a Material 3 frontend (`app/src`, Lit + Material Web) is the window. The owner reviews every unsure photo by hand, so the program's job is to be **right when it says it is sure, honest when it is not, and never to lose or change a photo or a decision of the owner's**. Two trained models (the **reader** and the **finder**) can be taught from the owner's own confirmed photos inside the app, and the owner's review work is remembered between scans.

## 1. How to work with the owner

These come from what the owner has asked for, repeatedly:

* **Say exactly what is true.** Distinguish *written*, *pushed*, *compiled by CI*, *tests run*, *tried on real scans*, *merged*. Never say something is fixed, tested or verified unless that status has actually been confirmed. Correct earlier mistakes plainly.
* **New features are optional and off by default; existing behaviour is preserved** unless the owner chooses otherwise. Never replace or damage an existing working model, photo, or setting. The built-in models are always the default and the fallback. (The one feature that is on by default, remembering review work, was the owner's explicit choice - "ask each time, with an off option".)
* **Complete a multi-part task before reporting back.** Do not stop after each small step. When asked for an explanation or an opinion, answer that - do not start changing code.
* **Do not wait for builds.** The owner has said waiting for CI is pointless: push, open the pull request, and carry on; read the result when it is there and the owner reports a failure.
* **Explain in plain language, with the correct term.** The owner is learning the machine-learning side (reader vs finder, fine-tuning vs from scratch, loss, held-out score). Name the real thing and say what it is.
* **Give exact commands and few steps** when asking the owner to do something. Do not give a path as an example that looks like a real one.
* The owner has a Windows PC (a Dell OptiPlex; check whether it has an NVIDIA card before promising GPU speed - the finder teaching run now says which device it uses), runs the training scripts themselves and pastes the output back.
* **Decided against (do not re-propose): saving file dates in the local time zone.** It needs a `chrono` build feature for a cosmetic gain. Dates before 1970 and the EXIF/XMP corner cases are also left as they are unless the owner asks.
* **The owner has an old, unrelated repository called `retrodate_v2`.** Ignore it; it is not this project.

## 2. The map

```
crates/ember-core/            ENGINE. No UI, no network, no Tauri. `cargo test -p ember-core --release`. KEPT ITS OLD NAME (section 5).
  build.rs                    bundles assets/stampnet.bin, stampnet_check.bin, finder.onnx (a missing one is embedded empty; the engine copes)
  assets/                     the reader's weights (checked in); the finder is added by the build (models/finder.onnx if present, else downloaded)
  src/engine.rs               THE PIPELINE AND THE VERDICT. Read its header before touching anything else.
  src/model.rs                plain data types shared with the app and the frontend (Reading, Analysis, EngineOptions, Rect, Corner...)
  src/layout.rs               print edges and the (usually four) search windows, each with the turn that makes its text upright
  src/stamp_map.rs            per-pixel "glowing ink" score + morphological top-hat; binarize
  src/line_finder.rs          ink -> glyphs -> stamp-shaped rows
  src/sevenseg.rs, dots.rs    the older reader: deslant, cut characters, match seven-segment / dot-matrix templates
  src/stampnet.rs             the trained reader (CRNN + CTC + prefix beam search); built-in or an installed override
  src/finder.rs               the stamp finder (YOLO exported to ONNX, run with `tract`); built-in or an installed override
  src/date_parse.rs           text -> dates (+ the ORDER PENALTY), year range as a hard limit, out_of_range()
  src/constrain.rs            what to do when the reader's top text is not a usable date (uses neighbour hints)
  src/spot.rs                 remembered stamp spots (where the camera prints the date), read hard first
  src/boost.rs, enhance.rs    extra reads and the optional brightened read
  src/exif.rs, export.rs      writing the date into JPEG/PNG, saving copies, backups (.retrodate-backups; the old .emberstamp-backups still counts), keeping/replacing the orientation tag
  src/learn/                  teaching the reader in-app: data (labels.csv, held-out split), train, nn, ctc, optim, rng, augment,
                              reader (Params), registry (saved readers, atomic_write), bundled, library (counts), boxes (boxes.csv for the finder)
  src/diag.rs                 per-photo notes the log shows (thread-local; take() after each photo) AND the engine's reason a photo
                              is "check" (set_verdict / take_verdict, kept at any log level - see section 4)
  tests/synthetic_scans.rs    drawn scans in 4 orientations: >= 6/8 right and NONE wrong while marked Read
app/src-tauri/                BACKEND (Tauri 2). The Rust package is `retrodate`: `cargo test -p retrodate --release`
  src/main.rs                 registers every command; first copies the old Emberstamp data (once), then applies the saved reader, finder and the review-work switch at start-up
  src/state.rs                AppState: settings, spots, records (the photo list), scanning/cancel flags, image cache.
                              EVERY change to a photo goes through update_record / update_record_if (see section 5)
  src/commands/               THIN. Unpack arguments, call services. Slow work goes through `commands::blocking`.
    library.rs                start_scan (async), cancel_scan, get_records (async), clear_records
    review.rs                 photo_preview, stamp_views, read_area/read_corner/read_enhanced, ai_read, set_date, confirm, confirm_agreeing,
                              reread_with_neighbors, set_rotation, auto_rotate(_all)
    export.rs                 export_photos (runs in a thread, emits progress), reveal. Holds the EXPORTING flag.
    settings.rs, spots.rs     settings, log, marks/training info; remembered spots
    teach.rs, finder.rs, crops.rs, work.rs   teaching the reader, teaching the finder, the "need a quick look" list, saved review work
  src/services/               THE WORK
    scanner.rs                list images (skips backups and output folders under either name), read them in parallel, batch AI requests, emit scan-* events;
                              gives each "check" photo its `why` (why_for)
    decide.rs                 combine stamp reader + AI into date/source/status (never touches Confirmed/Skipped)
    consensus.rs              neighbouring photos: support, suggestions, second pass with hints, "eligible to confirm"
    ai/                       gemini.rs, openrouter.rs, orient.rs (auto-rotate), mod.rs (prompt, batching, splitting on rejection)
    training.rs               saves crops + boxes when a date is confirmed; the "need a quick look" logic
    teach.rs                  runs the in-app reader training in a thread; saved readers, undo, export of weights
    finder_teach.rs           runs tools/finder/teach_finder.py with the PC's Python; saved finders; remembers progress for the window
    saved_work.rs             remembers the owner's decisions per photo (work.jsonl) and offers them back after a scan
    migrate.rs                the one-time COPY of the old Emberstamp data folder into RetroDate's (section 5)
    marks.rs                  marks.jsonl: every box the user drew and every date confirmed
    settings_store.rs         settings.json (atomic write, bad file kept aside, values sanitized)
    preview.rs, logger.rs     data-URL images; the log file (logs/retrodate.log)
app/src/                      FRONTEND (Lit, no decorators)
  app-shell.ts                the nav rail + the current page + the toast host + the "bring your work back?" box; defines the root element <retro-app> (index.html uses it - they change together)
  pages/                      scan-page, review-page, export-page ("Save"), settings-page
  components/                 nav-rail, photo-stage, stamp-panel (shows the readings and the "why it is waiting" line), status-chip,
                              toast-host, teach-card, finder-card, crop-check, work-card, work-offer
  services/                   api.ts (the ONLY door to Rust, with finder-api.ts, crop-api.ts, work-api.ts), types.ts, dates.ts, blobs.ts
  state/store.ts              one small observable store
  theme/                      theme.ts (M3 palette from a seed), shared-styles.ts (layout, typescale), tokens.css
tools/                        stampnet/ (synth.py, train.py), finder/ (export_finder.py, teach_finder.py), make_icon.py, dev.mjs
docs/                         ALGORITHM.md, FINDER.md, THIRD-PARTY.md
.github/workflows/build.yml          CI: build, test, release, lock files (section 9)
.github/workflows/train-reader.yml   CI: retrains the base reader and COMMITS it to the branch - read the warning in section 9 first
.gitignore                           build output, node_modules, generated icons, the downloaded finder (Cargo.lock and package-lock.json are NOT ignored)
```

## 3. What happens when a folder is read

`start_scan` (async, off the window thread) checks nothing else is running (a save, reader teaching, finder teaching), stores `last_folder`, then `scanner::start`: it lists images (`list_images` skips any folder whose own **name** contains `.retrodate-` or `.emberstamp-` and any folder holding a `.retrodate-output` or `.emberstamp-output` marker file), replaces `state.records` with fresh `PhotoRecord`s, clears the image cache, takes **one settings snapshot for the whole scan**, and spawns a thread. The thread reads photos in a rayon pool (all cores but one), each `analyse` calling `ember_core::analyze_image_ex` and then `decide::apply`; photos that want the AI are queued and sent `batch_size` at a time. Right after the engine returns, on the same worker thread, `analyse` takes the engine's notes (`diag::take`) and its reason the photo is "check" (`diag::take_verdict`), and `why_for` turns that into `PhotoRecord.why`. Events to the window: `scan-started`, `scan-item` (a whole `PhotoRecord`), `scan-progress`, `scan-finished` (`{done, total, cancelled}`). After the pool, `consensus::after_scan` runs the neighbour pass. `state.scanning` is the "busy" flag other commands check. When `scan-finished` arrives (not cancelled), the `work-offer` component asks `work_check`: if remembered decisions match photos in the new list it shows the "bring it back?" box.

A `PhotoRecord` is identified by its **index** in `state.records` - and a new folder replaces the whole list. So anything slow that writes back later must use `AppState::update_record_if(id, path, ..)` (writes only if photo `id` is still that file), never bare `update_record`. This was a real bug class; keep it fixed. The window empties its own copy of the list when a read starts (reading the same folder again gives the same paths, so a path check alone cannot tell last time's records from this time's).

## 4. The engine's rules (engine.rs header is the authority)

* **The stamp faces outward from the nearest print edge.** That is how the four windows are cut and the only way up anything is read. A box is never turned round to find a date; an upside-down or sideways stamp is not read (the trained reader was taught to say "nothing" for those).
* **A box the user draws is searched much harder** (several digit sizes, looser thresholds, the whole box as one row, the trained reader on the whole box) and its best reading is returned even when faint.
* **The finder only helps; it never hides a reading.** It adds a bonus to readings inside its box, and its box is read as hard as a drawn box. A reading from its box is only *Read* when the trained reader made it (CI run #20: the older reader read a yellow stamp as `'00 6 6` from the finder's box and marked it ok).
* **The second look and the strip search produce *Check* only, never *Read*.** They have no glow measure.
* **The trained reader has the last word on a row** (`net_judge`); if it sees no date, the older reader's date is kept at half confidence.
* **A date the reader is nearly blind to (confidence < 0.10) is kept as text but not offered as a date.**
* **Rows of only 1s and 7s have their confidence cut to 30%** (blinds, fences, the scanner's edge line).
* **"Read" (ok) needs all seven rules** in the README's *Why a clear stamp can still need a look*. They are implemented in `engine::why_not_ok`, which also produces the sentence in the log's `verdict:` line and in Review's "why it is waiting for you" line. When you change a rule, change `why_not_ok`, the list in the engine header, the README list, and the tests (`finish_why`, `order_settled`) together.
* **The reason is shown only when it is true.** `analyze_image` records the sentence with `diag::set_verdict`, tagged with a key of the reading it is about (`diag::reading_key`: its text and its box). A remembered spot, the second-chance search (`boost`) and the brightened read can each replace the best reading AFTER the engine judged it, so `scanner::why_for` shows the engine's sentence only when its key matches the reading that ended up best; otherwise it shows `EXTRA_SEARCH_WHY` (a general, true sentence: a date found by an extra search always waits for you). `AppState::update_record*` drops a photo's `why` when a later change replaces the reading it explains without setting a new reason. Do not add a field to `Analysis` for this: `boost.rs`'s tests build an `Analysis { ... }` by hand and would stop compiling.
* **Strength (glow) is measured against the brightest row that read as a date**, not any row. (Before, a bright shirt that read as nothing made a clear stamp "faint".)
* **Order is "settled"** when the penalty is 0, or when the digits can make only one date (`alternatives` empty), the text is exactly three groups, and the penalty is at most 2. `date_parse` penalties: year-last with an apostrophe prefers MDY (0), then DMY (1); year-first prefers YMD (0); no apostrophe is 0 only for YMD. The year range is a hard limit: a date outside it is not a date.
* **Never loosen `tests/synthetic_scans.rs`'s "no wrong date marked Read".** If a change makes it fail, the change is wrong, not the test.

## 5. Decisions and why (so you do not undo them by accident)

* **The rename (Emberstamp -> RetroDate), and what it deliberately did NOT change.**
  * *Renamed:* the product and window name, the installer and portable file names, the Rust package `retrodate` (`cargo test -p retrodate`), the npm package `retrodate-ui`, the root element `<retro-app>`, the CI artifact (`retrodate-windows`) and release names, the log file (`logs/retrodate.log`), the text in the window, the name sent to OpenRouter (`X-Title`), the marker `.retrodate-output`, the backup folder `.retrodate-backups` and the temporary-file suffix `.retrodate-tmp`.
  * *Kept: the engine crate and its folder, `ember-core` / `crates/ember-core`.* Moving a folder that holds a binary model needs a real `git mv`, which the push tool cannot do; nothing the user sees says `ember-core`. Rename it later with real git (`git mv crates/ember-core crates/retro-core`, then every `ember-core` / `ember_core` in the manifests and `use` lines) only if the owner asks.
  * *Kept: `tools/stampnet/**` and `train-reader.yml`.* Any change there on a branch starts the retraining workflow (section 9). They do not mention the old name.
  * *Kept: the GitHub repository's name.* Only the owner can rename it (Settings > General); the old address redirects.
  * *Old names are still RECOGNISED, never written:* `.emberstamp-output` (a folder holding it is skipped when scanning), anything with `.emberstamp-` in its name (a scan skips it), and `.emberstamp-backups` (a backup there still counts as the first, true original, so saving over a photo again never replaces the real original with an already-dated file - `export::OLD_BACKUP_DIR`). Do not remove these; people have such folders on disk.
  * *The data folder.* The app keeps its settings, taught readers/finders, remembered work and stamp pictures in a folder named after its bundle identifier, which changed (`io.github.tomtechch.emberstamp` -> `io.github.menachemerps.retrodate`). **`services/migrate.rs` copies the old folder across ONCE, on the first start,** whenever the new folder holds nothing of its own (it is missing, empty, or holds only an empty `logs` folder - `fs::remove_dir` only ever removes an EMPTY folder, so nothing can be lost) and the old one exists. A new folder with anything in it - a settings file, a log with text - is never touched, so a later start cannot overwrite what the new program saved. It is a COPY (the old folder is left as it was), built in `<new>.copying` and renamed into place (an interrupted copy leaves nothing half-filled), skips folders called `run` (the finder's rebuilt working set), and rewrites any full path into the old folder in every `.json`, `.txt`, `.csv` and `.jsonl` file of the copy, at any depth (never in weights, models or pictures). Never turn it into a move, and never let it overwrite a folder that holds data.
  * *Leftovers by design:* the lock files may still say `emberstamp` (cargo and npm rewrite them on their own; the CI job that commits lock files never touches one that is already there); `.emberstamp-tmp` is still the suffix of temporary CONFIG files written by `registry::atomic_write` (the scanner skips both suffixes); the `ember-` prefixes of test folders; a few comments in files that were not otherwise touched. The whole repository was searched for the old name once with a throwaway workflow (`git grep`), because the code search of the push tool returns nothing here; that is the way to do it again.
* **Originals are never changed unless the user chooses *change the originals*, and then a backup of the first, true original is made and verified first and never overwritten.** A copy is never written over its own source, however the folder is spelled (the check compares real files), and two photos with the same name never share one output file. A photo the user did not turn keeps the orientation tag it had; a photo whose picture was turned drops it (or the turn would apply twice).
* **The user's decisions beat the program's.** A date the user typed or confirmed (`Confirmed`/`Skipped`) is never changed by a scan, a re-read, the AI, the neighbours, a corner click, auto-rotate, or *bringing saved work back* - even if the slow job finishes *after* the user pressed Enter (`keep_decision`). A box the user draws, or a brightened read the user asks for, may re-read a decided photo (they asked), but not overrule a decision made while it ran.
* **The user's review work is remembered, and offered back, never forced.** `services/saved_work.rs` writes a line to `work.jsonl` whenever a photo's *decision* (confirmed date, skipped, a turn the user made) changes. The hook is **in `AppState::update_record` / `update_record_if`** - every change to a photo goes through them, so no command has to remember to save, and a change that is not a decision (a reading, an export, a fresh scan's own update) writes nothing. After a scan the window asks `work_check`; only on the user's yes does `work_restore` apply it, skipping any photo already decided this session and any file whose size or modified time changed. A restored date keeps its source (`Stamp`) when it is the date the reader also read, exactly as confirming does, so "Learn from my confirmed photos" still counts it. The choice was **"ask each time, with an off option"** (`work_mode.txt`, Settings > Your work). **If you add a new way to change a photo's decision, route it through `update_record*` and it is remembered for free; if you bypass them it will not be.**
* **"Confirm all that agree" and every neighbour feature only act on the user's say-so.** Nothing confirms a date by itself.
* **The built-in reader and finder are the default and the fallback.** A taught one is installed only after it loads and runs a blank probe; one that fails at start-up is dropped for the built-in; an own finder that fails on a photo falls back to the built-in for that photo; the built-in finder is not even loaded into memory while an own one works.
* **A taught model replaces the one in use only if it is clearly better on photos it never practised on** (reader: held-out stamps, fixed vs broken; finder: mAP and the program's own recall/extra-box counts), the old one is kept, Undo is one click.
* **Teaching the finder fine-tunes Will Pike's model; it never trains from scratch.** The first run downloads his `best.pt` and continues from it at a small learning rate (AdamW, `lr0=0.0005`, no mirroring or tilting); later runs carry on from the owner's own weights when they were kept, or from his again when the owner turns on *Start again from Will Pike's finder*. The owner specifically asked for this ("fine tune Will's"): do not change it to a from-scratch run.
* **Held-out photos are chosen by a fixed formula on the file name** (FNV-1a of the lower-cased file name, mod 5), the same for the reader and the finder (`learn::data::is_held_out`, mirrored in `teach_finder.py`), so adding photos never moves one across and the two never disagree. The finder script also takes about one in seven of the rest as a *tuning* set (to pick the round); the test set is only used for the final score.
* **Training data trusts a label only when it is safe to** (`training.rs`): the reader's own text if it matches the confirmed date; a box the user drew is trusted even if the reader misread it *when the reader's text has the shape of a stamp* (so the layout - zero-padding, order - can be copied), else it waits with a `?`; anything else waits with a `?`. Rows with `?` are not trained on until the user looks (Settings > Teaching > step 1). `Corner::Custom` is **not** "the user drew it": the engine gives boxes the *finder* located the same corner. Use `marks.jsonl` (`services/marks.rs`) to know who drew a box.
* **The reader is trained in Rust, the finder is trained in Python.** The program has no machine-learning library, so reader teaching is a hand-written CTC trainer (`learn/`); the finder is a YOLO network, so teaching it runs `tools/finder/teach_finder.py` with the PC's Python. The script is embedded in the program (`include_str!`) so it always matches the version. It says which device it uses and warns when an NVIDIA card is present but the installed PyTorch cannot use it (the usual Windows case: a plain `pip install` gets the processor-only build).
* **Auto-rotate may send a small copy of the whole photo to the AI** (when a key is set); this is the one feature that does, it is a setting (`ai.rotate_with_ai`, default on), and Review has the switch. Everything else the AI sees is stamp crops.
* **Keys are never logged and never in a URL** (Gemini sends `x-goog-api-key`, OpenRouter a bearer header); they reach disk only with *Remember keys*.
* **Many small, honest messages.** Every refusal says what to do. A photo the AI was not asked about says why (call limit reached, scan stopped).

## 6. Persistence (the config folder)

The config folder is `%APPDATA%\io.github.menachemerps.retrodate` on Windows (the old program's was `...\io.github.tomtechch.emberstamp`; see section 5 for the one-time copy).

| File | What | Notes |
|---|---|---|
| `settings.json` | all settings | written through a temp file; an unreadable one is renamed `settings.json.bad-<time>`; `save_settings` keeps the backend's `last_folder`/`recursive` and `engine.spots`; values are sanitized |
| `spots.json` | remembered stamp spots | own file on purpose: the settings screen saves its whole (possibly older) copy |
| `marks.jsonl` | one JSON line per box drawn (`"t":"mark"`) and per date confirmed (`"t":"date"`) | where on which scan, no pictures; the latest line per photo wins |
| `work.jsonl` | the user's review decisions: `{p, size, mtime, status, date, rotation}` per change | `p` = lower-cased forward-slash path; `status` is `confirmed`/`skipped`/null; `rotation` only when the user turned it; newest line per photo wins; append-only, compacted atomically when it holds more than twice what it needs |
| `work_mode.txt` | `off` or `ask` | absent = ask. `off` stops remembering AND offering; what was kept stays until *Forget* |
| `logs/retrodate.log` (+ `retrodate.old.log`) | the log | off by default; 8 MB then rotated |
| `learn/` | taught readers (`registry`), `folders.txt` (extra labelled folders), `active` | last eight readers kept |
| `finder/` | `<id>.onnx`, `<id>.pt`, `<id>.json`, `active.txt`, `teach_finder.py`, `run/` | last five finders kept |
| `teaching/` (default) | `labels.csv`, `boxes.csv`, `crops/` | `labels.csv`: `image,text,photo,date,how` (older files have `file,typed`; the first two columns are what matter). `how` is `read`, `marked`, `enhanced`, `checked`, or (left out of training) `loose`/`check`; a text starting with `?` waits for a look. `boxes.csv`: `photo,width,height,x,y,w,h,rotation,how,date` in the photo's own pixels |
| `.retrodate-backups/` | beside the photos | backups made before *change the originals* (the old `.emberstamp-backups/` still counts) |
| `.retrodate-output` | in an output folder | marker: a scan of a folder above it skips it (the old `.emberstamp-output` still counts) |

All files are written atomically (temp + rename, the temporary name is the whole file name plus `.emberstamp-tmp` for config files and `.retrodate-tmp` for exported photos) or only appended to - keep it that way. Reading a CSV or JSONL never fails the app: bad rows are skipped.

## 7. The frontend and the design

* **Stack:** Lit with `static properties` + `declare` fields set in the constructor (**no decorators**; `useDefineForClassFields` is off); Material Web (`md-*`) components; TypeScript checked in CI with `tsc --noEmit`.
* **The root element is `<retro-app>`** (`app-shell.ts` defines it, `index.html` uses it): rename one and the window is blank, so they always change together.
* **Never name a method like an `HTMLElement` member** (`remove`, `click`, `focus`, `hidden`, `title`...): it breaks the type check (`remove` did, in `crop-check.ts`).
* **One door to Rust:** `services/api.ts` (and `finder-api.ts`, `crop-api.ts`, `work-api.ts`, which exist to keep that file small). Types mirror the Rust structs one for one, in **camelCase** (`#[serde(rename_all = "camelCase")]`); when a struct in `model.rs`, `state.rs`, `settings_store.rs`, `finder_teach.rs`, `training.rs`, `saved_work.rs` changes, update `types.ts` / the bridge file **in the same commit**. (One exception: `PhotoRecord.why` is read in `stamp-panel.ts` through a cast, so `types.ts` was not changed; add it there properly the next time that file is touched.)
* **Events** from Rust: `scan-started|item|progress|finished`, `export-progress|finished`, `teach-progress|finished`, `finder-progress|finished`, `training-error`. A Settings card is destroyed when you leave the page, so anything long-running must **keep its own state in Rust** and let the card ask for it on return (the finder does: `status.progress` / `status.lastFinished`). Something that must react whichever page is showing (the "bring your work back?" box) lives in `app-shell.ts` instead.
* **Images** arrive as base64 `data:` URLs; turn them into `blob:` URLs with `blobs.ts` and `revokeUrl` the old one, or the window leaks memory when paging through hundreds of photos.
* **Material 3.** Colours come only from `--md-sys-color-*` (set by `theme/theme.ts` from a seed colour; the user picks the seed, light/dark/system). Type, shape and motion come from `theme/tokens.css` and `theme/shared-styles.ts` (`layout`, `typescale`). Use a Material Web component where one exists. Cards are `.card`; inside them a `.block` (surface container, large corner) holds one idea; progress is a stage list + a bar + a Stop button; results say what happened and offer Undo/Close.
* **Layout:** a navigation rail (Scan, Review, Save, Settings) and one page at a time. **Settings is one column** (max 820 px) with a jump bar and section headings in this order: *Reading* (Stamp spots; Reading the stamp), *Your work* (Remember my review work), *Teaching* (How teaching works; 1 Your confirmed stamps; 2 Teach the reader; 3 Teach the stamp finder), *AI helper*, *Appearance*, *Troubleshooting* (last). Teaching is numbered because step 1 feeds 2 and 3; the one switch for keeping pictures lives in step 1 only.
* **Wording:** plain, second person, no jargon without a gloss ("the reader reads the digits; the finder says where the stamp is"). A disabled button always has the reason beside it (the Save page greys out *File names* and *A folder per year* while changing the originals, and says why).
* **Keyboard first** in Review (see the README). Do not take a key away.
* **Accessibility basics:** labels on every control, `aria-live="polite"` on progress, visible focus.

## 8. The AI helper

Gemini or OpenRouter, user-chosen, off by default (`ai.mode` off / when unsure / every photo). Crops only, several photos per request (`MAX_IMAGES` 16 per request; a rejected request is split in half and retried, down to one photo with fewer crops). The reply must be a JSON array, one object per photo; a `?` in the text means no date; the app parses the text itself and uses the model's date only to settle a day/month tie. A date only the AI read waits for review unless *Trust AI-only dates*. `ai.max_calls` caps requests per scan; a request counts only if it is really sent. The log never contains keys.

## 9. CI, tests, and the honest limits

`.github/workflows/build.yml`: **finder** (use `models/finder.onnx` if committed, else download Will Pike's and export to ONNX; cached) -> **engine** (Linux: `cargo test -p ember-core --release`) and **app** (Windows: `npm install`, `npx tsc --noEmit`, icons, `tauri build`, then the app crate's own tests (`cargo test -p retrodate`) as an *informational* step, then the exact library versions it used are uploaded as the `lockfiles` artifact; the program goes up as the `retrodate-windows` artifact) -> **release** (only on `main`, only if all passed; tag `v0.1.<run>`, titled "RetroDate 0.1.<run>") and **lockfiles** (also only on `main`, only after the same three passed: when `Cargo.lock` / `app/package-lock.json` are missing from the repository, commits the ones that build used, once, as `github-actions[bot]`; it never changes a lock file that is already there, it is a separate job with `continue-on-error`, `release` does not depend on it, and its commit does not start another build). Docs-only changes (`*.md`, `docs/`) do not trigger a build on a push to `main`; on a pull request every push re-runs the build (and cancels the one running). On a pull request a failing job posts its error as a comment - **a pull request with no such comment and green jobs passed everything, including the app crate's own tests** (the informational step posts a comment only when it fails; it did once, for a test of mine that miscounted). **Read the comment's date**: a comment from an earlier run stays on the pull request after you push a fix.

**WARNING - `.github/workflows/train-reader.yml` retrains the bundled reader and commits it.** It runs on every push to a branch other than `main` that changes anything under `tools/stampnet/**` (or the workflow file itself), and by hand. It trains the reader **from scratch on generated stamps** (about an hour on CI; no real photos) and **commits the new `stampnet.bin`, `stampnet_check.bin` and `stampnet.txt` onto that branch**, then starts the build there. Merging such a branch replaces the reader bundled in `main` with a synthetic-only one. So: do not touch `tools/stampnet/**` on a branch unless you mean to retrain; never merge a branch that carries a `Stamp reader: trained model` commit unless the owner asked for it; and if a small change there is needed (for example `train.py`), ask the owner how to land it. (`main` is ignored by this workflow, and markdown, `docs/`, `tools/finder/` and the app do not match its filter.) Separately, `train.py` writes its files *before* it compares the accuracy with `--min-accuracy`, so a local run that fails still leaves files in `--out` - delete them. In CI that is harmless: a failed Train step stops the workflow before the commit step.

Things that are easy to get wrong:

* **No agent in this environment has a Rust compiler.** Code is written blind and checked by CI. So: keep changes small, reuse existing patterns, check every method name against the file you are calling (`read_rows`, `weight_for` etc. live in `learn/data.rs`), and read the CI comment on the pull request. **A test you write can be the thing that fails** (an exif test wrote to the wrong bytes; a saved-work test counted 304 lines where there were 303): check byte offsets, counts and expected values by hand. Python in `tools/` CAN be run in the sandbox (Pillow and Python 3.12 are there; PyTorch and Ultralytics are not), so test its pure functions before pushing, as was done for `teach_finder.py`.
* **Rust tests share one process and run side by side.** Never change a global in a test (the log level `diag::set_level`, a flag such as `EXPORTING`, an installed reader or finder override) unless you know every other test that reads it. A new test of mine reset the log level to "off" and broke an older one that had just turned it on, on another thread. A test that needs a global value should state the one thing it needs and leave the rest alone (the reason-a-photo-needs-a-look is kept at any level exactly so its test never has to touch the level).
* **The push tool rewrites whole files and mangles literal web addresses** (any scheme-colon-slash-slash-host text becomes a placeholder). Build URLs from parts (`services::ai::endpoint`, `tools/dev.mjs`, the workflow's `TORCH_SCHEME`/`TORCH_HOST`), never put one in a file, and after a push compare the commit's diff against what you meant (only the intended lines should change; re-sending a whole file can re-escape characters such as the ellipsis, so look for that). `GitHubMCP_create_or_update_file` changes one file with its blob SHA and is the safer tool for a one-line change.
* **A pull request stacked on another one does not follow it to `main`.** If #B is based on branch A and #A is merged, #B is NOT retargeted automatically: merging #B then goes into the old branch A, and `main` never gets it (this happened). Change #B's base to `main` first, or base work on `main`.
* **The GitHub connection drops mid-turn and then stays down until the next message.** Over a long session, after bursts of calls (and sometimes after one large read or push) every call started returning `NO CONTENT AVAILABLE` or an empty result, and **waiting - one minute, two, three - did not bring it back within the same turn**. What did bring it back: the owner sending another message (the connection is re-opened at the start of a turn), and searching for the GitHub tools again at the start of the turn (`api_tool_search_tools`; the tool list can also be reset between turns, which shows as "Could not find tool"). So: re-discover the tools first thing in every turn; make **one call at a time**; keep pushes to a few files; ask for less back (`get_commit` with `detail: stats`, directory listings with `fields`); when it drops, do work that does not need GitHub (write and test the next change in the sandbox) and end the turn with a plain list of what landed and what did not. **After a failed call, check whether it landed before sending it again** (`list_commits`, `list_pull_requests`): a call that reported failure had in fact created a pull request (#29), and a retry would have duplicated it. GitHub's published limits (about 80 content-creating requests a minute and 100 concurrent requests) are worth respecting, but they are not proven to be the cause here - the web search that was meant to confirm this failed. Never retry a permission error.
* Python tests: there is no test runner for `tools/`; import the module and test its pure functions.

## 10. Open work (known, not done)

* **Rename leftovers:** the engine crate and folder still say `ember-core` (needs a real `git mv`; section 5 says how), the GitHub repository is still named EmberStamp until the owner renames it, and a few comments in files that were not otherwise touched may still say Emberstamp. None is user-visible. (A user-visible one was found and fixed: the logo's tooltip.)
* **Date-order scoring** for stamps without an apostrophe (`date_parse::order_penalty`) is a heuristic; a regional camera that prints day first with no apostrophe will be *Check*. Do not "fix" it without real scans to measure on.
* **EXIF/XMP:** the old Exif block is replaced whole when a copy is saved (only the date and the orientation are written; camera make, exposure and GPS are not carried over). A PNG with an existing XMP date is not handled in every case.
* **A race** between starting a save and starting a scan is closed for the common case but not for two clicks in the same instant.
* **The finder is the main source of misses.** When it sees no stamp, a correctly read stamp is *Check* (rule 6). Teach it from boxes the user drew.
* **`PhotoRecord.why` is not in `types.ts`** (the stamp panel reads it through a cast). Add `why?: string | null` to the `PhotoRecord` type next time that file is touched.
* **The scanner-bed trim** (`layout::print_rect`) treats any flat, very dark or very bright band along an edge as scanner bed (up to a quarter of each side). A photo with a black or blown-out edge could lose a stamp that sits there. Not changed: the right limit needs real scans to measure.
* **The older reader's confidence is generous.** A clean row scores 85-100% whatever its digits' individual odds, so a clear stamp that scores low is the trained reader being unsure (it was first trained only on generated stamps). Teaching it from the owner's confirmed photos is the remedy, not a lower slider.
* **The reader trainer reports its score on the same held-out stamps it used to pick its best round.** That flatters the before/after a little; the gate's margin (clearly more fixed than broken) is what guards against it. A separate tuning split, as the finder has, would fix it properly.
* **`train.py` writes its files before its accuracy check.** Moving the check first is a six-line change, but it is under `tools/stampnet/**`, so it would start the retraining workflow on its branch (see the warning in section 9); land it together with an intended retrain, or by hand.
* **The webview has no content-security policy** (`app.security.csp` is `null` in `tauri.conf.json`). The risk is low here (no remote content is loaded), but a wrong policy would break the window silently, so it was not changed without being able to see the window.
* **Review coverage.** Every source file in the repository has now been read at least once by an agent that could not run anything; none has been run on real scans. The reading was uneven: the large files (`review-page.ts`, `review.rs`, `teach.rs`, `consensus.rs`, `engine.rs`, `spot.rs`, `boost.rs`, `enhance.rs`) were read in sections and the older reader files (`layout.rs`, `stamp_map.rs`, `line_finder.rs`, `sevenseg.rs`, `dots.rs`) for out-of-range indexing and underflow rather than for accuracy. Read is not the same as run.
* **Nothing has been tried on real scans by an agent.** Anything about real-world accuracy is unmeasured; the reader's reported accuracy is on generated stamps.
* The README's "reader was fine-tuned on real stamps" refers to the owner's own runs; the base weights in `assets/` are what they are - check `stampnet.txt` for what the bundled file says about itself.

## 11. Before you open a pull request

1. Does it keep every rule in section 5? Is anything new **optional and off by default** (unless the owner chose otherwise)?
2. Did you update the Rust struct, `types.ts`/the bridge, and the settings card **together**?
3. Did you add a test next to the code (and one for the failure you fixed), check its expected values by hand, and make sure it does not change a global other tests read?
4. Did you update this file, the README and the module header if a rule changed?
5. Did you diff your push against the base (only intended lines)?
6. Does your branch touch `tools/stampnet/**`? If so, stop and read the warning in section 9.
7. In the pull request, say plainly: what changed, what you **verified** (and how), what you **did not**, and what the owner should try on a real batch.

## 12. Glossary

* **Reader** - the part that reads the digits of a stamp row. Two exist: the older template reader and the trained network ("stampnet"). *Teach the reader* fine-tunes the network.
* **Finder** - the part that says where on the whole scan the stamp is (a YOLO detector). *Teach the stamp finder* fine-tunes it (Will Pike's model, never from scratch).
* **Fine-tuning** - continuing training from existing weights on new data (the program never trains from scratch on the owner's photos). **Held-out** - photos never practised on, used only to test. **Loss** - the number training tries to lower; lower is better but only the held-out score says whether it works.
* **CTC** - the way the reader learns to write a variable-length text from a fixed number of columns (blank, 0-9, apostrophe, space). **Confidence** - the probability the reader gives to all texts meaning the chosen date.
* **Window / corner** - one of the strips along a print edge where a stamp can be. **Spot** - a remembered stamp position on the upright print.
* **Check / Read / Confirmed** - see the README. **Neighbours** - the photos next to one in the list; a roll is mostly shot on a few days.
* **Mark** - a box the user drew round a stamp (`M`). **Marks file** - `marks.jsonl`. **Saved work / review work** - the user's own decisions (confirmed dates, photos left undated, turns) kept in `work.jsonl`. **Why line** - the sentence under the stamp readings in Review saying which rule keeps a photo waiting for the user.
