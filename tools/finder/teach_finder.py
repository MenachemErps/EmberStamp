#!/usr/bin/env python
"""
teach_finder.py - teach the stamp finder (the YOLO model that says WHERE the stamp is) from your own photos.

Emberstamp writes boxes.csv next to labels.csv in its teaching folder: for every photo you confirm, where on the
whole photo the stamp is. This script turns those boxes into a training set, fine-tunes the finder from where it
is now (it never starts from scratch), tests the old and the new finder on the same photos neither trained on, and
only writes finder.onnx when the new one is at least as good.

    python teach_finder.py "<teaching folder>"
    python teach_finder.py "<teaching folder>" --prepare-only      # just build and check the training set
    python teach_finder.py "<teaching folder>" --resume            # carry on a run that was stopped

Needs:  pip install ultralytics huggingface_hub onnx onnxslim
(PyTorch comes with ultralytics; with an NVIDIA card it uses the GPU by itself.)

What it reads and writes:
  * Your photos and the teaching folder are only READ.
  * Everything goes into --out (default: finder_run next to this script):
      dataset/            the training set (shrunk copies of your photos + one label file each)
      train/weights/      last.pt is saved after every round, best.pt whenever it improves (so a stop loses little)
      report.txt          old finder vs new finder on the test photos
      finder.onnx         only when the new finder is at least as good as the old one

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
import os
import shutil
import sys
from pathlib import Path

HF_REPO = "pike00/yolo-date-stamp-detector"
TRUSTED = {"marked", "read", "enhanced"}
MAX_SIDE = 1280          # photos are shrunk to this long side for training (the finder looks at 640 anyway)
MIN_TRAIN, MIN_TEST = 40, 10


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


def out_name(photo: str) -> str:
    stem = "".join(c if c.isalnum() or c in "-_" else "_" for c in Path(photo).stem)[:60] or "photo"
    return f"{stem}_{hashlib.sha1(photo.lower().encode('utf-8')).hexdigest()[:8]}"


# ------------------------------------------------------------------------------------------ the training set

def build_dataset(folders, out: Path, all_kinds: bool):
    from PIL import Image

    seen, chosen, left_out = set(), [], []
    found_any = False
    for folder in folders:
        rows = read_boxes(folder)
        if rows is None:
            print(f"  {folder}: no boxes.csv here (the app writes it once you confirm photos with this version)")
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
        sys.exit("None of those folders has a boxes.csv yet. Confirm photos in Emberstamp with 'Keep a picture of every "
                 "stamp I confirm' on (or press 'Save all confirmed now'), then run this again.")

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
                    im = im.convert("RGB")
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
            print(f"  prepared {i} of {len(chosen)} photos", end="\r")
    print()
    # remove pictures of photos that are no longer in the set (a date cleared since the last run)
    keep = {out_name(r["photo"]) for r in chosen}
    for side in ("train", "val"):
        for p in (ds / "images" / side).glob("*.jpg"):
            if p.stem not in keep:
                p.unlink(missing_ok=True)
                (ds / "labels" / side / f"{p.stem}.txt").unlink(missing_ok=True)

    (ds / "data.yaml").write_text(
        f"path: {ds.resolve().as_posix()}\ntrain: images/train\nval: images/val\nnames:\n  0: date_stamp\n", encoding="utf-8")
    (out / "left_out.txt").write_text("\n".join(left_out) + ("\n" if left_out else ""), encoding="utf-8")
    print(f"Training set: {n['train']} photos to practise on, {n['val']} kept aside to test with "
          f"({marked} with a box you drew). {len(left_out)} left out - reasons in {out / 'left_out.txt'}")
    return ds / "data.yaml", n


# ------------------------------------------------------------------------------------------ the finder

def base_weights(arg):
    if arg:
        p = Path(arg)
        if not p.is_file():
            sys.exit(f"--base {p} is not a file")
        return p
    from huggingface_hub import hf_hub_download, list_repo_files
    files = [f for f in list_repo_files(HF_REPO) if f.endswith(".pt")]
    if not files:
        sys.exit(f"No .pt weights found in {HF_REPO}; pass --base <file.pt>")
    files.sort(key=lambda f: (0 if "best" in f.lower() else 1, len(f)))
    print(f"Starting from the finder the app uses: {HF_REPO} / {files[0]}")
    return Path(hf_hub_download(HF_REPO, files[0]))


def score(weights, data_yaml, imgsz, batch):
    from ultralytics import YOLO
    m = YOLO(str(weights)).val(data=str(data_yaml), imgsz=imgsz, batch=batch, workers=0, plots=False, verbose=False)
    return {"map50": float(m.box.map50), "map": float(m.box.map), "precision": float(m.box.mp), "recall": float(m.box.mr)}


def main():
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
    a = ap.parse_args()

    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    folders = [Path(f) for f in a.folders]
    for f in folders:
        if not f.is_dir():
            sys.exit(f"{f} is not a folder")

    print("Building the training set ...")
    data_yaml, n = build_dataset(folders, out, a.all_kinds)
    if n["train"] < MIN_TRAIN or n["val"] < MIN_TEST:
        sys.exit(f"Not enough yet: at least {MIN_TRAIN} photos to practise on and {MIN_TEST} to test with are needed "
                 f"(there are {n['train']} and {n['val']}). Confirm more photos and run again.")
    if a.prepare_only:
        print(f"Done. Look through {out / 'dataset'} if you like; run again without --prepare-only to train.")
        return

    try:
        from ultralytics import YOLO
    except ImportError:
        sys.exit("Missing a library: pip install ultralytics huggingface_hub onnx onnxslim")

    base = base_weights(a.base)
    print("Testing the finder you have now on the test photos ...")
    before = score(base, data_yaml, a.imgsz, a.batch)

    last = out / "train" / "weights" / "last.pt"
    if a.resume and last.is_file():
        print(f"Carrying on from {last}")
        YOLO(str(last)).train(resume=True)
    else:
        print(f"Teaching for up to {a.epochs} rounds (it stops early when it stops getting better). "
              f"last.pt is saved after every round, so you can stop with Ctrl+C and use --resume.")
        YOLO(str(base)).train(
            data=str(data_yaml), epochs=a.epochs, imgsz=a.imgsz, batch=a.batch, workers=0,
            project=str(out), name="train", exist_ok=True, patience=15, seed=0, deterministic=True,
            lr0=0.001, warmup_epochs=1, close_mosaic=5, mosaic=0.5,
            # a stamp is never mirrored or tilted on a print, so the picture is not either
            fliplr=0.0, flipud=0.0, degrees=0.0, plots=False,
        )
    best = out / "train" / "weights" / "best.pt"
    if not best.is_file():
        sys.exit(f"Training ended without {best}; nothing was changed.")
    print("Testing the new finder on the same test photos ...")
    after = score(best, data_yaml, a.imgsz, a.batch)

    better = after["map50"] >= before["map50"] - 0.005 and after["recall"] >= before["recall"] - 0.01
    lines = [
        f"Test photos: {n['val']} (never trained on). Practice photos: {n['train']}.",
        "                 before    after",
        *(f"{k:<16} {before[k]:7.3f}  {after[k]:7.3f}" for k in ("map50", "map", "precision", "recall")),
        "",
        ("The new finder is at least as good: finder.onnx was written." if better else
         "The new finder is NOT better on the test photos, so no finder.onnx was written. More photos with boxes "
         "you drew (M in Review) usually help most."),
    ]
    report = "\n".join(lines) + "\n"
    (out / "report.txt").write_text(report, encoding="utf-8")
    print(report)
    if not better:
        return
    print("Exporting to ONNX (the format the app runs) ...")
    exported = Path(YOLO(str(best)).export(format="onnx", imgsz=a.imgsz, dynamic=False, simplify=True))
    target = out / "finder.onnx"
    shutil.copyfile(exported, target)
    print(f"Done: {target}")


if __name__ == "__main__":
    main()
