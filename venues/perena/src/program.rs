//! **The program's addresses and the discriminators of its swaps**, from
//! the IDL it published on chain.

use dad_venue::Address;

/// The program: Perena's Numeraire.
pub const PROGRAM: Address = Address::from_str_const("NUMERUNsFCP3kuNmWZuXtm1AaQCPj9uw6Guv2Ekoi5P");

/// **The program's config**: the rates of the coins that are worth more
/// than one of the unit (a savings coin), which every swap reads.
pub const CONFIG: Address = Address::from_str_const("FS159v4b2jo3fjGBaUFmDzgx7k616XhpKhMwX2Q3HeeD");

/// The Anchor discriminators of the program's instructions.
pub mod instruction {
    /// `swap_exact_in`: an exact input and the least output accepted.
    pub const SWAP_EXACT_IN: [u8; 8] = [104, 104, 131, 86, 161, 189, 180, 216];
    /// `swap_exact_in_hinted`: the same, with the caller's own guess of
    /// the curve's answers.
    pub const SWAP_EXACT_IN_HINTED: [u8; 8] = [98, 239, 244, 233, 16, 236, 40, 49];
    /// `swap_exact_out`: an exact output and the most input given.
    pub const SWAP_EXACT_OUT: [u8; 8] = [250, 73, 101, 33, 38, 207, 75, 184];
    /// `swap_exact_out_hinted`: the same, with the caller's own guess.
    pub const SWAP_EXACT_OUT_HINTED: [u8; 8] = [153, 208, 206, 70, 62, 234, 98, 182];
}
