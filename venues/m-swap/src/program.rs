//! **M Swap's program as the chain has it**, and the programs of the dollars
//! it swaps: addresses, seeds and discriminators.

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::Address;

const fn key(s: &str) -> Address {
    Address::from_str_const(s)
}

/// M Swap.
pub const PROGRAM: Address = key("MSwapi3WhNKMUGm9YrxGhypgUEt7wYQH3ZgG32XoWzH");

/// Its one account, which lists the dollars it swaps and signs for them.
pub const POOL: Address = key("6U4ZZZkftbuHxjRDHUfh83M9zG66aAAXDV3xTRX7yePr");

/// M, of Token-2022, which every dollar here is backed by, and the account
/// it passes through in a swap.
pub const M: Address = key("mzerojk9tg56ebsrEAhfkyc9VgKjTW2zDqp6C5mhjzH");
pub const M_ACCOUNT: Address = key("7dM9YCAbN9XGixnaP7wnyQDVZH6BVy6HPFeZr1SWVNka");

/// The seeds: of [`POOL`] and of each dollar's own account, of what signs
/// for the M that backs a dollar, and of what mints it.
pub const GLOBAL_SEED: &[u8] = b"global";
pub const VAULT_SEED: &[u8] = b"m_vault";
pub const MINT_SEED: &[u8] = b"mint_authority";

/// **How a dollar passes on what its M earns**, as its program is built.
/// Its place is the byte its account says it with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Yield {
    /// It does not: an atom is a millionth of a dollar.
    None = 0,
    /// An atom is worth more as M earns, by the multiplier of its mint.
    Scaled = 1,
    /// In more atoms, given to who holds them.
    PaidOut = 2,
}

/// **A dollar the program swaps**: its own program, which mints it for M and
/// gives M back for it.
#[derive(Debug, PartialEq, Eq)]
pub struct Dollar {
    pub program: Address,
    pub mint: Address,
    pub token_program: Address,
    pub earns: Yield,
    /// The program's own account.
    pub global: Address,
    /// The M that backs it, and what signs for it.
    pub vault: Address,
    pub vault_authority: Address,
    pub mint_authority: Address,
}

/// **The dollars the module trades**, the one that is not worth one of M
/// first: it is the base of its pairs.
pub static DOLLARS: [Dollar; 5] = [
    // KAST's dollar that earns: an atom is worth more of M as M earns.
    Dollar {
        program: key("extMahs9bUFMYcviKCvnSRaXgs5PcqmMzcnHRtTqE85"),
        mint: key("usdkyPPxgV7sfNyKb8eDz66ogPrkRXG3wS2FVb6LLUf"),
        token_program: TOKEN_2022_PROGRAM,
        earns: Yield::Scaled,
        global: key("6FUYfcR1r1TazHMw1hDUgCZfAmh8AK8i5a1c8ue3QeT9"),
        vault: key("BVo36cZqxD6KUJGhHPZvBDPbe1Q5fR7ekYDj1mbReVjc"),
        vault_authority: key("4QqDEKoXeD5esxx1UCDXiKyMsmQyhxN3zsaHSxUJZWmR"),
        mint_authority: key("EvEenAb6tQdgUCMgv9fpgxMzLw4Cj2PcQLbJbTEreQCm"),
    },
    // Wrapped M.
    Dollar {
        program: key("wMXX1K1nca5W4pZr1piETe78gcAVVrEFi9f4g46uXko"),
        mint: key("mzeroXDoBpRVhnEXBra27qzAMdxgpWVY3DzQW7xMVJp"),
        token_program: TOKEN_2022_PROGRAM,
        earns: Yield::PaidOut,
        global: key("GQBavw2gpCdbZkkSWk9PkzNTDdBwCHUGNpeuuQ7mV9GA"),
        vault: key("7upNeuSPSpinN7zzEsrxMe6p3N6tMub67dkkm5LFBTvp"),
        vault_authority: key("8vtsGdu4ErjK2skhV7FfPQwXdae6myWjgWJ8gRMnXi2K"),
        mint_authority: key("Anfx7wng5TEe5UrkFKTirtADBawmtRs9KoD15BUbEmvT"),
    },
    // KAST's dollar.
    Dollar {
        program: key("extaykYu5AQcDm3qZAbiDN3yp6skqn6Nssj7veUUGZw"),
        mint: key("usdkbee86pkLyRmxfFCdkyySpxRb5ndCxVsK2BkRXwX"),
        token_program: TOKEN_2022_PROGRAM,
        earns: Yield::None,
        global: key("AiiXk9Rztiv9E72Ying8byGzvxnVmyaeunysYEmvG1NU"),
        vault: key("EHNaRY1ZdtaoPVMqE3TW6pacACzEoU1e9V1ToLyavowN"),
        vault_authority: key("HGXvfS2MmJ1k6aGji7u13AtaiM62w2m7egwW3o5qLqqo"),
        mint_authority: key("C9eLDmptrnMxFb5QB3J4QuRFYjZFba7393ncm9cM7ot7"),
    },
    // USDSF, under the first token program.
    Dollar {
        program: key("extUkDFf3HLekkxbcZ3XRUizMjbxMJgKBay3p9xGVmg"),
        mint: key("usdsfJbX78ktZUnoRC7dwvvQz7xH3WdkpGne76gdUia"),
        token_program: TOKEN_PROGRAM,
        earns: Yield::None,
        global: key("DrmdLHLJYhmiiTJxgmsnDJbqEBurUmWpJPVT8HXq66Ru"),
        vault: key("67GWo9en5KtPfeZn5LWrCyhL2w31rf1oqeCoszPUKsAs"),
        vault_authority: key("ERJHhMRf53swz5APhH3dXr26i3icH2rf6UhBAEmA19G8"),
        mint_authority: key("8YpABqeKbg1xLWQAVrmGV87K5SPSnNXZ6AzS32o8UXy5"),
    },
    // USD.infra.
    Dollar {
        program: key("mextzNVPUbLbvyBwqBqnC5J1SSwjDLjjR4yppf6EBzc"),
        mint: key("dawn7ZUF7h7anFuEsDdAU1Y3HYwikwqNMAENZsQJdNL"),
        token_program: TOKEN_2022_PROGRAM,
        earns: Yield::None,
        global: key("G7dEeYfaTpJy39FtYkFjQVkCXiFEcvfAtr2zCAJppbpL"),
        vault: key("3rtUvF3XSMPTLw1pPLgeanfCu4T9YML8Vm1nMRRHagWd"),
        vault_authority: key("Hkyu8KCkXg16w74BL2D5JpsL5VZhKkXGpPj8UD6wyf9x"),
        mint_authority: key("Am4facCvkQkHjwSArPX8Jqxs1ss14XMoC8JkTV3BDG95"),
    },
];

