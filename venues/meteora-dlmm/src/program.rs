//! **Meteora's DLMM program as the chain has it**: its address, the seeds
//! of the accounts a pair derives, and the discriminators of the
//! instructions and the accounts this module builds or reads.
//!
//! A discriminator is written as its bytes and hashed again from its name
//! in the tests.

use dad_venue::Address;

/// The DLMM program.
pub const PROGRAM: Address = Address::from_str_const("LBUZKhRxPF3XUpBCjp4YzTKgLccjZhTSDM9YuVaPwxo");

/// The memo program the second form of each swap names: the program writes
/// a memo where the account it pays into requires one.
pub const MEMO_PROGRAM: Address =
    Address::from_str_const("MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr");

/// The address the program logs its events through, a call into itself
/// (`seed::EVENT_AUTHORITY`, bump 255).
pub const EVENT_AUTHORITY: Address =
    Address::from_str_const("D1ZN9Wj1fRSUQfCjhvnu1hqDMT7hzjzBBpi12nVniYD6");

/// The seeds of the accounts a pair derives.
pub mod seed {
    /// Followed by the pair and the array's index as an i64, little-endian.
    pub const BIN_ARRAY: &[u8] = b"bin_array";
    /// Followed by the pair.
    pub const BITMAP_EXTENSION: &[u8] = b"bitmap";
    /// Followed by the pair.
    pub const ORACLE: &[u8] = b"oracle";
    /// Alone.
    pub const EVENT_AUTHORITY: &[u8] = b"__event_authority";
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `swap`: both mints under the token program, the input pinned.
    pub const SWAP: [u8; 8] = [248, 198, 158, 145, 225, 117, 135, 200];
    /// `swap2`: a token program for each side, the input pinned.
    pub const SWAP2: [u8; 8] = [65, 75, 63, 76, 235, 91, 91, 136];
    /// `swap_exact_out`: both mints under the token program, the output
    /// pinned.
    pub const SWAP_EXACT_OUT: [u8; 8] = [250, 73, 101, 33, 38, 207, 75, 184];
    /// `swap_exact_out2`: a token program for each side, the output pinned.
    pub const SWAP_EXACT_OUT2: [u8; 8] = [43, 215, 247, 132, 137, 60, 243, 81];
}

/// The first eight bytes of an account: `sha256("account:<Name>")`.
pub mod account {
    pub const LB_PAIR: [u8; 8] = [33, 11, 49, 98, 181, 101, 177, 13];
    pub const BIN_ARRAY: [u8; 8] = [92, 142, 92, 220, 5, 148, 70, 181];
    pub const BITMAP_EXTENSION: [u8; 8] = [80, 111, 124, 113, 55, 237, 18, 5];
    pub const ORACLE: [u8; 8] = [139, 194, 131, 179, 140, 179, 229, 244];
}

/// The first eight bytes of the event a swap logs: `sha256("event:Swap")`.
pub const SWAP_EVENT: [u8; 8] = [81, 108, 227, 190, 205, 208, 10, 196];

/// The bin array of `pair` of index `index`, with its bump. `None` only
/// where the derivation has no answer ([`dad_token::pda::find`]).
pub fn bin_array(pair: &Address, index: i64) -> Option<(Address, u8)> {
    dad_token::pda::find(
        &[seed::BIN_ARRAY, pair.as_ref(), &index.to_le_bytes()],
        &PROGRAM,
    )
}

/// The bitmap extension of `pair`, with its bump: an account there holds
/// the bits of the arrays past the pair's own bitmap.
pub fn bitmap_extension(pair: &Address) -> Option<(Address, u8)> {
    dad_token::pda::find(&[seed::BITMAP_EXTENSION, pair.as_ref()], &PROGRAM)
}

/// The oracle the program makes for `pair`. A pair names its own: this is
/// where the program puts it.
pub fn oracle(pair: &Address) -> Option<(Address, u8)> {
    dad_token::pda::find(&[seed::ORACLE, pair.as_ref()], &PROGRAM)
}

