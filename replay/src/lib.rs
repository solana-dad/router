//! Records a live provider over the network and plays it back.
//!
//! - [`record`]: the recorder (`dad-router-record`): a Yellowstone gRPC
//!   subscription's sessions and frames, and JSON-RPC calls with their
//!   answers, written as they came in `dad-source-replay`'s format. It decodes
//!   nothing but the pings it answers.
//! - [`serve`]: loopback doubles (`dad-router-serve`) that serve a recording
//!   back, byte for byte, to a client that speaks to a provider.
//! - [`digest`]: a store's contents as lines and one hash (slot excluded), to
//!   compare two stores or one across a restart.
//!
//! The workspace also builds `dad-router-oracle`, which checks the search
//! against every route of up to four steps on a market, and
//! `dad-router-census`, which summarizes what a recording's feed would make a
//! store hold.
//!
//! # Guarantees
//!
//! - Recording the doubles reproduces the recording they serve: what is
//!   recorded is what came, and what is served is what was recorded.
//!
//! # Limits
//!
//! - A recording is held in memory once opened and the gRPC double copies its
//!   frames again, so serving takes about twice the recording's size.

#![doc(test(attr(forbid(unsafe_code))))]

pub mod digest;
pub mod record;
pub mod serve;

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}

/// See [`Nowhere`].
pub fn defect() {}