/// How many pairs they make.
pub const PAIRS: u16 = 10;

/// **The two dollars of the pair at `place`**, base then quote: the first
/// with each after it, then the second with each after it.
pub fn pair_at(place: u16) -> Option<[&'static Dollar; 2]> {
    let pairs = DOLLARS.iter().enumerate().flat_map(|(at, base)| {
        let after = DOLLARS.iter().skip(at + 1);
        after.map(move |quote| [base, quote])
    });
    pairs.into_iter().nth(usize::from(place))
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    pub const SWAP: [u8; 8] = [248, 198, 158, 145, 225, 117, 135, 200];
}

/// The first eight bytes of an account's data: `sha256("account:<Name>")`.
pub mod account {
    pub const POOL: [u8; 8] = [15, 184, 147, 129, 183, 219, 223, 163];
    /// A dollar's own account.
    pub const DOLLAR: [u8; 8] = [116, 209, 219, 83, 70, 143, 55, 127];
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_token::pda;

    /// The names are the source's, which M0 publishes, and those of the IDL
    /// the program keeps on chain.
    #[test]
    fn a_discriminator_is_the_hash_of_its_name() {
        for (name, bytes) in [
            ("global:swap", instruction::SWAP),
            ("account:SwapGlobal", account::POOL),
            ("account:ExtGlobalV2", account::DOLLAR),
        ] {
            let hash = dad_wire::pda::sha256v(&[name.as_bytes()]);
            assert_eq!(hash[..8], bytes, "{name}");
        }
    }

    #[test]
    fn every_address_is_derived_from_its_seeds() {
        let of = |seed: &[u8], program: &Address| pda::find(&[seed], program).unwrap().0;
        let holds_m = |owner: &Address| pda::ata(owner, &TOKEN_2022_PROGRAM, &M).unwrap();
        assert_eq!(of(GLOBAL_SEED, &PROGRAM), POOL);
        assert_eq!(holds_m(&POOL), M_ACCOUNT);
        for dollar in &DOLLARS {
            let program = &dollar.program;
            assert_eq!(of(GLOBAL_SEED, program), dollar.global, "{program}");
            assert_eq!(of(VAULT_SEED, program), dollar.vault_authority, "{program}");
            assert_eq!(of(MINT_SEED, program), dollar.mint_authority, "{program}");
            assert_eq!(holds_m(&dollar.vault_authority), dollar.vault, "{program}");
        }
    }

    /// Every two dollars make one pair, and the one that earns in its price
    /// is only ever a base.
    #[test]
    fn the_pairs_are_every_two_dollars_once() {
        let pairs: Vec<_> = (0..PAIRS).map(|place| pair_at(place).unwrap()).collect();
        assert_eq!(pair_at(PAIRS), None);
        for (at, [base, quote]) in pairs.iter().enumerate() {
            assert_ne!(base.mint, quote.mint);
            assert_ne!(quote.earns, Yield::Scaled);
            let same = |other: &[&Dollar; 2]| other.contains(base) && other.contains(quote);
            assert_eq!(pairs.iter().position(same), Some(at));
        }
    }
}
