//! The module, from the outside: a registry's view of it, real curves of
//! mainnet opened from their accounts (`data/README.md`), and accounts
//! written from them where a test needs a state the recorded ones do not
//! have.
//!
//! What a trade pays is held to what the venue's own program paid on these
//! same accounts (`data/swaps.in`). The other questions are the module's
//! own: what it refuses and why, which accounts it reads, which
//! instruction it builds for whom, and that a quote derives nothing.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{
    ASSOCIATED_TOKEN_PROGRAM, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT,
};
use dad_token::pda;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, Image, Info, Inverse, Kind,
    Leg, LegReq, Mode, PinsOutput, Pool, Query, Quoted, Refusal, Registry, Role, SignerBound,
    Venue, VenueId, Walk,
};
use dad_venue_moonit::accounts::{Config, CurveAccount, CurveType};
use dad_venue_moonit::price::{self, Shape};
use dad_venue_moonit::program::{self, account, instruction, CONFIG, PROGRAM};
use dad_venue_moonit::trade;
use dad_venue_moonit::{MoonitPool, MODULE};

/// A recorded curve: its name, its address, its coin, and the bytes of
/// both.
type Recorded = (
    &'static str,
    &'static str,
    &'static str,
    &'static [u8],
    &'static [u8],
);

const CURVES: &[Recorded] = &[
    (
        "product",
        "3tmfCM3FzgPB37oB85zAQmoEu5Yj89ZtYxNh1ECZQZLs",
        "B9uCnVsbgEdwC1fqucTeM4uGuice9iXAsoc5UfB1moon",
        include_bytes!("data/product-curve.bin"),
        include_bytes!("data/product-mint.bin"),
    ),
    (
        "young",
        "H19zesykuo6p6pokM2huZXV85oirTMwsybCp2FNeNtZB",
        "3Q3MgjNfUPbPbDFywMd1R1hrgR99g7AfaCrp8p3QXAwe",
        include_bytes!("data/young-curve.bin"),
        include_bytes!("data/young-mint.bin"),
    ),
    (
        "unsold",
        "DaH12F17nAJxuoMNhhbUWrn7H6Qjj4dbYV3qFR5fexer",
        "srEnz1qasYjTKtknHkipdahfXxqgJDeq64wgeJdmoon",
        include_bytes!("data/unsold-curve.bin"),
        include_bytes!("data/unsold-mint.bin"),
    ),
    (
        "near-complete",
        "BiZAoicujGyhvWNmriDnGsNHqBtrkd4jRKikdD1Fi1e6",
        "5PMWr2Fajj9u4bsohGRdZvTSqKw5JJT6V828U59Fmoon",
        include_bytes!("data/near-complete-curve.bin"),
        include_bytes!("data/near-complete-mint.bin"),
    ),
    (
        "complete",
        "HDPNuvnxfHvGABh25wyLgzkxPsCJcAsFyF5KuCtLvXGt",
        "6r3pKypcRBUvcUdCDNYya4bBmZbsUob1waSe8NN7moon",
        include_bytes!("data/complete-curve.bin"),
        include_bytes!("data/complete-mint.bin"),
    ),
    (
        "line",
        "4w1j8X5mur4yQsNdkoGmYb761PDz7vujbdDNzau4PhQW",
        "47hc7DsjKAtAV7VDhMXit3L59vU5DNwtP3Kfn83tj24U",
        include_bytes!("data/line-curve.bin"),
        include_bytes!("data/line-mint.bin"),
    ),
    (
        "line-short",
        "C6d8ccP43RMACZwFk8bKcxoCtfJBU7mUDqD9YNJyHoWu",
        "ExuaKaj1nG6WAkdxHRXLTWoy9pnyGQQpKdjaMGQM9aiR",
        include_bytes!("data/line-short-curve.bin"),
        include_bytes!("data/line-short-mint.bin"),
    ),
    (
        "flat",
        "49MDXqA4ucuiPdmKStzFRLye98arTuoxgHEaMrqKsK5H",
        "DnixF7mpaPjegB9A8tSN5Q7otvDPJZoJVE1X5dztmoon",
        include_bytes!("data/flat-curve.bin"),
        include_bytes!("data/flat-mint.bin"),
    ),
    (
        "anti-snipe",
        "C5SoPpgfC7E6tHEsA6Vr8SZT2px4GrYPQLHuxRSdiG9u",
        "BxxUDXABruNcXtetciuaQCo24QcEf1LxytpPkAjwmoon",
        include_bytes!("data/anti-snipe-curve.bin"),
        include_bytes!("data/anti-snipe-mint.bin"),
    ),
];

const CONFIG_BYTES: &[u8] = include_bytes!("data/config.bin");
const ROW_ON_CHAIN: &[u8; 96] = include_bytes!("data/swap-row.bin");

