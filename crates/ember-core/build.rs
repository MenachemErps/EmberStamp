//! Bundle the trained models into the engine: the stamp reader (`assets/stampnet.bin`, made by
//! `tools/stampnet/train.py`) and the stamp finder (`assets/finder.onnx`, exported by the Build
//! workflow with `tools/finder/export_finder.py`). A model that is missing is embedded as an empty
//! file and the engine does without it, so the crate always builds.

use std::{env, fs, path::Path};

fn main() {
    let out = env::var("OUT_DIR").expect("OUT_DIR");
    println!("cargo:rerun-if-changed=assets");
    for name in ["stampnet.bin", "stampnet_check.bin", "finder.onnx"] {
        let src = Path::new("assets").join(name);
        println!("cargo:rerun-if-changed={}", src.display());
        let bytes = fs::read(&src).unwrap_or_default();
        fs::write(Path::new(&out).join(name), bytes).expect("write model to OUT_DIR");
    }
}
