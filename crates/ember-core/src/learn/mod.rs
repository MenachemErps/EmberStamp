//! Learning inside the app: the reader teaches itself from the stamps you have confirmed.
//!
//! No machine-learning library is used. The reader is small (about 256 thousand numbers), so the few layers it
//! needs, their gradients, the CTC loss and the optimiser are written out here and checked against independent
//! calculations (see the tests in each file). What comes out is an ordinary `ESN1` reader file, the same
//! format the engine loads and `tools/stampnet/train_stamps.py` writes, so a model trained here can be
//! uploaded to the repository and bundled into the next build exactly like one trained on a PC by hand.
//!
//! * [`nn`], [`ctc`], [`optim`], [`rng`] - the building blocks
//! * [`reader`] - the network for training, and its file format
//! * [`augment`] - making every picture a little different each time it is used
//! * [`data`] - reading `labels.csv` folders and choosing which stamps are kept aside to test with
//! * [`boxes`] - `boxes.csv`: where the stamp is on each confirmed photo, which is what the stamp finder learns from
//! * [`train`] - the loop, the test on unseen stamps, and the rule for when a new reader is worth using
//! * [`library`] - counting what the teaching folders hold without opening a picture, and whether it is enough
//! * [`registry`] - the readers the app has taught itself: saved on disk, which one is in use, how to go back
//! * [`bundled`] - the reader built into the program, as a file (where a first run starts from)

pub mod augment;
pub mod boxes;
pub mod bundled;
pub mod ctc;
pub mod data;
pub mod library;
pub mod nn;
pub mod optim;
pub mod reader;
pub mod registry;
pub mod rng;
pub mod train;
