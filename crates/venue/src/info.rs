//! **What a module says of its venue without reading the chain**: its
//! number, its names, its programs, how it prices, what its program can and
//! cannot do for a swap, which accounts are its own, and which builds of its
//! program it was proved against.

use solana_address::Address;

use crate::pool::{Direction, Pair};

/// A venue's number in the registry.
///
/// It is stable for ever and unique: it is the `venue_id` of the venue's row
/// in the `swap` program's config, where a slot is never reused, and the
/// label of every metric. The ranges:
///
/// - `0..=12`: the first public modules, at the numbers their rows already
///   carry on chain;
/// - `13..=127`: [`VenueId::PRIVATE`], modules that live outside the public
///   repository and register in a build of their own;
/// - `128..`: public modules added after the first set, in order of merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VenueId(pub u16);

impl VenueId {
    /// The numbers kept for modules outside the public repository.
    pub const PRIVATE: std::ops::RangeInclusive<u16> = 13..=127;

    pub const fn is_private(self) -> bool {
        self.0 >= *Self::PRIVATE.start() && self.0 <= *Self::PRIVATE.end()
    }
}

impl std::fmt::Display for VenueId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Where a pool's price lives, which is what decides how it is followed and
/// how a route may split on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// In the pool account itself: a bonding curve's reserves.
    Curve,
    /// In the balances of the pool's token vaults.
    Vaults,
    /// In the pool account and the tick or bin arrays a swap walks.
    Walk,
    /// Not in accounts a quote can read: the module prices from what the
    /// venue's swaps did as they landed, which it keeps by means of its own,
    /// outside this contract.
    Observed,
}

/// How the input of a pinned-output swap is quoted, on the sides where the
/// venue pins ([`PinsOutput`]). Read through [`Info::quotes_exact_out`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Inverse {
    /// The module computes what the pinned-output instruction takes. A
    /// pool of a kind it does not invert says so for itself
    /// ([`Pool::quotes_exact_out`](crate::Pool::quotes_exact_out)).
    Closed,
    /// The module does not, on any pool: it answers
    /// [`Refusal::Unsupported`](crate::Refusal::Unsupported) to every
    /// [`Mode::ExactOut`](crate::Mode::ExactOut) query, and the caller
    /// searches for the smallest input whose exact-in quote delivers the
    /// output.
    Numeric,
}

/// **On which sides the venue's program has an instruction that pins a
/// swap's output**: one that delivers exactly the amount asked and takes
/// what that costs, up to a ceiling.
///
/// It is a fact of the program, per side, and it decides what an exact-out
/// swap spends. Where the venue pins, the trader spends what the output
/// costs when the transaction lands. Where it does not, the venue takes
/// whatever input it is handed, so the only way to be sure of the output is
/// to hand it the ceiling, and the trader spends the ceiling.
///
/// One predicate reads it for everyone, [`Info::pins`]: a search ranks its
/// exact-out routes by what each will spend, an assembler chooses the form
/// of the route, and the module's own [`Pool::leg`](crate::Pool::leg) builds
/// a [`Mode::ExactOut`](crate::Mode::ExactOut) leg on a side that pins and
/// declines it ([`Decline::ExactOutShape`](crate::Decline::ExactOutShape))
/// on one that does not. [`crate::check::descriptor`] holds any pool of a
/// module to what is said here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PinsOutput {
    /// Buying the pool's base ([`Direction::Buy`]).
    pub buy: bool,
    /// Selling the pool's base ([`Direction::Sell`]).
    pub sell: bool,
}

impl PinsOutput {
    pub const fn on(self, direction: Direction) -> bool {
        match direction {
            Direction::Buy => self.buy,
            Direction::Sell => self.sell,
        }
    }
}

