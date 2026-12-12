//! The module, from the outside: a registry's view of it, real curves of
//! mainnet opened from their accounts (`data/README.md`), and accounts
//! written by hand where a test needs a state the recorded ones do not
//! have.
//!
//! What a swap pays is held to what the venue's own program paid on these
//! same accounts (`data/swaps.in`). The other questions are the module's
//! own: what it refuses and why, which accounts it reads, which
//! instruction it builds for whom, and that it derives nothing but a
//! wallet's token accounts.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{INSTRUCTIONS_SYSVAR, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_token::pda;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, Image, Inverse, Kind, Leg,
    LegReq, Mode, PinsOutput, Pool, Query, Refusal, Registry, Role, SignerBound, Venue, VenueId,
    Walk,
};
use dad_venue_meteora_dbc::accounts::{PoolConfig, Terms, VirtualPool};
use dad_venue_meteora_dbc::price::{self, Swap};
use dad_venue_meteora_dbc::program::{
    self, account, instruction, EVENT_AUTHORITY, POOL_AUTHORITY, PROGRAM,
};
use dad_venue_meteora_dbc::trade;
use dad_venue_meteora_dbc::{DbcPool, MODULE};

/// A mint of a recorded curve: its address, whether Token-2022 owns it,
/// and its bytes.
type Mint = (&'static str, bool, &'static [u8]);
/// A recorded curve: a name, its address and bytes, its config's address
/// and bytes, the coin, the quote, and its vault of the coin.
type Recorded = (
    &'static str,
    &'static str,
    &'static [u8],
    &'static str,
    &'static [u8],
    Mint,
    Mint,
    (&'static str, &'static [u8]),
);
const POOLS: &[Recorded] = &include!("data/cases.in");

/// What the program answered: what left the trader, what the recipient
/// received, the fee, and whether the fee is in the coin; or the label of
/// the module's refusal.
type Answer = Result<(u64, u64, u64, bool), &'static str>;
/// A swap the program ran in the conformance bench (`data/swaps.in`).
type Row = (
    &'static str,
    &'static [(u8, usize, &'static [u8])],
    u64,
    i64,
    u64,
    bool,
    u8,
    u64,
    Answer,
);
const SWAPS: &[Row] = &include!("data/swaps.in");

/// A curve's account as the program left it after a swap (`data/after.in`):
/// the curve, its account before (empty: as recorded), the clock, the
/// direction, the mode, the amount, and the account after.
type Left = (
    &'static str,
    &'static [u8],
    u64,
    i64,
    u64,
    bool,
    u8,
    u64,
    &'static [u8],
);
const LEFT: &[Left] = &include!("data/after.in");

const ROW_ON_CHAIN: &[u8; 96] = include_bytes!("data/swap-row.bin");

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const TRADER: Address = key(50);
const OTHER_WALLET: Address = key(51);
const PAYER: Address = key(52);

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

    /// The same account with `bytes` written at `at`.
    fn patched(mut self, key: &Address, at: usize, bytes: &[u8]) -> Chain {
        let account = self.held.get_mut(key).unwrap();
        let mut data = account.data.to_vec();
        data[at..at + bytes.len()].copy_from_slice(bytes);
        account.data = Arc::from(data);
        self
    }

    /// The same account with other bytes altogether.
    fn rewritten(mut self, key: &Address, data: &[u8]) -> Chain {
        self.held.get_mut(key).unwrap().data = Arc::from(data);
        self
    }

    /// The same account under another owner.
    fn owned_by(mut self, key: &Address, owner: Address) -> Chain {
        self.held.get_mut(key).unwrap().owner = owner;
        self
    }

    /// The addresses asked for since the last call, in order.
    fn asked(&self) -> Vec<Address> {
        std::mem::take(&mut *self.asked.borrow_mut())
    }
}

/// A recorded curve, as the chain held all of it.
struct Case {
    chain: Chain,
    key: Address,
    config: Address,
    base: Address,
    quote: Address,
    vault: Address,
    /// The clock of the slot it was recorded at.
    clock: Clock,
}

fn at(s: &str) -> Address {
    s.parse().unwrap()
}

fn case(name: &str) -> Case {
    let (_, pool, bytes, config, config_bytes, base, quote, vault) = POOLS
        .iter()
        .find(|recorded| recorded.0 == name)
        .unwrap_or_else(|| panic!("no recorded curve {name}"));
    let owner = |token_2022: bool| {
        if token_2022 {
            TOKEN_2022_PROGRAM
        } else {
            TOKEN_PROGRAM
        }
    };
    let chain = Chain::default()
        .with(at(pool), PROGRAM, bytes)
        .with(at(config), PROGRAM, config_bytes)
        .with(at(base.0), owner(base.1), base.2)
        .with(at(quote.0), owner(quote.1), quote.2)
        .with(at(vault.0), owner(base.1), vault.1);
    // The first swap recorded on the curve as it was says when that was.
    let (_, _, slot, unix_timestamp, epoch, ..) = SWAPS
        .iter()
        .find(|swap| swap.0 == name && swap.1.is_empty())
        .unwrap();
    Case {
        chain,
        key: at(pool),
        config: at(config),
        base: at(base.0),
        quote: at(quote.0),
        vault: at(vault.0),
        clock: Clock {
            slot: *slot,
            unix_timestamp: *unix_timestamp,
            epoch: *epoch,
        },
    }
}

/// The names of the recorded curves that trade.
fn trading() -> Vec<&'static str> {
    POOLS
        .iter()
        .map(|recorded| recorded.0)
        .filter(|name| !name.starts_with("migrated"))
        .collect()
}

fn open(c: &Case) -> DbcPool {
    DbcPool::at(c.key, &c.chain).unwrap()
}

fn ask<'a>(
    chain: &'a Chain,
    clock: &'a Clock,
    input: Address,
    amount: u64,
    mode: Mode,
) -> Query<'a> {
    Query {
        accounts: chain,
        clock,
        input,
        amount,
        mode,
        walk: Walk::WIDEST,
    }
}

