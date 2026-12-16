# The stamp finder: the default, yours, and how yours becomes the default

The *finder* is the model that says where on a whole scan the date stamp is. Everything about which one is used is
meant to be boring and safe:

| | What it is | When it is used |
|---|---|---|
| **Built-in finder** | Will Pike's YOLO model (see `THIRD-PARTY.md`), exported to ONNX by the build and embedded in the program | **Always the default.** Also answers any photo that your own finder fails on. |
| **Your finder** | A copy of the built-in one that you taught on your own confirmed photos (or an `.onnx` file you loaded) | Only after you teach one and it is clearly better, or you pick it. One click goes back. |
| **Built-in finder, replaced at build time** | Your finder, committed to the repository as `models/finder.onnx` | Every future build uses it instead of downloading Will Pike's. |

## Teaching your own (Settings > Teaching > 3 · Teach the stamp finder)

Settings > Teaching has three steps, each its own card: **1 · Your confirmed stamps** (keeps what you confirm), **2 · Teach the
reader** (the part that reads the digits) and **3 · Teach the stamp finder** (the part that locates the stamp on the photo).

1. In **1 · Your confirmed stamps** turn on **Keep a picture of every stamp I confirm** and confirm photos. Each confirm also saves
   *where on the photo the stamp is* to `boxes.csv` next to `labels.csv`. For photos that are open and were confirmed earlier,
   press **Add the dates I already confirmed**. Photos confirmed before this existed, and no longer open, have no box: open that
   folder again and confirm them (or press the button) to give them one. (The reader's card and this one used to have a switch
   each; it is one setting, and it now lives in step 1 only.)
2. Which boxes are used:
   * **A box you drew** (Review, **M**) is always used, even when the reader then got the date wrong and you had to type it.
     That is the best lesson there is: it is exactly where the app failed. It also counts when the app found nothing at all.
     (Review records every box you draw in `marks.jsonl`; that file is how a box you drew is told from one the finder found.)
   * **A stamp the app found on its own** is used only when it read the date you confirmed. If you typed a different date, its
     box may be the wrong place, so it is left out.
   * Boxes the app thought loose are left out.
3. A run needs at least 60 photos to practise on and 20 to test with (about 100 photos in all). With fewer test photos one
   photo is worth 5-10 points of score, so a real improvement cannot be told from luck.
4. Press **Teach the finder**. The program runs `tools/finder/teach_finder.py` with the Python on the PC (it needs
   Python 3 and `pip install ultralytics huggingface_hub onnx onnxslim`; the first run downloads Will Pike's weights).
   There is a progress bar and a Stop button; no folder can be read and no reader taught while it runs. Your photos are
   only read.
5. The script fine-tunes the finder you have now - **yours if you have one, otherwise Will Pike's**. Your photos are split by a
   fixed formula on the file name into three groups: **test** (one in five, the same photos the reader keeps aside),
   **tune** (about one in seven of the rest) and **train**. The tune photos are only used to pick the best round and to stop
   early; the test photos are only used for the final before/after score, so the choice of round cannot flatter that score.
   The new finder is only written, and only switched on, when, on the test photos:
   * its mAP@0.5 is at least 0.01 higher, and
   * at the app's own settings (confidence 0.30 or more, at most 3 boxes, a box counts when it overlaps yours by half) it
     finds no fewer of your stamps (within 0.01 of the share) and puts no more boxes where there is no stamp (within 0.10
     boxes per photo).
   Otherwise nothing changes.
6. It is exported the way the build exports Will Pike's finder (opset 12, classic output) and the program loads it and
   runs it on a blank picture before keeping it. If that fails it is thrown away. While one of yours is in use it is
   asked first on every photo; if it fails on one, the built-in finder reads that photo. The built-in finder is not even
   loaded into memory while yours works.

A finder loaded from a bare `.onnx` file has no weights to carry on from, so the next run starts again from Will Pike's.
**Start again from Will Pike's finder** does the same on purpose.

A run takes long enough that you will want to review photos meanwhile. You can leave Settings and come back: the card asks
the app where the run is, and shows how it ended if it finished while you were away, until you press Close. If the graphics
card runs out of memory, the script tries again with fewer photos at a time.

## What this cannot tell you

* With about 20 test photos one photo is 5 points of the "stamps found" share, so a small gain can still be luck. The gate
  is a guard against making things worse, not proof of a real gain; trust it more as the number of test photos grows.
* The training photos all *have* a stamp. A finder taught only on those is never shown a print without one, so it may box
  things on prints that have none. The effect is mild (such a photo then reads "check" instead of "no stamp"), but the
  test cannot measure it.
* A stamp the app found on its own and read right is a case the finder already handles. Boxes like that teach it to
  place its boxes the way the reader likes them, but little else; most of what it learns comes from boxes you drew.
* Nothing here has been run on real scans yet.

## Making yours the built-in default

1. In **Your finders**, press **Save finder.onnx...** on the one you want.
2. Upload that file to the repository as `models/finder.onnx` (GitHub's web upload accepts files up to 25 MB; use git for
   anything bigger).
3. The next build copies it to `crates/ember-core/assets/finder.onnx` instead of downloading and exporting Will Pike's,
   so it is built into the program, and the release installs it for everyone. Delete `models/finder.onnx` to go back.

Keep the finder's AGPL-3.0 licence in mind when you share builds that contain a fine-tuned copy; see `THIRD-PARTY.md`.