/// **On which sides the venue's program pays a swap's output only to the
/// wallet that signs**: into a token account it checks to be the signer's
/// own. A leg on such a side cannot deliver to another wallet.
///
/// It is a fact of the program, per side: a venue can pay a buy's tokens
/// into any token account and still check that a sale's proceeds go to the
/// seller. It is measured, not read off an instruction's account list: the
/// check is inside the venue's program, and the proof runs a leg for
/// another wallet either way.
///
/// One predicate reads it for everyone, [`Info::pays_another_wallet`], and
/// [`crate::check::descriptor`] holds any pool of a module to what is said
/// here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SignerBound {
    /// Buying the pool's base ([`Direction::Buy`]).
    pub buy: bool,
    /// Selling the pool's base ([`Direction::Sell`]).
    pub sell: bool,
}

impl SignerBound {
    /// The program pays any token account, on both sides.
    pub const NEITHER: SignerBound = SignerBound {
        buy: false,
        sell: false,
    };
    /// The program pays only the signer, on both sides.
    pub const BOTH: SignerBound = SignerBound {
        buy: true,
        sell: true,
    };

    pub const fn on(self, direction: Direction) -> bool {
        match direction {
            Direction::Buy => self.buy,
            Direction::Sell => self.sell,
        }
    }
}

/// A program's image: what the runtime loads when its key is in the
/// message, which a transaction must declare (`loaded_accounts_data_size`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Image {
    /// Upgradeable loader: the 36-byte proxy and a `programdata` of this
    /// size. Two accounts.
    Upgradeable(u32),
    /// Loader v2 or a native builtin: one account, the code inside.
    Account(u32),
}

impl Image {
    /// What the runtime charges for every account it loads on top of its
    /// data (SIMD-0186).
    pub const LOADED_ACCOUNT_BASE: u32 = 64;
    const LOADER_V3_PROXY: u32 = 36;

    /// The bytes the runtime counts for this image, bases included.
    pub const fn loaded_bytes(self) -> u32 {
        match self {
            Image::Upgradeable(programdata) => {
                (2 * Self::LOADED_ACCOUNT_BASE + Self::LOADER_V3_PROXY).saturating_add(programdata)
            }
            Image::Account(len) => Self::LOADED_ACCOUNT_BASE.saturating_add(len),
        }
    }
}

/// What an account of the venue is to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// A pool: one market. Its address is the pool's key.
    Pool,
    /// A config many pools read (fee tiers, a global account).
    Config,
    /// An account one pool's swaps walk (a tick array, a bin array, a
    /// bitmap).
    Array,
    /// Anything else the program owns that a quote or a leg may read.
    Other,
}

/// **Which accounts are the venue's**, in the terms a feed filters on: the
/// owner, the first bytes, the length. A caller subscribes to them (a gRPC
/// account filter, a `getProgramAccounts` filter) without knowing the venue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Watch {
    pub owner: Address,
    pub role: Role,
    /// The account's first bytes (an Anchor discriminator, a tag). Empty
    /// where the layout has none.
    pub prefix: &'static [u8],
    /// The account's exact length, where it has one.
    pub len: Option<usize>,
}

impl Watch {
    /// `true` if an account with this owner and these bytes is one of these.
    pub fn matches(&self, owner: &Address, data: &[u8]) -> bool {
        *owner == self.owner
            && data.starts_with(self.prefix)
            && self.len.is_none_or(|l| l == data.len())
    }
}

/// A build of a program a module was proved against: the conformance test
/// ran this executable. A chain that runs another build makes the module
/// *unverified* until it is proved again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgramBuild {
    pub program: Address,
    /// SHA-256 of the executable, without the loader's header or padding.
    pub sha256: [u8; 32],
    /// The slot the build was deployed at.
    pub deployed_slot: u64,
}

impl ProgramBuild {
    /// A build by the SHA-256 of its executable as it is written
    /// everywhere else: 64 hexadecimal digits, in lower case. A module
    /// names its builds in constants, and a hash that is not one does not
    /// compile.
    pub const fn new(program: Address, sha256: &str, deployed_slot: u64) -> ProgramBuild {
        const fn digit(c: u8) -> u8 {
            match c {
                b'0'..=b'9' => c - b'0',
                b'a'..=b'f' => c - b'a' + 10,
                _ => panic!("a SHA-256 is written in lower-case hexadecimal digits"),
            }
        }
        let text = sha256.as_bytes();
        assert!(text.len() == 64, "a SHA-256 is 64 hexadecimal digits");
        let mut hash = [0u8; 32];
        let mut at = 0;
        while at < 32 {
            hash[at] = digit(text[2 * at]) << 4 | digit(text[2 * at + 1]);
            at += 1;
        }
        ProgramBuild {
            program,
            sha256: hash,
            deployed_slot,
        }
    }
}

