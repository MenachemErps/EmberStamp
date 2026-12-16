//! The reader built into the program, as a file.
//!
//! A first teaching run starts from the reader the program shipped with, so it needs that reader's `ESN1` file.
//! `stampnet` keeps its own copy of the same bytes private; this is a second view of the same file written by
//! `build.rs` (a build without a bundled reader gets an empty file, and the engine copes).

static BUNDLED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/stampnet.bin"));

/// The built-in reader's file; empty when this build has none.
pub fn reader_bytes() -> &'static [u8] {
    BUNDLED
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_reader_file_is_a_reader_the_trainer_and_the_engine_both_load() {
        let b = reader_bytes();
        if b.is_empty() {
            eprintln!("no reader bundled in this build; skipping");
            return;
        }
        assert!(crate::stampnet::parse(b).is_some(), "the engine cannot load the bundled reader");
        let p = super::super::reader::Params::from_esn1(b).expect("the trainer can read the bundled reader");
        assert_eq!(p.to_esn1(), b, "writing it back gives the same file");
    }
}
