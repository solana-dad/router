//! **The programs' addresses, the tokens the venue takes and what the
//! program keeps for each, and the first bytes of each instruction.**
//!
//! Every address here is derived from a seed of the program's; they are
//! written down, so that nothing is derived as a pool is read, and a test
//! derives them again.

use dad_venue::Address;

/// Hylo's exchange.
pub const PROGRAM: Address =
    Address::from_str_const("HYEXCHtHkBagdStcJCp3xbbb9B7sdMdWXFNj6mdsG4hn");
/// The program that posts Pyth's prices.
pub const PRICES: Address = Address::from_str_const("rec2HHDDnjLfj4kE7VyEtFA1HPGQLK33259532cRyHp");
/// What the program signs its events with.
pub const EVENTS: Address = Address::from_str_const("4VzpNE51Be5vD5Yg8MC3z6TVHq5gGbLJptjv18QbD6WP");

/// The program's own account: the numbers of the staked SOL it holds, and
/// whether it is stopped.
pub const HYLO: Address = Address::from_str_const("9cd2sAfbBvKs4SX9YKo4dcjwP3TgTVQ8dT5koshGcDND");
/// The account of the pair of USDC.
pub const USDC_PAIR: Address =
    Address::from_str_const("CMNPACEDebyvNJDgBxRc5fbScF8kmx52ZPBY4Cu4wuwS");

/// The dollar token, the staked SOL's leveraged token, and who mints each.
pub const HYUSD: Address = Address::from_str_const("5YMkXAYccHSGnHn9nob9xEvv6Pvka9DZWH7nTbotTu9E");
pub const HYUSD_AUTH: Address =
    Address::from_str_const("CfuSViqf6wvUKEprLhtuCsSanvfAsMbDmkAW92FP95qe");
pub const XSOL: Address = Address::from_str_const("4sWNB8zGWHkh6UnmwiEtzNxL4XrN7uK9tosbESbJFfVs");
/// Where the fees taken in hyUSD go.
pub const HYUSD_FEE_AUTH: Address =
    Address::from_str_const("3HT6dD6APJh89XJs9rkn3BmsvkXE9jPG9dWJmUjWu6TS");
pub const HYUSD_FEES: Address =
    Address::from_str_const("Hh8N3Fdauxgq1jjcKdzGBR3D8cdkpLZrFEVumL1tYQLp");

/// **A token that backs hyUSD**, and what the program keeps for it.
#[derive(Debug, PartialEq, Eq)]
pub struct Backing {
    pub mint: Address,
    /// The pair's account; for a staked SOL, the account of its rate.
    pub account: Address,
    /// The leveraged token of what backs hyUSD, and who mints it.
    pub lever: Address,
    pub lever_auth: Address,
    /// Where the program holds the token.
    pub vault_auth: Address,
    pub vault: Address,
    /// Where the fees taken in it go.
    pub fee_auth: Address,
    pub fee_vault: Address,
    pub decimals: u8,
}

/// **The staked SOL**, whose numbers are in the program's own account:
/// jitoSOL, the one the program takes.
pub static STAKED: Backing = Backing {
    mint: Address::from_str_const("J1toso1uCk3RLmjorhTtrVwY9HJ7X8V9yYac6Y7kGCPn"),
    account: Address::from_str_const("8Ri52tZXZehgAHKbx1MQiXhWXXkVsvAL9op6C5HytDKF"),
    lever: Address::from_str_const("4sWNB8zGWHkh6UnmwiEtzNxL4XrN7uK9tosbESbJFfVs"),
    lever_auth: Address::from_str_const("J8rGkrzsvqinX9kfwD8SkP3mRzXAk3uiDRUaiZKXM4as"),
    vault_auth: Address::from_str_const("82MNhUCha26wY4kohTUEC965b4ypEe7RPa4itp9UMrKK"),
    vault: Address::from_str_const("2Y3TLkdGoJwbdizxqrZmQwNLYJyGKTgzC4tbetbkvQ43"),
    fee_auth: Address::from_str_const("FpLaqELxKRm6S3bjfNSknwZu43TL89VYkwuMDwsRMj59"),
    fee_vault: Address::from_str_const("3JENUTyYnMMtZUSg5ErSHEvowjQteYD7wr7RDNw12bei"),
    decimals: 9,
};