/// **What a list of venues says of a venue in words**, where the venue
/// says other than its kind's word: where a quote reads a pool's depth,
/// how two routes of a split through its pools are priced, how its module
/// prices a pinned output, and the spellings it lists for the venue.
/// Clients read these words: a venue states the word they read, `None` the one its kind or its
/// inverse gives, or its own aliases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Words {
    /// `vault_balances`, `financials`, `tick_walk`, `bin_walk`, `observed`.
    pub depth: Option<&'static str>,
    /// `independent`, `shared_vault`, `walk`, `curve`, `unmeasured`.
    pub split: Option<&'static str>,
    /// `closed_form`, `numeric`, `opaque_inverse`.
    pub exact_out: Option<&'static str>,
    /// The spellings a list writes for the venue, in their order: each a
    /// name the venue answers to ([`Info::answers_to`]), which it may
    /// answer to beside them.
    pub aliases: Option<&'static [&'static str]>,
}

impl Words {
    /// Every word the venue's kind and inverse give.
    pub const OF_ITS_KIND: Words = Words {
        depth: None,
        split: None,
        exact_out: None,
        aliases: None,
    };
}

/// A venue's identity.
#[derive(Debug, Clone, Copy)]
pub struct Info {
    pub id: VenueId,
    /// The venue's identifier: one word of ASCII letters and digits, the
    /// spelling of metric labels, logs and machine-readable feeds
    /// (`RaydiumClmm`).
    pub name: &'static str,
    /// The venue's name for people, as a quote's route step carries it
    /// (`Raydium CLMM`).
    pub label: &'static str,
    /// Other spellings accepted on the way in. The comparison ignores case
    /// and every character that is not an ASCII letter or digit.
    pub aliases: &'static [&'static str],
    /// The program the venue's swap instruction calls. The `swap` program's
    /// config is searched by it.
    pub program: Address,
    pub image: Image,
    /// The other programs the venue's instruction names (a fee program, a
    /// vault program), with their images: the transaction loads them too.
    pub also_loads: &'static [(Address, Image)],
    pub kind: Kind,
    pub inverse: Inverse,
    /// On which sides the program pins a swap's output. Read through
    /// [`Info::pins`].
    pub pins_output: PinsOutput,
    /// On which sides the program pays a swap's output only to the wallet
    /// that signs. Read through [`Info::pays_another_wallet`].
    pub signer_bound_output: SignerBound,
    /// The accounts that are the venue's.
    pub watch: &'static [Watch],
    /// The builds the module was proved against.
    pub proved: &'static [ProgramBuild],
    /// What a list of venues says of it, where its kind does not say it.
    pub words: Words,
}

impl Info {
    /// **Whether a swap of `input` on a pool of `pair` can pin its output**:
    /// the one rule a search's ranking, an assembler and the module's own
    /// leg share ([`PinsOutput`]). `false` for a mint that is not the
    /// pool's.
    pub fn pins(&self, pair: &Pair, input: &Address) -> bool {
        pair.direction(input)
            .is_some_and(|d| self.pins_output.on(d))
    }

    /// **Whether the module prices a
    /// [`Mode::ExactOut`](crate::Mode::ExactOut) query of `input` on the
    /// venue's pools of `pair`**: where the venue pins that side and the
    /// module computes what the pinned instruction takes
    /// ([`Inverse::Closed`]). Elsewhere the query is
    /// [`Refusal::Unsupported`](crate::Refusal::Unsupported) on every pool,
    /// and the caller searches on exact-in quotes.
    ///
    /// This is the venue's answer, the widest any of its pools gives. A
    /// caller that holds the pool asks the pool
    /// ([`Pool::quotes_exact_out`](crate::Pool::quotes_exact_out)): one of
    /// a kind the module does not invert says no for itself.
    pub fn quotes_exact_out(&self, pair: &Pair, input: &Address) -> bool {
        self.inverse == Inverse::Closed && self.pins(pair, input)
    }

