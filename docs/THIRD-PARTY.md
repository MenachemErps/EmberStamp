# Third-party material and licensing

**RetroDate is licensed under the GNU Affero General Public License, version 3 or (at your option) any later version (AGPL-3.0-or-later).** The full text is in the `LICENSE` file. This page says why AGPL, what it asks of you, and what the third-party parts are. It is general information, not legal advice.

## Why AGPL

RetroDate bundles a stamp finder that is an AGPL-3.0 model (below), and the tool that trains and fine-tunes finders (the `ultralytics` package) is AGPL-3.0 too. Licensing the whole program under AGPL-3.0 matches its biggest part and keeps one set of terms. (GPL-3.0 code can be combined with AGPL-3.0 code - section 13 of each licence says so - but the AGPL's network rule would then apply to the combination anyway, so there is nothing to gain from mixing.) The other libraries the program uses (Tauri, tract, Lit, Material Web and similar) are permissively licensed (MIT, Apache-2.0 or BSD), which AGPL-3.0 accepts; they keep their own notices.

## What people may do

- **Run it.** Install it, run it on photos, keep the dated copies. Nothing is asked of you, and your photos and what you save are yours.
- **Share it, modified or not.** Whoever passes on a copy (or a changed copy) must give the recipient the complete source under AGPL-3.0, and keep the notices.
- **Run a modified copy as an online service.** AGPL section 13 asks you to offer the modified source to the people who use it over the network. For a desktop program this rarely matters.
- **Sell it.** AGPL allows that, with the same source obligation.

## Making models with it

| Model | Made with | Licence it ends up under |
|---|---|---|
| **Reader** (taught inside the app) | RetroDate's own trainer and RetroDate's own bundled weights - no Ultralytics code | Your choice. The simple, safe choice is the same licence as the program (AGPL-3.0-or-later), so anyone who passes the taught reader on also passes on its source. |
| **Finder** (`tools/finder/teach_finder.py`) | Will Pike's model, fine-tuned with the Ultralytics package | AGPL-3.0. Ultralytics states that its licence covers its code, its models and the models trained or fine-tuned with it, even from scratch. |

Training a finder for your own use is fine. If you pass the finder on - or ship a program that contains it - release the whole project's source, weights included, under AGPL-3.0. Your private training photos do not have to be published; the licence applies to the program and the models, not to the data they were taught from.

**Companies and proprietary use.** Ultralytics also says that using its YOLO code or models in a commercial product, an internal business tool, a hosted service or an embedded device, without open-sourcing the whole project, needs a paid Ultralytics Enterprise License. That is their position, and a lawyer would have to confirm how it applies. Anyone who wants a closed or internal-only version of RetroDate would have to buy that licence or replace the finder with a detector under a permissive licence (some YOLO alternatives are Apache-2.0, with caveats on certain weights); RetroDate would need changes to run another detector.

## Stamp finder model

RetroDate can use a trained object detector to find the date stamp on a whole scan before reading it.

- **What:** `yolo-date-stamp-detector`, a YOLO model fine-tuned to draw a box around the orange LED date
  stamp on scanned 1980s-2000s photographs.
- **Author:** Will Pike (Hugging Face user `pike00`; the training code is in his
  `yolo-datestamp-detector` project on GitHub).
- **Published results** (663 held-out scans): precision 0.959, recall 0.961, mAP@50 0.962.
- **License:** AGPL-3.0, as stated on the model card.

### How it is used here

The weights are **not stored in this repository**. The Build workflow downloads them from Hugging Face,
exports them to ONNX with `tools/finder/export_finder.py` (using the `ultralytics` package, also
AGPL-3.0, on the CI machine only) and bundles the result into the program at build time
(`crates/ember-core/build.rs`). The bundled file is `crates/ember-core/assets/finder.onnx`, which is
git-ignored (see `.gitignore`).

If you commit your own taught finder as `models/finder.onnx` (see `docs/FINDER.md`), the build uses that instead of
downloading Will Pike's. A taught finder is a fine-tuned copy of his model, so it is a derivative of it and the same
AGPL-3.0 terms apply to it.

### What that means for you

A built RetroDate program **contains a model licensed under AGPL-3.0**, and the program itself is AGPL-3.0-or-later too,
so the terms are the same all through. For personal use that changes nothing. If you distribute built programs to other
people, the AGPL's conditions apply to what you distribute (offer the corresponding source, keep the notices). Check the
licence text before distributing.

Without the file the program still builds and runs; it then searches the corners without a finder, as
before.

## The stamp reader

The trained reader (`crates/ember-core/assets/stampnet.bin`) is RetroDate's own: it is trained by
`tools/stampnet/train.py` on stamps generated by `tools/stampnet/synth.py`, and can be fine-tuned from your own
confirmed stamps inside the program. It is covered by the program's licence (AGPL-3.0-or-later).

## Old copies

The repository was published under the MIT licence before it was changed to AGPL-3.0-or-later. A copy someone already
has under MIT stays under MIT; new releases and later commits are AGPL-3.0-or-later.