/// **The tokens that have a pair of their own.**
pub static PAIRS: [Backing; 4] = [
    // cbBTC.
    Backing {
        mint: Address::from_str_const("cbbtcf3aa214zXHbiAZQwf4122FBYbraNdFqgw4iMij"),
        account: Address::from_str_const("8mgw2TsNxTMndWPyswLELw3V2tPrPvtqS7Ex9RyiGhML"),
        lever: Address::from_str_const("2zCo6bUowJMvr89ajxuWsPadAqJ2F9akCkxumNsSdgsL"),
        lever_auth: Address::from_str_const("UPC3Je1Ee93eX4XYzxzupoyBzDAEPyHADczktf5WUTs"),
        vault_auth: Address::from_str_const("7mxHjVnX6BdWo9Zv4t67ZSKkqpe98PNXV9Afgi9n8Cmy"),
        vault: Address::from_str_const("Hrdm1Q417g1kChwzZbdV1KhyPVGgzWvKnCSdafpqXNy"),
        fee_auth: Address::from_str_const("BqhiD7AdKeYfR6mex2zYhhheoEXpPTfsYG6vnTJ9ERk2"),
        fee_vault: Address::from_str_const("oacVCceELzvyK944xDJaMGhVKzwkaY9yBHw2uifhLJ8"),
        decimals: 8,
    },
    // ZEC.
    Backing {
        mint: Address::from_str_const("A7bdiYdS5GjqGFtxf17ppRHtDKPkkRqbKtR27dxvQXaS"),
        account: Address::from_str_const("Atssq1iqXhUrPX1qV9e2UyQCWdeAd6DXQrccK9eu3Bc"),
        lever: Address::from_str_const("FgLfLhT3QoPWynZ53L3KUUsPhspWbdPUfMtmPfezXci6"),
        lever_auth: Address::from_str_const("GEwgNdd1wzAGNSePyM1Duaq3tPJTKuNiZLmxN6CBh94a"),
        vault_auth: Address::from_str_const("GSdzTNg5iSuBcu5qHGXKWs9FTGhjProZ1rsrEXtDrwPj"),
        vault: Address::from_str_const("AHF55B4PYC3YFtzsKdaAPefqm4fdaxL3fyRJFAXQKqTW"),
        fee_auth: Address::from_str_const("Fw5s3m7RNBBZgdoR6qv3rMVAGm2BVJviWnY7ifoajjCR"),
        fee_vault: Address::from_str_const("BBrDawyruEpaknpHHgWAJZf2F3BY4iQzCa1txDLUZF8S"),
        decimals: 8,
    },
    // HYPE.
    Backing {
        mint: Address::from_str_const("98sMhvDwXj1RQi5c5Mndm3vPe9cBqPrbLaufMXFNMh5g"),
        account: Address::from_str_const("42GzNWvZ1H1hwXaBZ8mbeVZaSEgh6zMm8BABdS3v1BEB"),
        lever: Address::from_str_const("7ga6rtE9qSb3wdEiDCpTu2kHqoGVfT52jD8ign1rYTvx"),
        lever_auth: Address::from_str_const("BKdLWcUDE1Kmga2BfSNaMR2wbXSL4YouTbNQ8mTdcqTp"),
        vault_auth: Address::from_str_const("GwxovvRAGWvhpmveKmFLZeojeyfzDG3FcBTgAeWnVW1Z"),
        vault: Address::from_str_const("FWPLy9vhx2VRto91bcqh7f8xSUd285Sz2N12H6JC29rr"),
        fee_auth: Address::from_str_const("8Xrf6qAvuH3kXfVWJGT49aBLSEUGHyG8ETuvvnu5VRSr"),
        fee_vault: Address::from_str_const("DHZ2JuDXcmuTnkVfmx4fYKk6sStqdW9oBTjoPAhtKF37"),
        decimals: 9,
    },
    // ONyc.
    Backing {
        mint: Address::from_str_const("5Y8NV33Vv7WbnLfq3zBcKSdYPrk7g2KoiQoe7M2tcxp5"),
        account: Address::from_str_const("J1KqodmuXBdRZZbiHV9LDh3uYDz1QZ3hzsWYXLraHJWZ"),
        lever: Address::from_str_const("BzaYb37TkhSMW8d7Xfa1zB697NWZdRG9DGWesdiYs5qA"),
        lever_auth: Address::from_str_const("41hdycbSpV65V99rPddZYiN21TL14CiUaCG2bdVw8DjJ"),
        vault_auth: Address::from_str_const("2KvKxvqCpQvBqki3VetLDpMTHpUm8p5J9jUwH4unx9Yg"),
        vault: Address::from_str_const("3fReQsdmK7KyZ6Ggpgs1ayekZCEuqCSRH8U7CCqfvsFf"),
        fee_auth: Address::from_str_const("AGwxk6ATNcdfjMxs6ZwcXekuxSAbmZr3DUjyuhMLS4M7"),
        fee_vault: Address::from_str_const("FcEcoUtdaVDDbJbkfzCMwiGE3adL1pMFNEpRKgQWHiM6"),
        decimals: 9,
    },
];