    /// **Whether a swap of `input` on a pool of `pair` can pay its output
    /// to a wallet other than the trader's.** Not on a side where the
    /// program binds its output to the signer ([`SignerBound`]), and not
    /// where the output side is native SOL
    /// ([`Side::native`](crate::Side::native)): that is paid to the signer's
    /// own lamports, and no instruction names another account for it.
    /// `false` for a mint that is not the pool's.
    ///
    /// The one rule a search and an assembler read before they build for
    /// another wallet, and the one by which [`Pool::leg`](crate::Pool::leg)
    /// declines ([`Decline::Recipient`](crate::Decline::Recipient)). It
    /// takes the same two arguments as [`Info::pins`]: the pool's pair and
    /// the mint that goes IN.
    pub fn pays_another_wallet(&self, pair: &Pair, input: &Address) -> bool {
        match (pair.direction(input), pair.other(input)) {
            (Some(direction), Some(output)) => {
                !self.signer_bound_output.on(direction) && !output.native
            }
            _ => false,
        }
    }

    /// The role of an account with this owner and these bytes, if it is one
    /// of the venue's.
    pub fn role(&self, owner: &Address, data: &[u8]) -> Option<Role> {
        self.watch
            .iter()
            .find(|w| w.matches(owner, data))
            .map(|w| w.role)
    }

    /// **The programs that own the venue's pools**, by what it watches: its
    /// own, or another where its swap is a wrapper's. The same one as many
    /// times as the venue watches a kind of pool under it.
    pub fn pool_owners(&self) -> impl Iterator<Item = Address> {
        self.watch
            .iter()
            .filter(|w| w.role == Role::Pool)
            .map(|w| w.owner)
    }

    /// Whether `owner` owns pools of the venue ([`Info::pool_owners`]).
    pub fn owns_pools(&self, owner: &Address) -> bool {
        self.pool_owners().any(|of| of == *owner)
    }

    /// Every spelling the venue answers to: its name, its label, its
    /// aliases.
    pub fn spellings(&self) -> impl Iterator<Item = &'static str> {
        [self.name, self.label]
            .into_iter()
            .chain(self.aliases.iter().copied())
    }

    /// `true` if `name` is one of the venue's spellings.
    pub fn answers_to(&self, name: &str) -> bool {
        let want = fold(name);
        self.spellings().any(|s| fold(s) == want)
    }
}

