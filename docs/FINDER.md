# The stamp finder: the default, yours, and how yours becomes the default

The *finder* is the model that says where on a whole scan the date stamp is. Everything about which one is used is
meant to be boring and safe:

| | What it is | When it is used |
|---|---|---|
| **Built-in finder** | Will Pike's YOLO model (see `THIRD-PARTY.md`), exported to ONNX by the build and embedded in the program | **Always the default.** Also answers any photo that your own finder fails on. |
| **Your finder** | A copy of the built-in one that you taught on your own confirmed photos (or an `.onnx` file you loaded) | Only after you teach one and it is clearly better, or you pick it. One click goes back. |
| **Built-in finder, replaced at build time** | Your finder, committed to the repository as `models/finder.onnx` | Every future build uses it instead of downloading Will Pike's. |

## Teaching your own (Settings > Stamp finder)

1. In **Settings > Teach the reader** turn on **Save stamp crops when I confirm a date** and confirm photos. Each confirm
   also saves *where on the photo the stamp is* to `boxes.csv` next to `labels.csv`. For photos that are open and were
   confirmed earlier, press **Save all confirmed now**. Photos confirmed before this existed, and no longer open, have no
   box: open that folder again and confirm them (or press the button) to give them one.
2. Only boxes that were *marked* (by you with **M**, or located by the finder) or *found by the app and read to the date you
   confirmed* are used. A photo whose date you typed over the app's reading is left out (its box may be the wrong place),
   and so are boxes the app thought loose. Boxes you draw yourself are the most reliable teachers.
3. A run needs at least 60 photos to practise on and 20 to test with (about 100 photos in all). With fewer test photos one
   photo is worth 5-10 points of score, so a real improvement cannot be told from luck.
4. Press **Teach the finder**. The program runs `tools/finder/teach_finder.py` with the Python on the PC (it needs
   Python 3 and `pip install ultralytics huggingface_hub onnx onnxslim`; the first run downloads Will Pike's weights).
   There is a progress bar and a Stop button; no folder can be read and no reader taught while it runs. Your photos are
   only read.
5. The script fine-tunes the finder you have now - **yours if you have one, otherwise Will Pike's** - and tests the old
   and the new on photos neither trained on (the same one-in-five split by file name that the reader uses). The new
   finder is only written, and only switched on, when its mAP@0.5 is at least 0.01 higher, it finds no fewer stamps
   (within 0.01) and its boxes are no less often right (within 0.03). Otherwise nothing changes.
6. It is exported the way the build exports Will Pike's finder (opset 12, classic output) and the program loads it and
   runs it on a blank picture before keeping it. If that fails it is thrown away. While one of yours is in use it is
   asked first on every photo; if it fails on one, the built-in finder reads that photo. The built-in finder is not even
   loaded into memory while yours works.

A finder loaded from a bare `.onnx` file has no weights to carry on from, so the next run starts again from Will Pike's.
**Start again from Will Pike's finder** does the same on purpose.

## What this cannot tell you

* The best round is chosen on the same test photos the final comparison uses, so a small gain can still be luck. It is a
  guard against making things worse, not proof of a real gain.
* The training photos all *have* a stamp. A finder taught only on those is never shown a print without one, so it may box
  things on prints that have none. The effect is mild (such a photo then reads "check" instead of "no stamp"), but the
  test cannot measure it.
* A box marked `marked` may have been located by the finder rather than drawn by you, so a finder taught from such boxes
  partly learns from its own answers.
* Nothing here has been run on real scans yet.

## Making yours the built-in default

1. In **Your finders**, press **Save finder.onnx...** on the one you want.
2. Upload that file to the repository as `models/finder.onnx` (GitHub's web upload accepts files up to 25 MB; use git for
   anything bigger).
3. The next build copies it to `crates/ember-core/assets/finder.onnx` instead of downloading and exporting Will Pike's,
   so it is built into the program, and the release installs it for everyone. Delete `models/finder.onnx` to go back.

Keep the finder's AGPL-3.0 licence in mind when you share builds that contain a fine-tuned copy; see `THIRD-PARTY.md`.
