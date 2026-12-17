#!/usr/bin/env python
"""
teach_finder.py - teach the stamp finder (the YOLO model that says WHERE the stamp is) from your own photos.

RetroDate writes boxes.csv next to labels.csv in its teaching folder: for every photo you confirm, where on the
whole photo the stamp is. This script turns those boxes into a training set, fine-tunes the finder from where it
is now (it never starts from scratch), tests the old and the new finder on photos neither trained on, and
writes finder.onnx. The program only switches to it by itself when the new one is clearly better; when it is not,
the report says which rule it failed, and the program offers "Use it anyway".

    python teach_finder.py "<teaching folder>"
    python teach_finder.py "<teaching folder>" --prepare-only      # just build and check the training set
    python teach_finder.py "<teaching folder>" --resume            # carry on a run that was stopped
    python teach_finder.py "<teaching folder>" --base my_finder.pt # start from your own finder instead of Will Pike's
    python teach_finder.py "<teaching folder>" --no-early-stop     # go on to the last round even when the score stops improving

The app runs this same script (Settings > Teaching > step 3, Teach the stamp finder) and reads its progress lines (--machine).

Needs:  pip install ultralytics huggingface_hub onnx onnxslim
(PyTorch comes with ultralytics. With an NVIDIA card it uses the graphics card by itself - but only if the PyTorch that
got installed is a CUDA build; a plain pip install on Windows is usually the processor-only one. The run says which it is.)

What it reads and writes:
  * Your photos and the teaching folder are only READ.
  * Everything goes into --out (default: finder_run next to this script):
      dataset/            the training set (shrunk copies of your photos + one label file each)
      train/weights/      last.pt is saved after every round, best.pt whenever it improves (so a stop loses little)
      report.txt          old finder vs new finder on the test photos, and why it was or was not clearly better
      result.json         the same numbers, for the app
      finder.onnx         the new finder, written whether or not it was clearly better (see judge() below)

Three groups of photos, chosen by a fixed formula on the photo's file name (so adding photos never moves one across):
  * test  - one photo in five. Never used for anything but the final before/after score. Same photos the app
            keeps aside for the reader.
  * tune  - about one in seven of the rest. Only used to pick the best round and to stop early.
  * train - everything else.
The best round is chosen on the tune photos, not the test photos, so the final score is not flattered by the choice.

Only boxes the app is sure of are used: ones that were marked (by you, with M) and ones where the app found the stamp and
read the date you confirmed. Boxes marked loose or check are left out unless you pass --all-kinds.

The finder is Will Pike's YOLO model (AGPL-3.0, see docs/THIRD-PARTY.md). A copy you fine-tune is still under that
licence; keeping it for your own use is fine.
"""
import argparse
import csv
import hashlib
import json
import os
import shutil
import sys
import time
from pathlib import Path

HF_REPO = "pike00/yolo-date-stamp-detector"
TRUSTED = {"marked", "read", "enhanced"}
MAX_SIDE = 1280          # photos are shrunk to this long side for training (the finder looks at 640 anyway)
# A test set of ten photos cannot tell a real gain from luck (one photo is 10%), so a run needs a few more.
# MIN_TRAIN counts the train and tune photos together (the app counts them together too).
MIN_TRAIN, MIN_TEST = 60, 20
MIN_TUNE = 5             # fewer than this and there is nothing to pick the best round with
# The new finder is only switched on by itself when it is clearly better on photos neither trained on:
BETTER_MAP50 = 0.01      # mAP@0.5 must go up by at least this much ...
RECALL_SLACK = 0.01      # ... the share of stamps it finds (at the app's confidence) may not drop by more than this ...
EXTRA_SLACK = 0.10       # ... and the boxes per photo that are NOT on a stamp may not rise by more than this
PRECISION_SLACK = 0.03   # (used instead of EXTRA_SLACK only when the app's way of counting could not be run)
APP_CONF = 0.30          # boxes below this confidence are ignored by the app (ember_core::finder::CONF_MIN)
APP_MAX_BOXES = 3        # and it keeps at most this many per photo (ember_core::finder MAX_DETECTIONS)
MATCH_IOU = 0.5          # a box counts as on the stamp when it overlaps yours at least this much
SIDES = ("train", "tune", "test")