/// A name as it is compared: ASCII letters and digits only, lower case.
pub(crate) fn fold(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pool::Side;

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    fn info(pins_output: PinsOutput, signer_bound_output: SignerBound) -> Info {
        Info {
            id: VenueId(128),
            name: "Example",
            label: "Example AMM",
            aliases: &["ex-amm"],
            program: key(9),
            image: Image::Account(100),
            also_loads: &[],
            kind: Kind::Vaults,
            inverse: Inverse::Closed,
            pins_output,
            signer_bound_output,
            watch: &[],
            proved: &[],
            words: Words::OF_ITS_KIND,
        }
    }

    /// A build is named by its hash as everybody writes it, and the bytes
    /// are that hash's.
    #[test]
    fn a_build_is_named_by_its_hash_in_hexadecimal() {
        // SHA-256 of the three bytes `abc`.
        const BUILD: ProgramBuild = ProgramBuild::new(
            Address::new_from_array([9; 32]),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            459_932_378,
        );
        assert_eq!(BUILD.program, key(9));
        assert_eq!(BUILD.deployed_slot, 459_932_378);
        assert_eq!(
            BUILD.sha256,
            [
                0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
                0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
                0xf2, 0x00, 0x15, 0xad
            ]
        );
        // At run time a hash that is not one panics; in a constant it
        // does not compile.
        for bad in [
            "ba78",
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD",
            "ga7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad00",
        ] {
            assert!(
                std::panic::catch_unwind(|| ProgramBuild::new(key(9), bad, 0)).is_err(),
                "{bad}"
            );
        }
    }

    fn side(mint: u8, native: bool) -> Side {
        Side {
            mint: key(mint),
            token_program: key(200),
            native,
        }
    }

    #[test]
    fn an_image_counts_its_bases() {
        assert_eq!(
            Image::Upgradeable(10_485_760).loaded_bytes(),
            10_485_760 + 164
        );
        assert_eq!(Image::Account(21).loaded_bytes(), 85);
        // No length makes the count wrap.
        assert_eq!(Image::Upgradeable(u32::MAX).loaded_bytes(), u32::MAX);
        assert_eq!(Image::Account(u32::MAX).loaded_bytes(), u32::MAX);
    }

    #[test]
    fn names_are_compared_without_case_or_punctuation() {
        assert_eq!(fold("Pump.fun AMM"), "pumpfunamm");
        assert_eq!(fold("pump-fun_amm"), "pumpfunamm");
        let i = info(
            PinsOutput {
                buy: true,
                sell: true,
            },
            SignerBound::NEITHER,
        );
        assert!(i.answers_to("example"));
        assert!(i.answers_to("EXAMPLE amm"));
        assert!(i.answers_to("Ex.Amm"));
        assert!(!i.answers_to("exampl"));
        assert!(!i.answers_to(""));
    }

    #[test]
    fn the_private_range_is_where_it_says() {
        assert!(!VenueId(12).is_private());
        assert!(VenueId(13).is_private());
        assert!(VenueId(127).is_private());
        assert!(!VenueId(128).is_private());
        assert_eq!(VenueId::PRIVATE, 13..=127);
    }

    #[test]
    fn a_watch_matches_owner_prefix_and_length() {
        let owner = key(7);
        let w = Watch {
            owner,
            role: Role::Pool,
            prefix: &[1, 2, 3],
            len: Some(5),
        };
        assert!(w.matches(&owner, &[1, 2, 3, 0, 0]));
        // One byte short and one byte long: the length is exact.
        assert!(!w.matches(&owner, &[1, 2, 3, 0]));
        assert!(!w.matches(&owner, &[1, 2, 3, 0, 0, 0]));
        assert!(!w.matches(&owner, &[9, 2, 3, 0, 0]));
        assert!(!w.matches(&Address::default(), &[1, 2, 3, 0, 0]));
        let any_length = Watch { len: None, ..w };
        assert!(any_length.matches(&owner, &[1, 2, 3]));
        assert!(any_length.matches(&owner, &[1, 2, 3, 0, 0, 0, 0]));
    }

    #[test]
    fn an_account_has_the_role_of_the_first_watch_it_matches() {
        // The second matches whatever the first does, and more: only the
        // order tells them apart.
        static WATCH: [Watch; 2] = [
            Watch {
                owner: Address::new_from_array([9; 32]),
                role: Role::Pool,
                prefix: &[1, 2],
                len: None,
            },
            Watch {
                owner: Address::new_from_array([9; 32]),
                role: Role::Array,
                prefix: &[1],
                len: None,
            },
        ];
        let i = Info {
            watch: &WATCH,
            ..info(
                PinsOutput {
                    buy: false,
                    sell: false,
                },
                SignerBound::NEITHER,
            )
        };
        assert_eq!(i.role(&key(9), &[1, 2, 0]), Some(Role::Pool));
        assert_eq!(i.role(&key(9), &[1, 3, 0]), Some(Role::Array));
        assert_eq!(i.role(&key(9), &[3, 0]), None);
        assert_eq!(i.role(&key(8), &[1, 2, 0]), None);
    }

    /// The four answers a venue can give, each asked both ways: a predicate
    /// that read the wrong side, or one side for both, fails here.
    #[test]
    fn a_venue_pins_the_sides_it_says_and_no_other() {
        let pair = Pair {
            base: side(1, false),
            quote: side(2, false),
        };
        let (base, quote, stranger) = (key(1), key(2), key(3));
        for (buy, sell) in [(true, true), (true, false), (false, true), (false, false)] {
            let i = info(PinsOutput { buy, sell }, SignerBound::NEITHER);
            // The quote goes in: the base is bought.
            assert_eq!(i.pins(&pair, &quote), buy, "buy, {buy}/{sell}");
            // The base goes in: it is sold.
            assert_eq!(i.pins(&pair, &base), sell, "sell, {buy}/{sell}");
            assert!(!i.pins(&pair, &stranger));
        }
    }

    /// A pool whose quote is native SOL. A buy pays the base, a token; a
    /// sale pays the quote, the signer's own lamports. The predicate is
    /// asked with the mint that goes IN, as `pins` is.
    #[test]
    fn another_wallet_is_paid_unless_the_program_or_the_side_binds_it() {
        let both = PinsOutput {
            buy: true,
            sell: true,
        };
        let pair = Pair {
            base: side(1, false),
            quote: side(2, true),
        };
        let (base, quote, stranger) = (key(1), key(2), key(3));
        let free = info(both, SignerBound::NEITHER);
        assert!(free.pays_another_wallet(&pair, &quote));
        assert!(!free.pays_another_wallet(&pair, &base));
        assert!(!free.pays_another_wallet(&pair, &stranger));
        // A program that pays only its signer, on either side.
        let bound = info(both, SignerBound::BOTH);
        assert!(!bound.pays_another_wallet(&pair, &quote));
        assert!(!bound.pays_another_wallet(&pair, &base));
        // With no native side, both ways pay anyone.
        let tokens = Pair {
            base: side(1, false),
            quote: side(2, false),
        };
        assert!(free.pays_another_wallet(&tokens, &quote));
        assert!(free.pays_another_wallet(&tokens, &base));
        assert!(!bound.pays_another_wallet(&tokens, &quote));
        assert!(!bound.pays_another_wallet(&tokens, &base));
    }

    /// A program that binds one side alone: the four answers, each asked
    /// both ways, on a pair with no native side. A predicate that read the
    /// wrong side, or one side for both, fails here.
    #[test]
    fn a_venue_binds_its_output_on_the_sides_it_says_and_no_other() {
        let both = PinsOutput {
            buy: true,
            sell: true,
        };
        let pair = Pair {
            base: side(1, false),
            quote: side(2, false),
        };
        let (base, quote, stranger) = (key(1), key(2), key(3));
        for (buy, sell) in [(true, true), (true, false), (false, true), (false, false)] {
            let i = info(both, SignerBound { buy, sell });
            // The quote goes in: the base is bought.
            assert_eq!(i.pays_another_wallet(&pair, &quote), !buy, "{buy}/{sell}");
            // The base goes in: it is sold.
            assert_eq!(i.pays_another_wallet(&pair, &base), !sell, "{buy}/{sell}");
            assert!(!i.pays_another_wallet(&pair, &stranger));
        }
        assert_eq!(
            SignerBound::NEITHER,
            SignerBound {
                buy: false,
                sell: false
            }
        );
        assert_eq!(
            SignerBound::BOTH,
            SignerBound {
                buy: true,
                sell: true
            }
        );
    }

    /// An exact-out query has a number only where the venue pins and the
    /// module inverts.
    #[test]
    fn an_exact_out_is_quoted_where_the_venue_pins_and_the_module_inverts() {
        let pair = Pair {
            base: side(1, false),
            quote: side(2, false),
        };
        let (base, quote) = (key(1), key(2));
        let buy_only = PinsOutput {
            buy: true,
            sell: false,
        };
        let closed = info(buy_only, SignerBound::NEITHER);
        assert!(closed.quotes_exact_out(&pair, &quote));
        assert!(!closed.quotes_exact_out(&pair, &base));
        let numeric = Info {
            inverse: Inverse::Numeric,
            ..closed
        };
        assert!(numeric.pins(&pair, &quote));
        assert!(!numeric.quotes_exact_out(&pair, &quote));
        assert!(!numeric.quotes_exact_out(&pair, &base));
    }
}