fn request(c: &Case, buy: bool, amount_in: u64, amount_out: u64, mode: Mode) -> LegReq {
    let (input, output) = if buy {
        (c.quote, c.base)
    } else {
        (c.base, c.quote)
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

/// **Every swap the program ran in the bench is the module's answer**: on
/// the recorded curves and on the states written from them, each way, in
/// each of the three modes, what leaves the trader, what the recipient
/// receives, the fee and its token are the program's, to the atom; and
/// where the program was not sent a swap, the module's refusal is the one
/// recorded.
#[test]
fn every_swap_the_program_ran_is_the_modules_answer() {
    let (mut paid, mut refused) = (0, 0);
    for (name, writes, slot, unix_timestamp, epoch, buy, mode, amount, answer) in SWAPS {
        let c = case(name);
        let mut chain = c.chain.clone();
        for (which, offset, bytes) in *writes {
            let account = [c.key, c.config, c.vault][usize::from(*which)];
            chain = chain.patched(&account, *offset, bytes);
        }
        let clock = Clock {
            slot: *slot,
            unix_timestamp: *unix_timestamp,
            epoch: *epoch,
        };
        let what = format!(
            "{name} {writes:?} at {slot}/{unix_timestamp}: buy {buy}, mode {mode}, {amount}"
        );
        let input = if *buy { c.quote } else { c.base };
        let got: Answer = DbcPool::at(c.key, &chain)
            .and_then(|pool| {
                let pair = pool.pair();
                match mode {
                    1 => pool
                        .partial_fill(&ask(&chain, &clock, input, *amount, Mode::ExactIn))
                        .map(|(filled, _)| {
                            (
                                filled.amount_in,
                                filled.amount_out,
                                filled.fee_amount,
                                filled.fee_mint == pair.base.mint,
                            )
                        }),
                    _ => {
                        let mode = if *mode == 0 {
                            Mode::ExactIn
                        } else {
                            Mode::ExactOut
                        };
                        pool.quote(&ask(&chain, &clock, input, *amount, mode))
                            .map(|quoted| {
                                let (gives, receives) = match mode {
                                    Mode::ExactIn => (*amount, quoted.amount),
                                    Mode::ExactOut => (quoted.amount, *amount),
                                };
                                (
                                    gives,
                                    receives,
                                    quoted.fee_amount,
                                    quoted.fee_mint == pair.base.mint,
                                )
                            })
                    }
                }
            })
            .map_err(|refusal| refusal.label());
        assert_eq!(got, *answer, "{what}");
        match answer {
            Ok(_) => paid += 1,
            Err(_) => refused += 1,
        }
    }
    assert_eq!(
        (paid, refused),
        (1_292, 664),
        "swaps paid, swaps with no number"
    );
}

/// **The curve a swap leaves is the one the program wrote**, field by
/// field of what the module reads of it: the price, what the curve tracks
/// of each token, the fees it holds and has ever charged in each, the
/// tracker of its dynamic fee, how far its migration is, and that it has
/// swapped. Each way, in each of the three modes, on every recorded
/// curve; the swaps that complete a curve among them; and on the curves
/// with a dynamic fee, swaps in sequence with the clock moved between
/// them inside the filter period, at it, inside the decay period, at it
/// and past it.
#[test]
fn the_curve_a_swap_leaves_is_the_one_the_program_wrote() {
    let (mut swaps, mut completed, mut tracked) = (0, 0, 0);
    for (name, before, slot, unix_timestamp, epoch, buy, mode, amount, after) in LEFT {
        let c = case(name);
        let chain = if before.is_empty() {
            c.chain.clone()
        } else {
            c.chain.clone().rewritten(&c.key, before)
        };
        let clock = Clock {
            slot: *slot,
            unix_timestamp: *unix_timestamp,
            epoch: *epoch,
        };
        let what = format!("{name} at {slot}/{unix_timestamp}: buy {buy}, mode {mode}, {amount}");
        let pool = DbcPool::at(c.key, &chain).unwrap();
        let input = if *buy { c.quote } else { c.base };
        let left = match mode {
            1 => pool
                .partial_fill(&ask(&chain, &clock, input, *amount, Mode::ExactIn))
                .map(|(_, left)| left),
            0 => pool
                .after(&ask(&chain, &clock, input, *amount, Mode::ExactIn))
                .map(|(_, left)| left),
            _ => pool
                .after(&ask(&chain, &clock, input, *amount, Mode::ExactOut))
                .map(|(_, left)| left),
        }
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
        let wrote = VirtualPool::decode(after).unwrap();
        assert_eq!(*left.state(), wrote, "{what}");
        // And it opens as that curve from the account the program left.
        assert_eq!(
            DbcPool::at(c.key, &chain.clone().rewritten(&c.key, after)).unwrap(),
            left,
            "{what}"
        );
        swaps += 1;
        if wrote.quote_reserve >= pool.config().migration_quote_threshold {
            assert_ne!(wrote.migration_progress, 0, "{what}");
            completed += 1;
        }
        if pool.config().dynamic_fee.is_some() && wrote.volatility != pool.state().volatility {
            tracked += 1;
        }
    }
    assert_eq!(
        (swaps, completed, tracked),
        (121, 14, 52),
        "swaps, swaps that completed a curve, swaps that moved a dynamic fee's tracker"
    );
}

#[test]
fn the_module_says_what_its_venue_is() {
    let info = MODULE.info();
    assert_eq!(info.id, VenueId(9));
    assert_eq!((info.name, info.label), ("MeteoraDbc", "Meteora DBC"));
    assert_eq!(info.program, PROGRAM);
    assert_eq!(info.image, Image::Upgradeable(2_326_622));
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
    assert_eq!(info.signer_bound_output, SignerBound::NEITHER);
    assert_eq!(info.proved.len(), 1);
    assert_eq!(info.proved[0].program, PROGRAM);
    assert_eq!(info.proved[0].deployed_slot, 457_502_600);
}

#[test]
fn the_declared_row_is_the_row_on_chain() {
    let row = MODULE.row().of(MODULE.info()).unwrap();
    assert_eq!(&row.encode(), ROW_ON_CHAIN);
}

#[test]
fn the_module_registers_and_is_found_by_what_it_declares() {
    let registry = Registry::new([&MODULE as &'static dyn Venue]).unwrap();
    for spelling in [
        "MeteoraDbc",
        "meteora dbc",
        "Meteora-DBC",
        "DBC",
        "dynamic bonding curve",
        "Meteora Dynamic Bonding Curve",
    ] {
        assert!(registry.by_name(spelling).is_some(), "{spelling}");
    }
    assert!(registry.by_name("Meteora").is_none());
    assert!(registry.by_program(&PROGRAM).is_some());
    let c = case("sol");
    let roles = |address: &Address, owner: &Address| -> Vec<Role> {
        let data = &c.chain.held[address].data;
        registry.roles(owner, data).map(|(_, role)| role).collect()
    };
    assert_eq!(roles(&c.key, &PROGRAM), [Role::Pool]);
    assert_eq!(roles(&c.config, &PROGRAM), [Role::Config]);
    // The same bytes under another owner are nobody's, and a mint is no
    // account of the venue's.
    assert!(roles(&c.key, &TOKEN_PROGRAM).is_empty());
    assert!(roles(&c.base, &PROGRAM).is_empty());
    // A curve of the other kind and its config are not watched: the
    // module does not open them.
    let mut hook = c.chain.held[&c.key].data.to_vec();
    hook[..8].copy_from_slice(&account::TRANSFER_HOOK_POOL);
    assert_eq!(MODULE.info().role(&PROGRAM, &hook), None);
    // Nothing derives from a coin alone.
    assert!(MODULE.derive(&c.base).is_empty());
    assert_eq!(program::pool(&c.config, &c.base, &c.quote), Some(c.key));
    assert_eq!(program::pool(&c.config, &c.quote, &c.base), Some(c.key));
    assert_eq!(program::vault(&c.base, &c.key), Some(c.vault));
}

/// Every recorded curve opens as what its accounts say, through the
/// venue and as its own type, and opened again it is itself.
#[test]
fn a_recorded_curve_opens_as_what_its_accounts_say() {
    for (name, ..) in POOLS {
        let c = case(name);
        let pool = MODULE.open(&Candidate::account(c.key), &c.chain).unwrap();
        assert_eq!(pool.key(), c.key, "{name}");
        assert!(std::ptr::eq(pool.info(), MODULE.info()));
        let pair = pool.pair();
        assert_eq!(
            (pair.base.mint, pair.quote.mint),
            (c.base, c.quote),
            "{name}"
        );
        assert!(!pair.base.native && !pair.quote.native, "{name}");
        assert_eq!(
            pair.base.token_program, c.chain.held[&c.base].owner,
            "{name}"
        );
        assert_eq!(
            pair.quote.token_program, c.chain.held[&c.quote].owner,
            "{name}"
        );
        let own = open(&c);
        assert_eq!(
            *own.state(),
            VirtualPool::decode(&c.chain.held[&c.key].data).unwrap()
        );
        assert_eq!(
            *own.config(),
            PoolConfig::decode(&c.chain.held[&c.config].data).unwrap()
        );
        assert_eq!(own.state().config, c.config, "{name}");
        // What opening reads: the curve, its config, its two mints.
        c.chain.asked();
        let again = DbcPool::at(c.key, &c.chain).unwrap();
        assert_eq!(
            c.chain.asked(),
            [c.key, c.config, c.base, c.quote],
            "{name}"
        );
        assert_eq!(again, own, "{name}");
        // Asked again, it is the curve of what the accounts hold now.
        let reopened = pool.reopen(&c.chain).unwrap().unwrap();
        assert_eq!(
            c.chain.asked(),
            [c.key, c.config, c.base, c.quote],
            "{name}"
        );
        for (input, amount) in [(c.quote, 1_000_000u64), (c.base, 5_000_000_000)] {
            assert_eq!(
                reopened.quote(&ask(&c.chain, &c.clock, input, amount, Mode::ExactIn)),
                pool.quote(&ask(&c.chain, &c.clock, input, amount, Mode::ExactIn)),
                "{name}"
            );
        }
        let moved = c.chain.clone().patched(&c.key, 240, &7u64.to_le_bytes());
        let later = DbcPool::at(c.key, &moved).unwrap();
        assert_eq!(later.state().quote_reserve, 7, "{name}");
    }
}

/// An account that is not a curve of this module's is not opened, and
/// the refusal says which it is.
#[test]
fn only_a_curve_the_program_owns_with_its_config_and_mints_is_opened() {
    let c = case("sol");
    let refused = |chain: &Chain| DbcPool::at(c.key, chain).map(|_| ()).unwrap_err();
    let degenerate = |why: &'static str| Refusal::Degenerate(why);
    // The curve itself.
    assert_eq!(
        refused(&c.chain.clone().without(&c.key)),
        Refusal::NotHeld(c.key)
    );
    assert_eq!(
        refused(&c.chain.clone().knowing_absent(c.key)),
        Refusal::Absent(c.key)
    );
    assert_eq!(
        refused(&c.chain.clone().owned_by(&c.key, TOKEN_PROGRAM)),
        degenerate("the account is not owned by the expected program")
    );
    let bytes = c.chain.held[&c.key].data.to_vec();
    for other in [
        &bytes[..423],
        &[bytes.as_slice(), &[0]].concat()[..],
        &[][..],
    ] {
        assert_eq!(
            refused(&c.chain.clone().rewritten(&c.key, other)),
            degenerate("the account is not a curve")
        );
    }
    assert_eq!(
        refused(&c.chain.clone().patched(&c.key, 0, &account::POOL_CONFIG)),
        degenerate("the account is not a curve")
    );
    assert_eq!(
        refused(
            &c.chain
                .clone()
                .patched(&c.key, 0, &account::TRANSFER_HOOK_POOL)
        ),
        Refusal::Unsupported("a curve whose coin calls a program on transfer")
    );
    // A curve of the other kind is refused before its config is read.
    let hook = c
        .chain
        .clone()
        .patched(&c.key, 0, &account::TRANSFER_HOOK_POOL)
        .without(&c.config);
    assert_eq!(
        refused(&hook),
        Refusal::Unsupported("a curve whose coin calls a program on transfer")
    );
    // Its config.
    assert_eq!(
        refused(&c.chain.clone().without(&c.config)),
        Refusal::NotHeld(c.config)
    );
    assert_eq!(
        refused(&c.chain.clone().knowing_absent(c.config)),
        Refusal::Absent(c.config)
    );
    assert_eq!(
        refused(&c.chain.clone().owned_by(&c.config, SYSTEM_PROGRAM)),
        degenerate("the account is not owned by the expected program")
    );
    assert_eq!(
        refused(
            &c.chain
                .clone()
                .patched(&c.config, 0, &account::VIRTUAL_POOL)
        ),
        degenerate("the curve's config is not a config")
    );
    let config = c.chain.held[&c.config].data.to_vec();
    assert_eq!(
        refused(&c.chain.clone().rewritten(&c.config, &config[..1_047])),
        degenerate("the curve's config is not a config")
    );
    // A config of the longer kind is read as a config: the program takes
    // either for a curve.
    let mut longer = config.clone();
    longer[..8].copy_from_slice(&account::CONFIG_WITH_TRANSFER_HOOK);
    longer.resize(PoolConfig::LEN_WITH_TRANSFER_HOOK, 0);
    assert!(DbcPool::at(c.key, &c.chain.clone().rewritten(&c.config, &longer)).is_ok());
    // Kinds nobody knows.
    for (offset, unknown) in [
        (130usize, 3u8),
        (232, 2),
        (234, 2),
        (130, 255),
        (232, 255),
        (234, 255),
    ] {
        assert_eq!(
            refused(&c.chain.clone().patched(&c.config, offset, &[unknown])),
            Refusal::Unsupported("a kind of curve this module does not know"),
            "byte {offset}"
        );
    }
    // Its mints.
    assert_eq!(
        refused(&c.chain.clone().without(&c.base)),
        Refusal::NotHeld(c.base)
    );
    assert_eq!(
        refused(&c.chain.clone().without(&c.quote)),
        Refusal::NotHeld(c.quote)
    );
    assert_eq!(
        refused(&c.chain.clone().knowing_absent(c.quote)),
        Refusal::Absent(c.quote)
    );
    for mint in [c.base, c.quote] {
        assert_eq!(
            refused(&c.chain.clone().owned_by(&mint, SYSTEM_PROGRAM)),
            degenerate("the mint is not a token program's")
        );
    }
    assert_eq!(
        refused(&c.chain.clone().patched(&c.config, 8, c.base.as_ref())),
        degenerate("the curve's two mints are one")
    );
    // Through the venue, the same.
    assert_eq!(
        MODULE
            .open(
                &Candidate::account(c.key),
                &c.chain.clone().without(&c.config)
            )
            .map(|_| ())
            .unwrap_err(),
        Refusal::NotHeld(c.config)
    );
}

/// What a quote refuses, and in which order: zero first, then a mint
/// that is not the curve's, then the curve's state.
#[test]
fn a_quote_refuses_for_what_it_says() {
    let c = case("sol");
    let pool = open(&c);
    let quote = |chain: &Chain, clock: &Clock, input: Address, amount: u64, mode: Mode| {
        DbcPool::at(c.key, chain)
            .unwrap()
            .quote(&ask(chain, clock, input, amount, mode))
    };
    for mode in [Mode::ExactIn, Mode::ExactOut] {
        assert_eq!(
            quote(&c.chain, &c.clock, key(9), 0, mode),
            Err(Refusal::Degenerate("zero amount"))
        );
        assert_eq!(
            quote(&c.chain, &c.clock, key(9), 5, mode),
            Err(Refusal::NotThePool)
        );
        assert_eq!(
            quote(&c.chain, &c.clock, c.quote, u64::MAX, mode),
            Err(Refusal::NoDepth)
        );
        assert_eq!(
            quote(&c.chain, &c.clock, c.base, u64::MAX, mode),
            Err(Refusal::NoDepth)
        );
    }
    // A partial fill refuses zero and a stranger the same.
    assert_eq!(
        pool.partial_fill(&ask(&c.chain, &c.clock, c.quote, 0, Mode::ExactIn))
            .map(|_| ()),
        Err(Refusal::Degenerate("zero amount"))
    );
    assert_eq!(
        pool.partial_fill(&ask(&c.chain, &c.clock, key(9), 1, Mode::ExactIn))
            .map(|_| ()),
        Err(Refusal::NotThePool)
    );
    // Complete: what it tracks of the quote at the threshold, and past it.
    let threshold = pool.config().migration_quote_threshold;
    for tracked in [threshold, threshold + 1, u64::MAX] {
        let complete = c.chain.clone().patched(&c.key, 240, &tracked.to_le_bytes());
        for input in [c.quote, c.base] {
            assert_eq!(
                quote(&complete, &c.clock, input, 1_000, Mode::ExactIn),
                Err(Refusal::Inactive("the curve is complete"))
            );
        }
    }
    let under = c
        .chain
        .clone()
        .patched(&c.key, 240, &(threshold - 1).to_le_bytes());
    assert!(!matches!(
        quote(&under, &c.clock, c.quote, 1_000, Mode::ExactIn),
        Err(Refusal::Inactive(_))
    ));
    // A clock before 1970.
    let early = Clock {
        unix_timestamp: -1,
        ..c.clock
    };
    let timed = case("schedule-linear-time");
    assert_eq!(
        DbcPool::at(timed.key, &timed.chain).unwrap().quote(&ask(
            &timed.chain,
            &early,
            timed.quote,
            1_000_000,
            Mode::ExactIn
        )),
        Err(Refusal::Degenerate("a clock before 1970"))
    );
    // A quote on plain mints reads nothing; and none derives an address.
    c.chain.asked();
    let before = pda::count::derived();
    for (input, amount, mode) in [
        (c.quote, 1_000_000u64, Mode::ExactIn),
        (c.base, 9_000_000_000, Mode::ExactIn),
        (c.quote, 1_000_000, Mode::ExactOut),
        (c.base, 1_000, Mode::ExactOut),
    ] {
        assert!(pool
            .quote(&ask(&c.chain, &c.clock, input, amount, mode))
            .is_ok());
    }
    assert_eq!(c.chain.asked(), []);
    assert_eq!(pda::count::derived(), before);
}

/// The buy that completes the curve reads the curve's vault of the coin,
/// and no other swap does: without it that buy is asked for the vault by
/// its address, and every other swap is priced.
#[test]
fn the_buy_that_completes_the_curve_reads_its_vault_of_the_coin() {
    for name in trading() {
        let c = case(name);
        let pool = open(&c);
        assert_eq!(
            pool.reads(&c.quote, Walk::WIDEST, &c.chain).last(),
            Some(&c.vault),
            "{name}"
        );
        assert!(
            !pool
                .reads(&c.base, Walk::WIDEST, &c.chain)
                .contains(&c.vault),
            "{name}"
        );
        let without = c.chain.clone().without(&c.vault);
        let gone = c.chain.clone().knowing_absent(c.vault);
        let all = u64::MAX / 2;
        assert_eq!(
            pool.partial_fill(&ask(&without, &c.clock, c.quote, all, Mode::ExactIn))
                .map(|_| ()),
            Err(Refusal::NotHeld(c.vault)),
            "{name}"
        );
        assert_eq!(
            pool.partial_fill(&ask(&gone, &c.clock, c.quote, all, Mode::ExactIn))
                .map(|_| ()),
            Err(Refusal::Absent(c.vault)),
            "{name}"
        );
        // A vault that is no token account is not read as one.
        let wrong = c.chain.clone().rewritten(&c.vault, &[0; 20]);
        assert!(
            matches!(
                pool.partial_fill(&ask(&wrong, &c.clock, c.quote, all, Mode::ExactIn)),
                Err(Refusal::Degenerate(_))
            ),
            "{name}"
        );
        let (filled, after) = pool
            .partial_fill(&ask(&c.chain, &c.clock, c.quote, all, Mode::ExactIn))
            .unwrap();
        assert!(filled.partial, "{name}");
        assert!(after.state().quote_reserve >= pool.config().migration_quote_threshold);
        // Every other swap is priced without it.
        for (input, amount) in [(c.quote, 1_000_000u64), (c.base, 3_000_000_000)] {
            assert_eq!(
                pool.quote(&ask(&without, &c.clock, input, amount, Mode::ExactIn)),
                pool.quote(&ask(&c.chain, &c.clock, input, amount, Mode::ExactIn)),
                "{name}"
            );
        }
    }
}

/// The curve a swap leaves is the curve the next swap is priced on: two
/// swaps in a row are the one swap of the bench's sequence, and the
/// contract's answer is the type's own.
#[test]
fn the_curve_a_swap_leaves_prices_the_next() {
    for name in trading() {
        let c = case(name);
        let pool = open(&c);
        for (input, amount) in [(c.quote, 40_000_000u64), (c.base, 7_000_000_000)] {
            let query = ask(&c.chain, &c.clock, input, amount, Mode::ExactIn);
            let Ok((quoted, after)) = pool.after(&query) else {
                continue;
            };
            assert_eq!(pool.quote(&query), Ok(quoted), "{name}");
            let (also, boxed) = pool.quote_after(&query).unwrap().unwrap();
            assert_eq!(also, quoted, "{name}");
            // The curve after, opened from an account that holds it.
            let state = after.state();
            let written = c
                .chain
                .clone()
                .patched(&c.key, 232, &state.base_reserve.to_le_bytes())
                .patched(&c.key, 240, &state.quote_reserve.to_le_bytes())
                .patched(&c.key, 280, &state.sqrt_price.to_le_bytes());
            let opened = DbcPool::at(c.key, &written).unwrap();
            assert_eq!(opened.state().sqrt_price, state.sqrt_price, "{name}");
            for (next, size) in [(c.quote, 9_000_000u64), (c.base, 1_000_000_000)] {
                let then = ask(&c.chain, &c.clock, next, size, Mode::ExactIn);
                assert_eq!(after.quote(&then), boxed.quote(&then), "{name}");
                if pool.config().dynamic_fee.is_none() {
                    assert_eq!(
                        after.quote(&then).map(|quoted| quoted.amount),
                        opened.quote(&then).map(|quoted| quoted.amount),
                        "{name}"
                    );
                }
            }
            // The swap moved the price its way and the reserves by its
            // amounts.
            let before = pool.state();
            if input == c.quote {
                assert!(state.sqrt_price > before.sqrt_price, "{name}");
                assert!(state.quote_reserve > before.quote_reserve, "{name}");
                assert!(state.base_reserve < before.base_reserve, "{name}");
            } else {
                assert!(state.sqrt_price < before.sqrt_price, "{name}");
                assert!(state.quote_reserve < before.quote_reserve, "{name}");
                assert_eq!(state.base_reserve, before.base_reserve + amount, "{name}");
            }
            assert_eq!(state.has_swap, 1, "{name}");
        }
    }
}

fn metas(leg: &Leg) -> Vec<(Address, bool, bool)> {
    leg.swap
        .accounts
        .iter()
        .map(|m| (m.pubkey, m.is_signer, m.is_writable))
        .collect()
}

/// A leg is the program's `swap2` with the accounts of the curve, the
/// trader's token account of what goes in and the recipient's of what
/// comes out, and the request's own limit.
#[test]
fn a_leg_is_the_programs_instruction_with_the_requests_limit() {
    for name in trading() {
        let c = case(name);
        let pool = open(&c);
        let pair = pool.pair();
        let state = *pool.state();
        for buy in [true, false] {
            let (gives, receives) = if buy {
                (pair.quote, pair.base)
            } else {
                (pair.base, pair.quote)
            };
            let source = pda::ata(&TRADER, &gives.token_program, &gives.mint).unwrap();
            let destination = pda::ata(&TRADER, &receives.token_program, &receives.mint).unwrap();
            let mut req = request(&c, buy, 1_000_000, 777, Mode::ExactIn);
            req.slippage_bps = 100;
            let before = pda::count::derived();
            c.chain.asked();
            let leg = pool.leg(&req, &c.chain, &c.clock).unwrap();
            assert_eq!(
                pda::count::derived() - before,
                2,
                "{name}: the two token accounts"
            );
            assert_eq!(leg.swap.program_id, PROGRAM);
            assert_eq!(
                metas(&leg),
                [
                    (POOL_AUTHORITY, false, false),
                    (c.config, false, false),
                    (c.key, false, true),
                    (source, false, true),
                    (destination, false, true),
                    (state.base_vault, false, true),
                    (state.quote_vault, false, true),
                    (c.base, false, false),
                    (c.quote, false, false),
                    (TRADER, true, false),
                    (pair.base.token_program, false, false),
                    (pair.quote.token_program, false, false),
                    (PROGRAM, false, false),
                    (EVENT_AUTHORITY, false, false),
                    (PROGRAM, false, false),
                ],
                "{name}"
            );
            assert_eq!(leg.swap.data.len(), trade::DATA_LEN);
            assert_eq!(leg.swap.data[..8], instruction::SWAP2);
            assert_eq!(leg.swap.data[8..16], 1_000_000u64.to_le_bytes());
            // 777 less a hundredth, rounded down.
            assert_eq!(leg.swap.data[16..24], 769u64.to_le_bytes());
            assert_eq!(leg.swap.data[24], trade::MODE_EXACT_IN);
            assert_eq!(leg.amount_in_at, Some(8));
            assert_eq!((leg.source, leg.destination), (source, destination));
            assert_eq!(
                (leg.input_token_program, leg.output_token_program),
                (gives.token_program, receives.token_program)
            );
            assert!(leg.before.is_empty());
            assert_eq!(leg.payer_rent, 0);
            let needs: Vec<(Address, Address, Address, Address)> = leg
                .token_accounts
                .iter()
                .map(|t| (t.address, t.owner, t.mint, t.token_program))
                .collect();
            assert_eq!(
                needs,
                [
                    (source, TRADER, gives.mint, gives.token_program),
                    (destination, TRADER, receives.mint, receives.token_program)
                ],
                "{name}"
            );
            // Zero is the request's too, and so is the whole.
            for (slippage, least) in [(0u32, 777u64), (10_000, 0), (50_000, 0)] {
                req.slippage_bps = slippage;
                let leg = pool.leg(&req, &c.chain, &c.clock).unwrap();
                assert_eq!(leg.swap.data[16..24], least.to_le_bytes(), "{name}");
            }
            // The output pinned: the output first, the most it takes
            // second, and the data goes verbatim.
            let mut pinned = request(&c, buy, 5_000, 333, Mode::ExactOut);
            pinned.slippage_bps = 100;
            let leg = pool.leg(&pinned, &c.chain, &c.clock).unwrap();
            assert_eq!(leg.swap.data[8..16], 333u64.to_le_bytes());
            assert_eq!(leg.swap.data[16..24], 5_050u64.to_le_bytes());
            assert_eq!(leg.swap.data[24], trade::MODE_EXACT_OUT);
            assert_eq!(leg.amount_in_at, None);
            // A partial fill: the mode, and the same two amounts as an
            // input pinned.
            let leg = pool.partial_fill_leg(&req, &c.chain, &c.clock).unwrap();
            assert_eq!(leg.swap.data[8..16], 1_000_000u64.to_le_bytes());
            assert_eq!(leg.swap.data[24], trade::MODE_PARTIAL_FILL);
            assert_eq!(leg.amount_in_at, Some(8));
            // Another wallet receives, another pays: the recipient's
            // account, and no other signer.
            let mut theirs = request(&c, buy, 1_000_000, 1, Mode::ExactIn);
            theirs.recipient = OTHER_WALLET;
            theirs.payer = PAYER;
            let leg = pool.leg(&theirs, &c.chain, &c.clock).unwrap();
            let paid_into =
                pda::ata(&OTHER_WALLET, &receives.token_program, &receives.mint).unwrap();
            assert_eq!(leg.destination, paid_into);
            assert_eq!(leg.swap.accounts[4].pubkey, paid_into);
            assert_eq!(leg.token_accounts[1].owner, OTHER_WALLET);
            assert_eq!(leg.source, source);
            assert!(leg.before.is_empty() && leg.payer_rent == 0);
            assert!(leg
                .swap
                .accounts
                .iter()
                .all(|m| !m.is_signer || m.pubkey == TRADER));
        }
        // What the descriptor says holds on a swap of each side.
        for (buy, amount) in [(true, 1_000_000u64), (false, 5_000_000_000)] {
            let input = if buy { c.quote } else { c.base };
            if let Ok(quoted) = pool.quote(&ask(&c.chain, &c.clock, input, amount, Mode::ExactIn)) {
                let req = request(&c, buy, amount, quoted.amount, Mode::ExactIn);
                check::descriptor(&MODULE, &pool, &req, &OTHER_WALLET, &c.chain, &c.clock)
                    .unwrap_or_else(|why| panic!("{name}: {why}"));
            }
        }
    }
}

/// A request that does not fit the curve has no leg, and neither has a
/// curve that does not trade.
#[test]
fn a_leg_is_declined_for_what_it_says() {
    let c = case("sol");
    let pool = open(&c);
    let good = request(&c, true, 1_000, 1, Mode::ExactIn);
    for (input, output) in [
        (c.quote, c.quote),
        (c.base, c.base),
        (key(9), c.base),
        (c.quote, key(9)),
    ] {
        let req = LegReq {
            input,
            output,
            ..good
        };
        assert_eq!(
            pool.leg(&req, &c.chain, &c.clock),
            Err(Decline::Layout("the mints are not the curve's"))
        );
        assert_eq!(
            pool.partial_fill_leg(&req, &c.chain, &c.clock),
            Err(Decline::Layout("the mints are not the curve's"))
        );
    }
    let threshold = pool.config().migration_quote_threshold;
    let complete = c
        .chain
        .clone()
        .patched(&c.key, 240, &threshold.to_le_bytes());
    let done = DbcPool::at(c.key, &complete).unwrap();
    for buy in [true, false] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            assert_eq!(
                done.leg(&request(&c, buy, 1_000, 1, mode), &complete, &c.clock),
                Err(Decline::Layout("the curve is complete"))
            );
        }
    }
    for name in POOLS
        .iter()
        .map(|recorded| recorded.0)
        .filter(|name| name.starts_with("migrated"))
    {
        let m = case(name);
        let migrated = open(&m);
        assert_eq!(
            migrated.leg(
                &request(&m, true, 1_000, 1, Mode::ExactIn),
                &m.chain,
                &m.clock
            ),
            Err(Decline::Layout("the curve is complete")),
            "{name}"
        );
        assert_eq!(
            (
                migrated.state().is_migrated,
                migrated.state().migration_progress
            ),
            (1, 3)
        );
    }
    // A schedule before its curve's activation.
    let s = case("schedule-linear-slot");
    let early = Clock { slot: 1, ..s.clock };
    assert_eq!(
        open(&s).leg(
            &request(&s, true, 1_000, 1, Mode::ExactIn),
            &s.chain,
            &early
        ),
        Err(Decline::Layout("the curve is not open yet"))
    );
}

/// Inside the rate limiter's window a buy's leg names the instructions
/// sysvar after the program's fifteen accounts, and no other leg does.
#[test]
fn a_buy_inside_the_rate_limiters_window_names_the_instructions_sysvar() {
    let c = case("sol");
    let limited = c
        .chain
        .clone()
        .patched(&c.config, 130, &[2])
        .patched(&c.config, 128, &100u16.to_le_bytes())
        .patched(&c.config, 112, &1_000u64.to_le_bytes())
        .patched(&c.config, 120, &100_000_000u64.to_le_bytes())
        .patched(&c.key, 296, &c.clock.slot.to_le_bytes());
    let pool = DbcPool::at(c.key, &limited).unwrap();
    let at_slot = |slot: u64| Clock { slot, ..c.clock };
    for (slot, inside) in [
        (c.clock.slot, true),
        (c.clock.slot + 1_000, true),
        (c.clock.slot + 1_001, false),
        // The points before the curve was made are inside it too.
        (c.clock.slot - 5, true),
    ] {
        let clock = at_slot(slot);
        let buy = pool
            .leg(
                &request(&c, true, 1_000_000, 1, Mode::ExactIn),
                &limited,
                &clock,
            )
            .unwrap();
        assert_eq!(
            buy.swap.accounts.len(),
            if inside { 16 } else { 15 },
            "slot {slot}"
        );
        if inside {
            let last = &buy.swap.accounts[15];
            assert_eq!(
                (last.pubkey, last.is_signer, last.is_writable),
                (INSTRUCTIONS_SYSVAR, false, false)
            );
        }
        let sale = pool
            .leg(
                &request(&c, false, 1_000_000, 1, Mode::ExactIn),
                &limited,
                &clock,
            )
            .unwrap();
        assert_eq!(sale.swap.accounts.len(), 15, "slot {slot}");
        // The fee depends on the size inside the window only.
        assert_eq!(
            pool.fee_numerator(&c.quote, &clock).unwrap().is_none(),
            inside,
            "slot {slot}"
        );
        assert_eq!(
            pool.fee_numerator(&c.base, &clock),
            Ok(Some(pool.config().base_fee.cliff_fee_numerator))
        );
    }
    let clock = at_slot(c.clock.slot);
    let cliff = pool.config().base_fee.cliff_fee_numerator;
    // Up to the reference the cliff; past it more, and never past 99%.
    assert_eq!(
        pool.fee_numerator_of(&c.quote, 100_000_000, &clock),
        Ok(cliff)
    );
    let more = pool
        .fee_numerator_of(&c.quote, 100_000_001, &clock)
        .unwrap();
    let most = pool.fee_numerator_of(&c.quote, u64::MAX, &clock).unwrap();
    assert!(cliff <= more && more < most && most <= price::MAX_FEE_NUMERATOR);
    // None of its three numbers set: nothing is limited.
    let unset = limited
        .clone()
        .patched(&c.config, 128, &0u16.to_le_bytes())
        .patched(&c.config, 112, &0u64.to_le_bytes())
        .patched(&c.config, 120, &0u64.to_le_bytes());
    let pool = DbcPool::at(c.key, &unset).unwrap();
    assert_eq!(pool.fee_numerator(&c.quote, &clock), Ok(Some(cliff)));
    assert_eq!(
        pool.leg(
            &request(&c, true, 1_000_000, 1, Mode::ExactIn),
            &unset,
            &clock
        )
        .unwrap()
        .swap
        .accounts
        .len(),
        15
    );
}

/// What a leg declares of compute is a number of the model, by what
/// moves the burn: pinned here on recorded curves, each number the sum
/// the model's page gives. Each with the wallets' two accounts at their
/// costliest: under SPL Token 6 units from the trader's and 1 for the
/// delegate its transfer can clear, nothing to the recipient's, 269 to
/// an account under Token-2022, and 29 for each account the program
/// reads.
#[test]
fn a_leg_declares_the_compute_of_what_its_swap_is() {
    const WALLETS: u32 = 6 + 1 + 2 * 29;
    let units = |name: &str, buy: bool, amount: u64, mode: Mode| {
        let c = case(name);
        let pool = open(&c);
        let (amount_in, amount_out) = match mode {
            Mode::ExactIn => (amount, 1),
            Mode::ExactOut => (u64::MAX / 4, amount),
        };
        pool.leg(
            &request(&c, buy, amount_in, amount_out, mode),
            &c.chain,
            &c.clock,
        )
        .unwrap()
        .compute_units
    };
    // Two token-program mints, a flat fee, one segment.
    assert_eq!(
        units("sol", true, 1_000_000, Mode::ExactIn),
        33_420 + WALLETS
    );
    assert_eq!(
        units("sol", true, 1_000_000, Mode::ExactOut),
        34_420 + WALLETS
    );
    // A sale under the curve's lowest point, and one pinned.
    assert_eq!(
        units("sol", false, 1_000_000_000, Mode::ExactIn),
        31_990 + WALLETS
    );
    assert_eq!(units("sol", false, 1_000, Mode::ExactOut), 33_200 + WALLETS);
    // Sixteen segments: a buy across them, 3,650 each past the first.
    let small = units("sixteen-segments", true, 1_000_000, Mode::ExactIn);
    let large = units("sixteen-segments", true, 50_000_000_000, Mode::ExactIn);
    assert_eq!(small, 33_420 + WALLETS);
    assert_eq!((large - small) % 3_650, 0);
    assert!(large > small + 3_650 * 5, "{large}");
    // A coin under Token-2022, by its mint: two extensions and their
    // bytes.
    let c = case("token-2022");
    let mint = c.chain.held[&c.base].data.len() as u32;
    assert_eq!(
        units("token-2022", true, 1_000_000, Mode::ExactIn),
        33_420 + 2_950 + 2 * 345 + mint / 12 + 6 + 1 + 269 + 2 * 29
    );
    // A schedule that reduces by a share, and a dynamic fee.
    assert_eq!(
        units("schedule-exponential-slot", true, 1_000_000, Mode::ExactIn),
        33_420 + 2_300 + WALLETS
    );
    assert_eq!(
        units("schedule-linear-slot", true, 1_000_000, Mode::ExactIn),
        33_420 + WALLETS
    );
    assert_eq!(
        units("dynamic-fee-token-quote", true, 1_000_000, Mode::ExactIn),
        33_420 + 3_200 + WALLETS
    );
    // An amount the curve does not take: the most a swap that way can
    // come to, which completes the curve.
    let c = case("sol");
    let pool = open(&c);
    let past = pool
        .leg(
            &request(&c, true, u64::MAX, 1, Mode::ExactIn),
            &c.chain,
            &c.clock,
        )
        .unwrap()
        .compute_units;
    assert_eq!(past, 33_420 + 3_270 + WALLETS);
    // A partial fill that completes the curve: ten more for its mode.
    let fill = pool
        .partial_fill_leg(
            &request(&c, true, u64::MAX / 2, 1, Mode::ExactIn),
            &c.chain,
            &c.clock,
        )
        .unwrap()
        .compute_units;
    assert_eq!(fill, 33_420 + 3_270 + 10 + WALLETS);
    // A sale stopped at the start price.
    let stopped = pool
        .partial_fill_leg(
            &request(&c, false, u64::MAX / 2, 1, Mode::ExactIn),
            &c.chain,
            &c.clock,
        )
        .unwrap()
        .compute_units;
    assert_eq!(stopped, 31_990 + 2_300 + 10 + WALLETS);
}

/// A Token-2022 mint with a transfer fee, written from a recorded one.
fn with_fee(mint: &[u8], older: u16, newer: u16, from: u64) -> Vec<u8> {
    let mut data = mint.to_vec();
    let mut at = 166;
    while at + 4 <= data.len() && u16::from_le_bytes([data[at], data[at + 1]]) != 0 {
        at += 4 + usize::from(u16::from_le_bytes([data[at + 2], data[at + 3]]));
    }
    data.truncate(at);
    data.extend_from_slice(&1u16.to_le_bytes());
    data.extend_from_slice(&108u16.to_le_bytes());
    let mut fee = [0u8; 108];
    for (offset, (starts, bps)) in [(72usize, (0u64, older)), (90, (from, newer))] {
        fee[offset..offset + 8].copy_from_slice(&starts.to_le_bytes());
        fee[offset + 8..offset + 16].copy_from_slice(&u64::MAX.to_le_bytes());
        fee[offset + 16..offset + 18].copy_from_slice(&bps.to_le_bytes());
    }
    data.extend_from_slice(&fee);
    data
}

/// A coin that withholds a fee on a transfer: the curve prices what
/// arrives and the trader receives what is left, at the fee of the
/// clock's epoch; and the mint is read again at every quote.
#[test]
fn a_coin_that_withholds_a_fee_is_priced_on_what_arrives() {
    let c = case("token-2022");
    let plain = open(&c);
    assert!(plain.reads(&c.base, Walk::WIDEST, &c.chain).is_empty());
    let epoch = c.clock.epoch;
    let mint = c.chain.held[&c.base].data.to_vec();
    let quote = |chain: &Chain, clock: &Clock, input: Address, amount: u64, mode: Mode| {
        DbcPool::at(c.key, chain)
            .unwrap()
            .quote(&ask(chain, clock, input, amount, mode))
            .unwrap()
            .amount
    };
    for (older, newer, from, bps) in [
        (100u16, 700u16, epoch + 1, 100u64),
        (100, 700, epoch, 700),
        (100, 700, epoch - 1, 700),
    ] {
        let taxed = c
            .chain
            .clone()
            .rewritten(&c.base, &with_fee(&mint, older, newer, from));
        let pool = DbcPool::at(c.key, &taxed).unwrap();
        assert_eq!(pool.reads(&c.base, Walk::WIDEST, &taxed), [c.base]);
        assert_eq!(
            pool.reads(&c.quote, Walk::WIDEST, &taxed),
            [c.base, c.vault]
        );
        let withheld = |amount: u64| (u128::from(amount) * u128::from(bps)).div_ceil(10_000) as u64;
        // A buy: the vault sends what the curve pays, the trader receives
        // it less the fee.
        let sends = quote(&c.chain, &c.clock, c.quote, 50_000_000, Mode::ExactIn);
        assert_eq!(
            quote(&taxed, &c.clock, c.quote, 50_000_000, Mode::ExactIn),
            sends - withheld(sends)
        );
        // A sale: the curve prices what arrives.
        let given = 9_000_000_000u64;
        assert_eq!(
            quote(&taxed, &c.clock, c.base, given, Mode::ExactIn),
            quote(
                &c.chain,
                &c.clock,
                c.base,
                given - withheld(given),
                Mode::ExactIn
            )
        );
        // The output pinned: what must be sent for it to arrive.
        let wanted = 1_000_000_000u64;
        let sent = (u128::from(wanted) * 10_000).div_ceil(10_000 - u128::from(bps)) as u64;
        assert_eq!(
            quote(&taxed, &c.clock, c.quote, wanted, Mode::ExactOut),
            quote(&c.chain, &c.clock, c.quote, sent, Mode::ExactOut)
        );
        let takes = quote(&c.chain, &c.clock, c.base, 3_000, Mode::ExactOut);
        assert_eq!(
            quote(&taxed, &c.clock, c.base, 3_000, Mode::ExactOut),
            (u128::from(takes) * 10_000).div_ceil(10_000 - u128::from(bps)) as u64
        );
        // The mint is read again at every quote: without it, its
        // address.
        let without = taxed.clone().without(&c.base);
        assert_eq!(
            pool.quote(&ask(&without, &c.clock, c.quote, 1_000_000, Mode::ExactIn)),
            Err(Refusal::NotHeld(c.base))
        );
        // An amount of which nothing arrives is no swap.
        assert_eq!(
            pool.quote(&ask(&taxed, &c.clock, c.base, 1, Mode::ExactIn)),
            Err(Refusal::NoDepth)
        );
    }
    // A mint its issuer has paused does not trade; one that calls a
    // program on transfer, or does not transfer, is not priced.
    let extended = |kind: u16, value: &[u8]| {
        let mut data = with_fee(&mint, 0, 0, 0);
        data.extend_from_slice(&kind.to_le_bytes());
        data.extend_from_slice(&(value.len() as u16).to_le_bytes());
        data.extend_from_slice(value);
        c.chain.clone().rewritten(&c.base, &data)
    };
    let mut paused = [0u8; 33];
    paused[32] = 1;
    let mut hook = [0u8; 64];
    hook[32..].copy_from_slice(OTHER_WALLET.as_ref());
    for (kind, value, refusal) in [
        (
            26u16,
            &paused[..],
            Refusal::Inactive("a mint of the curve is paused"),
        ),
        (
            14,
            &hook[..],
            Refusal::Unsupported(
                "a mint of the curve calls a program on transfer, or does not transfer",
            ),
        ),
        (
            9,
            &[][..],
            Refusal::Unsupported(
                "a mint of the curve calls a program on transfer, or does not transfer",
            ),
        ),
    ] {
        let chain = extended(kind, value);
        let pool = DbcPool::at(c.key, &chain).unwrap();
        for input in [c.quote, c.base] {
            assert_eq!(
                pool.quote(&ask(&chain, &c.clock, input, 1_000_000, Mode::ExactIn)),
                Err(refusal.clone()),
                "extension {kind}"
            );
        }
    }
    // Not paused, the same mint trades.
    let chain = extended(26, &[0; 33]);
    assert!(DbcPool::at(c.key, &chain)
        .unwrap()
        .quote(&ask(&chain, &c.clock, c.quote, 1_000_000, Mode::ExactIn))
        .is_ok());
}

/// The pool a curve migrates into is derived from its config's migration
/// and its two mints: the recorded curves that migrated, each with the
/// pool the chain holds for it (`data/README.md`).
#[test]
fn the_pool_a_curve_migrates_into_is_derived_from_its_config_and_its_mints() {
    for (name, program_of, pool) in [
        (
            "migrated",
            program::migration::DAMM_V2_PROGRAM,
            "8NvkLLwLR4bwPXTRJycK8xWowW4duRxMKaMjFTxYu4E5",
        ),
        (
            "migrated-fixed-fee",
            program::migration::DAMM_V2_PROGRAM,
            "5hh3UYBFyUiGqEzuSmEHhyCTk8ARqu8ZzaW9tYbzUSbY",
        ),
        (
            "migrated-token-quote",
            program::migration::DAMM_V2_PROGRAM,
            "CLGYSsSEm3yGUAgTbBaKMWeGaEYjB53LNUvAS19J3Dwe",
        ),
        (
            "migrated-damm-v1",
            program::migration::DAMM_V1_PROGRAM,
            "F3svEtqQFQqFtmGBM1iugG9mq3SPCZVJqMMDm4SFFFEH",
        ),
    ] {
        let c = case(name);
        assert_eq!(open(&c).successor(), Some((program_of, at(pool))), "{name}");
    }
    // A curve that trades has the address too, before anything is there;
    // a migration or a fee option nobody knows has none.
    let c = case("sol");
    let pool = open(&c);
    let (program_of, successor) = pool.successor().unwrap();
    assert_eq!(program_of, program::migration::DAMM_V2_PROGRAM);
    assert_eq!(
        Some(successor),
        program::migration::damm_v2_pool(
            &program::migration::DAMM_V2_CONFIGS[usize::from(pool.config().migration_fee_option)],
            &c.quote,
            &c.base
        )
    );
    for (offset, unknown) in [(233usize, 2u8), (243, 7)] {
        let chain = c.chain.clone().patched(&c.config, offset, &[unknown]);
        assert_eq!(
            DbcPool::at(c.key, &chain).unwrap().successor(),
            None,
            "byte {offset}"
        );
    }
    // The first program has six configs: the seventh option is the
    // second's alone.
    let v1 = c.chain.clone().patched(&c.config, 233, &[0]);
    for (option, has) in [(5u8, true), (6, false)] {
        let chain = v1.clone().patched(&c.config, 243, &[option]);
        let answer = DbcPool::at(c.key, &chain).unwrap().successor();
        assert_eq!(answer.is_some(), has, "option {option}");
        if let Some((program_of, _)) = answer {
            assert_eq!(program_of, program::migration::DAMM_V1_PROGRAM);
        }
    }
}

/// What a curve tells of its fee as its own type is what a swap is
/// charged: the numerator of the clock, over 10⁹, rounded up on the
/// amount it is taken from.
#[test]
fn the_fee_a_curve_tells_is_the_fee_a_swap_is_charged() {
    for name in trading() {
        let c = case(name);
        let pool = open(&c);
        let terms = Terms::of(pool.config()).unwrap();
        for (buy, amount) in [(true, 3_000_000u64), (false, 8_000_000_000)] {
            let input = if buy { c.quote } else { c.base };
            let numerator = pool.fee_numerator(&input, &c.clock).unwrap().unwrap();
            assert_eq!(
                pool.fee_numerator_of(&input, amount, &c.clock),
                Ok(numerator),
                "{name}"
            );
            let Ok(quoted) = pool.quote(&ask(&c.chain, &c.clock, input, amount, Mode::ExactIn))
            else {
                continue;
            };
            let swap = Swap::at(pool.state(), pool.config(), &terms, buy, &c.clock).unwrap();
            let on = if swap.fee_on_input {
                amount
            } else {
                quoted.amount + quoted.fee_amount
            };
            assert_eq!(
                u128::from(quoted.fee_amount),
                (u128::from(on) * u128::from(numerator)).div_ceil(1_000_000_000),
                "{name}"
            );
            assert_eq!(
                quoted.fee_mint,
                if swap.fee_in_base { c.base } else { c.quote },
                "{name}"
            );
            assert_eq!(
                swap.fee_in_base,
                pool.config().collect_fee_mode == 1 && buy,
                "{name}"
            );
            assert_eq!(
                swap.fee_on_input,
                pool.config().collect_fee_mode == 0 && buy,
                "{name}"
            );
        }
        assert_eq!(
            pool.fee_numerator(&key(9), &c.clock),
            Err(Refusal::NotThePool),
            "{name}"
        );
    }
}

// --- the spot answer -------------------------------------------------------------

/// **The spot answer is held to the contract's page** ([`check::spot`])
/// on every recorded curve that trades, each way, at one, two and five
/// times every power of ten: no quote pays more than its answer nor a
/// pinned one takes less, the answers are one rate rounded once, and the
/// curve's own quotes point to it.
#[test]
fn the_spot_answer_is_held_to_the_contracts_page() {
    let mut all = (0, 0, 0, 0, 0, 0);
    for name in trading() {
        let c = case(name);
        let pool = open(&c);
        for input in [c.quote, c.base] {
            let held = check::spot(
                &pool,
                &input,
                &spot_ladder(),
                Walk::WIDEST,
                &c.chain,
                &c.clock,
            )
            .unwrap_or_else(|why| panic!("{name}, {input} in: {why}"));
            all.0 += 1;
            all.1 += held.answered;
            all.2 += held.quoted;
            all.3 += held.pinned;
            all.4 += held.refused;
            all.5 += u32::from(held.pointed != 0);
        }
    }
    assert_eq!(all, (28, 1_624, 703, 909, 0, 23));
}

/// **Across a coin that withholds, the spot answer is held to the
/// contract's page too** ([`check::spot_net`]), between the amounts the
/// curve itself moves: the recorded curve of a Token-2022 coin, its mint
/// written with six schedules, from 1 % with no maximum to all of a
/// transfer up to 10⁶ atoms, each way. What each schedule leaves of a
/// transfer is read here from the mint, by the token program's own
/// arithmetic. At the largest amounts an input worth more than a u64
/// holds is answered the most one holds, whatever the coin would withhold
/// of what the curve sends, and so is an output whose cost is past one.
#[test]
fn the_spot_answer_across_a_coin_that_withholds_is_held_to_the_contracts_page() {
    let c = case("token-2022");
    let mint = c.chain.held[&c.base].data.to_vec();
    let mut all = (0u32, 0u32, 0u32, 0u32, 0u32);
    let mut largest = Vec::new();
    for (bps, most) in [
        (100u16, u64::MAX),
        (700, u64::MAX),
        (5_000, 1_000_000u64),
        (700, 50_000_000_000),
        (300, 7_000_000_000_000),
        (10_000, 1_000_000),
    ] {
        // Both schedules of the extension, older and newer, each with its
        // maximum.
        let mut data = with_fee(&mint, bps, bps, 0);
        let n = data.len();
        for offset in [72usize, 90] {
            let at = n - 108 + offset + 8;
            data[at..at + 8].copy_from_slice(&most.to_le_bytes());
        }
        let taxed = c.chain.clone().rewritten(&c.base, &data);
        let pool = DbcPool::at(c.key, &taxed).unwrap();
        let fee = dad_token::mint::transfer_fee_config(&data)
            .unwrap()
            .unwrap();
        let epoch = Some(c.clock.epoch);
        let coin = |sent: u64| fee.after_fee_at(sent, epoch).unwrap_or(0);
        let plain = |sent: u64| sent;
        for input in [c.quote, c.base] {
            let kept = if input == c.base {
                check::Kept {
                    input: &coin,
                    output: &plain,
                }
            } else {
                check::Kept {
                    input: &plain,
                    output: &coin,
                }
            };
            let held = check::spot_net(
                &pool,
                &input,
                &spot_ladder(),
                Walk::WIDEST,
                &taxed,
                &c.clock,
                Some(&kept),
            )
            .unwrap_or_else(|why| panic!("{bps} bps up to {most}, {input} in: {why}"));
            all.0 += 1;
            all.1 += held.answered;
            all.2 += held.quoted;
            all.3 += held.pinned;
            all.4 += u32::from(held.pointed != 0);
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                largest.push(pool.at_spot(&ask(&taxed, &c.clock, input, u64::MAX, mode)));
            }
        }
    }
    assert_eq!(all, (12, 696, 333, 426, 12));
    // A buy of the most a u64 holds is worth more than one holds of the
    // coin, and an output of as much costs more, each way; a sale of as
    // much is worth a number of the quote.
    for (at, answer) in largest.iter().enumerate() {
        if at % 4 == 2 {
            assert!(
                matches!(answer, Ok(worth) if *worth < u64::MAX),
                "{at}: {answer:?}"
            );
        } else {
            assert_eq!(*answer, Ok(u64::MAX), "{at}");
        }
    }
}

/// Every power of ten, once, twice and five times, to the most a u64
/// holds: the amounts the contract's page is held on.
fn spot_ladder() -> Vec<u64> {
    (0..=19u32)
        .flat_map(|k| [1u64, 2, 5].map(|m| 10u64.checked_pow(k).and_then(|p| p.checked_mul(m))))
        .flatten()
        .collect()
}

/// **A curve worked out answers as it reads, and reads nothing**
/// ([`check::worked_out`]), and so does the curve a quote leaves: on every
/// recorded curve, to the buy that completes it, and on one of a
/// Token-2022 coin that withholds, by a schedule that starts.
#[test]
fn a_curve_worked_out_answers_as_it_reads_and_reads_nothing() {
    let amounts = [1, 1_000_000, 5_000_000_000, 90_000_000_000, u64::MAX];
    let (mut priced, mut completed) = (0, 0);
    for (name, ..) in POOLS {
        let c = case(name);
        let pool = open(&c);
        // What the curve takes of everything: what completes it.
        let all = ask(&c.chain, &c.clock, c.quote, u64::MAX / 2, Mode::ExactIn);
        let mut amounts = amounts.to_vec();
        if let Ok((filled, _)) = pool.partial_fill(&all) {
            amounts.push(filled.amount_in);
            completed += 1;
        }
        let held = check::worked_out(&pool, &amounts, &c.chain, &c.clock)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        priced += u32::from(held.priced > 0);
    }
    assert!(priced > 10 && completed > 5, "{priced}, {completed}");
    let mut c = case("token-2022");
    let mint = c.chain.held[&c.base].data.to_vec();
    for from in [c.clock.epoch, c.clock.epoch + 1] {
        c.chain = c.chain.rewritten(&c.base, &with_fee(&mint, 100, 700, from));
        let pool = open(&c);
        assert!(pool
            .reads(&c.base, Walk::WIDEST, &c.chain)
            .contains(&c.base));
        let held = check::worked_out(&pool, &amounts, &c.chain, &c.clock)
            .unwrap_or_else(|why| panic!("from {from}: {why}"));
        assert!(held.priced > 0, "{held:?}");
    }
}
