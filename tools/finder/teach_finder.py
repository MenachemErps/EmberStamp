#!/usr/bin/env python
"""
teach_finder.py - teach the stamp finder (the YOLO model that says WHERE the stamp is) from your own photos.

Emberstamp writes boxes.csv next to labels.csv in its teaching folder: for every photo you confirm, where on the
whole photo the stamp is. This script turns those boxes into a training set, fine-tunes the finder from where it
is now (it never starts from scratch), tests the old and the new finder on the same photos neither trained on, and
only writes finder.onnx when the new one is clearly better.

    python teach_finder.py "<teaching folder>"
    python teach_finder.py "<teaching folder>" --prepare-only      # just build and check the training set
    python teach_finder.py "<teaching folder>" --resume            # carry on a run that was stopped
    python teach_finder.py "<teaching folder>" --base my_finder.pt # start from your own finder instead of Will Pike's

The app runs this same script (Settings > Teach Emberstamp > Stamp finder) and reads its progress lines (--machine).

Needs:  pip install ultralytics huggingface_hub onnx onnxslim
(PyTorch comes with ultralytics; with an NVIDIA card it uses the GPU by itself.)

What it reads and writes:
  * Your photos and the teaching folder are only READ.
  * Everything goes into --out (default: finder_run next to this script):
      dataset/            the training set (shrunk copies of your photos + one label file each)
      train/weights/      last.pt is saved after every round, best.pt whenever it improves (so a stop loses little)
      report.txt          old finder vs new finder on the test photos
      result.json         the same numbers, for the app
      finder.onnx         only when the new finder is clearly better than the old one (see BETTER_MAP50 below)

Which photos are kept aside to test with is decided by the photo's file name with the same fixed formula the app
uses for the reader (one photo in five), so the two never disagree and adding photos never moves one across.

Only boxes the app is sure of are used: ones you drew (marked) and ones where it read the date you confirmed (read,
enhanced). Boxes marked loose or check are left out unless you pass --all-kinds.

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
MIN_TRAIN, MIN_TEST = 60, 20
# The new finder only replaces the old one when it is clearly better on photos neither trained on:
BETTER_MAP50 = 0.01      # mAP@0.5 must go up by at least this much ...
RECALL_SLACK = 0.01      # ... the share of stamps found may not drop by more than this ...
PRECISION_SLACK = 0.03   # ... and the share of its boxes that are right may not drop by more than this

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
    return fnv1a64(photo_key(photo)) % 5 == 0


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

def build_dataset(folders, out: Path, all_kinds: bool):
    from PIL import Image, ImageOps

    seen, chosen, left_out = set(), [], []
    found_any = False
    for folder in folders:
        rows = read_boxes(folder)
        if rows is None:
            print(f"  {folder}: no boxes.csv here (the app writes it when you confirm a photo with 'Save stamp crops' on)")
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
        die("None of those folders has a boxes.csv yet. In Emberstamp turn on 'Save stamp crops when I confirm a date' "
            "(Settings > Teach the reader) and confirm photos - or press 'Save all confirmed now' for the photos that are "
            "open - then run this again.")

    ds = out / "dataset"
    for sub in ("images/train", "images/val", "labels/train", "labels/val"):
        (ds / sub).mkdir(parents=True, exist_ok=True)
    n = {"train": 0, "val": 0}
    marked = 0
    for i, r in enumerate(chosen, 1):
        name = Path(r["photo"]).name
        side = "val" if is_test_photo(r["photo"]) else "train"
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
        marked += r["how"] == "marked"
        if i % 25 == 0 or i == len(chosen):
            if MACHINE:
                say("PREP", f"{i} {len(chosen)}")
            else:
                print(f"  prepared {i} of {len(chosen)} photos", end="\r")
    if not MACHINE:
        print()
    # remove pictures of photos that are no longer in the set (a date cleared since the last run)
    keep = {out_name(r["photo"]) for r in chosen}
    for side in ("train", "val"):
        for p in (ds / "images" / side).glob("*.jpg"):
            if p.stem not in keep:
                p.unlink(missing_ok=True)
                (ds / "labels" / side / f"{p.stem}.txt").unlink(missing_ok=True)

    # Ultralytics keeps a cache of the labels and trusts it when the file SIZES are unchanged. A box moved by a few
    # pixels writes the same number of characters, so without this the old box would be trained on.
    for cache in (ds / "labels").glob("*.cache"):
        cache.unlink(missing_ok=True)

    (ds / "data.yaml").write_text(
        f"path: {ds.resolve().as_posix()}\ntrain: images/train\nval: images/val\nnames:\n  0: date_stamp\n", encoding="utf-8")
    (out / "left_out.txt").write_text("\n".join(left_out) + ("\n" if left_out else ""), encoding="utf-8")
    print(f"Training set: {n['train']} photos to practise on, {n['val']} kept aside to test with "
          f"({marked} marked by hand or by the finder). {len(left_out)} left out - reasons in {out / 'left_out.txt'}")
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


def score(weights, data_yaml, imgsz, batch):
    from ultralytics import YOLO
    m = YOLO(str(weights)).val(data=str(data_yaml), imgsz=imgsz, batch=batch, workers=0, plots=False, verbose=False)
    return {"map50": float(m.box.map50), "map": float(m.box.map), "precision": float(m.box.mp), "recall": float(m.box.mr)}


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
    return {k: round(float(v), 4) for k, v in m.items()}


def main():
    global MACHINE
    ap = argparse.ArgumentParser(description="Teach the stamp finder from the boxes Emberstamp saved.")
    ap.add_argument("folders", nargs="+", help="teaching folder(s) with boxes.csv")
    ap.add_argument("--out", default=str(Path(__file__).resolve().parent / "finder_run"))
    ap.add_argument("--base", help="finder weights (.pt) to start from (default: the one the app bundles)")
    ap.add_argument("--epochs", type=int, default=60)
    ap.add_argument("--imgsz", type=int, default=640, help="keep 640: the app runs the finder at 640")
    ap.add_argument("--batch", type=int, default=8)
    ap.add_argument("--all-kinds", action="store_true", help="also use boxes marked loose or check")
    ap.add_argument("--prepare-only", action="store_true", help="build and check the training set, then stop")
    ap.add_argument("--resume", action="store_true", help="carry on the last run from train/weights/last.pt")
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
    if n["train"] < MIN_TRAIN or n["val"] < MIN_TEST:
        die(f"Not enough yet: at least {MIN_TRAIN} photos to practise on and {MIN_TEST} to test with are needed "
            f"(there are {n['train']} and {n['val']}). Confirm more photos and run again.")
    if a.prepare_only:
        print(f"Done. Look through {out / 'dataset'} if you like; run again without --prepare-only to train.")
        return

    from ultralytics import YOLO

    base = base_weights(a.base)
    say("STAGE", "baseline|Testing the finder you have now")
    print("Testing the finder you have now on the test photos ...", flush=True)
    before = score(base, data_yaml, a.imgsz, a.batch)

    say("STAGE", "train|Teaching the finder")
    last = out / "train" / "weights" / "last.pt"
    if a.resume and last.is_file():
        print(f"Carrying on from {last}", flush=True)
        model = YOLO(str(last))
        if MACHINE:
            model.add_callback("on_fit_epoch_end", epoch_callback)
        model.train(resume=True)
    else:
        print(f"Teaching for up to {a.epochs} rounds (it stops early when it stops getting better). "
              f"last.pt is saved after every round, so you can stop with Ctrl+C and use --resume.", flush=True)
        model = YOLO(str(base))
        if MACHINE:
            model.add_callback("on_fit_epoch_end", epoch_callback)
        model.train(
            data=str(data_yaml), epochs=a.epochs, imgsz=a.imgsz, batch=a.batch, workers=0,
            project=str(out), name="train", exist_ok=True, patience=15, seed=0,
            # optimizer="auto" would pick its own learning rate and ignore lr0; fine-tuning needs a small, known one
            optimizer="AdamW", lr0=0.0005, lrf=0.1, warmup_epochs=1, close_mosaic=5, mosaic=0.5,
            # a stamp is never mirrored or tilted on a print, so the picture is not either
            fliplr=0.0, flipud=0.0, degrees=0.0, plots=False,
        )
    best = out / "train" / "weights" / "best.pt"
    if not best.is_file():
        die(f"Training ended without {best}; nothing was changed.")
    say("STAGE", "final|Testing the new finder")
    print("Testing the new finder on the same test photos ...", flush=True)
    after = score(best, data_yaml, a.imgsz, a.batch)

    better = (after["map50"] >= before["map50"] + BETTER_MAP50
              and after["recall"] >= before["recall"] - RECALL_SLACK
              and after["precision"] >= before["precision"] - PRECISION_SLACK)
    verdict = ("The new finder is clearly better on the test photos." if better else
               "The new finder is NOT clearly better on the test photos, so no finder.onnx was written and nothing changes. "
               "More photos with boxes you drew (M in Review) usually help most.")
    lines = [
        f"Test photos: {n['val']} (never trained on). Practice photos: {n['train']}.",
        "                 before    after",
        *(f"{k:<16} {before[k]:7.3f}  {after[k]:7.3f}" for k in ("map50", "map", "precision", "recall")),
        "",
        verdict,
        "(The best round is picked on these same test photos, so treat a small gain with care.)",
    ]
    report = "\n".join(lines) + "\n"
    (out / "report.txt").write_text(report, encoding="utf-8")
    print(report, flush=True)

    wrote = False
    export_error = ""
    if better:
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
        "trainPhotos": n["train"], "testPhotos": n["val"],
        "before": metrics_line(before), "after": metrics_line(after),
        "better": bool(better), "onnx": wrote, "exportError": export_error, "base": str(base),
        "minutes": round((time.time() - started) / 60, 1), "message": verdict,
    }, indent=2), encoding="utf-8")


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
    main()
