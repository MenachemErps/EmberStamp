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
//!    fallback.
//! 7. [`date_parse::parse`] - turn `'98 7 15` into 1998-07-15, trying the common camera orders.
//! 8. [`exif`] / [`export`] - write the date into a copy of the file.
//!
//! [`engine::read_marked`] reads a box you drew much harder (several sizes, looser thresholds); the
//! finder's box is read the same way. A stamp is only ever read facing outward from the nearest edge.
//!
//! `analyze_image` and `analyze_path` below are the spot-aware ones; `engine::analyze_image` is the
//! plain search they fall back to. [`diag`] collects a plain-language trace of what they did, for the
//! app's log, when the app turns it on.

pub mod date_parse;
pub mod diag;
pub mod engine;
pub mod exif;
pub mod export;
pub mod finder;
pub mod imageops;
pub mod layout;
pub mod line_finder;
pub mod model;
pub mod sevenseg;
pub mod spot;
pub mod stamp_map;
pub mod stampnet;

pub use engine::{load_rgb, outward_rotation, read_area, read_marked, upright_crop, view_enhance};
pub use model::*;
pub use spot::{analyze_image, analyze_path};
