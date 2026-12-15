"""Download the stamp finder and export it to ONNX for the Rust engine.

    python tools/finder/export_finder.py finder-out/finder.onnx

The finder is a YOLO object detector fine-tuned by Will Pike to draw one box around the orange LED
date stamp on scanned 1980s-2000s photographs (Hugging Face: pike00/yolo-date-stamp-detector, AGPL-3.0,
see docs/THIRD-PARTY.md). The Build workflow runs this on a CI machine and caches the result; the
weights are never committed to the repository.

The export is tried the most Rust-friendly way first - the classic output layout, which needs only
basic operators - and then with the exporter's defaults. Whichever worked, the printed output shape
shows which layout the Rust side (crates/ember-core/src/finder.rs) will see; it understands both.
"""
import os
import shutil
import sys

REPO = "pike00/yolo-date-stamp-detector"
FILE = "best.pt"
SIZE = 640


def export(model):
    tries = []
    for opset in (12, 17):
        for extra in ({"end2end": False}, {}):
            tries.append((opset, extra))
    last = None
    for opset, extra in tries:
        try:
            path = model.export(format="onnx", imgsz=SIZE, opset=opset, simplify=True, dynamic=False, batch=1, **extra)
            print(f"exported with opset {opset} {extra}")
            return str(path)
        except Exception as e:  # keep trying the next combination
            last = e
            print(f"export failed with opset {opset} {extra}: {e!r}")
    raise SystemExit(f"could not export the finder: {last!r}")


def main():
    if len(sys.argv) != 2:
        raise SystemExit("usage: export_finder.py OUTPUT.onnx")
    out = sys.argv[1]
    from huggingface_hub import hf_hub_download
    from ultralytics import YOLO

    weights = hf_hub_download(REPO, FILE)
    print("weights:", weights)
    model = YOLO(weights)
    print("classes:", model.names)
    path = export(model)
    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    shutil.copy(path, out)
    print(f"wrote {out}: {os.path.getsize(out) / 1e6:.1f} MB")

    # Smoke test with a different runtime, so the log shows the real input and output shapes.
    import numpy as np
    import onnxruntime as ort

    sess = ort.InferenceSession(out, providers=["CPUExecutionProvider"])
    inp = sess.get_inputs()[0]
    print("input :", inp.name, inp.shape)
    blank = np.full((1, 3, SIZE, SIZE), 114.0 / 255.0, dtype=np.float32)
    for meta, arr in zip(sess.get_outputs(), sess.run(None, {inp.name: blank})):
        print("output:", meta.name, arr.shape, "max", float(arr.max()))
    ops = sorted({n.op_type for n in __import__("onnx").load(out).graph.node})
    print("operators:", ", ".join(ops))


if __name__ == "__main__":
    main()
