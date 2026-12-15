# Third-party material

## Stamp finder model

Emberstamp can use a trained object detector to find the date stamp on a whole scan before reading it.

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
git-ignored.

### What that means for you

A built Emberstamp program therefore **contains a model licensed under AGPL-3.0**. For personal use
that changes nothing. If you distribute built programs to other people, the AGPL's conditions apply to
what you distribute (offer the corresponding source, keep the notices). This note is not legal advice;
check the license text before distributing.

Without the file the program still builds and runs; it then searches the corners without a finder, as
before.
