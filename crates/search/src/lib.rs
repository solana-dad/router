//! Route search for a swap. No I/O, and it knows no venue.
//!
//! A search reads a [`market`]: the pools a caller holds, each as one state of
//! one moment with the module that opened it, and the mints they connect. It
//! prices routes through those modules and answers what it found.
//!
//! - [`market`]: what a search reads: pool states, each mint's pools in a fixed
//!   order, and an in-memory market tests use in place of the index;
//! - [`route`]: the request and the answer: a route and its steps, or why
//!   there is none;
//! - [`cache`]: what a search remembers between two requests;
//! - [`split`]: whether an amount is worth splitting across two routes, and at
//!   what share;
//! - [`guard`]: the checks a trade passes before it is served: the fees its
//!   venues keep, and what it pays against the pair's price before the trade.
//!
//! # Guarantees
//!
//! - Every amount it answers is one a module priced, or the sum of two.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod cache;
pub mod guard;
pub mod market;
pub mod route;
pub mod split;

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}

// pumpfun, VenueId(20)