/// A trade the program ran in the bench: the curve, a buy or not, the
/// input pinned or not, the amount, what it paid (or took), and the fee.
type Row = (&'static str, bool, bool, u64, u64, u64);
const SWAPS: &[Row] = &include!("data/swaps.in");

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const TRADER: Address = key(50);
const OTHER_WALLET: Address = key(51);
const PAYER: Address = key(52);

const CLOCK: Clock = Clock {
    slot: 470_652_839,
    unix_timestamp: 1_794_944_107,
    epoch: 1_089,
};

fn at(s: &str) -> Address {
    s.parse().unwrap()
}

/// What a caller holds: accounts, and addresses known to hold none. Every
/// address it is asked for is written down.
#[derive(Default, Clone)]
struct Chain {
    held: HashMap<Address, Account>,
    absent: Vec<Address>,
    asked: RefCell<Vec<Address>>,
}

impl Accounts for Chain {
    fn get(&self, key: &Address) -> Held {
        self.asked.borrow_mut().push(*key);
        if self.absent.contains(key) {
            return Held::Absent;
        }
        self.held
            .get(key)
            .map_or(Held::NotHeld, |a| Held::Present(a.clone()))
    }
}

impl Chain {
    fn with(mut self, key: Address, owner: Address, data: &[u8]) -> Chain {
        self.held.insert(
            key,
            Account {
                data: Arc::from(data),
                owner,
                lamports: 1,
            },
        );
        self
    }

    fn without(mut self, key: &Address) -> Chain {
        self.held.remove(key);
        self
    }

    fn knowing_absent(mut self, key: Address) -> Chain {
        self.held.remove(&key);
        self.absent.push(key);
        self
    }

    fn patched(mut self, key: &Address, at: usize, bytes: &[u8]) -> Chain {
        let account = self.held.get_mut(key).unwrap();
        let mut data = account.data.to_vec();
        data[at..at + bytes.len()].copy_from_slice(bytes);
        account.data = Arc::from(data);
        self
    }

    fn rewritten(mut self, key: &Address, data: &[u8]) -> Chain {
        self.held.get_mut(key).unwrap().data = Arc::from(data);
        self
    }

    fn owned_by(mut self, key: &Address, owner: Address) -> Chain {
        self.held.get_mut(key).unwrap().owner = owner;
        self
    }

    fn asked(&self) -> Vec<Address> {
        std::mem::take(&mut *self.asked.borrow_mut())
    }
}

/// A recorded curve, as the chain held what its trades read.
struct Case {
    chain: Chain,
    key: Address,
    mint: Address,
}

fn case(name: &str) -> Case {
    let (_, curve, mint, curve_bytes, mint_bytes) = CURVES
        .iter()
        .find(|recorded| recorded.0 == name)
        .unwrap_or_else(|| panic!("no recorded curve {name}"));
    Case {
        chain: Chain::default()
            .with(at(curve), PROGRAM, curve_bytes)
            .with(at(mint), TOKEN_PROGRAM, mint_bytes)
            .with(CONFIG, PROGRAM, CONFIG_BYTES),
        key: at(curve),
        mint: at(mint),
    }
}

/// The curves that trade: all but the one past its threshold.
fn trading() -> Vec<&'static str> {
    CURVES
        .iter()
        .map(|recorded| recorded.0)
        .filter(|name| *name != "complete")
        .collect()
}

fn open(c: &Case) -> MoonitPool {
    MoonitPool::at(c.key, &c.chain).unwrap()
}

fn ask<'a>(chain: &'a Chain, input: Address, amount: u64, mode: Mode) -> Query<'a> {
    Query {
        accounts: chain,
        clock: &CLOCK,
        input,
        amount,
        mode,
        walk: Walk::WIDEST,
    }
}

fn request(c: &Case, buy: bool, amount_in: u64, amount_out: u64, mode: Mode) -> LegReq {
    let (input, output) = if buy {
        (WRAPPED_SOL_MINT, c.mint)
    } else {
        (c.mint, WRAPPED_SOL_MINT)
    };
    LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: TRADER,
        input,
        output,
        amount_in,
        amount_out,
        slippage_bps: 0,
        mode,
        walk_steps: None,
        walk: Walk::WIDEST,
    }
}

fn mode(pinned_input: bool) -> Mode {
    if pinned_input {
        Mode::ExactIn
    } else {
        Mode::ExactOut
    }
}

#[test]
fn the_module_says_what_its_venue_is() {
    let info: &Info = MODULE.info();
    assert_eq!(info.id, VenueId(12));
    assert_eq!((info.name, info.label), ("Moonit", "Moonit"));
    assert_eq!(info.program, PROGRAM);
    assert_eq!(info.image, Image::Upgradeable(1_000_045));
    assert!(info.also_loads.is_empty());
    assert_eq!(info.kind, Kind::Curve);
    assert_eq!(info.inverse, Inverse::Closed);
    assert_eq!(
        info.pins_output,
        PinsOutput {
            buy: true,
            sell: true
        }
    );
    assert_eq!(info.signer_bound_output, SignerBound::BOTH);
    assert_eq!(info.proved.len(), 1);
    assert_eq!(info.proved[0].program, PROGRAM);
    assert_eq!(info.proved[0].deployed_slot, 350_198_871);
}

#[test]
fn the_declared_row_is_the_row_on_chain() {
    let row = MODULE.row().of(MODULE.info()).unwrap();
    assert_eq!(&row.encode(), ROW_ON_CHAIN);
}

