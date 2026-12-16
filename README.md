# RetroDate

**Reads the orange date stamp burned into old film prints and gives every scan its real date.**

RetroDate used to be called Emberstamp. Point it at a folder of scans. It looks where a camera's date back prints the date, reads it, shows you anything it is unsure about, and saves dated copies that your photo library sorts correctly. Your originals are never changed unless you ask - and then a backup is made first.

It is a Windows desktop program: an engine in **Rust**, a **Material 3** interface (Tauri 2 + Lit), two small trained models - a **reader** that reads the digits and a **finder** that says where the stamp is - and a way to **teach both from your own photos** and share what they learned.

**Contents:** [Get it](#get-it-windows) - [Coming from Emberstamp](#coming-from-emberstamp) - [Using it](#using-it) - [How a photo gets its date](#how-a-photo-gets-its-date) - [Why a clear stamp can still need a look](#why-a-clear-stamp-can-still-need-a-look) - [The two trained models and how they were trained](#the-two-trained-models-and-how-they-were-trained) - [Teaching it with your own photos](#teaching-it-with-your-own-photos) - [Lots of labelled photos? Train it properly](#lots-of-labelled-photos-train-it-properly) - [Sending your weights back](#sending-your-weights-back) - [Project layout](#project-layout) - [Build it yourself](#build-it-yourself) - [What is and is not tested](#what-is-and-is-not-tested) - [Where your data lives](#where-your-data-lives) - [Every setting and its default](#every-setting-and-its-default) - [Troubleshooting and questions](#troubleshooting-and-questions) - [Known limits](#known-limits) - [Working on the code](#working-on-the-code) - [Licence](#licence)

For people and agents who change the code, read [`AGENTS.md`](AGENTS.md) first: it explains how the app is built, why things are done the way they are, and what to keep in mind.

## Get it (Windows)

Open **Releases** and download the newest:

| File | What it is |
|---|---|
| `RetroDate_0.1.0_x64-setup.exe` | Installer for your user account (no admin). |
| `RetroDate-portable.exe` | One file, no install. |

A release is made automatically from every push to `main` - but only after the engine tests have passed and the Windows build has succeeded. Releases are numbered by the build that made them (`v0.1.98`, say), so the numbers jump. Windows may warn the first time because the program is not code-signed: **More info -> Run anyway** (see [Troubleshooting and questions](#troubleshooting-and-questions) if Windows 11 blocks it outright).

## Coming from Emberstamp

The program was renamed. What that means for you:

* **It installs beside the old Emberstamp**, as a separate program. Nothing of the old one is removed.
* **Your data comes with you.** The first time RetroDate starts it **copies** the old program's data folder (your settings, the readers and finders you taught, your remembered review work, the pictures of stamps you confirmed) into its own. It is a copy: the old folder is left exactly as it was. It happens once, only when RetroDate has no data of its own yet (a data folder that is missing, empty, or holds only an empty `logs` folder counts as none; one with anything of its own in it is never touched). A copy that was interrupted leaves nothing half-filled (the next start simply tries again), and the finder's working folder is not copied (it is rebuilt every time). A full path in your settings that pointed into the old folder is rewritten to the new one.
* **Old backups still count.** A backup that *Change the originals* made in `.emberstamp-backups` is still the first, true original: saving over that photo again does not make a new backup of the already-dated file. New backups go in `.retrodate-backups`.
* **Old output folders are still skipped.** A folder of dated copies that holds the old `.emberstamp-output` marker is not read again as new photos, just like one with the new `.retrodate-output`.
* **To switch over safely:** install RetroDate, start it once, look at Settings (your readers and finders, and *Your work*), and only then uninstall Emberstamp - and do not tick "delete app data" while you do, until you have checked.

## Using it

1. **Scan** - choose the folder (and whether to include sub-folders), press *Start reading*. Photos are read in parallel and appear as each one finishes. A folder that holds dated copies saved by RetroDate (it contains a small `.retrodate-output` file; the old `.emberstamp-output` counts too) is skipped when you read a folder above it, so copies are never read again as new photos.
   * **When the folder has been read**, a card says **why the photos that need a look are waiting**, counted per reason - for example *"The stamp finder saw no stamp - 96"*, *"The reader is not sure enough - 31"*, *"The order of the numbers is a guess - 4"*. Each row has one line on what usually fixes it and a **Look** button that opens the first photo of that group in Review. A photo leaves the count as soon as you confirm it. It is the same reason Review gives under each stamp, counted.
   * **If you have reviewed some of these photos before**, a box appears when the folder has been read: *"You already reviewed some of these photos ... Bring it back?"* - see [Your review work is remembered](#your-review-work-is-remembered).
2. **Review** - everything marked *Check* or *No stamp* is listed first. For each photo you see the scan with the search windows and the stamp it chose, the stamp **enlarged and upright**, what the reader (and the AI helper, if on) read, and the corners side by side.
   * `Enter` confirm - `Up`/`Down` move - start typing digits to enter a date (`1998-07-15`, `7 15 98`, `'98 7 15`)
   * `Ctrl+B` same date as the photo before (it prefers an earlier photo whose date you confirmed or the reader was sure of, and says so when it had to use an unconfirmed guess) - `Del` no date - `R` / `Shift+R` turn the photo
   * `M` **mark the stamp**: drag a box round it and it is read from there. A box you draw is also the best lesson you can give the program (see Teaching).
   * click a **corner** to read just that corner (on a photo whose date you already chose this only tells you what it read - your date is kept) - `A` ask the AI helper
   * under the stamp readings, a line says **why the photo is waiting for you** - for example *the reader is only 52% sure of it (60% is needed to skip review)* or *the stamp finder saw no stamp on this photo* (see [Why a clear stamp can still need a look](#why-a-clear-stamp-can-still-need-a-look))
   * there are also buttons to confirm every photo whose date neighbouring photos back up, to read unsure photos again using their neighbours' dates, and to auto-rotate
3. **Save** - pick an output folder. The date is written into the file (EXIF `DateTimeOriginal`, for JPEG and PNG, without re-compressing the picture) and set as the file's date (noon, one second apart per photo so the scan order is kept). Optional: date-first names, a folder per year. Two photos with the same name never overwrite each other (the second becomes `name_2.jpg`), and a copy is never written over the photo it is a copy of. *Change the originals* keeps each file's name and puts a backup of the first, true original in a `.retrodate-backups` folder beside the photos before replacing it (the file-name and year-folder choices are greyed out then, because they do nothing).
   * A turn you gave a photo is saved so it looks right everywhere: a PNG's picture is turned (lossless), a JPEG gets the EXIF orientation tag (lossless). You can force either way. A photo you did *not* turn keeps the orientation tag it already had.
4. **Settings** - six sections, with a jump bar at the top: **Reading** (stamp spots, window size, digit size, how sure it must be, date order, year range, the brightened read), **Your work** (remember my review work, and a **Back up** button), **Teaching** (three numbered steps - see below), **AI helper**, **Appearance** (light/dark theme and colour), **Troubleshooting** (the log). Every setting and its starting value is in [Every setting and its default](#every-setting-and-its-default).

### Your review work is remembered

The dates you confirm, the photos you leave without a date (`Del`) and the turns you give photos used to live only while the program was open and the folder was not read again. Now RetroDate **remembers them** and **asks each time**: after a folder is read, if some of its photos have remembered work, a box offers to bring it back (*Bring it back* / *Not now*). Rules:

* **Nothing returns without your yes**, and your photo files are never touched.
* A photo you have **already decided about this time keeps what you decided** - the newer decision wins.
* A photo whose **file has changed** since (different size or modified time) is left alone.
* Photos you had **not decided about are read fresh**, so a better reader or new settings still help them.
* Only *where on which scan* and *what you decided* is kept - no pictures.
* **Settings > Your work** has the switch (*Remember my review work and offer to bring it back*). Off means nothing new is remembered and nothing is offered. *Forget what was kept* empties it.

### Backing up everything RetroDate keeps

Your settings, the readers and finders you taught, your remembered review work and the pictures of your confirmed stamps all live in one data folder, which "delete app data" removes. **Settings > Your work > Back up...** copies all of it into a new folder, `RetroDate backup <date>_<time>`, inside a folder you choose.

* It only **copies**: the data folder is never changed, and an existing backup folder is never written into.
* The log and the finder's training set (rebuilt every time it teaches, often hundreds of megabytes) are left out.
* A destination inside RetroDate's own data folder is refused.
* There is **no Restore button**, on purpose: replacing live data is only safe with the program closed. To go back to a backup, close RetroDate and copy the files from the backup folder into the data folder (`%APPDATA%\io.github.menachemerps.retrodate`).

### What the status words mean

| Status | Meaning |
|---|---|
| **Read** (ok) | A complete date was read and every safety rule held. You need not look. It does *not* mean "certainly right". |
| **Check** | Something was read but a person should look. |
| **No stamp** | Nothing that looks like a stamp. |
| **Confirmed** | You confirmed or typed the date. Nothing the program does afterwards ever changes it. |
| **Skipped** | You chose to leave the photo undated. |
| **Error** | The scan could not be opened. |

### The AI helper (optional, off by default)

Google **Gemini** or **OpenRouter** (any vision model). For reading a stamp it is shown only **crops**: the close-up of the stamp the reader found (turned upright, contrast-boosted, enlarged) and, when nothing was found, the corner strips. Several photos go in one request. It is asked to answer in JSON and to write `?` for any digit it cannot read; a `?` means no date. A date only the AI read waits in Review unless you switch on *Trust AI-only dates*. Keys come from Settings or the `GEMINI_API_KEY` / `OPENROUTER_API_KEY` environment variables; they are only saved to disk if you switch on *Remember keys on this PC*.

The one exception: **auto-rotate** can send a small copy of the *whole* photo to the AI to work out which way up it goes. It does that only when you ask for auto-rotate and an API key is set, and there is a setting to stop it (then auto-rotate uses the date stamp alone).

## How a photo gets its date

The order of events for one scan (`crates/ember-core/src/engine.rs` is the authority):

1. **Find the print** - trim the flat scanner-bed border.
2. **Your remembered spots first** (optional): where your camera prints its date, learned from stamps you marked or confirmed, is read very hard before anywhere else.
3. **Four search windows** - on a 4x6 print the stamp is a short row along a long edge near a corner, *facing outward*, so there are four windows, each turned so the text is upright.
4. **First pass** - each pixel is scored for "glowing stamp ink" (red minus blue, a hue check, a morphological top-hat so red clothes and walls drop out), ink is joined into digits and the digits into rows shaped like a date. Every row is read twice: by the older **seven-segment template reader**, and - when the trained reader is bundled, as it is - by the **trained reader**, which has the last word on the row.
5. **The finder** looks at the whole scan and says where it thinks the stamp is. A reading inside its box gets a bonus; its box is also read as hard as a box you drew. It never hides a reading.
6. **Second look**, only if nothing confident turned up: each window is read exactly the way a click on that corner reads it; then stamp-sized boxes are slid along each strip. A reading from the second look is never marked *Read* by itself - you confirm it.
7. **Optional helpers**: the brightened read for faint stamps (off by default; its dates always wait for a check), the **neighbouring photos** (a roll is mostly shot on a few days, so a close neighbour's date is a hint; nothing it does ever confirms a date for you), and the AI helper.
8. **The verdict** - *Read* or *Check* - by the rules below.

A date whose year is outside your *Years the photos can be from* is not a date at all; the photo then says so ("the reader saw 7 4 '77, but 1977 is outside the years you set") instead of just showing nothing.

## Why a clear stamp can still need a look

A photo is only marked *Read* when **every** one of these holds:

1. a complete date was read;
2. its **order is settled** - the usual layout, or the only date those digits can make (a stamp that can only mean 25 December has no order to guess; a stamp that could be 6 April or 4 June is a person's call);
3. the reader is at least as sure as **Sure enough to skip review** (default 60%; Settings > Reading, 30%-95%);
4. the stamp **glows clearly** - at least a quarter as much as the brightest row that *read as a date* in the same picture (a bright shirt that reads as nothing does not count against it);
5. no other reading in the picture gives a different date that is nearly as good;
6. the **finder agrees** - with a finder box only a reading inside it can be *Read*, and when the finder saw no stamp nothing can (a safety net against dates read from patterns); and
7. a reading made from the finder's box is only trusted when the trained reader made it.

**To see which rule a photo failed:** open it in Review - the line *Why it is waiting for you*, under the stamp readings, names it - or look at the card on the Scan page, which counts the reasons for the whole folder. If the date came from a remembered stamp spot, the second-chance search for faint dots or dashes, or the brightened read, the line says so instead (a date found that way always waits for you). The same sentence is in the log: Settings > Troubleshooting, set Logging to *Basic*, read the folder, then *Copy recent log*; every photo's block ends with a `verdict:` line, for example `verdict: check, because the reader is only 52% sure of it (60% is needed to skip review)` or `verdict: check, because the stamp finder saw no stamp on this photo`. If most of your clear stamps fail on the same rule, that is the thing to fix: lower the slider (rule 3), teach the reader from your own photos (confidence is the reader's honest probability, and a reader trained only on generated stamps is less sure of real ones), or teach the finder (rule 6).

## The two trained models and how they were trained

### The reader (`crates/ember-core/assets/stampnet.bin`)

A small convolutional network (about 0.4 million parameters) that reads one stamp row **from its colour pixels**, the way a person does. A crop is scaled to 32 pixels high (at most 256 wide); five 3x3 convolutions turn it into 64 columns; two 1-D convolutions add context; a **CTC** head gives, for each column, the probability of *blank*, `0-9`, `'` or *space*. At read time a prefix beam search turns that into the most likely texts. The first one that is a real date wins, and its **confidence** is the probability the reader gives to all texts that mean that same date. Only exact three-group readings that are valid dates count. The weights are bundled into the program and run in pure Rust - nothing to install.

**How it was made** (`tools/stampnet/synth.py`, `tools/stampnet/train.py`): it was first trained **only on generated stamps** - LED dashes, dot matrix and solid seven-segment digits in orange, red, yellow and yellow-green; slanted, faint, burnt out; on stripes, leaves, red stitching and white walls; blurred, grainy, JPEG'd. 8% of samples hold no stamp and 4% an upside-down one, both labelled "nothing", so it learned not to invent dates. Training uses AdamW with a one-cycle learning rate, keeps the best round on held-out generated stamps, folds batch-norm into the weights, and writes three files (`stampnet.bin`, `stampnet_check.bin`, `stampnet.txt`). A Rust test then checks the Rust code gives the same numbers as Python on one sample. The accuracy in `stampnet.txt` is on **generated** stamps, not real scans.

Generated stamps are not real stamps, so the reader was then **fine-tuned on real ones**: hundreds of crops from real scans, each labelled with the date a person confirmed, starting from the weights above (never from scratch). Early runs used a separate PC script (`train_stamps.py`, not part of this repository); **Teaching inside the app does the same job and is the supported way** - and it starts from the reader you have, keeps your photos untouched, tests the result on stamps it never practised on, and only switches if it is clearly better.

### The finder (`models/finder.onnx`, or downloaded by the build)

The default finder is **Will Pike's** YOLO model (Hugging Face: `pike00/yolo-date-stamp-detector`, AGPL-3.0 - see `docs/THIRD-PARTY.md`). It was trained by its author on about 3,000 hand-labelled scans of 1980s-2000s family photos with orange LED stamps; he reports precision 0.959 and recall 0.961 on 663 held-out scans. The build downloads it, exports it to ONNX in the form the in-app runtime (`tract`, pure Rust) can load, and embeds it. It says *where* the stamp is, not *what* it says. It is always the default, and it answers for any photo your own finder fails on. See [`docs/FINDER.md`](docs/FINDER.md).

## Teaching it with your own photos

Settings > Teaching has three steps. Nothing starts without a click, your photos are only ever read, a run that fails or is not clearly better changes nothing by itself, and going back is one click.

1. **Your confirmed stamps** - turn on *Keep a picture of every stamp I confirm* (one click; it uses the program's own folder unless you choose one). From then on, every date you confirm saves a small picture of the stamp and the date you confirmed (`labels.csv` + `crops/`), and **where on the photo the stamp is** (`boxes.csv`). *Add the dates I already confirmed* does the same for photos that are open. Some pictures the program cannot be sure about (for example you typed a different date than the reader read and did not draw the box) are held back and offered for a quick look: you see the picture, fix the text if needed, and press *Looks right* or *Wrong spot*.
   * **A box you draw yourself (`M`) is the best lesson there is**, even when the reader got the date wrong and you had to type it - it is exactly where the program failed. A stamp the program found on its own only counts when it read the date you confirmed.
2. **Teach the reader** - *Teach now* (up to 1,200 steps, about 20 minutes at most, the first layers left alone) or *Long run* (up to 6,000 steps, every layer adjusted, up to about two hours). One in five photos, chosen by a fixed formula on the file name, is **never practised on** and only used to test. The new reader switches on only if it reads more of those test stamps right than the one you have without breaking ones it read right; *Undo* is one click, the last eight readers are kept, and a reader that cannot be loaded at start-up is replaced by the built-in one.
3. **Teach the stamp finder** - needs Python 3 on the PC (`pip install ultralytics huggingface_hub onnx onnxslim`) and about 100 photos with a stamp box (60 to practise on, 20 to test with, and a few to pick the best round). The program runs `teach_finder.py`, which **fine-tunes Will Pike's finder - it never starts from scratch**: the first run downloads his weights and continues training them on your photos at a small learning rate; later runs carry on from yours (or, with *Start again from Will Pike's finder*, from his again). It tests old and new on photos neither trained on - **at the program's own settings** (confidence 0.30, at most 3 boxes) - and switches to the new finder **by itself** only if it is clearly better: the score up by at least 1%, no fewer stamps found, and no more than 0.10 more boxes per photo where there is no stamp. When it is **not** clearly better the result card says **which of those rules it failed**, with the numbers, and - because the script exports the new finder either way - offers **Use it anyway**. That saves it with your other finders and switches to it; the finder you had stays saved, and *Go back to Will Pike's finder* undoes it. (A new finder that finds far more stamps usually also draws some wrong boxes, which is the rule most often hit.) If your PC has an **NVIDIA** graphics card and PyTorch with CUDA, training uses it automatically (a plain `pip install` on Windows normally installs the CPU-only PyTorch; check with `python -c "import torch; print(torch.cuda.is_available())"`). The run says which device it is using, and warns you when this PC has an NVIDIA card that the installed PyTorch cannot use. The reader's in-app teaching uses the CPU only.

## Lots of labelled photos? Train it properly

If you have hundreds or thousands of scans whose dates you know, you can teach a much better reader than a few dozen confirmations would. There are two ways; **both end in the same files**.

**A. Through the app (recommended).** Read your folder in RetroDate, make sure *Keep a picture of every stamp I confirm* is on, and confirm each photo (`Enter` when it is right; type the date when it is not; `Ctrl+B` for the same date as the one before - a roll is mostly one or two days). Mark the stamp with `M` whenever the program missed or misread it. Then Teach the reader, and Teach the stamp finder. If someone else has already made a folder of crops, **Add a folder of labelled stamps** lets you train on theirs too: it needs a `labels.csv` whose first column is the picture's path (relative to that folder) and second column the stamp as printed, three groups with the apostrophe before the two-digit year (`7 15 '98`, `15 7 '98` or `'98 7 15`). Rows whose text starts with `?` are left out until checked.

**B. On your own computer, from the command line.**

* *Reader from scratch on generated stamps* (this is how the base reader is made; you rarely need it): `python tools/stampnet/synth.py 1 sheet.png` to look at 24 samples, then `python tools/stampnet/train.py --out crates/ember-core/assets` (needs PyTorch; defaults to 6,000 steps or 80 minutes; refuses to write a reader under 85% on the generated test set). **Careful:** pushing a change under `tools/stampnet/` to a branch on GitHub starts a workflow that retrains the bundled reader from scratch and commits it onto that branch - see `AGENTS.md`.
* *Finder from your boxes*: `python tools/finder/teach_finder.py "<teaching folder>"` (add `--prepare-only` to just build and check the training set, `--resume` to carry on a stopped run, `--base my_finder.pt` to start from your own weights). It splits your photos by a fixed formula into test (one in five), tune (about one in seven of the rest, only to pick the best round) and train, so the final score is never flattered by the choice of round. It writes `finder.onnx` and a `report.txt` that says which rules the new finder passed and failed.

**What makes training data good:** a correct date on every row (a wrong label teaches a wrong reading - fix or delete rows that look wrong); crops cut tight round the stamp row, upright; the *variety* the program will meet (different cameras, colours, film, faint and bright stamps, stamps over busy backgrounds); and **boxes you drew** on the photos the program got wrong. Do not tune on your test photos.

## Sending your weights back

If you trained a reader or finder that does better on your photos, it may do better for everyone. Please share it as a pull request (or an issue with the files attached if you are not comfortable with pull requests).

**Reader** - in Teaching step 2 press *Save weights* on the reader you want. It writes `stampnet.bin`, `stampnet_check.bin`, `stampnet.txt` and `mistakes.txt`. Replace the first **three** in `crates/ember-core/assets/` - they belong together, and the build's parity test fails if `stampnet_check.bin` does not match `stampnet.bin`. In the pull request, say: how many stamps you trained on and tested on, the before/after score on the test stamps (`stampnet.txt` has it), what cameras, film and years they are from, and that you trained *from the bundled reader*. `mistakes.txt` lists what it still gets wrong - attaching it helps.

**Finder** - in Teaching step 3 press *Save finder.onnx* and upload it as `models/finder.onnx`. The build then uses it instead of downloading Will Pike's. His model is AGPL-3.0 and a fine-tuned copy is a derivative of it: read `docs/THIRD-PARTY.md` first and, if in doubt, open an issue instead of committing the file.

**Labelled stamps (no weights)** - you may also share your `labels.csv` and `crops/` folder (zipped, in an issue) so the base reader can be retrained on more variety. Only do this if you are happy to share the pictures: crops are small and mostly show only the date, but the background around it can show part of the photo. **Never send full photos** unless asked and you have the right to.

**What the maintainers check:** the engine tests (including the parity test and the drawn-scan test that requires *no wrong date marked Read*), and the new reader against a set of held-out stamps from several contributors before it replaces the bundled one. A reader that is better on your camera but worse on others will not replace it; it may be added later as an optional choice.

## Project layout

```
crates/ember-core/        the engine (pure Rust, no UI, no network) + its tests. It kept its old name (ember-core) when the app was renamed.
  src/engine.rs           the pipeline and the verdict (read its header first)
  src/layout.rs, stamp_map.rs, line_finder.rs, sevenseg.rs, dots.rs   the older reader: windows, glow score, rows, digits
  src/stampnet.rs         the trained reader (weights in assets/)
  src/finder.rs           the stamp finder (ONNX, run with tract)
  src/date_parse.rs       text -> date, and the order penalty
  src/constrain.rs, spot.rs, boost.rs, enhance.rs   year range, remembered spots, extra reads, brightened read
  src/exif.rs, export.rs  writing the date into copies, backups
  src/learn/              teaching the reader inside the app (data, train, nn, ctc, registry, boxes, ...)
  tests/synthetic_scans.rs  drawn scans in all four orientations
app/src-tauri/            the desktop backend (Tauri 2; the Rust package is called retrodate)
  src/commands/           what the window can call - thin
  src/services/           scanning, AI helper, previews, settings, decisions, neighbours, teaching, saved review work, the data backup (backup.rs), the one-time copy of the old Emberstamp data (migrate.rs), the log
  src/state.rs            what the app holds while it runs
app/src/                  the Material 3 frontend (Lit + Material Web)
  theme/, services/ (api.ts and typed bridges, why-summary.ts for the Scan page's reasons card), state/store.ts, components/, pages/
app/tests/                the test of the reasons card (run with node)
tools/stampnet/           make the reader (synth.py, train.py)
tools/finder/             export Will Pike's finder, teach your own (export_finder.py, teach_finder.py)
tools/make_icon.py        draws the app icon at build time
docs/                     ALGORITHM.md, FINDER.md, THIRD-PARTY.md
AGENTS.md                 how to work on this code (read this before changing anything)
```

## Build it yourself

Needs Rust (stable), Node 20+, Python 3 (the icon, and the finder tools) and, on Windows, the WebView2 runtime.

```
cd app
npm install
npm run icons            # once: draws the icon and makes every size
npm run tauri dev        # run with live reload
npm run tauri build      # make the installer
```

Engine tests: `cargo test -p ember-core --release`. The app crate's own tests: `cargo test -p retrodate --release` (after `npm run icons` and a build, so the window assets exist). Types of the interface: `npx tsc --noEmit` in `app`. The reasons-card test: `npm test` in `app` (it runs `node --experimental-strip-types tests/why-summary.test.mts`, so it needs Node 22 or newer).

**Library versions.** `Cargo.lock` and `app/package-lock.json` pin the exact library versions. They were not in the repository at first, so every build picked the newest versions that fit; now each Windows build saves the ones it used, and after the first green build on `main` a CI job ("Commit the lock files (once)") commits them if they are missing - and never touches them again. To update libraries on purpose, run `cargo update` or `npm update` and commit the result (or delete a lock file and let the next build on `main` make a new one).

## What is and is not tested

* **Run by CI on every pull request and push to `main`:** the engine tests (`cargo test -p ember-core`): image primitives; print trimming and search windows; the stamp score map; reading drawn seven-segment dates upright and slanted; date parsing (all camera orders, stray/merged groups, impossible dates); EXIF writing for JPEG and PNG; saving copies without touching the original; the trained reader's Rust-versus-Python parity check; and an end-to-end run on drawn scans with distractors in all four orientations, where at least 6 of 8 must be right and **none may be wrong while marked Read**. CI also type-checks the interface (`tsc --noEmit`), runs the test of the Scan page's reasons card (which sorts the engine's sentences into groups), and builds the Windows program.
* **The app crate's tests** (the Rust under `app/src-tauri`: scanning, saving, settings, saved review work, the teaching services, the crops-to-check logic, the copy of the old Emberstamp data, the data backup, "Use it anyway") run as an *informational* CI step: a failure is posted on the pull request but does not block a release yet. (They were not compiled by CI at all until recently, because a release build does not compile test code.)
* **Not tested yet:** real scans (there are none in the repository - try a batch and report back), real calls to Gemini or OpenRouter (reply handling is unit-tested; requests follow each service's documented format), training the finder end to end on a real PC (the dataset-building, judging and scoring logic is exercised with generated photos and numbers; the Ultralytics calls and the ONNX export of a fine-tuned model have not been run by whoever wrote the code), and how the window looks on your screen.

## Where your data lives

In the program's config folder (`%APPDATA%\io.github.menachemerps.retrodate` on Windows; Settings > Troubleshooting shows the log's path next to it): `settings.json` (an unreadable one is kept as `settings.json.bad-<time>`, never silently replaced), `spots.json` (your remembered stamp spots), `marks.jsonl` (every box you drew and every date you confirmed - only *where on which scan*, no pictures; it is how the program tells a box you drew from one the finder found), `work.jsonl` and `work_mode.txt` (your remembered review work and whether it is on - see above), `learn/` (readers you taught), `finder/` (finders you taught and the script's working files), `teaching/` (the default folder for `labels.csv`, `boxes.csv` and `crops/`), and `logs/retrodate.log`. Beside your photos: `.retrodate-backups/` (backups made by *change the originals*; `.emberstamp-backups/` from the older program still counts) and, in an output folder, `.retrodate-output` (a marker so a later scan of a folder above it skips the copies; `.emberstamp-output` still counts). Your scans are only ever read, except when you choose *change the originals*. The old program kept its data in `%APPDATA%\io.github.tomtechch.emberstamp`; RetroDate copies that once (see [Coming from Emberstamp](#coming-from-emberstamp)). To keep a copy of all of it yourself, use *Back up* (see above).

## Every setting and its default

Changes are saved straight away. A value that makes no sense is put right instead of refused (for example a first year after the last year is swapped, and photos per AI request are held between 1 and 30).

| Setting | Where | Starts as |
|---|---|---|
| Corner window length | Settings > Reading | 45% of the long side |
| Corner window depth | Settings > Reading | 16% of the short side |
| Digit size | Settings > Reading | 2% of the long side |
| Years the photos can be from | Settings > Reading | 1975 to 2015 (the boxes take 1900 to 2100) |
| Date order | Settings > Reading | Automatic (US order when month and day could swap); or Month Day Year, Day Month Year, Year Month Day |
| Sure enough to skip review | Settings > Reading | 60% (the slider runs from 30% to 95%) |
| Prints are standard 4x6 | Settings > Reading | on |
| Use my spots / how hard to read a spot | Settings > Reading | My spots first, then everywhere / Hard (about 19 reads) |
| Try a brightened read when a stamp can't be read | Settings > Reading | off |
| Neighbouring photos help firm up a date | (on by default; nothing it does confirms a date for you) | on |
| Include sub-folders | Scan page | off (the last folder you read is remembered) |
| Remember my review work | Settings > Your work | on, and it asks each time before bringing anything back |
| Keep a picture of every stamp I confirm | Settings > Teaching, step 1 | off |
| AI helper: when to ask | Settings > AI helper | Never |
| AI helper: service and models | Settings > AI helper | Google Gemini (`gemini-flash-latest`); OpenRouter uses `google/gemini-2.5-flash` |
| AI helper: remember keys on this PC | Settings > AI helper | off (keys stay in memory) |
| AI helper: most calls per scan | Settings > AI helper | 300 (0 = no limit) |
| AI helper: photos per request | Settings > AI helper | 12 (between 1 and 30) |
| AI helper: trust AI-only dates | Settings > AI helper | off |
| Auto-rotate may show the AI a small copy of the whole photo | Review | on (only when you ask for auto-rotate and a key is set) |
| Theme and colour | Settings > Appearance | System; orange (`#E8590C`) |
| Logging | Settings > Troubleshooting | Off (Basic or Detailed when you need to send a log) |
| Save: change the originals | Save page | off |
| Save: file names | Save page | keep the scan's name (or date first) |
| Save: write the date inside the file | Save page | on |
| Save: set the file's date | Save page | on |
| Save: a folder per year | Save page | off |
| Save: saving the turn | Save page | Automatic (a PNG's picture is turned, a JPEG gets the orientation tag) |

## Troubleshooting and questions

**Windows says it "protected your PC", or blocks the installer.** RetroDate is not code-signed, so Windows does not know the publisher. On the warning choose **More info**, then **Run anyway**. On Windows 11 with **Smart App Control** on, Windows asks Microsoft's cloud service about an unfamiliar program, and if it cannot tell and the program is unsigned it is blocked, with no per-program way round it. Your choices are to turn Smart App Control off in Windows Security (App & browser control) - your call, since it lowers protection, and Microsoft says recent Windows updates allow turning it back on without reinstalling Windows - or to wait for a signed build. Signing is not set up yet (`AGENTS.md` has the options).

**A stamp I can read clearly still waits in Review.** Open the photo: the line *Why it is waiting for you* names the rule. The most common are the reader being under 60% sure (teach the reader from your confirmed stamps) and the finder having seen no stamp (teach the finder from boxes you draw with `M`). See [Why a clear stamp can still need a look](#why-a-clear-stamp-can-still-need-a-look). The card on the Scan page counts the reasons for the whole folder.

**Teaching the finder says "No clear improvement" although the score went up.** The card says which rule failed and shows the numbers. A finder that finds many more stamps usually also puts a few boxes where there is no stamp, and the rule allows at most 0.10 more such boxes per photo. If you would still rather use it, press **Use it anyway**: it is saved with your other finders and switched on, and **Go back to Will Pike's finder** undoes it.

**The "finder saw no stamp" reason is on most of my photos.** Teach the finder: in Review press `M` and drag a box round the stamp on photos it missed, then confirm them; about 100 photos with a box are needed (60 to practise on, 20 to test with).

**The month and day are swapped, or the date is a year that does not exist.** Set *Date order* in Settings > Reading, and *Years the photos can be from*. A photo whose order is a guess waits for you instead of being marked Read.

**My prints are not 4x6.** Switch off *Prints are standard 4x6* in Settings > Reading; the whole border is then searched, which is slower.

**Does it upload my photos?** No. Nothing leaves your PC unless you switch the AI helper on. Then only the stamp close-ups (the corner strips when no stamp was found) are sent, several photos to a request. The one exception is auto-rotate, which can send a small copy of the whole photo; Review has the switch to stop that. Your API keys are only saved to disk if you ask.

**I deleted RetroDate's data, or reinstalled Windows.** Everything it keeps is in one folder (see *Where your data lives*). If you used **Back up**, close RetroDate and copy the files from the backup folder into that folder. Without a backup, only the dates you already saved into your photos survive; the readers and finders you taught, your remembered work and your stamp pictures are gone.

**I stopped a scan or a teaching run. Is anything damaged?** No. Stop changes nothing: a stopped teaching run keeps the reader or finder you had, and a stopped scan just leaves the photos it had not read yet.

**Does it run on a Mac or Linux?** Only the Windows program is built and released. The engine tests also run on Linux in CI.

**How do I report a problem?** In Settings > Troubleshooting set Logging to *Basic*, read the folder (or do what went wrong), press *Copy recent log* and paste it into the issue. The log never contains your API keys.

## Known limits

* Dot-matrix stamps are read less reliably than LED dashes; a stamp printed over something equally orange and bright can be missed.
* Non-4x6 prints need *Prints are standard 4x6* switched off (then the whole border is searched, slower).
* TIFF and other formats get the file date and name but no date inside the file.
* The stamp finder can miss a stamp; when it does, a correctly read stamp still waits for a check (rule 6 above). Teaching the finder from boxes you drew is the fix.
* The scanner-bed trim treats a very dark or very bright flat band along an edge (up to a quarter of each side) as the scanner bed, so a black or blown-out edge of a photo could cost a stamp that sits there.
* Remembered review work is matched by the photo's path, size and modified time: a photo you moved, renamed or saved over (for example with *change the originals*) is not matched and is read fresh.
* A saved copy's file date is set in UTC (noon), not your local time zone. That was a deliberate decision not to change (it needs a build feature for a cosmetic gain).

## Working on the code

Start with [`AGENTS.md`](AGENTS.md). Its "Start here" list is the first ten minutes; section 5 lists the decisions you must not undo, section 9 the traps in the tooling, and sections 13 to 16 say where the project stands, how it got here, how to do the common changes, and give reference tables (all 60 commands the window can call, the events, every setting and its default, and the engine's reasons).

In short: keep changes small and optional (new features are off by default), put a test next to the code, check every push against what you meant, and say plainly in the pull request what you verified and what you did not. A build runs on every pull request; a green build with no failure comment is what "it passed" means. Do not change anything under `tools/stampnet/` on a branch without reading the warning in `AGENTS.md` (it starts a workflow that retrains the bundled reader), and do not edit `LICENSE`.

## Licence

RetroDate is free software under the **GNU Affero General Public License, version 3 or any later version (AGPL-3.0-or-later)**; the full text is in `LICENSE`. In short:

* **Using it** costs nothing and asks nothing of you. Your photos and the dated copies you save are yours.
* **Sharing it, or a changed version of it,** means giving the people you share it with the complete source under the same licence. If you run a changed version as an online service, the people using it must be able to get your changed source.
* **Models:** the reader you teach inside the app is made by this program's own code, so it can carry the program's licence. A finder you teach is made with the Ultralytics package from Will Pike's AGPL-3.0 model, so it is AGPL-3.0 too (Ultralytics says its licence covers models trained or fine-tuned with it). Teaching one for yourself is fine; if you share it, or a program containing it, share the source with it. A company that wants a closed or internal-only version would need a separate licence from Ultralytics or a different detector.

The details, and the third-party parts (the finder model, and the permissively licensed libraries Tauri, `image`, `tract`, Lit, Material Web and material-color-utilities), are in [`docs/THIRD-PARTY.md`](docs/THIRD-PARTY.md). The repository was MIT-licensed before this; a copy someone already has under MIT stays under MIT. This is general information, not legal advice.
