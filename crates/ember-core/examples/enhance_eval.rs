//! The both-ways evaluation for the optional brightened read: does reading a brightened copy of a stamp
//! crop FIX more crops than it BREAKS?
//!
//!     cargo run -p ember-core --release --example enhance_eval -- <folder> [--render orange|gray|both]
//!
//! `<folder>` holds a `labels.csv` in the layout `tools/stampnet/train_stamps.py` and `stamp_picker.py`
//! use (columns `image,text,...`, the crop pictures next to it). Rows whose text starts with `?` (unchecked)
//! or is empty are skipped. For every labelled crop it reads
//!
//! * the ORIGINAL crop with the normal reader, and
//! * every brightened variant of the same crop (with `--render both`, in both drawings), and
//! * the voted result (the date most variants agree on),
//!
//! and compares each with the label (spaces ignored). It prints, per variant: **fixed** (original wrong,
//! variant right), **broken** (original right, variant wrong), **both right** and **both wrong**, and writes
//! `enhance_eval.csv` (one row per crop) to the current folder.
//!
//! Decision rule: a variant stays in `enhance::VARIANTS` only if it fixes more than it breaks, in the order
//! of "fixed". The feature is a fallback (only used when the original failed), so "fixed" matters most, but
//! "broken" is printed too, in case it is ever turned on for every read. If no variant fixes more than it
//! breaks, the better fix is training the reader on fainter versions of the crops, not this feature.
//!
//! Years outside the default range (1975-2015) do not count as a date for the voted result; change
//! `EngineOptions::default()` below if your photos are older or newer.

use ember_core::enhance::{self, Render, VARIANTS};
use ember_core::{stampnet, EngineOptions};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Spaces and the different apostrophes do not matter when comparing a reading with a label.
fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| if matches!(c, '\u{2019}' | '\u{2018}' | '`' | '\u{b4}') { '\'' } else { c })
        .collect()
}

fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            c => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