/// A registry finds the module by its names and its program, and sorts its
/// accounts; a coin derives its curve, for every recorded coin.
#[test]
fn the_module_registers_and_derives_a_coins_curve() {
    let registry = Registry::new([&MODULE as &'static dyn Venue]).unwrap();
    for spelling in ["Moonit", "moonit", "Moonshot", "MOON-IT"] {
        assert!(registry.by_name(spelling).is_some(), "{spelling}");
    }
    assert!(registry.by_program(&PROGRAM).is_some());
    let c = case("product");
    let roles = |address: &Address, owner: &Address| -> Vec<Role> {
        let data = &c.chain.held[address].data;
        registry.roles(owner, data).map(|(_, role)| role).collect()
    };
    assert_eq!(roles(&c.key, &PROGRAM), [Role::Pool]);
    assert_eq!(roles(&CONFIG, &PROGRAM), [Role::Config]);
    assert!(roles(&c.key, &TOKEN_PROGRAM).is_empty());
    assert!(roles(&c.mint, &PROGRAM).is_empty());
    for (name, curve, mint, ..) in CURVES {
        let found = MODULE.derive(&at(mint));
        assert_eq!(found, [Candidate::of_mint(at(curve), at(mint))], "{name}");
        // Opened from its coin, the curve is the one its account names.
        let c = case(name);
        let pool = MODULE.open(&found[0], &c.chain).unwrap();
        assert_eq!((pool.key(), pool.pair().base.mint), (c.key, c.mint));
        // Its token account is the curve's associated account of the coin.
        assert_eq!(
            program::curve_token_account(&c.key, &c.mint),
            pda::ata(&c.key, &TOKEN_PROGRAM, &c.mint)
        );
    }
    // A curve opened from another coin's candidate is no curve of it.
    let c = case("product");
    assert!(matches!(
        MODULE.open(&Candidate::of_mint(c.key, key(9)), &c.chain),
        Err(Refusal::Degenerate(_))
    ));
}

/// **Every trade the program ran in the bench is the module's answer**,
/// to the atom with its fee; where the module has no number for it, the
/// trade is a pinned-output swap on a line.
#[test]
fn every_trade_the_program_ran_is_the_modules_answer() {
    let (mut same, mut declined) = (0, 0);
    for &(name, buy, pinned_input, amount, paid, fee) in SWAPS {
        let c = case(name);
        let pool = open(&c);
        let input = if buy { WRAPPED_SOL_MINT } else { c.mint };
        let quoted = pool.quote(&ask(&c.chain, input, amount, mode(pinned_input)));
        let line = matches!(pool.curve().shape, Shape::Line { .. });
        match quoted {
            Ok(q) => {
                assert_eq!(
                    q,
                    Quoted {
                        amount: paid,
                        fee_amount: fee,
                        fee_mint: WRAPPED_SOL_MINT,
                        walk_steps: None
                    },
                    "{name} {buy} {pinned_input} {amount}"
                );
                same += 1;
            }
            Err(Refusal::Unsupported(_)) if line && !pinned_input => declined += 1,
            Err(other) => panic!("{name} {buy} {pinned_input} {amount}: {other}"),
        }
    }
    assert_eq!(
        (same, declined),
        (69, 12),
        "to the atom, except for a line's two pinned-output ways"
    );
}

/// What the module refuses, and why: each answer is the reason the
/// program's refusal has, or the account a caller lacks.
#[test]
fn a_quote_refuses_for_what_it_says() {
    let c = case("product");
    let pool = open(&c);
    // Zero first, whatever the mode.
    for m in [Mode::ExactIn, Mode::ExactOut] {
        assert!(matches!(
            pool.quote(&ask(&c.chain, WRAPPED_SOL_MINT, 0, m)),
            Err(Refusal::Degenerate(_))
        ));
    }
    assert_eq!(
        pool.quote(&ask(&c.chain, key(9), 1_000, Mode::ExactIn)),
        Err(Refusal::NotThePool)
    );
    // The config, not held, then not on chain, then not the config.
    let chain = c.chain.clone().without(&CONFIG);
    assert_eq!(
        pool.quote(&ask(&chain, WRAPPED_SOL_MINT, 1_000, Mode::ExactIn)),
        Err(Refusal::NotHeld(CONFIG))
    );
    let chain = c.chain.clone().knowing_absent(CONFIG);
    assert_eq!(
        pool.quote(&ask(&chain, WRAPPED_SOL_MINT, 1_000, Mode::ExactIn)),
        Err(Refusal::Absent(CONFIG))
    );
    let chain = c.chain.clone().owned_by(&CONFIG, SYSTEM_PROGRAM);
    assert!(matches!(
        pool.quote(&ask(&chain, WRAPPED_SOL_MINT, 1_000, Mode::ExactIn)),
        Err(Refusal::Degenerate(_))
    ));
    let chain = c
        .chain
        .clone()
        .patched(&CONFIG, 168, &10_000u16.to_le_bytes());
    assert!(matches!(
        pool.quote(&ask(&chain, WRAPPED_SOL_MINT, 1_000, Mode::ExactIn)),
        Err(Refusal::Degenerate(_))
    ));
    // The curve: not held, not the program's, too short, of a kind or a
    // currency the program has no word for, of a supply it does not make.
    assert_eq!(
        MoonitPool::at(c.key, &c.chain.clone().without(&c.key)),
        Err(Refusal::NotHeld(c.key))
    );
    assert!(matches!(
        MoonitPool::at(c.key, &c.chain.clone().owned_by(&c.key, SYSTEM_PROGRAM)),
        Err(Refusal::Degenerate(_))
    ));
    let bytes = c.chain.held[&c.key].data.to_vec();
    let short = c
        .chain
        .clone()
        .rewritten(&c.key, &bytes[..CurveAccount::FIELDS_LEN - 1]);
    assert!(matches!(
        MoonitPool::at(c.key, &short),
        Err(Refusal::Degenerate(_))
    ));
    assert!(MoonitPool::at(
        c.key,
        &c.chain
            .clone()
            .rewritten(&c.key, &bytes[..CurveAccount::FIELDS_LEN])
    )
    .is_ok());
    // The program reads 84 bytes of a curve, and refuses 83 (its
    // framework's `AccountDidNotDeserialize`, on the bench).
    assert!(matches!(
        MoonitPool::at(c.key, &c.chain.clone().rewritten(&c.key, &bytes[..83])),
        Err(Refusal::Degenerate(_))
    ));
    assert!(MoonitPool::at(c.key, &c.chain.clone().rewritten(&c.key, &bytes[..84])).is_ok());
    for (at, byte) in [(58usize, 5u8), (81, 2)] {
        assert!(matches!(
            MoonitPool::at(c.key, &c.chain.clone().patched(&c.key, at, &[byte])),
            Err(Refusal::Degenerate(_))
        ));
    }
    for at in [57usize, 67] {
        assert!(matches!(
            MoonitPool::at(c.key, &c.chain.clone().patched(&c.key, at, &[1])),
            Err(Refusal::Unsupported(_))
        ));
    }
    let other_supply =
        c.chain
            .clone()
            .patched(&c.key, 8, &2_000_000_000_000_000_000u64.to_le_bytes());
    assert!(matches!(
        MoonitPool::at(c.key, &other_supply),
        Err(Refusal::Unsupported(_))
    ));
    // The coin: not held, and a mint of another program.
    assert_eq!(
        MoonitPool::at(c.key, &c.chain.clone().without(&c.mint)),
        Err(Refusal::NotHeld(c.mint))
    );
    assert!(matches!(
        MoonitPool::at(
            c.key,
            &c.chain.clone().owned_by(&c.mint, TOKEN_2022_PROGRAM)
        ),
        Err(Refusal::Unsupported(_))
    ));
    // A complete curve trades neither way, in either mode.
    let done = case("complete");
    for input in [WRAPPED_SOL_MINT, done.mint] {
        for m in [Mode::ExactIn, Mode::ExactOut] {
            assert!(matches!(
                open(&done).quote(&ask(&done.chain, input, 1_000_000_000, m)),
                Err(Refusal::Inactive(_))
            ));
        }
    }
    // The anti-snipe curve buys neither way, and sells.
    let anti = case("anti-snipe");
    for m in [Mode::ExactIn, Mode::ExactOut] {
        assert!(matches!(
            open(&anti).quote(&ask(&anti.chain, WRAPPED_SOL_MINT, 1_000_000_000, m)),
            Err(Refusal::Unsupported(_))
        ));
    }
    assert!(open(&anti)
        .quote(&ask(
            &anti.chain,
            anti.mint,
            1_000_000_000_000,
            Mode::ExactIn
        ))
        .is_ok());
    // A line's buy with its SOL pinned is priced, unlike the pinned sale.
    let line = case("line");
    let lp = open(&line);
    assert_eq!(
        lp.quote(&ask(&line.chain, WRAPPED_SOL_MINT, 1, Mode::ExactIn))
            .unwrap()
            .amount,
        1_833_744
    );
    assert!(matches!(
        lp.quote(&ask(&line.chain, line.mint, 1_000_000, Mode::ExactOut)),
        Err(Refusal::Unsupported(_))
    ));
    assert!(matches!(
        lp.quote(&ask(
            &line.chain,
            WRAPPED_SOL_MINT,
            1_000_000_000,
            Mode::ExactOut
        )),
        Err(Refusal::Unsupported(_))
    ));
    assert!(!lp.quotes_exact_out(&line.mint));
    assert!(!lp.quotes_exact_out(&WRAPPED_SOL_MINT));
    assert!(pool.quotes_exact_out(&c.mint));
    // The limit: a pinned buy must leave the position under it.
    let curve = pool.curve();
    let room = u64::try_from(curve.limit() - curve.position).unwrap();
    assert!(pool
        .quote(&ask(&c.chain, WRAPPED_SOL_MINT, room - 1, Mode::ExactOut))
        .is_ok());
    assert_eq!(
        pool.quote(&ask(&c.chain, WRAPPED_SOL_MINT, room, Mode::ExactOut)),
        Err(Refusal::NoDepth)
    );
    // A sale of more than the curve sold, and one that pays nothing.
    let sold = u64::try_from(curve.position).unwrap();
    assert!(pool
        .quote(&ask(&c.chain, c.mint, sold, Mode::ExactIn))
        .is_ok());
    assert_eq!(
        pool.quote(&ask(&c.chain, c.mint, sold + 1, Mode::ExactIn)),
        Err(Refusal::NoDepth)
    );
    assert_eq!(
        pool.quote(&ask(&c.chain, c.mint, 1_000, Mode::ExactIn)),
        Err(Refusal::NoDepth)
    );
    // A curve that has sold nothing has nothing to buy back.
    let unsold = case("unsold");
    assert_eq!(
        open(&unsold).quote(&ask(
            &unsold.chain,
            unsold.mint,
            1_000_000_000,
            Mode::ExactIn
        )),
        Err(Refusal::NoDepth)
    );
}

/// **Where a curve completes**: the threshold before a trade, and only
/// before. A constant product and a flat curve stop where their cap meets
/// the threshold exactly (the bench finds the program's own edge there);
/// a line a margin earlier.
#[test]
fn a_curve_is_complete_from_its_threshold() {
    let edge = |name: &str| -> u64 {
        let c = case(name);
        let supply = open(&c).curve().supply as u64;
        let trades_at = |p: u64| {
            let chain = c
                .chain
                .clone()
                .patched(&c.key, 16, &(supply - p).to_le_bytes());
            open(&Case {
                chain,
                key: c.key,
                mint: c.mint,
            })
            .curve()
            .trades()
        };
        let (mut lo, mut hi) = (0u64, supply);
        while hi - lo > 1 {
            let mid = lo + (hi - lo) / 2;
            if trades_at(mid) {
                lo = mid
            } else {
                hi = mid
            }
        }
        lo
    };
    // The last position each trades at.
    assert_eq!(edge("product"), 799_820_983_207_404_441);
    assert_eq!(edge("flat"), 490_000_000_000_000_000);
    let line = edge("line");
    assert_eq!(line, 549_999_999_740_315_631);
    // The margin: the exact cap meets the threshold at 55 %, and the
    // module stops some 2.6 · 10⁸ atoms before.
    assert_eq!(550_000_000_000_000_000 - line, 259_684_369);
    // A buy that crosses the threshold is priced.
    let c = case("near-complete");
    let pool = open(&c);
    let tokens = 20_000_000_000_000_000;
    assert!(pool
        .quote(&ask(&c.chain, WRAPPED_SOL_MINT, tokens, Mode::ExactOut))
        .is_ok());
    assert!(pool.curve().position + u128::from(tokens) > 799_820_983_207_404_441);
}

/// A quote reads the config and nothing else, and no call but a leg
/// derives an address.
#[test]
fn a_quote_reads_the_config_and_derives_nothing() {
    for name in trading() {
        let c = case(name);
        let before = pda::count::derived();
        let pool = open(&c);
        c.chain.asked();
        for input in [WRAPPED_SOL_MINT, c.mint] {
            for m in [Mode::ExactIn, Mode::ExactOut] {
                let _ = pool.quote(&ask(&c.chain, input, 1_000_000_000, m));
                assert_eq!(c.chain.asked(), [CONFIG], "{name}: quote");
                let _ = pool.at_spot(&ask(&c.chain, input, 1_000_000_000, m));
                assert_eq!(c.chain.asked(), [CONFIG], "{name}: spot");
            }
            assert_eq!(pool.reads(&input, Walk::WIDEST, &c.chain), [CONFIG]);
        }
        assert_eq!(pda::count::derived(), before, "{name}: open, quotes, spot");
        let again = pool.reopen(&c.chain).unwrap().unwrap();
        assert_eq!(pda::count::derived(), before, "{name}: reopen");
        for input in [WRAPPED_SOL_MINT, c.mint] {
            let q = ask(&c.chain, input, 123_456_789, Mode::ExactIn);
            assert_eq!(again.quote(&q), pool.quote(&q), "{name}");
        }
        // A leg derives the two token accounts it names.
        let _ = pool.leg(
            &request(&c, false, 1_000_000_000_000, 1, Mode::ExactIn),
            &c.chain,
            &CLOCK,
        );
        assert_eq!(pda::count::derived(), before + 2, "{name}: leg");
    }
}

fn metas(leg: &Leg) -> Vec<(Address, bool, bool)> {
    leg.swap
        .accounts
        .iter()
        .map(|m| (m.pubkey, m.is_signer, m.is_writable))
        .collect()
}

fn word(data: &[u8], at: u16) -> u64 {
    let at = usize::from(at);
    u64::from_le_bytes(data[at..at + 8].try_into().unwrap())
}

/// **A leg is the program's instruction**, for each side and mode: the
/// eleven accounts, the config's two fee wallets, the request's own limit
/// where the program reads it, zero included, and no slippage for the
/// program to widen it by.
#[test]
fn a_leg_is_the_programs_instruction_with_the_requests_limit() {
    let config = Config::decode(CONFIG_BYTES).unwrap();
    for name in ["product", "flat", "line"] {
        let c = case(name);
        let pool = open(&c);
        let own = pda::ata(&TRADER, &TOKEN_PROGRAM, &c.mint).unwrap();
        let curve_tokens = program::curve_token_account(&c.key, &c.mint).unwrap();
        for (buy, m, amount_in, amount_out, tokens, lamports, side) in [
            (
                true,
                Mode::ExactIn,
                1_000_000,
                30_000,
                30_000,
                1_000_000,
                0u8,
            ),
            (true, Mode::ExactIn, 1_000_000, 0, 0, 1_000_000, 0),
            (true, Mode::ExactOut, 7_000, 9_000_000, 9_000_000, 7_000, 1),
            (false, Mode::ExactIn, 9_000_000, 7_000, 9_000_000, 7_000, 0),
            (false, Mode::ExactIn, 9_000_000, 0, 9_000_000, 0, 0),
            (false, Mode::ExactOut, 9_000_000, 7_000, 9_000_000, 7_000, 1),
        ] {
            let req = request(&c, buy, amount_in, amount_out, m);
            let leg = pool.leg(&req, &c.chain, &CLOCK).unwrap();
            let what = format!("{name} {buy} {m:?} {amount_out}");
            assert_eq!(leg.swap.program_id, PROGRAM, "{what}");
            assert_eq!(
                metas(&leg),
                [
                    (TRADER, true, true),
                    (own, false, true),
                    (c.key, false, true),
                    (curve_tokens, false, true),
                    (config.dex_fee, false, true),
                    (config.helio_fee, false, true),
                    (c.mint, false, false),
                    (CONFIG, false, false),
                    (TOKEN_PROGRAM, false, false),
                    (ASSOCIATED_TOKEN_PROGRAM, false, false),
                    (SYSTEM_PROGRAM, false, false),
                ],
                "{what}"
            );
            let d = &leg.swap.data;
            assert_eq!(d.len(), trade::DATA_LEN, "{what}");
            assert_eq!(
                d[..8],
                if buy {
                    instruction::BUY
                } else {
                    instruction::SELL
                }
            );
            assert_eq!(word(d, trade::TOKEN_AMOUNT_AT), tokens, "{what}");
            assert_eq!(word(d, trade::COLLATERAL_AMOUNT_AT), lamports, "{what}");
            assert_eq!(d[usize::from(trade::FIXED_SIDE_AT)], side, "{what}");
            assert_eq!(word(d, trade::SLIPPAGE_AT), 0, "{what}");
            assert_eq!(
                leg.amount_in_at,
                match (buy, m) {
                    (true, Mode::ExactIn) => Some(trade::COLLATERAL_AMOUNT_AT),
                    (false, Mode::ExactIn) => Some(trade::TOKEN_AMOUNT_AT),
                    _ => None,
                },
                "{what}"
            );
            let (source, destination) = if buy { (TRADER, own) } else { (own, TRADER) };
            assert_eq!((leg.source, leg.destination), (source, destination));
            assert_eq!(
                (leg.input_token_program, leg.output_token_program),
                (TOKEN_PROGRAM, TOKEN_PROGRAM)
            );
            assert!(leg.before.is_empty());
            assert_eq!(leg.token_accounts.len(), 1);
            assert_eq!(
                (
                    leg.token_accounts[0].address,
                    leg.token_accounts[0].owner,
                    leg.token_accounts[0].mint
                ),
                (own, TRADER, c.mint)
            );
            assert_eq!(leg.payer_rent, 0);
            // Another payer changes nothing of the leg.
            let paid = pool
                .leg(
                    &LegReq {
                        payer: PAYER,
                        ..req
                    },
                    &c.chain,
                    &CLOCK,
                )
                .unwrap();
            assert_eq!(paid, leg, "{what}: another payer");
        }
        // A slippage lowers the minimum the leg writes, by the request's
        // own rule.
        let req = LegReq {
            slippage_bps: 150,
            ..request(&c, true, 1_000_000, 30_000, Mode::ExactIn)
        };
        let leg = pool.leg(&req, &c.chain, &CLOCK).unwrap();
        assert_eq!(word(&leg.swap.data, trade::TOKEN_AMOUNT_AT), req.min_out());
        let req = LegReq {
            slippage_bps: 150,
            ..request(&c, true, 7_000, 9_000_000, Mode::ExactOut)
        };
        let leg = pool.leg(&req, &c.chain, &CLOCK).unwrap();
        assert_eq!(
            word(&leg.swap.data, trade::COLLATERAL_AMOUNT_AT),
            req.max_in()
        );
    }
}

/// A leg is declined where the program could not run it: for another
/// wallet, either way; on a complete curve; for a buy of an anti-snipe
/// curve; for another pair; and without the config.
#[test]
fn a_leg_is_declined_for_what_it_says() {
    let c = case("product");
    let pool = open(&c);
    for buy in [true, false] {
        let req = LegReq {
            recipient: OTHER_WALLET,
            ..request(&c, buy, 1_000_000, 1, Mode::ExactIn)
        };
        assert!(matches!(
            pool.leg(&req, &c.chain, &CLOCK),
            Err(Decline::Recipient(_))
        ));
    }
    let done = case("complete");
    assert!(matches!(
        open(&done).leg(
            &request(&done, true, 1_000_000, 1, Mode::ExactIn),
            &done.chain,
            &CLOCK
        ),
        Err(Decline::Layout(_))
    ));
    let anti = case("anti-snipe");
    assert!(matches!(
        open(&anti).leg(
            &request(&anti, true, 1_000_000, 1, Mode::ExactIn),
            &anti.chain,
            &CLOCK
        ),
        Err(Decline::Layout(_))
    ));
    assert!(open(&anti)
        .leg(
            &request(&anti, false, 1_000_000, 1, Mode::ExactIn),
            &anti.chain,
            &CLOCK
        )
        .is_ok());
    let wrong = LegReq {
        output: key(9),
        ..request(&c, true, 1_000_000, 1, Mode::ExactIn)
    };
    assert!(matches!(
        pool.leg(&wrong, &c.chain, &CLOCK),
        Err(Decline::Layout(_))
    ));
    assert_eq!(
        pool.leg(
            &request(&c, true, 1_000_000, 1, Mode::ExactIn),
            &c.chain.clone().without(&CONFIG),
            &CLOCK
        ),
        Err(Decline::NotHeld(CONFIG))
    );
}

/// What a leg declares, by shape, side and what is pinned.
#[test]
fn a_leg_declares_the_compute_of_its_trade() {
    let units = |name: &str, buy: bool, m: Mode| {
        let c = case(name);
        let req = match m {
            Mode::ExactIn => request(&c, buy, 1_000_000_000, 1, m),
            Mode::ExactOut => request(&c, buy, 1_000_000_000_000, 1_000, m),
        };
        open(&c).leg(&req, &c.chain, &CLOCK).unwrap().compute_units
    };
    for (name, buy_in, buy_out, sell_in, sell_out) in [
        ("product", 47_000, 47_000, 35_500, 35_500),
        ("young", 47_000, 47_000, 35_500, 35_500),
        ("flat", 43_000, 43_000, 33_000, 33_000),
        ("line", 97_000, 50_500, 38_500, 85_000),
        ("line-short", 97_000, 50_500, 38_500, 85_000),
    ] {
        assert_eq!(
            [
                units(name, true, Mode::ExactIn),
                units(name, true, Mode::ExactOut),
                units(name, false, Mode::ExactIn),
                units(name, false, Mode::ExactOut),
            ],
            [buy_in, buy_out, sell_in, sell_out],
            "{name}"
        );
    }
    assert_eq!(units("anti-snipe", false, Mode::ExactIn), 37_500);
}

/// The descriptor and what the module's quotes and legs do are one story,
/// on every curve that trades, each way that it prices.
#[test]
fn the_descriptor_holds_on_every_curve() {
    let mut held = 0;
    for name in trading() {
        let c = case(name);
        let pool = open(&c);
        for (buy, amount) in [(true, 1_000_000_000u64), (false, 10_000_000_000_000)] {
            let input = if buy { WRAPPED_SOL_MINT } else { c.mint };
            let Ok(q) = pool.quote(&ask(&c.chain, input, amount, Mode::ExactIn)) else {
                continue;
            };
            let req = request(&c, buy, amount, q.amount, Mode::ExactIn);
            check::descriptor(&MODULE, &pool, &req, &OTHER_WALLET, &c.chain, &CLOCK)
                .unwrap_or_else(|why| panic!("{name} {buy}: {why}"));
            held += 1;
        }
    }
    assert_eq!(held, 14);
}

/// The config's fee, as `accounts` hold it.
fn fee_of(accounts: &dyn Accounts) -> Option<u16> {
    let Held::Present(config) = accounts.get(&CONFIG) else {
        return None;
    };
    Config::decode(&config.data).map(|config| config.fee_bps)
}

/// The recorded curve `name` with the config's fee written as `bps`.
fn at_fee(name: &str, bps: u16) -> Case {
    let c = case(name);
    Case {
        chain: c.chain.patched(&CONFIG, 168, &bps.to_le_bytes()),
        ..c
    }
}

/// **What a trade is paid past its spot answer, at most**, by the page's
/// two exceptions, worked here from the config's fee and the answer for
/// an atom: the fee rounded down, and a pinned trade's fee on top. `None`
/// where the pool does not answer.
fn stated(pool: &MoonitPool, q: &Query<'_>) -> Option<u64> {
    let atom = |mode: Mode| {
        pool.at_spot(&Query {
            amount: 1,
            mode,
            ..*q
        })
        .ok()
    };
    let keep = 10_000 - u64::from(fee_of(q.accounts)?);
    match q.mode {
        // A buy: what a lamport buys at the curve's price before its fee,
        // at most the rate's worth of a lamport over what the fee keeps; a
        // sale of a constant product: a lamport; another sale: nothing.
        Mode::ExactIn if q.input == WRAPPED_SOL_MINT => {
            let fee = u64::try_from(
                (u128::from(atom(Mode::ExactIn)?) * 10_000).div_ceil(u128::from(keep)),
            )
            .ok()?;
            // Both recorded lines' p*s exceeds 10^-23 in whole-coin
            // units, which limits rounding to 10,003 atoms for a
            // discriminant below one.
            let rounding = if matches!(pool.curve().shape, Shape::Line { .. }) {
                10_003
            } else {
                0
            };
            Some(fee + rounding)
        }
        Mode::ExactIn => Some(u64::from(matches!(
            pool.curve().shape,
            Shape::Product { .. }
        ))),
        // `f²` of the answer, what an atom of the output costs, and an
        // atom: the ceiling of both ways, a sale's floor term under it.
        Mode::ExactOut => {
            let answer = u128::from(pool.at_spot(q).ok()?);
            let fee = u128::from(fee_of(q.accounts)?);
            let share = (answer * fee * fee).div_ceil(100_000_000);
            u64::try_from(share + u128::from(atom(Mode::ExactOut)?) + 1).ok()
        }
    }
}

fn spot_ladder() -> Vec<u64> {
    (2..=19u32)
        .flat_map(|k| [1u64, 2, 5].map(|m| 10u64.checked_pow(k).and_then(|p| p.checked_mul(m))))
        .flatten()
        .collect()
}

/// **The spot answer is held to the contract's page**, both ways on every
/// curve, at the config's fee of 100 basis points and at 30: refusals,
/// one rate rounded once, no quote past it by more than the bound the
/// curve declares (`Pool::small_trade_bound`), and the rate the curve's
/// own quotes point to.
#[test]
fn the_spot_answer_is_held_to_the_contracts_page() {
    let mut all = (0, 0, 0, 0, 0, 0, 0);
    for (name, bps) in CURVES.iter().flat_map(|r| [(r.0, 100), (r.0, 30)]) {
        let c = at_fee(name, bps);
        let pool = open(&c);
        for input in [WRAPPED_SOL_MINT, c.mint] {
            let held = check::spot(
                &pool,
                &input,
                &spot_ladder(),
                Walk::WIDEST,
                &c.chain,
                &CLOCK,
            )
            .unwrap_or_else(|why| panic!("{name} at {bps} bps, {input} in: {why}"));
            all.0 += 1;
            all.1 += held.answered;
            all.2 += held.quoted;
            all.3 += held.pinned;
            all.4 += held.refused;
            all.5 += u32::from(held.pointed != 0);
            all.6 += held.beaten;
        }
    }
    // Ways, amounts answered, exact-in and pinned quotes held, amounts
    // refused, ways whose quotes point to the answer (all but the
    // complete curve's two, the anti-snipe curve's buy and the sale of a
    // curve that sold nothing), and quotes that beat
    // their answer within the bound.
    assert_eq!(all, (36, 1_456, 826, 534, 416, 28, 289));
}

/// **The two exceptions the page states, to their bounds**: the curve
/// declares a bound (`Pool::small_trade_bound`) no larger than the page's
/// ([`stated`]), and no trade beats its answer by more,
/// on every amount to a thousand and a ladder to 2⁶², each way and in each
/// mode the curve prices, at the config's fee of 100 basis points and at
/// 30; and how often a trade is paid over its answer at all. At 30 a buy
/// of 333 lamports keeps 0.999 of a lamport its fee rounds away, more
/// than the 0.997 the rate's fee leaves of one: the bound is a lamport's
/// worth before the fee.
#[test]
fn a_trade_beats_its_spot_answer_by_no_more_than_the_page_says() {
    let mut over = [0u32; 4];
    // How near a trade comes to the bound declared for it, each way and
    // mode: the least atoms between them where one is declared. A bound
    // looser than the program's rounding reads farther.
    let mut nearest = [u64::MAX; 4];
    for (name, bps) in trading()
        .into_iter()
        .flat_map(|name| [(name, 100), (name, 30)])
    {
        let c = at_fee(name, bps);
        let pool = open(&c);
        for input in [WRAPPED_SOL_MINT, c.mint] {
            // Every amount to a thousand, where a fee's rounding leaves
            // the most of an atom, then a ladder to 2⁶².
            let mut ladder = (1..=1_000u64).collect::<Vec<_>>();
            let mut step = 1_001u64;
            while step < 1 << 62 {
                ladder.push(step);
                step = step * 3 + 1;
            }
            for amount in ladder {
                for (at, m) in [(0, Mode::ExactIn), (2, Mode::ExactOut)] {
                    let q = ask(&c.chain, input, amount, m);
                    let (Ok(quoted), Ok(answer)) = (pool.quote(&q), pool.at_spot(&q)) else {
                        continue;
                    };
                    let bound = pool.small_trade_bound(&q);
                    let page = stated(&pool, &q).unwrap();
                    assert!(
                        bound <= page,
                        "{name} at {bps} bps, {amount}, {m:?}: declares {bound}, the page {page}"
                    );
                    let side = at + usize::from(input != WRAPPED_SOL_MINT);
                    match m {
                        Mode::ExactIn => {
                            assert!(
                                quoted.amount <= answer.saturating_add(bound),
                                "{name} at {bps} bps, {amount}: pays {} over {answer} by more than {bound}",
                                quoted.amount
                            );
                            over[side] += u32::from(quoted.amount > answer);
                            if bound != 0 {
                                let gap = answer.saturating_add(bound) - quoted.amount;
                                nearest[side] = nearest[side].min(gap);
                            }
                        }
                        Mode::ExactOut => {
                            assert!(
                                quoted.amount.saturating_add(bound) >= answer,
                                "{name} {amount} pinned: takes {} under {answer} by more \
                                 than {bound}",
                                quoted.amount
                            );
                            over[side] += u32::from(quoted.amount < answer);
                            if bound != 0 {
                                let gap = quoted.amount.saturating_add(bound) - answer;
                                nearest[side] = nearest[side].min(gap);
                            }
                        }
                    }
                }
            }
        }
    }
    // Exact-in buys and sales paid over their answer, pinned buys and
    // sales that took less; and how near each comes to its bound: at it,
    // each way and mode.
    assert_eq!((over, nearest), ([12_537, 13, 74, 8_684], [0, 0, 0, 0]));
}

/// The decoders and the opening read any bytes without a panic.
#[test]
fn any_bytes_are_read_without_a_panic() {
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let c = case("product");
    let base = c.chain.held[&c.key].data.to_vec();
    let mut opened = 0;
    for round in 0..20_000 {
        let mut d = base.clone();
        // A few bytes of the fields changed, or the whole length.
        for _ in 0..(next() % 6) {
            let at = (next() as usize) % CurveAccount::FIELDS_LEN;
            d[at] = next() as u8;
        }
        if round % 7 == 0 {
            d.truncate((next() as usize) % base.len());
        }
        let _ = CurveAccount::decode(&d);
        let _ = Config::decode(&d);
        let chain = c.chain.clone().rewritten(&c.key, &d);
        if let Ok(pool) = MoonitPool::at(c.key, &chain) {
            opened += 1;
            for input in [WRAPPED_SOL_MINT, c.mint] {
                for m in [Mode::ExactIn, Mode::ExactOut] {
                    let amount = next() >> (next() % 64);
                    let _ = pool.quote(&ask(&chain, input, amount.max(1), m));
                    let _ = pool.at_spot(&ask(&chain, input, amount.max(1), m));
                }
            }
            let _ = pool.leg(&request(&c, true, 1_000, 1, Mode::ExactIn), &chain, &CLOCK);
        }
    }
    assert!(opened > 1_000, "{opened}");
    // The flat price on a tie of its last place is not priced.
    assert!(matches!(
        price::flat_price(2, 49),
        Ok(_) | Err(Refusal::Unsupported(_))
    ));
    let _ = (account::CURVE_ACCOUNT, CurveType::Flat);
}

/// **What a curve's bytes say before it is opened** (`check::bytes`): no
/// pair, since the account carries its coin and not SOL; that it trades,
/// on every recorded curve but the complete one, whose quotes are all
/// `inactive`; no scan, every curve being its coin's derived address.
/// Written past its threshold, a curve that traded is stopped by its
/// bytes; written back under it, it trades again.
#[test]
fn a_curves_bytes_say_whether_it_trades() {
    let mut stopped = Vec::new();
    for (name, curve, mint, curve_bytes, _) in CURVES {
        let c = case(name);
        let pool = open(&c);
        check::bytes(&MODULE, &pool, &c.chain, &CLOCK)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        assert_eq!(MODULE.names(Role::Pool, curve_bytes), None, "{name}");
        assert!(MODULE.scan(&at(mint)).is_empty(), "{name}");
        match MODULE.trading(Role::Pool, curve_bytes) {
            Some(true) => {}
            Some(false) => stopped.push(*name),
            None => panic!("{name}: no answer"),
        }
        assert_eq!(MODULE.trading(Role::Config, curve_bytes), None, "{name}");
        let _ = curve;
    }
    assert_eq!(stopped, ["complete"]);
    // The product curve written at the last position it trades at, and one
    // past it.
    let c = case("product");
    for (position, trades) in [
        (799_820_983_207_404_441u64, true),
        (799_820_983_207_404_442, false),
    ] {
        let chain = c.chain.clone().patched(
            &c.key,
            16,
            &(1_000_000_000_000_000_000 - position).to_le_bytes(),
        );
        let data = chain.held[&c.key].data.clone();
        assert_eq!(
            MODULE.trading(Role::Pool, &data),
            Some(trades),
            "{position}"
        );
        let pool = MoonitPool::at(c.key, &chain).unwrap();
        check::bytes(&MODULE, &pool, &chain, &CLOCK)
            .unwrap_or_else(|why| panic!("{position}: {why}"));
    }
    // Bytes that are no curve have no answer.
    assert_eq!(MODULE.trading(Role::Pool, CONFIG_BYTES), None);
    assert_eq!(MODULE.trading(Role::Pool, &[0u8; 84]), None);
}

/// **A line or a flat curve of other places than nine, or of another
/// supply than a billion tokens, is not opened** (`unsupported`): the
/// program holds such a curve's price per whole token, which is not the
/// price per atom this module computes, and pays otherwise (on the
/// bench). The constant product was already held to the one supply and
/// the places the program makes it with.
#[test]
fn a_curve_of_other_places_or_another_supply_is_not_opened() {
    let mut refused = 0;
    for name in ["flat", "anti-snipe", "line", "line-short", "product"] {
        let c = case(name);
        for (supply, places) in [
            (10_000_000u64 * 10_000_000, 7u8),
            (1_000_000_000_000_000, 6),
            (123_456_780_000_000_000, 9),
            (1_000_000_000_000_000_000, 8),
        ] {
            let position = supply / 100;
            let chain = c
                .chain
                .clone()
                .patched(&c.key, 8, &supply.to_le_bytes())
                .patched(&c.key, 16, &(supply - position).to_le_bytes())
                .patched(&c.key, 56, &[places]);
            assert!(
                matches!(MoonitPool::at(c.key, &chain), Err(Refusal::Unsupported(_))),
                "{name}: {supply} at {places} places"
            );
            refused += 1;
        }
        // At nine places and a billion tokens, it opens.
        assert!(open(&c).curve().supply == 1_000_000_000_000_000_000);
    }
    assert_eq!(refused, 20);
}

/// **A curve an atom from its limit has nothing to buy**: a buy must leave
/// the position under the limit, so at the limit less one no buy of any
/// amount fills, and the spot answer of a buy is `no_depth` too; at the
/// limit less two the one atom a buy may take has a price, and the spot
/// answers. A sale has its rate either way.
#[test]
fn a_curve_an_atom_from_its_limit_has_nothing_to_buy() {
    let c = case("product");
    let limit = u64::try_from(open(&c).curve().limit()).unwrap();
    // The limit is past the threshold: written there, the curve is held
    // under it by a threshold it would not reach.
    let high = c.chain.clone().patched(&c.key, 59, &u64::MAX.to_le_bytes());
    let at = |position: u64| {
        let chain = high.clone().patched(
            &c.key,
            16,
            &(1_000_000_000_000_000_000 - position).to_le_bytes(),
        );
        (MoonitPool::at(c.key, &chain).unwrap(), chain)
    };
    let (full, chain) = at(limit - 1);
    assert!(full.curve().trades());
    for m in [Mode::ExactIn, Mode::ExactOut] {
        for amount in [1u64, 1_000, 1_000_000_000] {
            assert_eq!(
                full.quote(&ask(&chain, WRAPPED_SOL_MINT, amount, m)),
                Err(Refusal::NoDepth),
                "{amount} {m:?}"
            );
        }
        assert_eq!(
            full.at_spot(&ask(&chain, WRAPPED_SOL_MINT, 1_000, m)),
            Err(Refusal::NoDepth)
        );
        assert!(full.at_spot(&ask(&chain, c.mint, 1_000_000_000, m)).is_ok());
    }
    let (room, chain) = at(limit - 2);
    assert!(room
        .at_spot(&ask(&chain, WRAPPED_SOL_MINT, 1_000, Mode::ExactIn))
        .is_ok());
}

/// **A curve worked out answers as it reads, and reads nothing**
/// ([`check::worked_out`]): every recorded curve, its config's fee other
/// than the one it was recorded at too.
#[test]
fn a_curve_worked_out_answers_as_it_reads_and_reads_nothing() {
    let amounts = [1, 1_000_000, 5_000_000_000, 900_000_000_000];
    let mut priced = 0;
    for (name, bps) in CURVES.iter().flat_map(|r| [(r.0, 100), (r.0, 30)]) {
        let c = at_fee(name, bps);
        let held = check::worked_out(&open(&c), &amounts, &c.chain, &CLOCK)
            .unwrap_or_else(|why| panic!("{name} at {bps}: {why}"));
        priced += u32::from(held.priced > 0);
    }
    assert!(priced > 4, "{priced}");
}
