# Emberstamp

**Reads the orange date stamp burned into old film prints and gives every scan its real date.**

Point it at a folder of scans. It looks where a camera's date back prints the date, reads the
seven-segment digits, shows you anything it is unsure about, and saves dated copies your photo
library will sort correctly. Your originals are never changed unless you ask.

A fresh start after *Retrodate*: a new engine in **Rust**, a **Material 3** interface, and only
well-known methods (see [`docs/ALGORITHM.md`](docs/ALGORITHM.md) for each step and where it comes from).

## Get it (Windows)

Open **Releases** and download the newest:

| File | What it is |
|---|---|
| `Emberstamp_0.1.0_x64-setup.exe` | Installer for your user account (no admin). |
| `Emberstamp-portable.exe` | One file, no install. |

A release is made automatically from every push to `main` - but only after the engine tests have
passed and the Windows build has succeeded. Windows may warn the first time because the program is not
code-signed: **More info -> Run anyway**.

## Using it

1. **Scan** - choose the folder, press *Start reading*. Results appear as each scan finishes.
2. **Review** - everything marked *Check* or *No stamp* is listed first. For each photo you see the
   scan with the four search windows and the stamp it chose, the stamp **enlarged and upright**, what
   the reader (and the AI helper, if on) read, and the four corners side by side.
   * `Enter` confirm - `↑`/`↓` move - start typing digits to enter a date (`1998-07-15`, `7 15 98`, `'98 7 15`)
   * `Ctrl+B` same date as the photo before - `Del` no date - `R` / `Shift+R` turn the photo
   * `M` **mark the stamp**: drag a box round it on the photo and it is read from there
   * click a **corner** to read just that corner - `A` ask the AI helper about this photo
3. **Save** - pick an output folder. The date is written into the file (EXIF `DateTimeOriginal`, for
   JPEG and PNG, without re-compressing the picture) and set as the file's date (noon, one second apart
   per photo so the scan order is kept). Optional: date-first names, a folder per year.
4. **Settings** - window size, digit size, how sure it must be, date order, year range, the AI helper,
   light/dark theme and colour.

### The AI helper (optional, off by default)

Google **Gemini** or **OpenRouter** (any vision model). It is shown **only the four corner strips**,
turned upright and contrast-boosted, stacked into one picture - one call per photo, never the whole
photo. It is asked to answer in JSON and to write `?` for any digit it cannot read; a `?` means no date.
A date only the AI read waits in Review unless you switch on *Trust AI-only dates*. Keys come from
Settings or the `GEMINI_API_KEY` / `OPENROUTER_API_KEY` environment variables; they are only saved to
disk if you switch on *Remember keys on this PC*.

## How it reads a stamp (short version)

1. Trim the flat scanner-bed border to find the print.
2. On a 4x6 print the stamp is a short row **along a long edge near a corner, facing outward**. That
   gives four windows per print, each turned so the text is upright.
3. Score each pixel for "glowing orange ink" (red minus blue, hue check) and keep only stroke-sized
   features with a **morphological top-hat**, so red clothes and walls drop out.
4. Join the LED dashes into digits and the digits into a **row shaped like a date stamp**.
5. Undo italic slant, cut the row into characters, and match each against **seven-segment templates**
   (normalised cross-correlation). A short mark at the top is the year's apostrophe.
6. Parse `'98 7 15`, `7 15 '98`, `15 7 '98` into a real date inside your year range.
7. Mark it *Read* only if it is a valid date, confident, the strongest row, and no other row gives a
   different date that is nearly as good. Everything else is *Check*.

## Project layout

```
crates/ember-core/        the engine (pure Rust, no UI, no network) + its tests
  src/layout.rs           print edges and the four search windows
  src/stamp_map.rs        orange-glow score + top-hat
  src/line_finder.rs      marks -> glyphs -> stamp rows
  src/sevenseg.rs         deslant, segment, template-match digits
  src/date_parse.rs       text -> date
  src/engine.rs           the pipeline and the verdict
  src/exif.rs, export.rs  writing the date into copies
  tests/synthetic_scans.rs  drawn scans in all four orientations
app/src-tauri/            the desktop backend (Tauri 2)
  src/commands/           what the UI can call - thin
  src/services/           scanning jobs, AI helper, previews, settings, decisions
  src/state.rs            what the app holds while it runs
app/src/                  the Material 3 frontend (Lit + Material Web)
  theme/                  M3 colour roles from a seed, type/shape/motion tokens
  services/               typed bridge to Rust (api.ts) and shared types
  state/                  one small observable store
  components/             nav rail, photo stage, stamp panel, chips, snackbars
  pages/                  Scan, Review, Save, Settings
tools/make_icon.py        draws the app icon at build time
```

## Build it yourself

Needs Rust (stable), Node 20+, Python 3 (only for the icon) and, on Windows, the WebView2 runtime.

```
cd app
npm install
npm run icons            # once: draws the icon and makes every size
npm run tauri dev        # run with live reload
npm run tauri build      # make the installer
```

Engine tests: `cargo test -p ember-core --release`.

## What is and is not tested

* **Covered by automated tests** (run by CI on every PR and push to `main`; check the Actions tab for the latest result): the image primitives (filters against brute force,
  Otsu, labelling, closing); print trimming and search windows; the stamp score map; reading drawn
  dashed seven-segment dates upright and slanted; date parsing (all camera orders, stray/merged
  groups, impossible dates); EXIF writing for JPEG and PNG (read back, image still decodes, re-writing
  replaces); saving copies without touching the original; and an end-to-end run on drawn scans with
  distractors in all four orientations, where at least 6 of 8 must be right and **none may be wrong
  while marked Read**.
* **Not tested yet:** real scans (there are none in the repository - try a batch and report back),
  real calls to Gemini or OpenRouter (the reply handling is unit-tested, the requests follow each
  service's documented format), and how the window looks on your screen.
* **Known limits:** dot-matrix stamps are read less reliably than LED dashes; a stamp printed over
  something equally orange and bright can be missed; non-4x6 prints need *Prints are standard 4x6*
  switched off; TIFF and other formats get the file date and name but no date inside the file.

## Licence

MIT. Uses Tauri, the `image` crate, Lit, Material Web and material-color-utilities (all permissive).
