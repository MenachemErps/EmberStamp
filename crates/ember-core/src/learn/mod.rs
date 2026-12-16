//! Learning inside the app: the reader teaches itself from the stamps you have confirmed.
//!
//! No machine-learning library is used. The reader is small (257,037 numbers), so the few layers it needs,
//! their gradients, the CTC loss and the optimiser are written out here and checked against independent
//! calculations (see the tests in each file). What comes out is an ordinary `ESN1` reader file, the same
//! format the engine loads and `tools/stampnet/train_stamps.py` writes, so a model trained here can be
//! uploaded to the repository and bundled into the next build exactly like one trained on a PC by hand.
//!
//! * [`nn`], [`ctc`], [`optim`], [`rng`] - the building blocks
//! * [`reader`] - the network for training, and its file format
//! * [`augment`] - making every picture a little different each time it is used
//! * [`data`] - reading `labels.csv` folders and choosing which stamps are kept aside to test with
//! * [`train`] - the loop, the test on unseen stamps, and the rule for when a new reader is worth using

pub mod augment;
pub mod ctc;
pub mod data;
pub mod nn;
pub mod optim;
pub mod reader;
pub mod rng;
pub mod train;
