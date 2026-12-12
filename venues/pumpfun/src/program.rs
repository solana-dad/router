//! **Pump.fun's programs as the chain has them**: their addresses, the
//! accounts every trade names, the seeds of the derived ones, and the
//! discriminators of the instructions and accounts this module reads or
//! builds.
//!
//! An address that is derived is written as a constant and derived again
//! in the tests; a discriminator is written as its bytes and hashed again
//! from its name. A constant costs nothing on a quote's path.

use dad_venue::Address;

/// The bonding-curve program.
pub const PROGRAM: Address = Address::from_str_const("6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P");

/// The fee program: it owns the curves' `FeeConfig`, which every trade is
/// charged from, and the V2 trades name it.
pub const FEE_PROGRAM: Address =
    Address::from_str_const("pfeeUxB6jkeY1Hxd7CsFCAjcbHA9rWtchMGdZ6VojVZ");

/// **The Mayhem program**: it trades the curves of Mayhem coins for its
/// agent, calling this program, and its agent's trades are not charged
/// the fees the module quotes.
pub const MAYHEM_PROGRAM: Address =
    Address::from_str_const("MAyhSmzXzV1pTf7LsNkrNwkWKTo4ougAJ1PPg47MD4e");

/// `[b"global"]`: the program's one `Global` account.
pub const GLOBAL: Address = Address::from_str_const("4wTV1YmiEkRvAtNtsSGPtUrqRYQMe5SKy2uB4Jjaxnjf");

/// `[b"__event_authority"]`.
pub const EVENT_AUTHORITY: Address =
    Address::from_str_const("Ce6TQqeHC9p8KetsN6JsjHK7UTZk7nasjjnr7XxXp9F1");

/// `[b"global_volume_accumulator"]`.
pub const GLOBAL_VOLUME_ACCUMULATOR: Address =
    Address::from_str_const("Hq2wp8uJ9jCPsYgNHex8RtqdvMPfVGoYwjvF1ATiwn2Y");

/// `[b"fee_config", PROGRAM]` under the fee program: the one `FeeConfig`
/// of every curve.
pub const FEE_CONFIG: Address =
    Address::from_str_const("8Wf5TiAheLUqBrKXeYg2JtAFFMWtKdG2BSFgqUcPVwTt");

/// The mint of USDC: curves quoted in it are charged from a table of their
/// own.
pub const USDC_MINT: Address =
    Address::from_str_const("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");

/// The seeds of the program's derived addresses.
pub mod seed {
    pub const GLOBAL: &[u8] = b"global";
    pub const EVENT_AUTHORITY: &[u8] = b"__event_authority";
    pub const GLOBAL_VOLUME_ACCUMULATOR: &[u8] = b"global_volume_accumulator";
    /// Under the fee program, followed by the program whose fees they are.
    pub const FEE_CONFIG: &[u8] = b"fee_config";
    /// Followed by the mint.
    pub const BONDING_CURVE: &[u8] = b"bonding-curve";
    /// Followed by the creator.
    pub const CREATOR_VAULT: &[u8] = b"creator-vault";
    /// Followed by the trader.
    pub const USER_VOLUME_ACCUMULATOR: &[u8] = b"user_volume_accumulator";
    /// Under the fee program, followed by the mint.
    pub const SHARING_CONFIG: &[u8] = b"sharing-config";
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `buy_exact_quote_in_v3`: spend exactly this much quote.
    pub const BUY_EXACT_QUOTE_IN_V3: [u8; 8] = [225, 247, 80, 30, 213, 179, 132, 136];
    /// `buy_v3`: receive exactly this many tokens.
    pub const BUY_V3: [u8; 8] = [7, 5, 29, 196, 245, 23, 101, 80];
    /// `sell_v3`.
    pub const SELL_V3: [u8; 8] = [28, 146, 222, 119, 38, 196, 105, 213];
    /// `buy_exact_quote_in_v2`, `buy_v2`, `sell_v2`: the trades of a coin
    /// that pays cashback, which the V3 ones refuse.
    pub const BUY_EXACT_QUOTE_IN_V2: [u8; 8] = [194, 171, 28, 70, 104, 77, 91, 47];
    pub const BUY_V2: [u8; 8] = [184, 23, 238, 97, 103, 197, 211, 61];
    pub const SELL_V2: [u8; 8] = [93, 246, 130, 60, 231, 233, 64, 178];
    /// `init_user_volume_accumulator`.
    pub const INIT_USER_VOLUME_ACCUMULATOR: [u8; 8] = [94, 6, 202, 115, 255, 96, 232, 183];
}

/// The first eight bytes of an account: `sha256("account:<Name>")`.
pub mod account {
    pub const BONDING_CURVE: [u8; 8] = [23, 183, 248, 55, 96, 216, 172, 96];
    pub const GLOBAL: [u8; 8] = [167, 232, 232, 177, 200, 108, 114, 127];
    /// The fee program's.
    pub const FEE_CONFIG: [u8; 8] = [143, 52, 146, 187, 219, 123, 76, 155];
}

