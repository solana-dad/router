//! **The program's address, its config, its seeds and its
//! discriminators**, and the addresses that derive from them: a coin's
//! curve, the curve's token vault, its SOL vault and its fee vault.
//!
//! An address that is derived once for every coin is written as a
//! constant and derived again in the tests; a discriminator is written as
//! its bytes and hashed again from its name.

use dad_venue::Address;

/// The launch-curve program.
pub const PROGRAM: Address = Address::from_str_const("boop8hVGQGqehUK2iVEMEnMrL5RbjywRzHKBmBE7ry4");

/// `[b"config"]`: the program's one config, whose pause stops every trade.
pub const CONFIG: Address = Address::from_str_const("AbgFqRWjGWgUaVrZrLLWU5HDY5dktmAL6zT9aacQW7y1");

/// `[b"vault_authority"]`: the owner of every curve's token vault and fee
/// vault.
pub const VAULT_AUTHORITY: Address =
    Address::from_str_const("GVVUi6DaocSEAp8ATnXFAPNF5irCWjCvmPCzoaGAf5eJ");

/// The seeds of the program's derived addresses; each but the config's
/// and the vault authority's is followed by the coin's mint.
pub mod seed {
    pub const CONFIG: &[u8] = b"config";
    pub const VAULT_AUTHORITY: &[u8] = b"vault_authority";
    /// The coin's curve.
    pub const CURVE: &[u8] = b"bonding_curve";
    /// The token account of the coin the curve sells from.
    pub const CURVE_VAULT: &[u8] = b"bonding_curve_vault";
    /// The account of the program that holds the curve's lamports.
    pub const SOL_VAULT: &[u8] = b"bonding_curve_sol_vault";
    /// The wrapped-SOL account the swap fee is paid into.
    pub const FEES_VAULT: &[u8] = b"trading_fees_vault";
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `buy_token`: lamports in, the coin out, the lamports pinned.
    pub const BUY: [u8; 8] = [138, 127, 14, 91, 38, 87, 115, 105];
    /// `sell_token`: the coin in, lamports out, the coin pinned.
    pub const SELL: [u8; 8] = [109, 61, 40, 187, 230, 176, 135, 174];
}

/// The first eight bytes of an account: `sha256("account:<Name>")`.
pub mod account {
    pub const BONDING_CURVE: [u8; 8] = [23, 183, 248, 55, 96, 216, 172, 96];
    pub const CONFIG: [u8; 8] = [155, 12, 170, 224, 30, 250, 204, 130];
}

fn of_mint(seed: &[u8], mint: &Address) -> Option<(Address, u8)> {
    dad_token::pda::find(&[seed, mint.as_ref()], &PROGRAM)
}

/// **The curve of `mint`**: one per coin. `None` only where the derivation
/// has no answer ([`dad_token::pda::find`]).
pub fn curve(mint: &Address) -> Option<Address> {
    of_mint(seed::CURVE, mint).map(|(address, _)| address)
}

/// **How many addresses a derivation tries beyond the first** on its way
/// to one of `bump`: none at bump 255.
pub const fn beyond(bump: u8) -> u32 {
    255 - bump as u32
}

/// **The addresses a trade of `mint` names besides its curve**: the
/// curve's token vault, its SOL vault and its fee vault, in that order.
pub fn vaults(mint: &Address) -> Option<[Address; 3]> {
    derived(mint).map(|d| d.vaults)
}

/// **What the program derives of a coin in every trade.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Derived {
    pub curve: Address,
    /// The curve's token vault, its SOL vault and its fee vault.
    pub vaults: [Address; 3],
    /// The tries of the four beyond the first of each ([`beyond`]).
    pub tries: u32,
}

/// The four addresses of `mint`, as [`curve`] and [`vaults`] give them.
pub fn derived(mint: &Address) -> Option<Derived> {
    let (curve, a) = of_mint(seed::CURVE, mint)?;
    let (tokens, b) = of_mint(seed::CURVE_VAULT, mint)?;
    let (sol, c) = of_mint(seed::SOL_VAULT, mint)?;
    let (fees, d) = of_mint(seed::FEES_VAULT, mint)?;
    Some(Derived {
        curve,
        vaults: [tokens, sol, fees],
        tries: beyond(a) + beyond(b) + beyond(c) + beyond(d),
    })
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

    /// Every discriminator is the hash of the name the program's IDL gives
    /// it.
    #[test]
    fn the_discriminators_are_the_hashes_of_their_names() {
        assert_eq!(instruction::BUY, sighash("global", "buy_token"));
        assert_eq!(instruction::SELL, sighash("global", "sell_token"));
        assert_eq!(account::BONDING_CURVE, sighash("account", "BondingCurve"));
        assert_eq!(account::CONFIG, sighash("account", "Config"));
    }

    /// The config and the vault authority are the derivations of their
    /// seeds, and a coin's addresses are its own: a curve, the curve's
    /// three vaults, all apart, as mainnet holds them for one coin.
    #[test]
    fn the_derived_addresses_are_their_seeds() {
        let find = |seeds: &[&[u8]]| dad_token::pda::find(seeds, &PROGRAM).map(|(a, _)| a);
        assert_eq!(find(&[seed::CONFIG]), Some(CONFIG));
        assert_eq!(find(&[seed::VAULT_AUTHORITY]), Some(VAULT_AUTHORITY));
        let mint = Address::from_str_const("1hcyHAgffXKUJuqChGj2ok2WFuAso1ZzJm3XY35boop");
        assert_eq!(
            curve(&mint),
            Some(Address::from_str_const(
                "KKeqgoVNipVNNHNtNMKaRvP9YKonr9WyVsZwcz8jb5b"
            ))
        );
        assert_eq!(
            vaults(&mint),
            Some([
                Address::from_str_const("AfopVJFmbnxxqBrBEuYuik96VnJ8tnyWxxozaq7pwAqd"),
                Address::from_str_const("F6XgLYGJiNHvmyYf2VNRo4Vw3VTPKKMsTcmUNjAkmVJU"),
                Address::from_str_const("HL6CfzcZHrd4vVwMf9C2C3vb8R4we2c5cMEj8thbjqk8"),
            ])
        );
    }
}