/// **The pair of two mints at `bin_step` and `base_factor`**, as a
/// permissionless pair is made today, with its bump: the lower mint as
/// bytes first. Other kinds of pair are made under other seeds (a key of
/// their creator's, a preset parameter's account): a pair's address takes
/// both mints and more, and a coin alone does not find it.
pub fn pair(
    mint_x: &Address,
    mint_y: &Address,
    bin_step: u16,
    base_factor: u16,
) -> Option<(Address, u8)> {
    let (low, high) = if mint_x.as_ref() <= mint_y.as_ref() {
        (mint_x, mint_y)
    } else {
        (mint_y, mint_x)
    };
    dad_token::pda::find(
        &[
            low.as_ref(),
            high.as_ref(),
            &bin_step.to_le_bytes(),
            &base_factor.to_le_bytes(),
        ],
        &PROGRAM,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sighash(namespace: &str, name: &str) -> [u8; 8] {
        let digest = dad_wire::pda::sha256v(&[namespace.as_bytes(), b":", name.as_bytes()]);
        let mut out = [0u8; 8];
        out.copy_from_slice(&digest[..8]);
        out
    }

    /// Every discriminator is the hash of the name it is written under.
    #[test]
    fn the_discriminators_are_the_hashes_of_their_names() {
        for (bytes, name) in [
            (instruction::SWAP, "swap"),
            (instruction::SWAP2, "swap2"),
            (instruction::SWAP_EXACT_OUT, "swap_exact_out"),
            (instruction::SWAP_EXACT_OUT2, "swap_exact_out2"),
        ] {
            assert_eq!(bytes, sighash("global", name), "{name}");
        }
        for (bytes, name) in [
            (account::LB_PAIR, "LbPair"),
            (account::BIN_ARRAY, "BinArray"),
            (account::BITMAP_EXTENSION, "BinArrayBitmapExtension"),
            (account::ORACLE, "Oracle"),
        ] {
            assert_eq!(bytes, sighash("account", name), "{name}");
        }
        assert_eq!(SWAP_EVENT, sighash("event", "Swap"));
    }

    /// The event authority is where its seed puts it.
    #[test]
    fn the_event_authority_is_derived_from_its_seed() {
        assert_eq!(
            dad_token::pda::find(&[seed::EVENT_AUTHORITY], &PROGRAM),
            Some((EVENT_AUTHORITY, 255))
        );
    }

    /// The addresses of the largest SOL/USDC pair, as the chain has them:
    /// the array its price was in, with the bump it is made with, and the
    /// oracle the pair names.
    #[test]
    fn a_pairs_accounts_are_where_the_program_derives_them() {
        let pair = Address::from_str_const("5rCf1DM8LjKTw4YqhnoLcngyZYeNnQqztScTogYHAS6");
        let index = -94i64;
        let (key, bump) = bin_array(&pair, index).unwrap();
        assert_eq!(
            key.to_string(),
            "42zf8Gxhidg48BBmhiCbskKg5jRtWYq7ZTuEtk8B2Lpr"
        );
        let made = dad_token::pda::create(
            &[
                seed::BIN_ARRAY,
                pair.as_ref(),
                &index.to_le_bytes(),
                &[bump],
            ],
            &PROGRAM,
        );
        assert_eq!(made, Some(key));
        assert_eq!(
            oracle(&pair).map(|(key, _)| key.to_string()).as_deref(),
            Some("59YuGWPunbchD2mbi9U7qvjWQKQReGeepn4ZSr9zz9Li")
        );
    }

    /// A pair's accounts are addresses of their own, by pair and by index,
    /// the sign of the index included.
    #[test]
    fn a_pairs_addresses_differ_by_pair_and_by_index() {
        let a = Address::new_from_array([1; 32]);
        let b = Address::new_from_array([2; 32]);
        let all = [
            bin_array(&a, 0),
            bin_array(&a, 1),
            bin_array(&a, -1),
            bin_array(&b, 0),
            bitmap_extension(&a),
            bitmap_extension(&b),
            oracle(&a),
        ];
        for (i, x) in all.iter().enumerate() {
            assert!(x.is_some());
            for y in all.iter().skip(i + 1) {
                assert_ne!(x.map(|(key, _)| key), y.map(|(key, _)| key));
            }
        }
    }

    /// A permissionless pair's address is the same whichever mint is
    /// named first, and another step or factor is another pair.
    #[test]
    fn a_permissionless_pair_is_derived_from_its_mints_its_step_and_its_factor() {
        let x = Address::new_from_array([7; 32]);
        let y = Address::new_from_array([9; 32]);
        assert_eq!(pair(&x, &y, 10, 10_000), pair(&y, &x, 10, 10_000));
        assert_ne!(pair(&x, &y, 10, 10_000), pair(&x, &y, 20, 10_000));
        assert_ne!(pair(&x, &y, 10, 10_000), pair(&x, &y, 10, 5_000));
    }
}