/// What the program keeps for USDC.
pub mod usdc {
    use dad_venue::Address;

    pub const MINT: Address =
        Address::from_str_const("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");
    pub const VAULT_AUTH: Address =
        Address::from_str_const("FVVUPkXtkiwYz8epMSGMgNwZNVKcyyWfN9iQSJ9z5SX4");
    pub const VAULT: Address =
        Address::from_str_const("5ykRvDpEXwKEdoE6yfZ45zeuZ62CcRQRUoZoye4tTJd7");
    pub const FEE_AUTH: Address =
        Address::from_str_const("39ACqviD7R5XyGBcwwV1YVru4uvSmz5Pgt7S9RxPRPkL");
    /// The account of Pyth's price of it, a constant of the program.
    pub const ORACLE: Address =
        Address::from_str_const("6HAuqASbHEh4w4REJEUUUCginTLfj1kwCh215ZLtMkrT");
    pub const FEES: Address =
        Address::from_str_const("Bz6Xsr7vTo2oSFxjmJVpoC4bVNGVpP5egbdVk4Jeu1JZ");
}

/// The pair whose account is at `key`.
pub fn pair_at(key: &Address) -> Option<&'static Backing> {
    PAIRS.iter().find(|backing| backing.account == *key)
}

/// The first bytes of the program's swaps.
pub mod instruction {
    /// A token in, hyUSD out.
    pub const MINT_STABLE: [u8; 8] = [0x34, 0x79, 0xBB, 0x6C, 0xE3, 0xED, 0x33, 0x16];
    /// hyUSD in, the token out.
    pub const REDEEM_STABLE: [u8; 8] = [0xAB, 0x0F, 0xBE, 0xC4, 0x60, 0x29, 0x3A, 0x5B];
    /// The token in, its leveraged token out.
    pub const MINT_LEVER: [u8; 8] = [0xCE, 0x9C, 0xF7, 0x63, 0xEB, 0xC7, 0xA6, 0x4F];
    /// And back.
    pub const REDEEM_LEVER: [u8; 8] = [0x33, 0x62, 0xDF, 0xCA, 0x0D, 0x61, 0xB7, 0x02];
    /// hyUSD in, the leveraged token out.
    pub const STABLE_TO_LEVER: [u8; 8] = [0xDF, 0x26, 0xFC, 0xE2, 0x0C, 0xFB, 0xC2, 0xD7];
    /// And back.
    pub const LEVER_TO_STABLE: [u8; 8] = [0x4B, 0x4D, 0x17, 0x15, 0x03, 0x57, 0x14, 0x80];
    /// The same six, of a staked SOL.
    pub const MINT_STABLE_STAKED: [u8; 8] = [0x06, 0xD0, 0x1C, 0xAF, 0xE5, 0x23, 0x91, 0xE2];
    pub const REDEEM_STABLE_STAKED: [u8; 8] = [0x0C, 0xE6, 0xBD, 0x7E, 0x6E, 0xE9, 0xEA, 0xC3];
    pub const MINT_LEVER_STAKED: [u8; 8] = [0xB8, 0x4B, 0x63, 0x64, 0x99, 0x40, 0xF3, 0x44];
    pub const REDEEM_LEVER_STAKED: [u8; 8] = [0x22, 0x93, 0x42, 0xC5, 0xA0, 0x52, 0x93, 0xCA];
    pub const STABLE_TO_LEVER_STAKED: [u8; 8] = [0x46, 0x99, 0xEC, 0x8D, 0x98, 0x66, 0xEE, 0x9D];
    pub const LEVER_TO_STABLE_STAKED: [u8; 8] = [0xCB, 0xFB, 0x8F, 0xB5, 0xE6, 0x75, 0x40, 0xCF];
    /// One staked SOL for the other.
    pub const SWAP_STAKED: [u8; 8] = [0x69, 0x27, 0x9B, 0xA5, 0xF2, 0x02, 0xEB, 0x63];
    /// USDC in, hyUSD out, and back.
    pub const MINT_STABLE_USDC: [u8; 8] = [0x0E, 0x0E, 0xA3, 0x1A, 0xE0, 0xB6, 0x9F, 0x9B];
    pub const REDEEM_STABLE_USDC: [u8; 8] = [0xAA, 0xED, 0x62, 0x68, 0x3C, 0x52, 0x48, 0xA1];
    /// The swaps against USDC that rebalance a pair, which the module does
    /// not build.
    pub const BUY: [u8; 8] = [0xEA, 0x4F, 0xF7, 0xF4, 0x3D, 0x7D, 0x12, 0x33];
    pub const BUY_ALL: [u8; 8] = [0x6B, 0x45, 0x64, 0xCB, 0xBC, 0xBE, 0x9F, 0x4A];
    pub const SELL: [u8; 8] = [0x0E, 0xDF, 0x46, 0xC0, 0xE5, 0xC4, 0x71, 0xA6];
    pub const BUY_STAKED: [u8; 8] = [0x66, 0xBA, 0x86, 0xCD, 0x8B, 0x72, 0xDA, 0x46];
    pub const BUY_ALL_STAKED: [u8; 8] = [0x0A, 0xA9, 0x93, 0xB9, 0x7A, 0xA3, 0xB9, 0x77];
    pub const SELL_STAKED: [u8; 8] = [0xCF, 0x8A, 0x64, 0xBE, 0x7D, 0x48, 0x25, 0x40];
}

