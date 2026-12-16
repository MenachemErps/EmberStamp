//! # ember-core
//!
//! The Emberstamp engine. It has no UI and no network code: it takes a scanned print and returns
//! where the orange date stamp is, what it says and how sure it is. It also writes the date back
//! into the file.
//!
//! Pipeline (see `docs/ALGORITHM.md` for the reasoning and the sources):
//!
//! 0. [`spot::analyze_image`] - when you have remembered where this camera prints its date, that
//!    exact spot is read very hard first ([`spot`]). Only when it gives nothing convincing does the
//!    search below run (unless the mode is "only my spots").
//! 1. [`finder::detect`] - when the trained finder is bundled it says where on the whole scan the
//!    stamp is (or that there is none); only that box is read hard. Without it, steps 2-5 do the
//!    searching alone.
//! 2. [`layout::print_rect`] - ignore the flat scanner-bed border around the print.
//! 3. [`layout::search_windows`] - a 4x6 print has its stamp along a long edge near a corner,
//!    printed facing outward. That gives four windows, each with the turn that makes it upright.
//! 4. [`stamp_map::score_map`] - how "glowing orange" each pixel is compared with its surroundings
//!    (colour + morphological top-hat).
//! 5. [`line_finder::find_rows`] - group the marks into rows shaped like a date stamp.
//! 6. [`stampnet::read`] - the trained reader reads each row from the colour pixels (when the
//!    model is bundled); [`sevenseg::read_row`] - the older segment-by-segment reader - is the
//!    fallback. When its top text is not a usable date, [`constrain`] looks for a better reading per
//!    character inside the year range, or says there is no date (and why), instead of reporting a guess.
//! 7. [`date_parse::parse`] - turn `'98 7 15` into 1998-07-15, trying the common camera orders. A year outside
//!    `EngineOptions::min_year .. max_year` is not a date; [`date_parse::out_of_range`] says which one it was.
//! 8. [`exif`] / [`export`] - write the date into a copy of the file.
//!
//! [`engine::read_marked`] reads a box you drew much harder (several sizes, looser thresholds); the
//! finder's box is read the same way. A stamp is only ever read facing outward from the nearest edge.
//!
//! [`boost`] wraps steps 0-7 and [`engine::read_marked`]: when they end with no date they are sure of,
//! it looks again with [`dots::find_rows`], which proposes rows of dots or dashes from how the ink is
//! built rather than how much there is (so a faint dot-matrix stamp, or one beside a red sleeve, is
//! still proposed) and has the trained reader read each. It can only add a "check", never an "ok".
//!
//! [`enhance`] is the OPTIONAL brightened read (off by default, `EngineOptions::enhance`): when it is on,
//! a box the steps above could not give a date for is read once more from a brightened copy, and what it
//! finds always waits for the user to check it (`analyze_image_ex` / `read_marked_ex` also say when that
//! happened). With it off, nothing differs from before.
//!
//! `EngineOptions::date_hints` (set by the app, one photo at a time) lets neighbouring photos' dates nudge the
//! reader towards a date it has real evidence for (see [`constrain`]); with no hints, nothing changes.
//!
//! [`learn`] lets the reader teach itself from the stamps you confirm: it trains on them, tests on stamps it has
//! not seen, and writes an ordinary reader file. [`stampnet::install_override`] switches the engine to such a file
//! at run time without rebuilding.
//!
//! `analyze_image`, `analyze_path` and `read_marked` below are [`boost`]'s; `engine::analyze_image` is
//! the plain search under them, and [`spot`] the spot-aware one in between. [`diag`] collects a
//! plain-language trace of what they did, for the app's log, when the app turns it on.

pub mod boost;
pub mod constrain;
pub mod date_parse;
pub mod diag;
pub mod dots;
pub mod engine;
pub mod enhance;
pub mod exif;
pub mod export;
pub mod finder;
pub mod imageops;
pub mod layout;
pub mod learn;
pub mod line_finder;
pub mod model;
pub mod sevenseg;
pub mod spot;
pub mod stamp_map;
pub mod stampnet;

pub use boost::{analyze_image, analyze_image_ex, analyze_path, read_marked, read_marked_ex};
pub use engine::{load_rgb, outward_rotation, read_area, upright_crop, view_enhance};
pub use model::*;