MACHINE = False          # --machine: print @@ lines the app reads for its progress bar


def say(kind: str, text: str = ""):
    """A progress line for the app (nothing when run by hand)."""
    if MACHINE:
        print(f"@@{kind} {text}".rstrip(), flush=True)


def die(message: str):
    say("ERROR", message)
    sys.exit(message)


# ------------------------------------------------------------------------------------------ same rules as the app

def fnv1a64(text: str) -> int:
    h = 0xCBF29CE484222325
    for b in text.encode("utf-8"):
        h ^= b
        h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def photo_key(photo: str) -> str:
    """The file name alone, lower case - exactly ember_core::learn::data::photo_key."""
    k = photo.strip().replace("\\", "/").lower()
    name = k.rsplit("/", 1)[-1]
    return name if name else k


def is_test_photo(photo: str) -> bool:
    """One photo in five - exactly ember_core::learn::data::is_held_out."""
    return fnv1a64(photo_key(photo)) % 5 == 0


def base_side(photo: str) -> str:
    k = fnv1a64(photo_key(photo))
    if k % 5 == 0:
        return "test"
    return "tune" if (k // 5) % 7 == 0 else "train"


# ------------------------------------------------------------------------------------------ reading boxes.csv

def read_boxes(folder: Path):
    path = folder / "boxes.csv"
    if not path.is_file():
        return None
    rows = []
    with open(path, newline="", encoding="utf-8-sig") as f:
        for r in csv.DictReader(f):
            try:
                rows.append({
                    "photo": (r.get("photo") or "").strip(),
                    "width": int(r["width"]), "height": int(r["height"]),
                    "x": int(r["x"]), "y": int(r["y"]), "w": int(r["w"]), "h": int(r["h"]),
                    "how": (r.get("how") or "").strip().lower(),
                    "date": (r.get("date") or "").strip(),
                })
            except (KeyError, TypeError, ValueError):
                continue
    return rows


def sensible(r) -> bool:
    return (r["photo"] and r["width"] >= 16 and r["height"] >= 16 and r["w"] >= 4 and r["h"] >= 4
            and r["x"] + r["w"] <= r["width"] and r["y"] + r["h"] <= r["height"])


def to_rgb(im):
    """8-bit RGB the way the app decodes it. The app keeps the top 8 bits of a 16-bit picture; Pillow's own
    conversion would clip it to white."""
    if im.mode.startswith("I"):
        import numpy as np
        a = np.asarray(im).astype("float32")
        if a.size and a.max() > 255:
            a = a / 256.0
        from PIL import Image as _Image
        return _Image.fromarray(a.clip(0, 255).astype("uint8"), "L").convert("RGB")
    return im.convert("RGB")


def out_name(photo: str) -> str:
    stem = "".join(c if c.isalnum() or c in "-_" else "_" for c in Path(photo).stem)[:60] or "photo"
    return f"{stem}_{hashlib.sha1(photo.lower().encode('utf-8')).hexdigest()[:8]}"


# ------------------------------------------------------------------------------------------ the training set

def assign_sides(photos):
    """train / tune / test for each photo, by the fixed formula - with a few photos moved from train to tune when
    the formula gave too few (a small set), so the choice of best round always has something to go on."""
    sides = {p: base_side(p) for p in photos}
    tune = [p for p in photos if sides[p] == "tune"]
    if len(tune) < MIN_TUNE:
        spare = sorted((p for p in photos if sides[p] == "train"), key=lambda p: fnv1a64(photo_key(p)) // 5)
        for p in spare[:MIN_TUNE - len(tune)]:
            sides[p] = "tune"
    return sides


def build_dataset(folders, out: Path, all_kinds: bool):
    from PIL import Image

    seen, chosen, left_out = set(), [], []
    found_any = False
    for folder in folders:
        rows = read_boxes(folder)
        if rows is None:
            print(f"  {folder}: no boxes.csv here (the app writes it when you confirm a photo with 'Keep a picture of every stamp I confirm' on)")
            continue
        found_any = True
        for r in rows:
            key = r["photo"].replace("\\", "/").lower()
            if key in seen:
                continue
            seen.add(key)
            name = Path(r["photo"]).name or r["photo"]
            if not sensible(r):
                left_out.append(f"{name}: the box does not fit on the photo")
            elif not all_kinds and r["how"] not in TRUSTED:
                left_out.append(f"{name}: box kind '{r['how'] or '?'}' is not trusted (use --all-kinds to include)")
            elif not Path(r["photo"]).is_file():
                left_out.append(f"{name}: the photo is not at {r['photo']} any more")
            else:
                chosen.append(r)
    if not found_any:
        die("None of those folders has a boxes.csv yet. In RetroDate open Settings > Teaching, turn on 'Keep a picture of "
            "every stamp I confirm' (step 1) and confirm photos - or press 'Add the dates I already confirmed' for the "
            "photos that are open - then run this again.")

    ds = out / "dataset"
    # an earlier version of this script used images/val: nothing may be left behind in it
    for old in ("images/val", "labels/val"):
        shutil.rmtree(ds / old, ignore_errors=True)
    for side in SIDES:
        (ds / "images" / side).mkdir(parents=True, exist_ok=True)
        (ds / "labels" / side).mkdir(parents=True, exist_ok=True)

    sides = assign_sides([r["photo"] for r in chosen])
    n = {s: 0 for s in SIDES}
    kept = {s: set() for s in SIDES}
    marked = 0
    for i, r in enumerate(chosen, 1):
        name = Path(r["photo"]).name
        side = sides[r["photo"]]
        stem = out_name(r["photo"])
        img_path = ds / "images" / side / f"{stem}.jpg"
        lbl_path = ds / "labels" / side / f"{stem}.txt"
        try:
            if not img_path.is_file():
                with Image.open(r["photo"]) as im:
                    # the app reads pixels as stored; a rotation flag would move the box, so it is not applied
                    w, h = im.size
                    if (w, h) != (r["width"], r["height"]):
                        if abs(w / h - r["width"] / r["height"]) > 0.01:
                            left_out.append(f"{name}: the photo changed shape since its box was saved")
                            continue
                    im = to_rgb(im)
                    scale = min(1.0, MAX_SIDE / max(w, h))
                    if scale < 1.0:
                        im = im.resize((max(1, round(w * scale)), max(1, round(h * scale))), Image.LANCZOS)
                    tmp = img_path.with_suffix(".tmp.jpg")
                    im.save(tmp, "JPEG", quality=95)
                    os.replace(tmp, img_path)
        except Exception as e:  # one bad photo must not stop the rest
            left_out.append(f"{name}: could not open it ({e})")
            continue
        W, H = r["width"], r["height"]
        cx, cy = (r["x"] + r["w"] / 2) / W, (r["y"] + r["h"] / 2) / H
        lbl_path.write_text(f"0 {cx:.6f} {cy:.6f} {r['w'] / W:.6f} {r['h'] / H:.6f}\n", encoding="utf-8")
        n[side] += 1
        kept[side].add(stem)
        marked += r["how"] == "marked"
        if i % 25 == 0 or i == len(chosen):
            if MACHINE:
                say("PREP", f"{i} {len(chosen)}")
            else:
                print(f"  prepared {i} of {len(chosen)} photos", end="\r")
    if not MACHINE:
        print()
    # Remove what no longer belongs: a photo whose date was cleared, or that moved from one group to another since
    # the last run (a copy in the wrong group would be trained on AND tested on).
    for side in SIDES:
        for p in (ds / "images" / side).glob("*.jpg"):
            if p.stem not in kept[side]:
                p.unlink(missing_ok=True)
        for p in (ds / "labels" / side).glob("*.txt"):
            if p.stem not in kept[side]:
                p.unlink(missing_ok=True)

    # Ultralytics keeps a cache of the labels and trusts it when the file SIZES are unchanged. A box moved by a few
    # pixels writes the same number of characters, so without this the old box would be trained on.
    for cache in (ds / "labels").glob("*.cache"):
        cache.unlink(missing_ok=True)

    (ds / "data.yaml").write_text(
        f"path: {ds.resolve().as_posix()}\ntrain: images/train\nval: images/tune\ntest: images/test\n"
        f"names:\n  0: date_stamp\n", encoding="utf-8")
    (out / "left_out.txt").write_text("\n".join(left_out) + ("\n" if left_out else ""), encoding="utf-8")
    print(f"Training set: {n['train']} photos to practise on, {n['tune']} to pick the best round with, {n['test']} kept "
          f"aside to test with ({marked} marked). {len(left_out)} left out - reasons in {out / 'left_out.txt'}")
    return ds / "data.yaml", n


# ------------------------------------------------------------------------------------------ the finder

def base_weights(arg):
    if arg:
        p = Path(arg)
        if not p.is_file():
            die(f"--base {p} is not a file")
        return p
    from huggingface_hub import hf_hub_download, list_repo_files
    files = [f for f in list_repo_files(HF_REPO) if f.endswith(".pt")]
    if not files:
        die(f"No .pt weights found in {HF_REPO}; pass --base <file.pt>")
    files.sort(key=lambda f: (0 if "best" in f.lower() else 1, len(f)))
    print(f"Starting from the finder the app uses: {HF_REPO} / {files[0]}")
    return Path(hf_hub_download(HF_REPO, files[0]))


def read_truth(label_file: Path):
    """The real boxes of one photo: (centre x, centre y, width, height) as fractions of the photo."""
    out = []
    try:
        for line in label_file.read_text(encoding="utf-8").splitlines():
            p = line.split()
            if len(p) >= 5:
                out.append(tuple(float(v) for v in p[1:5]))
    except OSError:
        pass
    return out


def iou_xywh(a, b) -> float:
    ax1, ay1, ax2, ay2 = a[0] - a[2] / 2, a[1] - a[3] / 2, a[0] + a[2] / 2, a[1] + a[3] / 2
    bx1, by1, bx2, by2 = b[0] - b[2] / 2, b[1] - b[3] / 2, b[0] + b[2] / 2, b[1] + b[3] / 2
    iw = max(0.0, min(ax2, bx2) - max(ax1, bx1))
    ih = max(0.0, min(ay2, by2) - max(ay1, by1))
    inter = iw * ih
    union = a[2] * a[3] + b[2] * b[3] - inter
    return inter / union if union > 0 else 0.0


def match_boxes(truth, preds, thr: float = MATCH_IOU):
    """(found, missed, extra) for one photo: each real box takes the best-overlapping unused predicted box."""
    used = set()
    found = 0
    for t in truth:
        best, best_iou = None, thr
        for j, p in enumerate(preds):
            if j in used:
                continue
            v = iou_xywh(t, p)
            if v >= best_iou:
                best, best_iou = j, v
        if best is not None:
            used.add(best)
            found += 1
    return found, len(truth) - found, len(preds) - len(used)


def app_metrics(weights, side_dir: Path, imgsz: int):
    """What the app would do with this finder on these photos: boxes at the app's confidence (0.30 or more, at most
    three per photo), each matched to your real box. 'found' is the share of real stamps found; 'extra' is the
    number of boxes per photo that are NOT on a stamp. Ultralytics' own precision and recall are taken at whatever
    confidence suits the model best, which is not the one the app uses."""
    from ultralytics import YOLO
    model = YOLO(str(weights))
    labels_dir = side_dir.parent.parent / "labels" / side_dir.name
    found = missed = extra = photos = 0
    for img in sorted(side_dir.glob("*.jpg")):
        truth = read_truth(labels_dir / f"{img.stem}.txt")
        if not truth:
            continue
        res = model.predict(str(img), imgsz=imgsz, conf=APP_CONF, iou=0.5, max_det=APP_MAX_BOXES, verbose=False)[0]
        preds = [tuple(b) for b in res.boxes.xywhn.tolist()]
        f, m, e = match_boxes(truth, preds)
        found, missed, extra, photos = found + f, missed + m, extra + e, photos + 1
    if photos == 0:
        return None
    total = found + missed
    return {"found": found / total if total else 0.0, "extra": extra / photos}


def score(weights, data_yaml, imgsz, batch, out: Path, name: str):
    """mAP on the test photos, and - when it can be done - the app's own way of counting."""
    from ultralytics import YOLO
    m = YOLO(str(weights)).val(data=str(data_yaml), split="test", imgsz=imgsz, batch=batch, workers=0, plots=False,
                               verbose=False, project=str(out), name=name, exist_ok=True)
    r = {"map50": float(m.box.map50), "map": float(m.box.map), "precision": float(m.box.mp),
         "recall": float(m.box.mr), "extra": 0.0, "app": False}
    try:
        a = app_metrics(weights, Path(data_yaml).parent / "images" / "test", imgsz)
    except Exception as e:  # a courtesy number: never worth losing the run over
        print(f"could not count boxes the way the app does ({e!r}); using the model's own precision and recall", flush=True)
        a = None
    if a:
        r["recall"], r["extra"], r["app"] = a["found"], a["extra"], True
    return r


def tune_map50(weights, data_yaml, imgsz, batch, out: Path, name: str):
    """mAP at 0.5 of these weights on the TUNING photos - the photos every teaching round is scored on - so it is the
    starting point of the app's chart. (The test photos are kept for the final before/after, not for this.)"""
    from ultralytics import YOLO
    m = YOLO(str(weights)).val(data=str(data_yaml), split="val", imgsz=imgsz, batch=batch, workers=0, plots=False,
                               verbose=False, project=str(out), name=name, exist_ok=True)
    return float(m.box.map50)


def export_onnx(weights, imgsz):
    """Export the way the build does (tools/finder/export_finder.py): opset 12 and the classic output layout first,
    because that is what the program's own ONNX runtime is known to load. A finder that cannot be loaded there is
    thrown away only after hours of teaching, so use the same recipe."""
    from ultralytics import YOLO
    last = None
    for opset in (12, 17):
        for extra in ({"end2end": False}, {}):
            for simplify in (True, False):
                try:
                    path = YOLO(str(weights)).export(format="onnx", imgsz=imgsz, opset=opset, simplify=simplify,
                                                     dynamic=False, batch=1, **extra)
                    print(f"exported with opset {opset} {extra} simplify={simplify}", flush=True)
                    return Path(path)
                except Exception as e:  # try the next combination
                    last = e
                    print(f"export failed with opset {opset} {extra} simplify={simplify}: {e!r}", flush=True)
    raise RuntimeError(f"could not export the finder to ONNX: {last!r}")


def metrics_line(m):
    return {k: round(float(v), 4) for k, v in m.items() if k != "app"}


def pct(v: float) -> str:
    return f"{v * 100:.0f}%"


def judge(before: dict, after: dict):
    """Is the new finder clearly better than the old one? Returns (better, reasons): `reasons` says, in words, every
    rule it failed (empty when it is clearly better), so the report can say WHY instead of only 'no'. The program
    switches to the new finder by itself only when `better` is true; otherwise it offers 'Use it anyway'."""
    reasons = []
    if after["map50"] < before["map50"] + BETTER_MAP50:
        reasons.append(
            f"its score went from {pct(before['map50'])} to {pct(after['map50'])}, and it has to go up by at least {pct(BETTER_MAP50)}"
        )
    if before["app"] and after["app"]:
        if after["recall"] < before["recall"] - RECALL_SLACK:
            reasons.append(f"it finds fewer of your stamps ({pct(after['recall'])} of them, it was {pct(before['recall'])})")
        if after["extra"] > before["extra"] + EXTRA_SLACK:
            reasons.append(
                f"it puts more boxes where there is no stamp ({after['extra']:.2f} per photo, it was {before['extra']:.2f}; "
                f"it may go up by at most {EXTRA_SLACK:.2f})"
            )
    else:
        if after["recall"] < before["recall"] - RECALL_SLACK:
            reasons.append(f"it finds fewer of your stamps ({pct(after['recall'])} of them, it was {pct(before['recall'])})")
        if after["precision"] < before["precision"] - PRECISION_SLACK:
            reasons.append(f"its boxes are right less often ({pct(after['precision'])}, it was {pct(before['precision'])})")
    return (not reasons, reasons)


def verdict_text(better: bool, reasons, before: dict, after: dict) -> str:
    """The sentence the report and the app show."""
    if better:
        return "The new finder is clearly better on the test photos."
    text = "The new finder is NOT clearly better on the test photos, because " + "; and ".join(reasons) + "."
    if after["map50"] > before["map50"]:
        text += " Its score is higher, though, so you can still choose to use it anyway."
    else:
        text += " More photos with boxes you drew (M in Review) usually help most."
    return text


def batch_sizes(first: int):
    """The batch size to try, then smaller ones if the graphics card runs out of memory."""
    out = []
    for b in (first, 4, 2):
        if 1 <= b <= first and b not in out:
            out.append(b)
    return out


def is_out_of_memory(e: Exception) -> bool:
    t = str(e).lower()
    return "out of memory" in t or "cuda error: out of memory" in t


def device_note():
    """Where teaching will run, in words - and a warning when this PC has an NVIDIA graphics card that the installed
    PyTorch cannot use (a plain pip install on Windows usually gets the processor-only build, and nothing else says so).
    Returns (where, warning or None). Never raises: it is only a message."""
    try:
        import torch
    except Exception:
        return "the processor", None
    try:
        if torch.cuda.is_available():
            try:
                name = str(torch.cuda.get_device_name(0))
            except Exception:
                name = "NVIDIA"
            return f"the graphics card ({name})", None
    except Exception:
        pass
    warning = None
    try:
        import subprocess
        if shutil.which("nvidia-smi"):
            r = subprocess.run(["nvidia-smi", "-L"], capture_output=True, text=True, timeout=15,
                               creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
            if r.returncode == 0 and "GPU" in (r.stdout or ""):
                warning = ("This PC has an NVIDIA graphics card, but the PyTorch that is installed cannot use it, so teaching "
                           "runs on the processor and is much slower. Installing the CUDA build of PyTorch (see the install "
                           "page on pytorch.org) fixes that.")
    except Exception:
        pass
    return "the processor (no graphics card in use)", warning


def teach(base: Path, data_yaml: Path, out: Path, a):
    from ultralytics import YOLO
    sizes = batch_sizes(a.batch)
    for k, b in enumerate(sizes):
        try:
            model = YOLO(str(base))
            if MACHINE:
                model.add_callback("on_fit_epoch_end", epoch_callback)
            model.train(
                data=str(data_yaml), epochs=a.epochs, imgsz=a.imgsz, batch=b, workers=0,
                # patience = rounds in a row without a better tuning score before it stops; with --no-early-stop it is
                # one more than the number of rounds, so it can never be reached
                project=str(out), name="train", exist_ok=True, patience=(a.epochs + 1 if a.no_early_stop else 15), seed=0,
                # optimizer="auto" would pick its own learning rate and ignore lr0; fine-tuning needs a small, known one
                optimizer="AdamW", lr0=0.0005, lrf=0.1, warmup_epochs=1, close_mosaic=5, mosaic=0.5,
                # a stamp is never mirrored or tilted on a print, so the picture is not either
                fliplr=0.0, flipud=0.0, degrees=0.0, plots=False,
            )
            return
        except Exception as e:
            if is_out_of_memory(e) and k + 1 < len(sizes):
                print(f"Out of memory at {b} photos at a time; trying {sizes[k + 1]}.", flush=True)
                try:
                    import torch
                    torch.cuda.empty_cache()
                except Exception:
                    pass
                shutil.rmtree(out / "train", ignore_errors=True)
                continue
            raise


def main():
    global MACHINE
    ap = argparse.ArgumentParser(description="Teach the stamp finder from the boxes RetroDate saved.")
    ap.add_argument("folders", nargs="+", help="teaching folder(s) with boxes.csv")
    ap.add_argument("--out", default=str(Path(__file__).resolve().parent / "finder_run"))
    ap.add_argument("--base", help="finder weights (.pt) to start from (default: the one the app bundles)")
    ap.add_argument("--epochs", type=int, default=60)
    ap.add_argument("--imgsz", type=int, default=640, help="keep 640: the app runs the finder at 640")
    ap.add_argument("--batch", type=int, default=8)
    ap.add_argument("--all-kinds", action="store_true", help="also use boxes marked loose or check")
    ap.add_argument("--prepare-only", action="store_true", help="build and check the training set, then stop")
    ap.add_argument("--resume", action="store_true", help="carry on the last run from train/weights/last.pt")
    ap.add_argument("--no-early-stop", action="store_true",
                    help="go on to the last round even when the tuning score stops improving (the best round is still kept)")
    ap.add_argument("--machine", action="store_true", help="print @@ progress lines for the app")
    a = ap.parse_args()
    MACHINE = a.machine

    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    folders = [Path(f) for f in a.folders]
    for f in folders:
        if not f.is_dir():
            die(f"{f} is not a folder")

    # Nothing left over from an earlier run may be mistaken for this run's result.
    for name in ("finder.onnx", "result.json", "report.txt"):
        (out / name).unlink(missing_ok=True)
    if not a.resume and (out / "train").is_dir():
        shutil.rmtree(out / "train", ignore_errors=True)

    if not a.prepare_only:
        try:
            import ultralytics  # noqa: F401
            import huggingface_hub  # noqa: F401
        except ImportError:
            die("Missing a library. In a command prompt run: pip install ultralytics huggingface_hub onnx onnxslim")

    started = time.time()
    say("STAGE", "prepare|Getting your photos ready")
    if not MACHINE:
        print("Building the training set ...")
    data_yaml, n = build_dataset(folders, out, a.all_kinds)
    if n["train"] + n["tune"] < MIN_TRAIN or n["test"] < MIN_TEST:
        die(f"Not enough yet: at least {MIN_TRAIN} photos to practise on and {MIN_TEST} to test with are needed "
            f"(there are {n['train'] + n['tune']} and {n['test']}). Confirm more photos and run again.")
    if a.prepare_only:
        print(f"Done. Look through {out / 'dataset'} if you like; run again without --prepare-only to train.")
        return

    try:
        base = base_weights(a.base)
    except SystemExit:
        raise
    except Exception as e:
        die(f"Could not get Will Pike's finder from Hugging Face ({type(e).__name__}: {e}). "
            f"Check the internet connection and try again.")
    say("STAGE", "baseline|Testing the finder you have now")
    print("Testing the finder you have now on the test photos ...", flush=True)
    before = score(base, data_yaml, a.imgsz, a.batch, out, "test_before")
    if MACHINE:
        # the dashed starting line of the app's chart: the finder you have now, on the tuning photos the rounds are scored on
        try:
            say("BASE", f"{tune_map50(base, data_yaml, a.imgsz, a.batch, out, 'tune_before'):.4f} {n['tune']}")
        except Exception as e:  # a courtesy line: never worth losing the run over
            print(f"could not score the finder you have on the tuning photos ({e!r}); the chart will have no starting line", flush=True)

    where, device_warning = device_note()
    print(f"Teaching will run on {where}.", flush=True)
    if device_warning:
        print(device_warning, flush=True)
        say("STAGE", "train|Teaching the finder on the processor - slow: this PC has a graphics card the installed PyTorch cannot use")
    else:
        say("STAGE", f"train|Teaching the finder on {where}")
    last = out / "train" / "weights" / "last.pt"
    if a.resume and last.is_file():
        from ultralytics import YOLO
        print(f"Carrying on from {last}", flush=True)
        model = YOLO(str(last))
        if MACHINE:
            model.add_callback("on_fit_epoch_end", epoch_callback)
        if a.no_early_stop:
            # a resumed run takes its settings, patience included, from the checkpoint, so the patience given to
            # train() below would be ignored: switch the early stop off on the trainer itself when it starts
            model.add_callback("on_train_start", no_early_stop_callback)
        model.train(resume=True)
    else:
        print(f"Teaching for up to {a.epochs} rounds "
              f"({'it goes on to the last round' if a.no_early_stop else 'it stops early when it stops getting better'}). "
              f"last.pt is saved after every round, so you can stop with Ctrl+C and use --resume.", flush=True)
        teach(base, data_yaml, out, a)
    best = out / "train" / "weights" / "best.pt"
    if not best.is_file():
        die(f"Training ended without {best}; nothing was changed.")
    say("STAGE", "final|Testing the new finder")
    print("Testing the new finder on the same test photos ...", flush=True)
    after = score(best, data_yaml, a.imgsz, a.batch, out, "test_after")

    better, reasons = judge(before, after)
    verdict = verdict_text(better, reasons, before, after)
    rows = ["map50", "map", "precision", "recall"] + (["extra"] if before["app"] and after["app"] else [])
    lines = [
        f"Test photos: {n['test']} (never trained on, never used to pick a round). "
        f"Practice photos: {n['train']}, tuning photos: {n['tune']}.",
        "                 before    after",
        *(f"{k:<16} {before[k]:7.3f}  {after[k]:7.3f}" for k in rows),
        "(recall and extra are at the app's own settings: confidence 0.30 or more, at most 3 boxes; "
        "extra = boxes per photo that are not on a stamp)" if "extra" in rows else
        "(the app's own way of counting could not be run, so precision and recall are Ultralytics' own)",
        "",
        verdict,
    ]
    report = "\n".join(lines) + "\n"
    (out / "report.txt").write_text(report, encoding="utf-8")
    print(report, flush=True)

    # The new finder is exported whether or not it was clearly better: the program only switches to it by itself when
    # it was, but the owner can choose "Use it anyway" - which needs the file.
    wrote = False
    export_error = ""
    say("STAGE", "export|Saving the new finder")
    print("Exporting to ONNX (the format the app runs) ...", flush=True)
    try:
        exported = export_onnx(best, a.imgsz)
        target = out / "finder.onnx"
        shutil.copyfile(exported, target)
        wrote = True
        print(f"Done: {target}", flush=True)
    except Exception as e:  # the teaching worked; do not lose that news
        export_error = str(e)
        print(export_error, flush=True)
    (out / "result.json").write_text(json.dumps({
        "trainPhotos": n["train"] + n["tune"], "tunePhotos": n["tune"], "testPhotos": n["test"],
        "before": metrics_line(before), "after": metrics_line(after),
        "better": bool(better), "reasons": reasons, "onnx": wrote, "exportError": export_error, "base": str(base),
        "minutes": round((time.time() - started) / 60, 1), "message": verdict,
    }, indent=2), encoding="utf-8")


def no_early_stop_callback(trainer):
    """Called by ultralytics when training starts, on a resumed run with --no-early-stop: make the trainer's early stop
    wait forever. Never raises (a message says so when this version of ultralytics does not look the way it expects)."""
    try:
        stopper = getattr(trainer, "stopper", None)
        if stopper is None:
            raise AttributeError("no stopper on the trainer")
        stopper.patience = float("inf")
        print("Early stopping is switched off for this resumed run.", flush=True)
    except Exception as e:
        print(f"could not switch off early stopping on this ultralytics version ({e!r}); the run may still stop early", flush=True)


_epoch_started = [None]


def epoch_callback(trainer):
    """Called by ultralytics after every round: tells the app how far along it is."""
    try:
        if _epoch_started[0] is None:
            _epoch_started[0] = time.time()
        m = getattr(trainer, "metrics", {}) or {}
        map50 = float(m.get("metrics/mAP50(B)", 0.0) or 0.0)
        say("EPOCH", f"{int(trainer.epoch) + 1} {int(trainer.epochs)} {map50:.4f}")
    except Exception:  # progress is a courtesy; it must never stop the training
        pass


if __name__ == "__main__":
    try:
        main()
    except (SystemExit, KeyboardInterrupt):
        raise
    except Exception as e:  # tell the app what went wrong in words, not just a traceback
        import traceback
        traceback.print_exc()
        say("ERROR", f"The finder run failed: {type(e).__name__}: {e}")
        sys.exit(1)
