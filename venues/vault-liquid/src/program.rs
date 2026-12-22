//! **The program's address, its derived accounts and the discriminators of
//! its two swaps**.

use dad_token::pda;
use dad_venue::Address;

/// The program.
pub const PROGRAM: Address =
    Address::from_str_const("2rU1oCHtQ7WJUvy15tKtFvxdYNNSc3id7AzUcjeFSddo");

/// Where a pool keeps when its tokens were last counted.
pub fn inventory(pool: &Address) -> Option<Address> {
    pda::find(&[b"inventory_summary", pool.as_ref()], &PROGRAM).map(|(at, _)| at)
}

/// The Anchor discriminators of the program's instructions.
pub mod instruction {
    /// `sell_lst`: a stake pool's token in, SOL out, the input pinned.
    pub const SELL: [u8; 8] = [100, 3, 79, 209, 191, 157, 180, 11];
    /// `buy_lst`: SOL in, the token out, the output pinned.
    pub const BUY: [u8; 8] = [56, 97, 82, 138, 114, 186, 53, 12];
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The account the live pool names.
    #[test]
    fn the_inventory_is_derived_as_the_program_derives_it() {
        let pool = Address::from_str_const("9nyw5jxhzuSs88HxKJyDCsWBZMhxj2uNXsFcyHF5KBAb");
        let at = Address::from_str_const("8baArWS1aoaBMK8sAPrWcsoXHxnNTAVTcrUWxnRPg2Jk");
        assert_eq!(inventory(&pool), Some(at));
    }
}