fn quote(s: &str) -> String {
    if s.contains(|c: char| matches!(c, ',' | '"' | '\n' | '\r')) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// [fixed, broken, both right, both wrong]
fn tally(stats: &mut BTreeMap<String, [usize; 4]>, key: String, original_ok: bool, variant_ok: bool) {
    let t = stats.entry(key).or_insert([0; 4]);
    match (original_ok, variant_ok) {
        (false, true) => t[0] += 1,
        (true, false) => t[1] += 1,
        (true, true) => t[2] += 1,
        (false, false) => t[3] += 1,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut folder: Option<PathBuf> = None;
    let mut render = "orange".to_string();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--render" {
            i += 1;
            render = args.get(i).cloned().unwrap_or_default();
        } else {
            folder = Some(PathBuf::from(&args[i]));
        }
        i += 1;
    }
    let Some(folder) = folder else {
        eprintln!("usage: enhance_eval <folder with labels.csv and the crops> [--render orange|gray|both]");
        std::process::exit(2);
    };
    let modes: Vec<(Render, &str)> = match render.as_str() {
        "orange" => vec![(Render::OrangeOnDark, "orange")],
        "gray" | "grey" => vec![(Render::Gray, "gray")],
        "both" => vec![(Render::OrangeOnDark, "orange"), (Render::Gray, "gray")],
        other => {
            eprintln!("--render must be orange, gray or both (not {other:?})");
            std::process::exit(2);
        }
    };
    if !stampnet::available() {
        eprintln!("The trained reader (stampnet.bin) is not bundled in this build, so there is nothing to compare.");
        std::process::exit(1);
    }
    let text = match std::fs::read_to_string(folder.join("labels.csv")) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("could not read {}: {e}", folder.join("labels.csv").display());
            std::process::exit(1);
        }
    };
    let rows = parse_csv(text.trim_start_matches('\u{feff}'));
    if rows.len() < 2 {
        eprintln!("labels.csv has no rows");
        std::process::exit(1);
    }
    // The columns: by the header's names when it has them, else the first two.
    let header: Vec<String> = rows[0].iter().map(|c| c.trim().to_lowercase()).collect();
    let img_col = header.iter().position(|c| c == "image").unwrap_or(0);
    let text_col = header.iter().position(|c| c == "text").unwrap_or(1);

    let opts = EngineOptions::default();
    let mut stats: BTreeMap<String, [usize; 4]> = BTreeMap::new();
    let mut csv = String::new();
    let mut head = vec!["image".to_string(), "label".to_string(), "original".to_string()];
    for (_, name) in &modes {
        for v in VARIANTS {
            head.push(format!("{}_{}", name, v.name()));
        }
        head.push(format!("{name}_voted"));
    }
    csv.push_str(&head.iter().map(|h| quote(h)).collect::<Vec<_>>().join(","));
    csv.push('\n');

    let (mut done, mut skipped, mut unreadable, mut original_right) = (0usize, 0usize, 0usize, 0usize);
    for r in rows.iter().skip(1) {
        let (Some(rel), Some(label)) = (r.get(img_col), r.get(text_col)) else { continue };
        let (rel, label) = (rel.trim().replace('\\', "/"), label.trim().to_string());
        if rel.is_empty() {
            continue;
        }
        if label.is_empty() || label.starts_with('?') {
            skipped += 1;
            continue;
        }
        let img = match image::open(folder.join(&rel)) {
            Ok(i) => i.to_rgb8(),
            Err(e) => {
                eprintln!("could not open {rel}: {e}");
                unreadable += 1;
                continue;
            }
        };
        let original = stampnet::read(&img, &opts).map(|n| n.text).unwrap_or_default();
        let original_ok = norm(&original) == norm(&label);
        if original_ok {
            original_right += 1;
        }
        let mut cols = vec![rel.clone(), label.clone(), original.clone()];
        for (render, name) in &modes {
            let reads = enhance::read_variants_with(&img, &opts, *render, None);
            for v in VARIANTS {
                let got = reads.iter().find(|x| x.variant == v).map(|x| x.text.clone()).unwrap_or_default();
                tally(&mut stats, format!("{name} / {}", v.name()), original_ok, norm(&got) == norm(&label));
                cols.push(got);
            }
            let voted = enhance::vote(&reads).map(|x| x.text).unwrap_or_default();
            tally(&mut stats, format!("{name} / voted"), original_ok, norm(&voted) == norm(&label));
            cols.push(voted);
        }
        csv.push_str(&cols.iter().map(|c| quote(c)).collect::<Vec<_>>().join(","));
        csv.push('\n');
        done += 1;
        if done % 25 == 0 {
            eprintln!("  {done} crops...");
        }
    }

    if let Err(e) = std::fs::write("enhance_eval.csv", csv) {
        eprintln!("could not write enhance_eval.csv: {e}");
    }
    println!(
        "\n{done} labelled crops compared ({skipped} skipped as unchecked, {unreadable} unreadable); the normal reader got {original_right} right ({:.0}%).",
        100.0 * original_right as f32 / done.max(1) as f32
    );
    println!("{:<28} {:>6} {:>7} {:>10} {:>10}   fixed - broken", "variant", "fixed", "broken", "both right", "both wrong");
    let mut keep = 0usize;
    for (key, t) in &stats {
        let net = t[0] as i64 - t[1] as i64;
        let verdict = if key.ends_with("/ voted") {
            ""
        } else if net > 0 {
            keep += 1;
            "  keep"
        } else {
            "  drop"
        };
        println!("{key:<28} {:>6} {:>7} {:>10} {:>10}   {net:+}{verdict}", t[0], t[1], t[2], t[3]);
    }
    println!("\nWrote enhance_eval.csv (one row per crop).");
    if keep == 0 {
        println!(
            "No variant fixes more than it breaks on these crops. The better fix is training the reader on fainter\nversions of the crops (augmentation in train_stamps.py), not this feature."
        );
    } else {
        println!("Keep only the variants marked 'keep' in enhance::VARIANTS, in the order of 'fixed'.");
    }
}
