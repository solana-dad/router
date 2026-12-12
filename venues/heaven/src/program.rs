//! **The program's address, the programs and the account its swaps read
//! besides their pool, its seeds and discriminators, and the address a
//! coin's pool is created at.**

use dad_token::address::WRAPPED_SOL_MINT;
use dad_token::pda;
use dad_venue::Address;

const fn at(s: &str) -> Address {
    Address::from_str_const(s)
}

/// The Heaven program.
pub const PROGRAM: Address = at("HEAVENoP2qxoeuF8Dj2oT1GHEnu49U5mJYkdeC8BAX2o");

/// The program that keeps the price feed every swap asks: each swap calls
/// it for the feed's latest answer and its decimals.
pub const FEED_PROGRAM: Address = at("HEvSKofvBgfaexv23kMabbYqxasxU3mQ4ibBMEmJWHny");

/// The feed of SOL's price in dollars a swap asks for, the one the pools'
/// market caps are counted in. Its account is the feed program's.
pub const SOL_USD_FEED: Address = at("CH31Xns5z3M1cTAbKW34jcxPPciazARpijcHj9rxtemt");

/// The seeds of the program's addresses.
pub mod seed {
    /// With the coin's mint and the quote's (wrapped SOL): the coin's
    /// pool.
    pub const POOL: &[u8] = b"liquidity_pool_state";
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `buy`: wrapped SOL in, the coin out; the input pinned, a minimum
    /// of the output.
    pub const BUY: [u8; 8] = [102, 6, 61, 18, 1, 218, 235, 234];
    /// `sell`: the coin in, wrapped SOL out; the input pinned, a minimum
    /// of the output.
    pub const SELL: [u8; 8] = [51, 230, 133, 164, 1, 127, 131, 173];
    /// `pro_buy`: `buy` on a Pro pool, the same arguments and accounts.
    pub const PRO_BUY: [u8; 8] = [103, 171, 196, 238, 159, 45, 187, 246];
    /// `pro_sell`: `sell` on a Pro pool, the same arguments and accounts.
    pub const PRO_SELL: [u8; 8] = [140, 79, 122, 96, 22, 137, 238, 124];
}

/// The first eight bytes of an account: `sha256("account:<Name>")`.
pub mod account {
    /// `LiquidityPoolState`: a pool.
    pub const POOL: [u8; 8] = [190, 158, 220, 130, 15, 162, 132, 252];
    /// `ProtocolConfig`: the config a pool's fees are read from.
    pub const PROTOCOL_CONFIG: [u8; 8] = [207, 91, 250, 28, 152, 179, 215, 209];
}

/// The first eight bytes of the event a swap logs:
/// `sha256("event:TradeEvent")`. Another program's event can start so: it
/// is this program's inside this program's own instruction.
pub const TRADE_EVENT: [u8; 8] = [189, 219, 127, 211, 78, 230, 97, 238];

/// **The pool the program creates for `mint`**, a coin quoted in wrapped
/// SOL: its address for [`seed::POOL`], the coin's mint and wrapped
/// SOL's. Every pool the program creates for a coin of its own is there,
/// and no other: the program creates a coin's pool only against wrapped
/// SOL. `None` for wrapped SOL itself, which is no coin's.
pub fn pool(mint: &Address) -> Option<Address> {
    if *mint == WRAPPED_SOL_MINT {
        return None;
    }
    pda::find(
        &[seed::POOL, mint.as_ref(), WRAPPED_SOL_MINT.as_ref()],
        &PROGRAM,
    )
    .map(|(key, _)| key)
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
        assert_eq!(instruction::BUY, sighash("global", "buy"));
        assert_eq!(instruction::SELL, sighash("global", "sell"));
        assert_eq!(instruction::PRO_BUY, sighash("global", "pro_buy"));
        assert_eq!(instruction::PRO_SELL, sighash("global", "pro_sell"));
        assert_eq!(account::POOL, sighash("account", "LiquidityPoolState"));
        assert_eq!(
            account::PROTOCOL_CONFIG,
            sighash("account", "ProtocolConfig")
        );
        assert_eq!(TRADE_EVENT, sighash("event", "TradeEvent"));
        assert_ne!(instruction::BUY, instruction::SELL);
    }

    /// A coin's pool is the program's address for its mint and wrapped
    /// SOL's, in that order: three pools read from the chain, on two
    /// configs.
    #[test]
    fn a_coins_pool_is_at_the_address_of_its_mint_and_wrapped_sol() {
        for (mint, pool_at) in [
            (
                "LiGHtkg3uTa9836RaNkKLLriqTNRcMdRAhqjGWNv777",
                "EkU9zGSkUnVVK6nhmPSqnxqcKPzt1PicrCjdxSbWo9uA",
            ),
            (
                "9MffuqEbKTGY5ceDFjnwUNMnYhiCh8aWDP6xwTXED777",
                "G4geKjk9D17ZT14LH6sgRFm1BbUwQnxmfc5RcHjaqH25",
            ),
            (
                "2fGwY1jnVTrgsLfKtQEU7nzkFWdP7wZV9KudSLAzw777",
                "F4bdrvxjxC7HdHtUtgB69p7RrJtYxnDK9GQdb2CnCX3w",
            ),
        ] {
            let (mint, pool_at) = (at(mint), at(pool_at));
            assert_eq!(pool(&mint), Some(pool_at));
            // The quote first is another address.
            let swapped = pda::find(
                &[seed::POOL, WRAPPED_SOL_MINT.as_ref(), mint.as_ref()],
                &PROGRAM,
            )
            .map(|(key, _)| key);
            assert_ne!(swapped, Some(pool_at));
        }
        assert_eq!(pool(&WRAPPED_SOL_MINT), None);
    }
}
