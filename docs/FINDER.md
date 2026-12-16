# The stamp finder: the default, yours, and how yours becomes the default

The *finder* is the model that says where on a whole scan the date stamp is. Everything about which one is used is
meant to be boring and safe:

| | What it is | When it is used |
|---|---|---|
| **Built-in finder** | Will Pike's YOLO model (see `THIRD-PARTY.md`), exported to ONNX by the build and embedded in the program | **Always the default.** Also answers any photo that your own finder fails on. |
| **Your finder** | A copy of the built-in one that you taught on your own confirmed photos (or an `.onnx` file you loaded) | Only after you teach one and it is clearly better, or you pick it. One click goes back. |
| **Built-in finder, replaced at build time** | Your finder, committed to the repository as `models/finder.onnx` | Every future build uses it instead of downloading Will Pike's. |

## Teaching your own (Settings > Stamp finder)

1. Turn on **Keep a picture of every stamp I confirm** (Teach Emberstamp) and confirm photos. Each confirm also saves
   *where on the photo the stamp is* to `boxes.csv` next to `labels.csv`. For photos confirmed earlier, press
   **Add the dates I already confirmed**.
2. Boxes you drew yourself (Review, **M**) teach the finder the most. Boxes the app found and read to the date you
   confirmed are used too. Boxes marked `loose` or `check` are left out.
3. Press **Teach the finder**. The program runs `tools/finder/teach_finder.py` with the Python on the PC (it needs
   Python 3 and `pip install ultralytics huggingface_hub onnx onnxslim`; the first run downloads Will Pike's weights).
   There is a progress bar and a Stop button. Your photos are only read.
4. The script fine-tunes the finder you have now - **yours if you have one, otherwise Will Pike's** - and tests the old
   and the new on photos neither trained on (the same one-in-five split by file name that the reader uses). The new
   finder is only written, and only switched on, when its mAP@0.5 is at least 0.005 higher and it finds no fewer
   stamps (within 0.01). Otherwise nothing changes.
5. Before a new finder is kept the program loads it and runs it on a blank picture. If that fails it is thrown away.
   While one of yours is in use it is asked first on every photo; if it fails on one, the built-in finder reads that photo.

A finder loaded from a bare `.onnx` file has no weights to carry on from, so the next run starts again from Will Pike's.
**Start again from Will Pike's finder** does the same on purpose.

The best round is chosen on the same test photos the final comparison uses, so a small gain may be luck. Trust it more
as the number of test photos grows.

## Making yours the built-in default

1. In **Your finders**, press **Save finder.onnx...** on the one you want.
2. Upload that file to the repository as `models/finder.onnx` (GitHub's web upload accepts files up to 25 MB; use git for
   anything bigger).
3. The next build copies it to `crates/ember-core/assets/finder.onnx` instead of downloading and exporting Will Pike's,
   so it is built into the program, and the release installs it for everyone. Delete `models/finder.onnx` to go back.

Keep the finder's AGPL-3.0 licence in mind when you share builds that contain a fine-tuned copy; see `THIRD-PARTY.md`.