/// The bonding curve of `mint`: one per mint, whatever the curve is quoted
/// in. `None` only where the derivation has no answer
/// ([`dad_token::pda::find`]).
pub fn bonding_curve(mint: &Address) -> Option<Address> {
    bonding_curve_with_bump(mint).map(|(address, _)| address)
}

/// [`bonding_curve`], and the bump of its address.
pub fn bonding_curve_with_bump(mint: &Address) -> Option<(Address, u8)> {
    derived(&[seed::BONDING_CURVE, mint.as_ref()])
}

/// The account the program keeps of a trader's volume. A wallet's first
/// trade needs it created.
pub fn user_volume_accumulator(trader: &Address) -> Option<Address> {
    user_volume_accumulator_with_bump(trader).map(|(address, _)| address)
}

/// [`user_volume_accumulator`], and the bump of its address: the
/// wallet's, read from the addresses its caller remembers where it lends
/// them ([`dad_token::pda::of_wallet`]).
pub fn user_volume_accumulator_with_bump(trader: &Address) -> Option<(Address, u8)> {
    dad_token::pda::of_wallet(seed::USER_VOLUME_ACCUMULATOR, trader, &PROGRAM)
}

/// Where the creator fees of a curve go: named by the V2 trades.
pub fn creator_vault(creator: &Address) -> Option<Address> {
    creator_vault_with_bump(creator).map(|(address, _)| address)
}

/// [`creator_vault`], and the bump of its address.
pub fn creator_vault_with_bump(creator: &Address) -> Option<(Address, u8)> {
    derived(&[seed::CREATOR_VAULT, creator.as_ref()])
}

/// How a coin shares its creator fees, under the fee program: named by the
/// V2 trades.
pub fn sharing_config(mint: &Address) -> Option<Address> {
    sharing_config_with_bump(mint).map(|(address, _)| address)
}

/// [`sharing_config`], and the bump of its address.
pub fn sharing_config_with_bump(mint: &Address) -> Option<(Address, u8)> {
    dad_token::pda::find(&[seed::SHARING_CONFIG, mint.as_ref()], &FEE_PROGRAM)
}

fn derived(seeds: &[&[u8]]) -> Option<(Address, u8)> {
    dad_token::pda::find(seeds, &PROGRAM)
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
            (instruction::BUY_EXACT_QUOTE_IN_V3, "buy_exact_quote_in_v3"),
            (instruction::BUY_V3, "buy_v3"),
            (instruction::SELL_V3, "sell_v3"),
            (instruction::BUY_EXACT_QUOTE_IN_V2, "buy_exact_quote_in_v2"),
            (instruction::BUY_V2, "buy_v2"),
            (instruction::SELL_V2, "sell_v2"),
            (
                instruction::INIT_USER_VOLUME_ACCUMULATOR,
                "init_user_volume_accumulator",
            ),
        ] {
            assert_eq!(bytes, sighash("global", name), "{name}");
        }
        for (bytes, name) in [
            (account::BONDING_CURVE, "BondingCurve"),
            (account::GLOBAL, "Global"),
            (account::FEE_CONFIG, "FeeConfig"),
        ] {
            assert_eq!(bytes, sighash("account", name), "{name}");
        }
    }

    /// Every derived address is the derivation of its seeds.
    #[test]
    fn the_derived_addresses_are_their_seeds() {
        let find = |seeds: &[&[u8]], program: &Address| {
            dad_token::pda::find(seeds, program).map(|(address, _)| address)
        };
        assert_eq!(find(&[seed::GLOBAL], &PROGRAM), Some(GLOBAL));
        assert_eq!(
            find(&[seed::EVENT_AUTHORITY], &PROGRAM),
            Some(EVENT_AUTHORITY)
        );
        assert_eq!(
            find(&[seed::GLOBAL_VOLUME_ACCUMULATOR], &PROGRAM),
            Some(GLOBAL_VOLUME_ACCUMULATOR)
        );
        assert_eq!(
            find(&[seed::FEE_CONFIG, PROGRAM.as_ref()], &FEE_PROGRAM),
            Some(FEE_CONFIG)
        );
        // Under the program itself, the fee config is another address.
        assert_ne!(
            find(&[seed::FEE_CONFIG, PROGRAM.as_ref()], &PROGRAM),
            Some(FEE_CONFIG)
        );
    }

    /// A mint, a trader and a creator each give their own address, and two
    /// of them never share one.
    #[test]
    fn the_per_key_addresses_differ_by_key_and_by_seed() {
        let a = Address::new_from_array([1; 32]);
        let b = Address::new_from_array([2; 32]);
        let all = [
            bonding_curve(&a),
            bonding_curve(&b),
            user_volume_accumulator(&a),
            user_volume_accumulator(&b),
            creator_vault(&a),
            creator_vault(&b),
            sharing_config(&a),
            sharing_config(&b),
        ];
        for (i, x) in all.iter().enumerate() {
            assert!(x.is_some());
            for y in all.iter().skip(i + 1) {
                assert_ne!(x, y);
            }
        }
    }
}