#[cfg(test)]
mod tests {
    use dad_token::address::TOKEN_PROGRAM;
    use dad_token::pda;

    use super::*;

    fn of(seeds: &[&[u8]]) -> Address {
        pda::find(seeds, &PROGRAM).unwrap().0
    }

    fn holds(owner: &Address, mint: &Address) -> Address {
        pda::ata(owner, &TOKEN_PROGRAM, mint).unwrap()
    }

    /// Every address is the one its seeds give.
    #[test]
    fn the_addresses_are_the_programs() {
        assert_eq!(HYLO, of(&[b"hylo"]));
        assert_eq!(HYUSD, of(&[b"hyUSD"]));
        assert_eq!(XSOL, of(&[b"xSOL"]));
        assert_eq!(USDC_PAIR, of(&[b"usdc_pair"]));
        assert_eq!(EVENTS, of(&[b"__event_authority"]));
        assert_eq!(HYUSD_AUTH, of(&[b"mint_auth", HYUSD.as_ref()]));
        assert_eq!(HYUSD_FEE_AUTH, of(&[b"fee_auth", HYUSD.as_ref()]));
        assert_eq!(HYUSD_FEES, holds(&HYUSD_FEE_AUTH, &HYUSD));
        let mint = usdc::MINT;
        assert_eq!(usdc::VAULT_AUTH, of(&[b"usdc_vault_auth", mint.as_ref()]));
        assert_eq!(usdc::VAULT, holds(&usdc::VAULT_AUTH, &mint));
        assert_eq!(usdc::FEE_AUTH, of(&[b"fee_auth", mint.as_ref()]));
        assert_eq!(usdc::FEES, holds(&usdc::FEE_AUTH, &mint));
        let pairs = PAIRS.iter().map(|b| (b, false));
        for (backing, staked) in std::iter::once((&STAKED, true)).chain(pairs) {
            let mint = backing.mint.as_ref();
            let (account, vault, lever) = match staked {
                true => (&b"lst_header"[..], &b"vault_auth"[..], XSOL),
                false => (
                    &b"exo_pair"[..],
                    &b"exo_vault_auth"[..],
                    of(&[b"exo_levercoin", mint]),
                ),
            };
            assert_eq!(backing.account, of(&[account, mint]));
            assert_eq!(backing.lever, lever);
            assert_eq!(backing.lever_auth, of(&[b"mint_auth", lever.as_ref()]));
            assert_eq!(backing.vault_auth, of(&[vault, mint]));
            assert_eq!(backing.vault, holds(&backing.vault_auth, &backing.mint));
            assert_eq!(backing.fee_auth, of(&[b"fee_auth", mint]));
            assert_eq!(backing.fee_vault, holds(&backing.fee_auth, &backing.mint));
        }
    }
}
