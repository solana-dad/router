//! The module, from the outside: a registry's view of it, real pools of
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

use dad_token::address::{SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::{compute, pda};
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, Image, Inverse, Kind, Leg,
    LegReq, Mode, PinsOutput, Pool, Query, Quoted, Refusal, Registry, Role, SignerBound, Venue,
    VenueId, Walk,
};
use dad_venue_meteora_damm_v2::accounts::{CollectFeeMode, PoolState, Terms};
use dad_venue_meteora_damm_v2::price::{self, Curve, Tracked};
use dad_venue_meteora_damm_v2::program::{
    self, account, instruction, EVENT_AUTHORITY, POOL_AUTHORITY, PROGRAM,
};
use dad_venue_meteora_damm_v2::trade::{self, Amounts};
use dad_venue_meteora_damm_v2::{DammV2Pool, MODULE};

/// A mint of a recorded pool: its address, whether Token-2022 owns it, and
/// its bytes.
type Mint = (&'static str, bool, &'static [u8]);
/// A recorded pool: a name, its address, its bytes, and its two mints.
type Recorded = (&'static str, &'static str, &'static [u8], Mint, Mint);
const POOLS: &[Recorded] = &include!("data/cases.in");

/// What the program answered: what it paid or took, the fee, and whether
/// the fee is in token b; or the label of the module's refusal.
type Answer = Result<(u64, u64, bool), &'static str>;
/// A swap the program ran in the conformance bench (`data/swaps.in`).
type Swap = (
    &'static str,
    &'static [(usize, &'static [u8])],
    u64,
    i64,
    u64,
    bool,
    bool,
    u64,
    Answer,
);
const SWAPS: &[Swap] = &include!("data/swaps.in");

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

/// A recorded pool, as the chain held all of it: the chain, the pool's
/// address, and its two mints.
struct Case {
    chain: Chain,
    key: Address,
    a: Address,
    b: Address,
    /// The clock of the slot it was recorded at.
    clock: Clock,
}

fn case(name: &str) -> Case {
    let (_, pool, bytes, a, b) = POOLS
        .iter()
        .find(|recorded| recorded.0 == name)
        .unwrap_or_else(|| panic!("no recorded pool {name}"));
    let owner = |token_2022: bool| {
        if token_2022 {
            TOKEN_2022_PROGRAM
        } else {
            TOKEN_PROGRAM
        }
    };
    let at = |s: &str| s.parse::<Address>().unwrap();
    let chain = Chain::default()
        .with(at(pool), PROGRAM, bytes)
        .with(at(a.0), owner(a.1), a.2)
        .with(at(b.0), owner(b.1), b.2);
    // The first swap recorded on the pool as it was says when that was.
    let (_, _, slot, unix_timestamp, epoch, ..) = SWAPS
        .iter()
        .find(|swap| swap.0 == name && swap.1.is_empty())
        .unwrap();
    Case {
        chain,
        key: at(pool),
        a: at(a.0),
        b: at(b.0),
        clock: Clock {
            slot: *slot,
            unix_timestamp: *unix_timestamp,
            epoch: *epoch,
        },
    }
}

fn open(chain: &Chain, pool: Address) -> Arc<dyn Pool> {
    let opened = MODULE
        .open(&Candidate::account(pool), chain)
        .unwrap_or_else(|r| panic!("{r}"));
    chain.asked();
    opened
}

fn refused(chain: &Chain, pool: Address) -> Refusal {
    MODULE
        .open(&Candidate::account(pool), chain)
        .err()
        .expect("the pool opened")
}

fn ask(
    pool: &dyn Pool,
    chain: &Chain,
    clock: &Clock,
    input: Address,
    amount: u64,
    mode: Mode,
) -> Result<Quoted, Refusal> {
    pool.quote(&Query {
        accounts: chain,
        clock,
        input,
        amount,
        mode,
        walk: Walk::WIDEST,
    })
}

fn request(pool: &dyn Pool, input: Address, amount_in: u64, amount_out: u64) -> LegReq {
    LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: TRADER,
        input,
        output: pool.pair().other(&input).unwrap().mint,
        amount_in,
        amount_out,
        slippage_bps: 100,
        mode: Mode::ExactIn,
        walk_steps: None,
        walk: Walk::WIDEST,
    }
}

/// A Token-2022 mint with these extensions, each a type and its value.
fn mint_with(extensions: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let mut d = vec![0u8; 166];
    d[36..44].copy_from_slice(&1_000_000_000_000_000u64.to_le_bytes());
    d[44] = 6;
    d[45] = 1;
    d[165] = 1;
    for (kind, value) in extensions {
        d.extend_from_slice(&kind.to_le_bytes());
        d.extend_from_slice(&(value.len() as u16).to_le_bytes());
        d.extend_from_slice(value);
    }
    d
}

/// `Pausable`: an authority and the flag.
fn pausable(paused: bool) -> (u16, Vec<u8>) {
    let mut v = vec![0u8; 33];
    v[32] = u8::from(paused);
    (26, v)
}

/// `TransferHook`: an authority and the program, the zero key for none.
fn hook(program: u8) -> (u16, Vec<u8>) {
    let mut v = vec![0u8; 64];
    v[32..].fill(program);
    (14, v)
}

/// `TransferFeeConfig` at `bps` in both of its schedules, with no ceiling
/// on the fee.
fn transfer_fee(bps: u16) -> (u16, Vec<u8>) {
    let mut v = vec![0u8; 72];
    for _ in 0..2 {
        v.extend_from_slice(&0u64.to_le_bytes());
        v.extend_from_slice(&u64::MAX.to_le_bytes());
        v.extend_from_slice(&bps.to_le_bytes());
    }
    (1, v)
}

// --- what the program paid ---------------------------------------------------------

/// **Every swap the program ran in the bench is the module's quote**, on
/// the same accounts at the same clock: what it paid or took, the fee, and
/// the token the fee is in; and where the module had no number there, it
/// has none here for the same reason. The pools are of every fee mode,
/// with flat, scheduled and dynamic fees, as recorded and with their
/// schedules written to start over.
#[test]
fn the_programs_answers_are_the_modules_quotes() {
    let (mut numbers, mut refusals) = (0, 0);
    let mut on = HashMap::new();
    for (name, patches, slot, unix_timestamp, epoch, a_to_b, exact_in, amount, answer) in SWAPS {
        let recorded = case(name);
        let mut chain = recorded.chain.clone();
        for (at, bytes) in *patches {
            chain = chain.patched(&recorded.key, *at, bytes);
        }
        let pool = open(&chain, recorded.key);
        let clock = Clock {
            slot: *slot,
            unix_timestamp: *unix_timestamp,
            epoch: *epoch,
        };
        let input = if *a_to_b { recorded.a } else { recorded.b };
        let mode = if *exact_in {
            Mode::ExactIn
        } else {
            Mode::ExactOut
        };
        let quoted = ask(&*pool, &chain, &clock, input, *amount, mode);
        let what = format!("{name} {patches:?} {slot} {unix_timestamp} {input} {amount} {mode:?}");
        match answer {
            Ok((paid, fee, fee_in_b)) => {
                let fee_mint = if *fee_in_b { recorded.b } else { recorded.a };
                assert_eq!(
                    quoted,
                    Ok(Quoted {
                        amount: *paid,
                        fee_amount: *fee,
                        fee_mint,
                        walk_steps: None,
                    }),
                    "{what}"
                );
                numbers += 1;
            }
            Err(label) => {
                assert_eq!(
                    quoted.as_ref().map_err(Refusal::label),
                    Err(*label),
                    "{what}"
                );
                refusals += 1;
            }
        }
        *on.entry(*name).or_insert(0) += 1;
    }
    assert_eq!((numbers, refusals), (804, 86));
    assert_eq!(on.len(), POOLS.len(), "every recorded pool has its swaps");
}

// --- the module in a registry ---------------------------------------------------

/// **The row the module declares is the row the chain holds** for this
/// venue in the config of the `swap` program's reference deploy, byte for
/// byte.
#[test]
fn the_declared_row_is_the_row_on_chain() {
    let row = MODULE.row().of(MODULE.info()).unwrap();
    assert_eq!(&row.encode(), ROW_ON_CHAIN);
}

#[test]
fn the_module_registers_and_is_found_by_what_it_declares() {
    let registry = Registry::new([&MODULE as &'static dyn Venue]).unwrap();
    for spelling in [
        "MeteoraDammV2",
        "meteora damm v2",
        "Meteora-DAMM-v2",
        "DAMM v2",
        "dammv2",
        "cp-amm",
    ] {
        assert!(registry.by_name(spelling).is_some(), "{spelling}");
    }
    assert!(registry.by_name("meteora").is_none());
    assert!(registry.by_program(&PROGRAM).is_some());
    let recorded = case("only-b");
    let pool = &recorded.chain.held[&recorded.key];
    let role = |owner: &Address, data: &[u8]| registry.roles(owner, data).next().map(|(_, r)| r);
    assert_eq!(role(&PROGRAM, &pool.data), Some(Role::Pool));
    // Another program's account with the same first bytes, a pool cut
    // short, a mint.
    assert_eq!(role(&TOKEN_PROGRAM, &pool.data), None);
    assert_eq!(role(&PROGRAM, &pool.data[..1_111]), None);
    assert_eq!(role(&PROGRAM, &recorded.chain.held[&recorded.a].data), None);
}

/// **What the module says of its venue**, spelled out: a registry, a
/// search and an assembler read these and nothing else.
#[test]
fn what_the_module_says_of_its_venue() {
    let info = MODULE.info();
    assert_eq!(info.id, VenueId(7));
    assert_eq!(
        (info.name, info.label),
        ("MeteoraDammV2", "Meteora DAMM V2")
    );
    assert_eq!(info.program, PROGRAM);
    assert_eq!(info.image, Image::Upgradeable(2_174_397));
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
    assert_eq!(info.watch.len(), 1);
    assert_eq!(
        (info.watch[0].owner, info.watch[0].prefix, info.watch[0].len),
        (PROGRAM, &account::POOL[..], Some(1_112))
    );
    let builds: Vec<(Address, u64, [u8; 4])> = info
        .proved
        .iter()
        .map(|build| {
            (
                build.program,
                build.deployed_slot,
                [
                    build.sha256[0],
                    build.sha256[1],
                    build.sha256[2],
                    build.sha256[3],
                ],
            )
        })
        .collect();
    assert_eq!(builds, [(PROGRAM, 457_080_014, [0xca, 0x7a, 0x32, 0x62])]);
    let row = MODULE.row();
    assert_eq!((row.max_slack_bps, row.max_impact_bps), (10_000, 500));
    let rules: Vec<([u8; 8], u16, u8, u8, u16)> = row
        .rules
        .iter()
        .map(|r| (r.disc, r.data_len, r.mode_off, r.mode_val, r.min_off))
        .collect();
    assert_eq!(
        rules,
        [
            (instruction::SWAP, 24, 255, 0, 16),
            (instruction::SWAP2, 25, 24, 0, 16),
        ]
    );
    // The venue derives no pool from a mint: a pool is found by its
    // address. A coin's successors are the pools a launch curve's
    // migration makes of it: under each of the seven configs, quoted in
    // wrapped SOL, then in USDC, found from that mint; a quote is not
    // paired with itself.
    let coin = key(9);
    assert!(MODULE.derive(&coin).is_empty());
    assert!(MODULE.derive(&WRAPPED_SOL_MINT).is_empty());
    let made: Vec<Candidate> = program::DERIVED_QUOTES
        .iter()
        .flat_map(|quote| {
            program::MIGRATION_CONFIGS.iter().map(move |config| {
                Candidate::of_mint(program::config_pool(config, &coin, quote).unwrap(), coin)
            })
        })
        .collect();
    assert_eq!(made.len(), 14);
    assert_eq!(MODULE.successors(&coin), made);
    let sol = MODULE.successors(&WRAPPED_SOL_MINT);
    assert_eq!(sol.len(), 7);
    assert!(sol.iter().all(|c| c.mint == Some(WRAPPED_SOL_MINT)));
    assert_eq!(program::DERIVED_QUOTES[0], WRAPPED_SOL_MINT);
}

// --- opening a pool ----------------------------------------------------------------

/// A pool of mainnet: its two mints in its own order, each under the
/// program that owns it, neither native, and nothing to read at a quote
/// where no mint of it can stop or tax a transfer. Found from a mint, it
/// opens only for one of its two.
#[test]
fn a_real_pool_opens_from_its_account() {
    let recorded = case("only-b");
    let pool = MODULE
        .open(&Candidate::account(recorded.key), &recorded.chain)
        .unwrap();
    // What opening reads: the pool and its two mints.
    assert_eq!(
        recorded.chain.asked(),
        [recorded.key, recorded.a, recorded.b]
    );
    assert_eq!(pool.key(), recorded.key);
    let pair = pool.pair();
    assert_eq!((pair.base.mint, pair.quote.mint), (recorded.a, recorded.b));
    assert_eq!(
        (pair.base.token_program, pair.quote.token_program),
        (TOKEN_PROGRAM, TOKEN_PROGRAM)
    );
    assert!(!pair.base.native && !pair.quote.native);
    assert!(std::ptr::eq(pool.info(), MODULE.info()));
    for input in [recorded.a, recorded.b] {
        // The two mints, which a leg's number is read off.
        assert_eq!(
            pool.reads(&input, Walk::WIDEST, &recorded.chain),
            [recorded.a, recorded.b]
        );
        assert!(pool.quotes_exact_out(&input));
    }
    // A quote reads nothing at all: not a vault, not a mint.
    ask(
        &*pool,
        &recorded.chain,
        &recorded.clock,
        recorded.b,
        1_000_000,
        Mode::ExactIn,
    )
    .unwrap();
    assert!(recorded.chain.asked().is_empty());
    assert!(ask(
        &*pool,
        &Chain::default(),
        &recorded.clock,
        recorded.b,
        1_000_000,
        Mode::ExactIn
    )
    .is_ok());

    // A side under Token-2022 with nothing that stops a transfer is under
    // that program, and a quote does not read it; one that withholds a fee
    // is read at every quote. The pool lists both mints all the same.
    let recorded = case("price-schedule-both-token");
    let pool = open(&recorded.chain, recorded.key);
    assert_eq!(pool.pair().base.token_program, TOKEN_2022_PROGRAM);
    assert_eq!(
        pool.reads(&recorded.a, Walk::WIDEST, &recorded.chain),
        [recorded.a, recorded.b]
    );
    let recorded = case("transfer-fee");
    let pool = open(&recorded.chain, recorded.key);
    assert_eq!(
        pool.reads(&recorded.b, Walk::WIDEST, &recorded.chain),
        vec![recorded.a, recorded.b]
    );
    ask(
        &*pool,
        &recorded.chain,
        &recorded.clock,
        recorded.b,
        1_000_000,
        Mode::ExactIn,
    )
    .unwrap();
    assert_eq!(recorded.chain.asked(), [recorded.a]);
    // Found from either of its mints it opens; from another, not.
    for mint in [recorded.a, recorded.b] {
        let found = MODULE.open(&Candidate::of_mint(recorded.key, mint), &recorded.chain);
        assert_eq!(found.unwrap().key(), recorded.key);
    }
    assert_eq!(
        MODULE
            .open(&Candidate::of_mint(recorded.key, key(9)), &recorded.chain)
            .err(),
        Some(Refusal::Degenerate(
            "the pool is not of the mint it was found from"
        ))
    );
}

/// What a pool is opened from must be held, be the program's, and read:
/// each missing or wrong piece is refused for what it is.
#[test]
fn a_pool_is_opened_only_from_what_reads_as_one() {
    let recorded = case("only-b");
    let (chain, at) = (recorded.chain.clone(), recorded.key);
    for missing in [at, recorded.a, recorded.b] {
        assert_eq!(
            refused(&chain.clone().without(&missing), at),
            Refusal::NotHeld(missing)
        );
        assert_eq!(
            refused(&chain.clone().knowing_absent(missing), at),
            Refusal::Absent(missing)
        );
    }
    let why = |chain: Chain| refused(&chain, at);
    assert_eq!(
        why(chain.clone().owned_by(&at, TOKEN_PROGRAM)),
        Refusal::Degenerate("the account is not owned by the expected program")
    );
    let bytes = chain.held[&at].data.to_vec();
    for not_a_pool in [
        &bytes[..1_111],
        &[&bytes[..], &[0]].concat()[..],
        &bytes[8..],
    ] {
        assert_eq!(
            why(chain.clone().with(at, PROGRAM, not_a_pool)),
            Refusal::Degenerate("the account is not a pool")
        );
    }
    assert_eq!(
        why(chain.clone().patched(&at, 0, &[0])),
        Refusal::Degenerate("the account is not a pool")
    );
    // A kind the bytes name and the module does not know: a fee mode, a
    // base fee mode, an activation type, a fee version, a layout.
    for (byte, unknown) in [(484, 3u8), (16, 5), (480, 2), (486, 2), (696, 2)] {
        assert_eq!(
            why(chain.clone().patched(&at, byte, &[unknown])),
            Refusal::Unsupported("a kind of pool this module does not know"),
            "{byte}"
        );
        // The last one it knows opens.
        assert!(
            MODULE
                .open(
                    &Candidate::account(at),
                    &chain.clone().patched(&at, byte, &[unknown - 1])
                )
                .is_ok(),
            "{byte}"
        );
    }
    // A layout the program takes no swap on, whatever its number: the
    // two it knows are the first two.
    for layout in [3u8, 0x80, 0xFF] {
        assert_eq!(
            why(chain.clone().patched(&at, 696, &[layout])),
            Refusal::Unsupported("a kind of pool this module does not know"),
            "layout {layout}"
        );
    }
    assert_eq!(chain.held[&at].data[696], 1, "the recorded pool's layout");
    assert_eq!(
        why(chain.clone().patched(&at, 200, recorded.a.as_ref()).with(
            recorded.a,
            TOKEN_PROGRAM,
            &chain.held[&recorded.a].data
        )),
        Refusal::Degenerate("the pool's two mints are one")
    );
    for mint in [recorded.a, recorded.b] {
        assert_eq!(
            why(chain.clone().owned_by(&mint, SYSTEM_PROGRAM)),
            Refusal::Degenerate("the mint is not a token program's")
        );
    }
    // A Token-2022 mint whose extensions do not read cannot be said to
    // move.
    let cut = mint_with(&[pausable(false)]);
    assert!(matches!(
        why(chain
            .clone()
            .with(recorded.a, TOKEN_2022_PROGRAM, &cut[..cut.len() - 3])),
        Refusal::Degenerate(_)
    ));
}

// --- a quote -----------------------------------------------------------------------

/// The refusals of a quote, each for its own reason, in the order the
/// module meets them.
#[test]
fn a_quote_is_refused_for_what_is_wrong_first() {
    let recorded = case("only-b");
    let (chain, at, clock) = (recorded.chain.clone(), recorded.key, recorded.clock);
    let pool = open(&chain, at);
    // Zero is no swap, whatever else is asked.
    for (input, mode) in [
        (recorded.a, Mode::ExactIn),
        (recorded.b, Mode::ExactOut),
        (key(9), Mode::ExactOut),
    ] {
        assert_eq!(
            ask(&*pool, &chain, &clock, input, 0, mode),
            Err(Refusal::Degenerate("zero amount"))
        );
    }
    assert_eq!(
        ask(&*pool, &chain, &clock, key(9), 1, Mode::ExactIn),
        Err(Refusal::NotThePool)
    );
    // A pool written disabled, and one that opens a point after the
    // clock: neither trades, either way and in either mode; at the point
    // it opens, it does.
    let by_slot = chain.held[&at].data[480] == 0;
    let now = if by_slot {
        clock.slot
    } else {
        clock.unix_timestamp as u64
    };
    // Every status but the one that trades is a pool that does not: the
    // program refuses 2, 3 and 255 as it refuses 1.
    for status in [2u8, 3, 255] {
        let written = chain.clone().patched(&at, 481, &[status]);
        assert_eq!(
            ask(
                &*open(&written, at),
                &written,
                &clock,
                recorded.b,
                1_000_000,
                Mode::ExactIn
            ),
            Err(Refusal::Inactive("the pool is disabled")),
            "status {status}"
        );
    }
    let disabled = chain.clone().patched(&at, 481, &[1]);
    let ahead = chain.clone().patched(&at, 472, &(now + 1).to_le_bytes());
    let opening = chain.clone().patched(&at, 472, &now.to_le_bytes());
    for (written, why) in [
        (&disabled, Some("the pool is disabled")),
        (&ahead, Some("the pool is not open yet")),
        (&opening, None),
    ] {
        let pool = open(written, at);
        for input in [recorded.a, recorded.b] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let quoted = ask(&*pool, written, &clock, input, 1_000_000, mode);
                match why {
                    Some(why) => assert_eq!(quoted, Err(Refusal::Inactive(why))),
                    None => assert!(quoted.is_ok(), "{quoted:?}"),
                }
            }
        }
        // A mint that is not the pool's is said first.
        assert_eq!(
            ask(&*pool, written, &clock, key(9), 1, Mode::ExactIn),
            Err(Refusal::NotThePool)
        );
    }
    // The other unit of the clock does not open it.
    let other = if by_slot {
        Clock {
            unix_timestamp: clock.unix_timestamp + 1_000,
            ..clock
        }
    } else {
        Clock {
            slot: clock.slot + 1_000_000_000,
            ..clock
        }
    };
    assert!(matches!(
        ask(
            &*open(&ahead, at),
            &ahead,
            &other,
            recorded.b,
            1_000_000,
            Mode::ExactIn
        ),
        Err(Refusal::Inactive(_))
    ));
    // A clock before 1970 is no clock, on a pool that counts in seconds.
    let seconds = case("schedule-linear-time");
    let before = Clock {
        unix_timestamp: -1,
        ..seconds.clock
    };
    assert_eq!(
        ask(
            &*open(&seconds.chain, seconds.key),
            &seconds.chain,
            &before,
            seconds.b,
            1_000_000,
            Mode::ExactIn
        ),
        Err(Refusal::Degenerate("a clock before 1970"))
    );
    // A position with no liquidity, or no price, has no depth.
    for (byte, len) in [(360, 16), (456, 16)] {
        let empty = chain.clone().patched(&at, byte, &vec![0; len]);
        assert_eq!(
            ask(
                &*open(&empty, at),
                &empty,
                &clock,
                recorded.b,
                1_000_000,
                Mode::ExactIn
            ),
            Err(Refusal::NoDepth),
            "{byte}"
        );
        assert_eq!(
            DammV2Pool::at(at, &empty).unwrap().tracked_reserves(),
            Err(Refusal::NoDepth),
            "{byte}"
        );
        // The least there is of either is a position all the same.
        let least = chain.clone().patched(&at, byte, &1u128.to_le_bytes());
        assert!(
            DammV2Pool::at(at, &least)
                .unwrap()
                .tracked_reserves()
                .is_ok(),
            "{byte}"
        );
    }
    // More than the pool tracks of the output: no depth, with the output
    // pinned and with the input.
    let tracked = PoolState::decode(&chain.held[&at].data).unwrap();
    for want in [tracked.token_b_amount, tracked.token_b_amount + 1, u64::MAX] {
        assert_eq!(
            ask(&*pool, &chain, &clock, recorded.a, want, Mode::ExactOut),
            Err(Refusal::NoDepth),
            "{want}"
        );
    }
    assert_eq!(
        ask(&*pool, &chain, &clock, recorded.a, u64::MAX, Mode::ExactIn),
        Err(Refusal::NoDepth)
    );
    // An input that buys nothing.
    assert_eq!(
        ask(&*pool, &chain, &clock, recorded.a, 1, Mode::ExactIn),
        Err(Refusal::NoDepth)
    );
}

/// **The protocol's part of a swap's fee must fit beside what the protocol
/// has accumulated of the fee's token**, which the pool's account holds
/// for each token until somebody collects it: the program adds the part
/// to it within a balance, and refuses the swap past it. On a pool that
/// takes its fee from the output, on one that takes it in token b and on
/// one priced on a constant product, each way and in each mode: with the
/// accumulated fee of the swap's fee token written to leave exactly the
/// room of the part, the quote is the recorded pool's; with one atom
/// less room there is none; and the other token's accumulated fee at the
/// most there is changes nothing. One way on one pool no size has a fee
/// that leaves the protocol an atom: a part of nothing fits beside the
/// most there is.
#[test]
fn the_protocols_part_of_a_fee_must_fit_beside_what_it_accumulated() {
    /// The protocol's accumulated fee in token a and in token b, and its
    /// percentage of a fee.
    const PROTOCOL_A_FEE_AT: usize = 392;
    const PROTOCOL_B_FEE_AT: usize = 400;
    const PROTOCOL_PERCENT_AT: usize = 48;
    let (mut lines, mut no_part) = (0, 0);
    for name in ["both-token", "only-b", "compounding"] {
        let recorded = case(name);
        let (chain, at, clock) = (recorded.chain.clone(), recorded.key, recorded.clock);
        let pool = open(&chain, at);
        let percent = u64::from(chain.held[&at].data[PROTOCOL_PERCENT_AT]);
        assert!(percent > 0, "{name}: the protocol takes a part");
        // Reopening the pool reads the two numbers again.
        let written = |fee_at: usize, accumulated: u64| {
            let chain = chain
                .clone()
                .patched(&at, fee_at, &accumulated.to_le_bytes());
            let pool = pool.reopen(&chain).expect("the module reopens").unwrap();
            (chain, pool)
        };
        for (input, gives_a) in [(recorded.a, true), (recorded.b, false)] {
            // The first size whose fee leaves the protocol a part of an
            // atom or more, and what it pays, pinned.
            let part_of = |fee: u64| fee * percent / 100;
            let sizes = [1_000_000_000u64, 50_000_000_000, 500_000_000_000];
            let with_a_part = sizes.into_iter().find_map(|size| {
                ask(&*pool, &chain, &clock, input, size, Mode::ExactIn)
                    .ok()
                    .filter(|quoted| part_of(quoted.fee_amount) > 0)
                    .map(|quoted| (size, quoted.amount))
            });
            let Some((size, pays)) = with_a_part else {
                // No size leaves the protocol a part: with both tokens'
                // accumulated fees at the most there is, every quote is
                // the recorded pool's.
                let full = chain
                    .clone()
                    .patched(&at, PROTOCOL_A_FEE_AT, &u64::MAX.to_le_bytes())
                    .patched(&at, PROTOCOL_B_FEE_AT, &u64::MAX.to_le_bytes());
                let reopened = pool.reopen(&full).expect("the module reopens").unwrap();
                let mut quoted_some = 0;
                for size in sizes {
                    let quoted = ask(&*pool, &chain, &clock, input, size, Mode::ExactIn);
                    quoted_some += u32::from(quoted.is_ok());
                    assert_eq!(
                        ask(&*reopened, &full, &clock, input, size, Mode::ExactIn),
                        quoted,
                        "{name}: {size} of {input}"
                    );
                }
                assert!(quoted_some > 0, "{name}: {input}: no size quoted");
                no_part += 1;
                continue;
            };
            for (amount, mode) in [(size, Mode::ExactIn), (pays, Mode::ExactOut)] {
                let what = format!("{name}: {amount} of {input}, {mode:?}");
                let quoted = ask(&*pool, &chain, &clock, input, amount, mode)
                    .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                // The fee is in token a only where it is taken from an
                // output of token a.
                let fee_in_a = !gives_a && name == "both-token";
                assert_eq!(
                    quoted.fee_mint,
                    if fee_in_a { recorded.a } else { recorded.b },
                    "{what}"
                );
                let (fees, others) = if fee_in_a {
                    (PROTOCOL_A_FEE_AT, PROTOCOL_B_FEE_AT)
                } else {
                    (PROTOCOL_B_FEE_AT, PROTOCOL_A_FEE_AT)
                };
                let part = part_of(quoted.fee_amount);
                assert!(part > 0, "{what}: a part");
                let asked = |fee_at: usize, accumulated: u64| {
                    let (chain, pool) = written(fee_at, accumulated);
                    ask(&*pool, &chain, &clock, input, amount, mode)
                };
                assert_eq!(asked(fees, u64::MAX - part), Ok(quoted), "{what}");
                assert_eq!(
                    asked(fees, u64::MAX - part + 1),
                    Err(Refusal::NoDepth),
                    "{what}"
                );
                assert_eq!(asked(fees, u64::MAX), Err(Refusal::NoDepth), "{what}");
                assert_eq!(asked(others, u64::MAX), Ok(quoted), "{what}");
                // Opened from nothing it answers the same.
                let (full, _) = written(fees, u64::MAX - part + 1);
                assert_eq!(
                    ask(&*open(&full, at), &full, &clock, input, amount, mode),
                    Err(Refusal::NoDepth),
                    "{what}"
                );
                lines += 1;
            }
        }
    }
    assert_eq!(
        (lines, no_part),
        (10, 1),
        "swaps held at the line, and ways no size leaves the protocol a part"
    );
}

/// **A mint that can come to stop or to tax a transfer is read at every
/// quote; one that cannot was looked at when the pool was opened.** A mint
/// that withholds a fee is priced: the pool prices what arrives, the
/// trader receives what the mint leaves.
#[test]
fn a_mint_that_can_stop_or_tax_a_transfer_is_read_at_every_quote() {
    let recorded = case("only-b");
    let (at, clock) = (recorded.key, recorded.clock);
    let plain = mint_with(&[(18, vec![0; 64])]);
    // The recorded pool with each of its mints written as a Token-2022
    // mint.
    let with = |a: &[u8], b: &[u8]| {
        recorded
            .chain
            .clone()
            .with(recorded.a, TOKEN_2022_PROGRAM, a)
            .with(recorded.b, TOKEN_2022_PROGRAM, b)
    };
    let buy = |pool: &dyn Pool, chain: &Chain| {
        ask(pool, chain, &clock, recorded.b, 1_000_000, Mode::ExactIn)
    };
    let chain = with(&plain, &plain);
    let pool = open(&chain, at);
    let untaxed = buy(&*pool, &chain).unwrap();
    assert_eq!(
        pool.reads(&recorded.a, Walk::WIDEST, &chain),
        [recorded.a, recorded.b]
    );
    assert_eq!(buy(&*pool, &Chain::default()), Ok(untaxed));
    for watched in [recorded.a, recorded.b] {
        let on = |mint: Vec<u8>| {
            if watched == recorded.a {
                with(&mint, &plain)
            } else {
                with(&plain, &mint)
            }
        };
        let quiet = on(mint_with(&[pausable(false)]));
        let pool = open(&quiet, at);
        assert_eq!(buy(&*pool, &quiet), Ok(untaxed));
        assert_eq!(
            pool.reads(&recorded.b, Walk::WIDEST, &quiet),
            vec![recorded.a, recorded.b]
        );
        assert_eq!(
            buy(&*pool, &quiet.clone().without(&watched)),
            Err(Refusal::NotHeld(watched))
        );
        assert!(matches!(
            buy(&*pool, &quiet.clone().owned_by(&watched, TOKEN_PROGRAM)),
            Err(Refusal::Degenerate(_))
        ));
        // Paused since the pool was opened.
        assert_eq!(
            buy(&*pool, &on(mint_with(&[pausable(true)]))),
            Err(Refusal::Inactive("a mint of the pool is paused"))
        );
        // A mint that does not transfer, and can do nothing else, is read
        // too: a pool opened on it has no quote.
        let stuck = on(mint_with(&[(9, vec![])]));
        let pool_on_stuck = open(&stuck, at);
        assert_eq!(
            pool_on_stuck.reads(&recorded.b, Walk::WIDEST, &stuck),
            vec![recorded.a, recorded.b]
        );
        assert_eq!(
            buy(&*pool_on_stuck, &stuck),
            Err(Refusal::Unsupported(
                "a mint of the pool calls a program on transfer, or does not transfer"
            ))
        );
        // A hook with no program is none; one with a program stops the
        // swap, and so does a mint that does not transfer.
        let unarmed = on(mint_with(&[hook(0)]));
        assert_eq!(buy(&*open(&unarmed, at), &unarmed), Ok(untaxed));
        for stopped in [
            mint_with(&[hook(7)]),
            mint_with(&[pausable(false), (9, vec![])]),
        ] {
            assert_eq!(
                buy(&*pool, &on(stopped)),
                Err(Refusal::Unsupported(
                    "a mint of the pool calls a program on transfer, or does not transfer"
                ))
            );
        }
        // A transfer fee of nothing changes nothing; one of 1% leaves
        // less: taken on the way in from what the trader sends, on the
        // way out from what the pool pays.
        let free = on(mint_with(&[transfer_fee(0)]));
        let pool = open(&free, at);
        assert_eq!(buy(&*pool, &free), Ok(untaxed));
        let taxed = on(mint_with(&[transfer_fee(100)]));
        let quoted = buy(&*pool, &taxed).unwrap();
        if watched == recorded.b {
            // 1% of the million does not reach the pool: the quote is
            // the one of 990,000.
            assert_eq!(
                quoted.amount,
                ask(&*pool, &free, &clock, recorded.b, 990_000, Mode::ExactIn)
                    .unwrap()
                    .amount
            );
        } else {
            // The pool pays the same, and the mint keeps 1% of it,
            // rounded up.
            assert_eq!(quoted.amount, untaxed.amount - untaxed.amount.div_ceil(100));
            assert_eq!(quoted.fee_amount, untaxed.fee_amount);
        }
        // With the output pinned the trader receives the amount asked:
        // the pool is asked for more where its payment is taxed, and the
        // trader sends more where its own is.
        let pinned = |chain: &Chain| {
            ask(
                &*pool,
                chain,
                &clock,
                recorded.b,
                untaxed.amount,
                Mode::ExactOut,
            )
            .unwrap()
            .amount
        };
        assert!(pinned(&taxed) > pinned(&free), "{watched}");
    }
}

// --- what a pool says of itself --------------------------------------------------

/// **The reserves a swap is priced on, and the whole fee it is charged**,
/// as the opened pool tells them: the amounts its account tracks, not its
/// vaults', and the fee at the clock, the same number a quote charges.
#[test]
fn a_pool_tells_its_reserves_and_its_fee() {
    // Half of every swap, flat.
    let recorded = case("high-fee");
    let pool = DammV2Pool::at(recorded.key, &recorded.chain).unwrap();
    let state = PoolState::decode(&recorded.chain.held[&recorded.key].data).unwrap();
    assert_eq!(
        pool.tracked_reserves(),
        Ok(Tracked {
            a: state.token_a_amount,
            b: state.token_b_amount,
            curve: Curve::Concentrated {
                sqrt_price: state.sqrt_price,
                liquidity: state.liquidity,
                min: state.sqrt_min_price,
                max: state.sqrt_max_price,
            },
        })
    );
    assert_eq!(
        (state.token_b_amount, state.token_a_amount > 0),
        (11_611_219_336, true)
    );
    for input in [recorded.a, recorded.b] {
        assert_eq!(
            pool.fee_numerator(&input, &recorded.clock),
            Ok(Some(500_000_000))
        );
        assert_eq!(pool.fee_bps(&input, &recorded.clock), Ok(Some(5_000)));
    }
    assert_eq!(
        pool.fee_numerator(&key(9), &recorded.clock),
        Err(Refusal::NotThePool)
    );
    // The same pool as the venue's.
    let opened = open(&recorded.chain, recorded.key);
    for input in [recorded.a, recorded.b] {
        assert_eq!(
            ask(
                &pool,
                &recorded.chain,
                &recorded.clock,
                input,
                1_000_000_000,
                Mode::ExactIn
            ),
            ask(
                &*opened,
                &recorded.chain,
                &recorded.clock,
                input,
                1_000_000_000,
                Mode::ExactIn
            )
        );
    }
    assert_eq!(
        DammV2Pool::at(recorded.key, &Chain::default()).err(),
        Some(Refusal::NotHeld(recorded.key))
    );
    // The fee is the one a quote charges: of a sale of token a, half of
    // what the curve pays, rounded up.
    let sale = ask(
        &pool,
        &recorded.chain,
        &recorded.clock,
        recorded.a,
        1_000_000_000_000,
        Mode::ExactIn,
    )
    .unwrap();
    assert!(sale.fee_amount == sale.amount || sale.fee_amount == sale.amount + 1);
    assert_eq!(sale.fee_mint, recorded.b);

    // A compounding pool prices on a constant product of what it tracks.
    let recorded = case("compounding");
    let pool = DammV2Pool::at(recorded.key, &recorded.chain).unwrap();
    let state = PoolState::decode(&recorded.chain.held[&recorded.key].data).unwrap();
    assert_eq!(
        pool.tracked_reserves(),
        Ok(Tracked {
            a: state.token_a_amount,
            b: state.token_b_amount,
            curve: Curve::Compounding {
                a: state.token_a_amount,
                b: state.token_b_amount,
            },
        })
    );
    assert_eq!(pool.fee_bps(&recorded.a, &recorded.clock), Ok(Some(150)));
    // A fee under a basis point is one: 0.01% and a ten-thousandth of it.
    let tiny = recorded
        .chain
        .clone()
        .patched(&recorded.key, 8, &100_001u64.to_le_bytes());
    let pool = DammV2Pool::at(recorded.key, &tiny).unwrap();
    assert_eq!(
        pool.fee_numerator(&recorded.a, &recorded.clock),
        Ok(Some(100_001))
    );
    assert_eq!(pool.fee_bps(&recorded.a, &recorded.clock), Ok(Some(2)));

    // A dynamic fee is in it, and the cap: 50% and the variable part, on
    // a pool capped at 99%.
    let recorded = case("dynamic-fee");
    let pool = DammV2Pool::at(recorded.key, &recorded.chain).unwrap();
    assert_eq!(
        pool.fee_numerator(&recorded.b, &recorded.clock),
        Ok(Some(500_246_710))
    );
    assert_eq!(pool.fee_bps(&recorded.b, &recorded.clock), Ok(Some(5_003)));
    let capped = recorded.chain.clone().patched(&recorded.key, 486, &[0]);
    assert_eq!(
        DammV2Pool::at(recorded.key, &capped)
            .unwrap()
            .fee_numerator(&recorded.b, &recorded.clock),
        Ok(Some(500_000_000))
    );
    // A pool that does not trade has no fee to tell.
    let disabled = recorded.chain.clone().patched(&recorded.key, 481, &[1]);
    assert_eq!(
        DammV2Pool::at(recorded.key, &disabled)
            .unwrap()
            .fee_bps(&recorded.b, &recorded.clock),
        Err(Refusal::Inactive("the pool is disabled"))
    );

    // Inside the rate limiter's window the fee of a swap that gives token
    // b depends on its size: none is told. The other way it is the base
    // fee, and after the window both are.
    let recorded = case("rate-limiter");
    let state = PoolState::decode(&recorded.chain.held[&recorded.key].data).unwrap();
    let (duration, _) = state.base_fee.second_factor_halves();
    let now = recorded.clock.unix_timestamp as u64;
    let inside = recorded
        .chain
        .clone()
        .patched(&recorded.key, 472, &now.to_le_bytes());
    let pool = DammV2Pool::at(recorded.key, &inside).unwrap();
    let flat = DammV2Pool::at(recorded.key, &recorded.chain)
        .unwrap()
        .fee_numerator(&recorded.b, &recorded.clock)
        .unwrap();
    assert!(flat.is_some());
    let at = |seconds: u32| Clock {
        unix_timestamp: recorded.clock.unix_timestamp + i64::from(seconds),
        ..recorded.clock
    };
    for clock in [at(0), at(duration)] {
        assert_eq!(pool.fee_numerator(&recorded.b, &clock), Ok(None));
        assert_eq!(pool.fee_bps(&recorded.b, &clock), Ok(None));
        assert_eq!(pool.fee_numerator(&recorded.a, &clock), Ok(flat));
        assert_eq!(
            ask(&pool, &inside, &clock, recorded.b, 1_000_000, Mode::ExactIn),
            Err(Refusal::Unsupported(
                "a swap inside the rate limiter's window"
            ))
        );
        assert!(ask(
            &pool,
            &inside,
            &clock,
            recorded.a,
            1_000_000_000,
            Mode::ExactIn
        )
        .is_ok());
    }
    assert_eq!(pool.fee_numerator(&recorded.b, &at(duration + 1)), Ok(flat));
    // A limiter with nothing set limits nothing.
    let unset =
        inside
            .clone()
            .patched(&recorded.key, 22, &[0; 2])
            .patched(&recorded.key, 24, &[0; 16]);
    assert_eq!(
        DammV2Pool::at(recorded.key, &unset)
            .unwrap()
            .fee_numerator(&recorded.b, &at(0)),
        Ok(flat)
    );
    // With any one of its four numbers set, it limits: the increment, the
    // duration, the highest fee and the reference amount.
    let numbers: [(usize, usize); 4] = [(22, 2), (24, 4), (28, 4), (32, 8)];
    for set in numbers {
        let mut one = inside.clone();
        assert!(
            inside.held[&recorded.key].data[set.0..set.0 + set.1]
                .iter()
                .any(|byte| *byte != 0),
            "{set:?}"
        );
        for (byte, len) in numbers {
            if (byte, len) != set {
                one = one.patched(&recorded.key, byte, &vec![0; len]);
            }
        }
        assert_eq!(
            DammV2Pool::at(recorded.key, &one)
                .unwrap()
                .fee_numerator(&recorded.b, &at(0)),
            Ok(None),
            "{set:?}"
        );
    }
    // The kinds a pool's bytes name.
    assert_eq!(
        Terms::of(&state).map(|terms| terms.collect),
        Some(CollectFeeMode::OnlyB)
    );

    // A pool from before the tracked amounts: what its position holds of
    // each token, rounded up, as the program writes them before a swap.
    // The conformance bench holds these numbers to what the program
    // tracks after a swap, to the atom.
    for (name, a, b) in [
        ("only-b", 6_469_590_755_926u64, 8_883_745_938u64),
        ("both-token", 285_930_535_394_052, 1_569_941),
    ] {
        let recorded = case(name);
        let first = recorded
            .chain
            .clone()
            .patched(&recorded.key, 696, &[0])
            .patched(&recorded.key, 680, &[0; 16]);
        let tracked = DammV2Pool::at(recorded.key, &first)
            .unwrap()
            .tracked_reserves()
            .unwrap();
        assert_eq!((tracked.a, tracked.b), (a, b), "{name}");
        // Neither is a whole number of atoms on the curve: rounded down
        // they are an atom less.
        let state = PoolState::decode(&first.held[&recorded.key].data).unwrap();
        assert_eq!(
            (
                price::delta_a(
                    state.sqrt_price,
                    state.sqrt_max_price,
                    state.liquidity,
                    false
                ),
                price::delta_b(
                    state.sqrt_min_price,
                    state.sqrt_price,
                    state.liquidity,
                    false
                )
            ),
            (Some(a - 1), Some(b - 1)),
            "{name}"
        );
    }
}

/// **A schedule in price is at the step the price has reached**, to the
/// atom of the price the pool was made at, and at its last step from the
/// point after it expires, whatever the price.
#[test]
fn a_schedule_in_price_steps_at_the_atom_of_a_price() {
    for name in ["price-schedule", "compounding-price-schedule"] {
        let recorded = case(name);
        let (key, clock) = (recorded.key, recorded.clock);
        let state = PoolState::decode(&recorded.chain.held[&key].data).unwrap();
        let exponential = match state.base_fee.mode {
            3 => false,
            4 => true,
            other => panic!("{name}: mode {other}"),
        };
        let (step_bps, lasts) = state.base_fee.second_factor_halves();
        let periods = state.base_fee.first_factor;
        let by_slot = state.activation_type == 0;
        let now = if by_slot {
            clock.slot
        } else {
            clock.unix_timestamp as u64
        };
        let after = |points: u64| {
            if by_slot {
                Clock {
                    slot: clock.slot + points,
                    ..clock
                }
            } else {
                Clock {
                    unix_timestamp: clock.unix_timestamp + points as i64,
                    ..clock
                }
            }
        };
        // The whole fee is the base fee at a period and what the pool's
        // dynamic fee adds, which the schedule does not move.
        let variable = state.dynamic_fee.map_or(0, |dynamic| {
            price::variable_fee(
                dynamic.volatility_accumulator,
                dynamic.bin_step,
                dynamic.variable_fee_control,
            )
            .unwrap() as u64
        });
        let at_period = |period: u64| {
            price::scheduled_fee(
                state.base_fee.cliff_fee_numerator,
                periods,
                state.base_fee.third_factor,
                period,
                exponential,
            )
            .unwrap()
                + variable
        };
        assert!(at_period(0) > at_period(1) && at_period(1) > at_period(u64::from(periods)));
        // The schedule written to start at the clock, and the price the
        // pool was made at written to `made_at`.
        let started = |made_at: u128| {
            recorded
                .chain
                .clone()
                .patched(&key, 472, &now.to_le_bytes())
                .patched(&key, 152, &made_at.to_le_bytes())
        };
        let fee = |chain: &Chain, clock: &Clock| {
            DammV2Pool::at(key, chain)
                .unwrap()
                .fee_numerator(&recorded.b, clock)
        };
        // One step up from the price the pool was made at, and one atom
        // of that price short of it.
        let scale = 10_000 + u128::from(step_bps);
        let at_it = state.sqrt_price * 10_000 / scale;
        let short_of_it = at_it + 1;
        assert!(!(state.sqrt_price * 10_000).is_multiple_of(scale), "{name}");
        assert_eq!(fee(&started(short_of_it), &clock), Ok(Some(at_period(0))));
        assert_eq!(fee(&started(at_it), &clock), Ok(Some(at_period(1))));
        // Two steps, and every step there is.
        let two = state.sqrt_price * 10_000 / (10_000 + 2 * u128::from(step_bps));
        assert_eq!(fee(&started(two), &clock), Ok(Some(at_period(2))));
        assert_eq!(fee(&started(two + 1), &clock), Ok(Some(at_period(1))));
        assert_eq!(
            fee(&started(1), &clock),
            Ok(Some(at_period(u64::from(periods))))
        );
        // The price the pool was made at, and one under it, are no step:
        // with no step set either, where a price above has no number.
        let no_step = |made_at: u128| started(made_at).patched(&key, 24, &[0; 4]);
        for made_at in [state.sqrt_price, state.sqrt_price + 1] {
            assert_eq!(fee(&started(made_at), &clock), Ok(Some(at_period(0))));
            assert_eq!(fee(&no_step(made_at), &clock), Ok(Some(at_period(0))));
        }
        assert_eq!(
            fee(&no_step(state.sqrt_price - 1), &clock),
            Err(Refusal::Degenerate("the pool's fee does not compute"))
        );
        // The schedule lasts to its last point, and is at its last step
        // from the point after.
        let lasts = u64::from(lasts);
        assert!(lasts > 0, "{name}");
        assert_eq!(fee(&started(at_it), &after(lasts)), Ok(Some(at_period(1))));
        assert_eq!(
            fee(&started(at_it), &after(lasts + 1)),
            Ok(Some(at_period(u64::from(periods))))
        );
        // A schedule whose end is past the last point there is has no
        // number: on a pool that counts in slots, at the last slots of
        // all.
        let endless = started(at_it).patched(&key, 480, &[0]).patched(
            &key,
            472,
            &(u64::MAX - 1).to_le_bytes(),
        );
        for (slot, answer) in [
            (
                u64::MAX - 2,
                Err(Refusal::Inactive("the pool is not open yet")),
            ),
            (
                u64::MAX - 1,
                Err(Refusal::Degenerate("the pool's fee does not compute")),
            ),
            (
                u64::MAX,
                Err(Refusal::Degenerate("the pool's fee does not compute")),
            ),
        ] {
            assert_eq!(fee(&endless, &Clock { slot, ..clock }), answer, "{slot}");
        }
    }
}

/// **A dynamic fee counts from a reference price by a bin step**, and a
/// pool with neither has no number: the reference the pool wrote within
/// its filter period, its own price from the end of it.
#[test]
fn a_dynamic_fee_with_nothing_to_count_from_does_not_compute() {
    let recorded = case("dynamic-fee");
    let (key, clock) = (recorded.key, recorded.clock);
    let state = PoolState::decode(&recorded.chain.held[&key].data).unwrap();
    let filter = u64::from(state.dynamic_fee.unwrap().filter_period);
    assert!(filter > 1);
    let now = clock.unix_timestamp as u64;
    let no_number = Err(Refusal::Degenerate("the pool's fee does not compute"));
    let quoted = |chain: &Chain, input: Address| {
        ask(
            &*open(chain, key),
            chain,
            &clock,
            input,
            1_000_000_000,
            Mode::ExactIn,
        )
    };
    // The reference written, and the pool last moved `elapsed` seconds
    // before the clock.
    let referring = |reference: u128, elapsed: u64| {
        recorded
            .chain
            .clone()
            .patched(&key, 104, &reference.to_le_bytes())
            .patched(&key, 80, &(now - elapsed).to_le_bytes())
    };
    for input in [recorded.a, recorded.b] {
        let as_recorded = quoted(&recorded.chain, input);
        assert!(as_recorded.is_ok(), "{as_recorded:?}");
        // Within the filter period the written reference stands, and
        // none is no number; from its last second on the pool counts
        // from its own price.
        for elapsed in [0, 1, filter - 1] {
            assert_eq!(
                quoted(&referring(0, elapsed), input),
                no_number,
                "{elapsed}"
            );
            assert_ne!(
                quoted(&referring(1, elapsed), input),
                no_number,
                "{elapsed}"
            );
        }
        for elapsed in [filter, filter + 1, now] {
            assert_eq!(
                quoted(&referring(0, elapsed), input),
                as_recorded,
                "{elapsed}"
            );
        }
        // A pool moved after the clock is within its filter period.
        let ahead = recorded.chain.clone().patched(&key, 104, &[0; 16]).patched(
            &key,
            80,
            &(now + 1).to_le_bytes(),
        );
        assert_eq!(quoted(&ahead, input), no_number);
        // No bin step is no number, at any time; the least one is one.
        for elapsed in [0, filter] {
            let stepless = |step: u128| {
                recorded
                    .chain
                    .clone()
                    .patched(&key, 88, &step.to_le_bytes())
                    .patched(&key, 80, &(now - elapsed).to_le_bytes())
            };
            assert_eq!(quoted(&stepless(0), input), no_number, "{elapsed}");
            assert_ne!(quoted(&stepless(1), input), no_number, "{elapsed}");
        }
    }
}

/// **A pool priced on a constant product is left some of token a by
/// every swap it prices**: the program writes its price after a swap as b
/// over a. Tracking nothing of token b, it has no quote for a swap that
/// gives token b, which the product would pay all of token a; tracking
/// nothing of token a, it quotes a swap that gives token a all it tracks
/// of token b less the fee. The numbers are the program's, run on these
/// states.
#[test]
fn a_constant_product_has_no_quote_that_leaves_nothing_of_token_a() {
    let recorded = case("compounding");
    let (key, clock) = (recorded.key, recorded.clock);
    let state = PoolState::decode(&recorded.chain.held[&key].data).unwrap();
    assert_eq!(
        (state.token_a_amount, state.token_b_amount),
        (38_229_223_639_443, 718_147_930_621)
    );
    let tracking = |a: u64, b: u64| {
        recorded
            .chain
            .clone()
            .patched(&key, 680, &a.to_le_bytes())
            .patched(&key, 688, &b.to_le_bytes())
    };
    let quoted = |chain: &Chain, input: Address, amount: u64, mode: Mode| {
        ask(&*open(chain, key), chain, &clock, input, amount, mode).map(|quoted| quoted.amount)
    };
    let (a, b) = (state.token_a_amount, state.token_b_amount);
    // Nothing of token b: every amount of it would take all of token a.
    let no_b = tracking(a, 0);
    for amount in [1, 2, 1_000, 1_000_000_000, u64::MAX / 2] {
        assert_eq!(
            quoted(&no_b, recorded.b, amount, Mode::ExactIn),
            Err(Refusal::NoDepth),
            "{amount}"
        );
    }
    // One atom of it, and all but an atom of token a at most.
    let one_b = tracking(a, 1);
    assert_eq!(
        quoted(&one_b, recorded.b, 2, Mode::ExactIn),
        Ok(19_114_611_819_721)
    );
    assert_eq!(
        quoted(&one_b, recorded.b, 1_000_000_000, Mode::ExactIn),
        Ok(38_229_223_600_631)
    );
    assert_eq!(
        quoted(&one_b, recorded.b, a - 1, Mode::ExactOut),
        Ok(38_811_394_557_810)
    );
    assert_eq!(
        quoted(&one_b, recorded.b, a, Mode::ExactOut),
        Err(Refusal::NoDepth)
    );
    // Nothing of token a: any amount of it is paid all of token b, less
    // the fee.
    let no_a = tracking(0, b);
    for amount in [1, 2, 1_000, 1_000_000_000] {
        assert_eq!(
            quoted(&no_a, recorded.a, amount, Mode::ExactIn),
            Ok(707_375_711_661),
            "{amount}"
        );
    }
    // And a swap that gives token b there takes nothing out, and leaves
    // nothing of token a all the same.
    assert_eq!(
        quoted(&no_a, recorded.b, 1_000, Mode::ExactIn),
        Err(Refusal::NoDepth)
    );
    // The pool as recorded is left some either way.
    for input in [recorded.a, recorded.b] {
        assert!(quoted(&recorded.chain, input, 1_000_000_000, Mode::ExactIn).is_ok());
    }
    // A constant product does not price on its liquidity, and has no
    // quote without any all the same: the program shares every fee out
    // over it. One unit is enough.
    let with_liquidity = |liquidity: u128| {
        recorded
            .chain
            .clone()
            .patched(&key, 360, &liquidity.to_le_bytes())
    };
    for input in [recorded.a, recorded.b] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            assert_eq!(
                quoted(&with_liquidity(0), input, 1_000_000, mode),
                Err(Refusal::NoDepth),
                "{input} {mode:?}"
            );
            assert_eq!(
                quoted(&with_liquidity(1), input, 1_000_000, mode),
                quoted(&recorded.chain, input, 1_000_000, mode),
                "{input} {mode:?}"
            );
        }
    }
    assert_eq!(
        DammV2Pool::at(key, &with_liquidity(0))
            .unwrap()
            .tracked_reserves(),
        Err(Refusal::NoDepth)
    );
}

/// **A constant product with a dynamic fee counts its bins**, from the
/// reference and from the price in its account to the price the swap
/// leaves: no quote where one of them is nothing, or 2⁶⁴ times the other.
/// The recorded price is a little over four in Q64.64: a reference of 5
/// counts for every swap, and one of 4 only for the swap that leaves a
/// price under four. Which swaps the program runs on these states is in
/// the proofs; here are the same answers.
#[test]
fn a_constant_product_with_a_dynamic_fee_counts_its_bins() {
    let recorded = case("compounding-dynamic");
    let (key, clock) = (recorded.key, recorded.clock);
    let state = PoolState::decode(&recorded.chain.held[&key].data).unwrap();
    let price = state.sqrt_price;
    assert_eq!(price, 77_116_006_836_263_583_710);
    assert_eq!(price >> 64, 4);
    let now = clock.unix_timestamp as u64;
    // The reference and the account's price written, the pool last moved
    // at the clock: inside its filter period.
    let written = |reference: u128, stored: u128| {
        recorded
            .chain
            .clone()
            .patched(&key, 104, &reference.to_le_bytes())
            .patched(&key, 80, &now.to_le_bytes())
            .patched(&key, 456, &stored.to_le_bytes())
    };
    let quoted = |chain: &Chain, input: Address, amount: u64| {
        ask(
            &*open(chain, key),
            chain,
            &clock,
            input,
            amount,
            Mode::ExactIn,
        )
        .map(|quoted| quoted.amount)
    };
    let (small, large) = (1_000, 1_000_000_000);
    let every = [
        (recorded.a, small, 17_301),
        (recorded.a, large, 15_645_027_686),
        (recorded.b, small, 56),
        (recorded.b, large, 56_310_368),
    ];
    for (input, amount, pays) in every {
        // Counted: the quote is the one of the pool as recorded, whose
        // reference is its own price.
        for chain in [
            written(5, price),
            written(price, price),
            written(u128::MAX, price),
            written(price, 5),
            written(price, 2 * price),
        ] {
            assert_eq!(quoted(&chain, input, amount), Ok(pays), "{input} {amount}");
        }
        // Nothing to count between.
        for chain in [written(1, price), written(3, price), written(price, 1)] {
            assert_eq!(
                quoted(&chain, input, amount),
                Err(Refusal::NoDepth),
                "{input} {amount}"
            );
        }
        assert_eq!(
            quoted(&written(price, 0), input, amount),
            Err(Refusal::NoDepth),
            "{input} {amount}"
        );
        // Four to count from: only the swap that leaves a price under
        // four.
        let under_four = input == recorded.a && amount == large;
        for chain in [written(4, price), written(price, 4)] {
            assert_eq!(
                quoted(&chain, input, amount),
                if under_four {
                    Ok(pays)
                } else {
                    Err(Refusal::NoDepth)
                },
                "{input} {amount}"
            );
        }
    }
    // The atom the count turns at, as the program's.
    let four = written(4, price);
    assert_eq!(
        quoted(&four, recorded.a, 426_286_795),
        Err(Refusal::NoDepth)
    );
    assert!(quoted(&four, recorded.a, 426_286_796).is_ok());
}

// --- a leg -------------------------------------------------------------------------

/// **A leg, account by account**: the program's fixed accounts, the pool
/// and its vaults as its account names them, the wallets' two token
/// accounts, and the two amounts as the mode says.
#[test]
fn a_leg_names_the_pools_side_and_the_wallets_side() {
    let recorded = case("transfer-fee");
    let (chain, at, clock) = (&recorded.chain, recorded.key, recorded.clock);
    let pool = open(chain, at);
    let state = PoolState::decode(&chain.held[&at].data).unwrap();
    let ata = |owner: &Address, token_program: &Address, mint: &Address| {
        pda::ata(owner, token_program, mint).unwrap()
    };
    let user_a = ata(&TRADER, &TOKEN_2022_PROGRAM, &recorded.a);
    let user_b = ata(&TRADER, &TOKEN_PROGRAM, &recorded.b);
    let named = |input: Address, output: Address| trade::Accounts {
        pool: at,
        trader: TRADER,
        input_token_account: input,
        output_token_account: output,
        token_a_vault: state.token_a_vault,
        token_b_vault: state.token_b_vault,
        token_a_mint: recorded.a,
        token_b_mint: recorded.b,
        token_a_program: TOKEN_2022_PROGRAM,
        token_b_program: TOKEN_PROGRAM,
    };
    // Token b in: 1% under the quoted output is its minimum.
    let req = request(&*pool, recorded.b, 5_000_000, 250_000);
    let leg = pool.leg(&req, chain, &clock).unwrap();
    // A leg reads no account.
    assert!(chain.asked().is_empty());
    assert_eq!(pool.leg(&req, &(), &clock).as_ref(), Ok(&leg));
    assert_eq!(
        leg.swap,
        trade::swap2(
            &named(user_b, user_a),
            Amounts::ExactIn {
                amount_in: 5_000_000,
                min_out: 247_500,
            }
        )
    );
    assert_eq!(leg.swap.accounts[0].pubkey, POOL_AUTHORITY);
    assert_eq!(leg.swap.accounts[12].pubkey, EVENT_AUTHORITY);
    assert_eq!(leg.amount_in_at, Some(8));
    assert_eq!((leg.source, leg.destination), (user_b, user_a));
    assert_eq!(
        (leg.input_token_program, leg.output_token_program),
        (TOKEN_PROGRAM, TOKEN_2022_PROGRAM)
    );
    assert!(leg.before.is_empty());
    let asked: Vec<(Address, Address, Address, Address)> = leg
        .token_accounts
        .iter()
        .map(|t| (t.address, t.owner, t.mint, t.token_program))
        .collect();
    assert_eq!(
        asked,
        [
            (user_b, TRADER, recorded.b, TOKEN_PROGRAM),
            (user_a, TRADER, recorded.a, TOKEN_2022_PROGRAM),
        ]
    );
    // A swap creates nothing and extends nothing.
    assert_eq!(leg.payer_rent, 0);

    // The same swap with its output pinned: the output wanted, and 1%
    // over the quoted input as its ceiling. It goes verbatim.
    let pinned = LegReq {
        mode: Mode::ExactOut,
        ..req
    };
    let leg = pool.leg(&pinned, chain, &clock).unwrap();
    assert_eq!(
        leg.swap,
        trade::swap2(
            &named(user_b, user_a),
            Amounts::ExactOut {
                amount_out: 250_000,
                max_in: 5_050_000,
            }
        )
    );
    assert_eq!(leg.amount_in_at, None);

    // Token a in: the other way round, either mode.
    let req = request(&*pool, recorded.a, 3_000_000_000, 58_439);
    let leg = pool.leg(&req, chain, &clock).unwrap();
    assert_eq!(
        leg.swap,
        trade::swap2(
            &named(user_a, user_b),
            Amounts::ExactIn {
                amount_in: 3_000_000_000,
                min_out: 57_854,
            }
        )
    );
    assert_eq!((leg.source, leg.destination), (user_a, user_b));
    assert_eq!(
        (leg.input_token_program, leg.output_token_program),
        (TOKEN_2022_PROGRAM, TOKEN_PROGRAM)
    );
    assert!(pool
        .leg(
            &LegReq {
                mode: Mode::ExactOut,
                ..req
            },
            chain,
            &clock
        )
        .is_ok());
    // The minimum is the request's own, zero included: the program takes
    // it.
    for input in [recorded.a, recorded.b] {
        for (slippage_bps, min) in [(10_000u32, 0u64), (0, 1_000), (100, 990)] {
            let req = LegReq {
                slippage_bps,
                ..request(&*pool, input, 1_000, 1_000)
            };
            let leg = pool.leg(&req, chain, &clock).unwrap();
            assert_eq!(leg.swap.data[16..24], min.to_le_bytes(), "{input}");
        }
    }
    for input in [recorded.a, recorded.b] {
        let req = request(&*pool, input, 5_000_000, 1_000);
        check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, chain, &clock).unwrap();
    }

    // Another wallet is paid into its own token account, and another
    // payer changes nothing of the swap: the trader signs alone.
    let own = pool
        .leg(
            &request(&*pool, recorded.b, 1_000_000, 1_000),
            chain,
            &clock,
        )
        .unwrap();
    let other = LegReq {
        recipient: OTHER_WALLET,
        payer: PAYER,
        ..request(&*pool, recorded.b, 1_000_000, 1_000)
    };
    let leg = pool.leg(&other, chain, &clock).unwrap();
    let theirs = ata(&OTHER_WALLET, &TOKEN_2022_PROGRAM, &recorded.a);
    assert_eq!((leg.source, leg.destination), (own.source, theirs));
    assert_eq!(leg.swap.accounts[3].pubkey, theirs);
    assert_eq!(leg.swap.data, own.swap.data);
    assert_eq!(
        (leg.token_accounts[1].address, leg.token_accounts[1].owner),
        (theirs, OTHER_WALLET)
    );
    let signers: Vec<Address> = leg
        .swap
        .accounts
        .iter()
        .filter(|meta| meta.is_signer)
        .map(|meta| meta.pubkey)
        .collect();
    assert_eq!(signers, [TRADER]);
}

/// **What a leg declares for the wallets' two accounts at their
/// costliest**, written out: the transfer from the trader's account of
/// the input, with the call that clears its delegate, and the one to the
/// recipient's of the output (`dad_token::compute::own_units`), and 29
/// units for each account the program reads.
fn wallets_units(chain: &Chain, pool: &dyn Pool, input: Address) -> u32 {
    let pair = pool.pair();
    let (gives, receives) = if input == pair.base.mint {
        (pair.base, pair.quote)
    } else {
        (pair.quote, pair.base)
    };
    let own = |side: &dad_venue::Side, from: bool| {
        compute::own_units(&chain.held[&side.mint].data, &side.token_program, from).unwrap()
    };
    own(&gives, true)
        + compute::cleared_units(&gives.token_program)
        + own(&receives, false)
        + 2 * 29
}

/// **A leg declares the wallets' two accounts at the costliest state
/// their owner can leave them in**: from the trader's account of the
/// input under SPL Token 6 units and 1 for the call that clears its
/// delegate, to the recipient's nothing; under Token-2022 326 and 8 from
/// it, 269 to it, and 125 more each way for each extension of the mint
/// that lets its accounts take a confidential state; and 29 for each of
/// the two accounts the program reads. On the recorded pools: both mints
/// under SPL Token, and one of two extensions under Token-2022 beside
/// wrapped SOL, each way; and that mint written with a confidential
/// state's extension.
#[test]
fn a_leg_declares_the_wallets_accounts_at_their_costliest() {
    let legs = |recorded: &Case, chain: &Chain| {
        let pool = open(chain, recorded.key);
        [recorded.a, recorded.b].map(|input| {
            pool.leg(
                &request(&*pool, input, 1_000_000, 1_000),
                chain,
                &recorded.clock,
            )
            .unwrap()
            .compute_units
        })
    };
    // Both under SPL Token: 6 and 1 from the trader's, nothing to the
    // recipient's, each way.
    let plain = case("only-b");
    assert_eq!(legs(&plain, &plain.chain), [16_150 + 105 + 105 + 65; 2]);
    // Token a under Token-2022, two extensions, beside wrapped SOL: a in,
    // 334 from the trader's and nothing to the recipient's of SOL; SOL
    // in, 7 from the trader's and 269 to the recipient's of a.
    let mixed = case("price-schedule-both-token");
    let extended = 2_977 + 1 + 113 + 2 * 54;
    let at = 16_150 + extended + 112;
    assert_eq!(
        legs(&mixed, &mixed.chain),
        [at + 334 + 58, at + 7 + 269 + 58]
    );
    // The mint given a confidential state's extension after its last,
    // against one of another kind and the same length: 125 more each way.
    let written = |kind: u16| {
        let mut mint = mixed.chain.held[&mixed.a].data.to_vec();
        mint.extend(kind.to_le_bytes());
        mint.extend(65u16.to_le_bytes());
        mint.extend([0u8; 65]);
        mixed.chain.clone().with(mixed.a, TOKEN_2022_PROGRAM, &mint)
    };
    let (confidential, other) = (legs(&mixed, &written(4)), legs(&mixed, &written(99)));
    assert_eq!(
        [confidential[0] - other[0], confidential[1] - other[1]],
        [125, 125]
    );
}

/// **A swap is declared by what the pool is, and by its two mints**: the
/// program's own number, more with a dynamic fee and on a compounding
/// pool; and for each mint its transfer, at what its token program burns
/// for it and a unit for every 250 bytes of it, and the program's own
/// look through it under Token-2022: 30 units for a mint with no
/// extension, 113 for one with extensions and 54 for each it goes past.
#[test]
fn a_leg_is_declared_by_what_the_pool_is() {
    // Each way and in each mode, the leg less what it declares for the
    // wallets' two accounts (`wallets_units`): the same.
    let units = |chain: &Chain, at: Address, clock: &Clock| {
        let pool = open(chain, at);
        let pair = pool.pair();
        let both: Vec<u32> = [pair.base.mint, pair.quote.mint]
            .into_iter()
            .flat_map(|input| [Mode::ExactIn, Mode::ExactOut].map(|mode| (input, mode)))
            .map(|(input, mode)| {
                pool.leg(
                    &LegReq {
                        mode,
                        ..request(&*pool, input, 1_000_000, 1_000)
                    },
                    chain,
                    clock,
                )
                .unwrap()
                .compute_units
                    - wallets_units(chain, &*pool, input)
            })
            .collect();
        assert!(both.iter().all(|units| *units == both[0]), "{both:?}");
        both[0]
    };
    // A transfer under SPL Token, and of wrapped SOL.
    let (token, sol) = (105, 112);
    // The two recorded mints of two extensions under Token-2022, a
    // metadata pointer and metadata, of 400 and 418 bytes: the transfer,
    // a unit for their bytes, and the look through both.
    let extended = 2_977 + 1 + 113 + 2 * 54;
    for (name, own, a, b) in [
        // Two mints of the token program, a flat fee.
        ("only-b", 16_150, token, token),
        ("both-token", 16_150, token, sol),
        ("high-fee", 16_150, token, sol),
        ("dynamic-fee", 21_176, token, sol),
        ("compounding", 31_849, token, sol),
        ("compounding-dynamic", 31_896, token, sol),
        // One side under Token-2022.
        ("price-schedule-both-token", 16_150, extended, sol),
        ("fee-99", 21_176, extended, sol),
    ] {
        let recorded = case(name);
        assert_eq!(
            units(&recorded.chain, recorded.key, &recorded.clock),
            own + a + b,
            "{name}"
        );
    }
    // A transfer fee that names a rate, the first of three extensions and
    // the second: the look goes as far as the fee, and computes it.
    for (name, a) in [
        ("rate-limiter", 3_893 + 1 + 113 + 54 + 972),
        ("transfer-fee", 3_947 + 1 + 113 + 2 * 54 + 972),
    ] {
        let recorded = case(name);
        assert_eq!(
            units(&recorded.chain, recorded.key, &recorded.clock),
            21_176 + a + sol,
            "{name}"
        );
    }
    // The mint of two extensions written with more: bytes after its last,
    // where a look that finds no fee stops; and a fee after them that
    // takes nothing, which the look finds third and answers. Its transfer
    // is what `dad-token` reads off it.
    let recorded = case("price-schedule-both-token");
    let mint = recorded.chain.held[&recorded.a].data.to_vec();
    let mut padded = mint.clone();
    padded.extend([0u8; 8]);
    let mut with_a_fee = mint.clone();
    with_a_fee.extend(1u16.to_le_bytes());
    with_a_fee.extend(108u16.to_le_bytes());
    with_a_fee.extend([0u8; 108]);
    for (written, look) in [
        (padded, 113 + 2 * 54 + 36),
        (with_a_fee, 113 + 3 * 54 + 245),
    ] {
        let transfer = compute::transfer_units(&recorded.a, &written, &TOKEN_2022_PROGRAM).unwrap()
            + compute::handed_units(written.len());
        let chain = recorded
            .chain
            .clone()
            .with(recorded.a, TOKEN_2022_PROGRAM, &written);
        assert_eq!(
            units(&chain, recorded.key, &recorded.clock),
            16_150 + transfer + look + sol,
            "{} bytes",
            written.len()
        );
    }
    // A pool of the first layout, which the program rewrites before it
    // swaps: 4,433 more.
    let recorded = case("only-b");
    let first = recorded.chain.clone().patched(&recorded.key, 696, &[0]);
    assert_eq!(
        units(&first, recorded.key, &recorded.clock),
        16_150 + 4_433 + token + token
    );
    // Both sides under Token-2022, mints of no extension, on a compounding
    // pool with a dynamic fee: a transfer of 2,031 units and a look of 30
    // each.
    let recorded = case("compounding-dynamic");
    let both = recorded
        .chain
        .clone()
        .owned_by(&recorded.a, TOKEN_2022_PROGRAM)
        .owned_by(&recorded.b, TOKEN_2022_PROGRAM);
    assert_eq!(
        units(&both, recorded.key, &recorded.clock),
        31_896 + 2 * (2_031 + 30)
    );
}

/// **A leg declares its mints as the pool read them when it was opened,
/// and a pool opened again declares them as they are.** A mint's issuer
/// can make its fee name a rate after the pool was opened: the pool held
/// since declares 1,113 units less a mint than the pool opened again, 386
/// for the transfer of a fee that takes some and 727 for the program's
/// look that computes it. The pool lists the mint among what it reads,
/// for a caller to open it again when the mint is written.
#[test]
fn a_pool_opened_again_declares_its_mints_as_they_are() {
    let recorded = case("only-b");
    let (at, clock) = (recorded.key, recorded.clock);
    let with = |a: &[u8]| {
        recorded
            .chain
            .clone()
            .with(recorded.a, TOKEN_2022_PROGRAM, a)
    };
    let units = |pool: &dyn Pool, chain: &Chain| {
        [recorded.a, recorded.b].map(|input| {
            pool.leg(&request(pool, input, 1_000_000, 1_000), chain, &clock)
                .unwrap()
                .compute_units
        })
    };
    let nothing = with(&mint_with(&[transfer_fee(0)]));
    let held = open(&nothing, at);
    assert_eq!(
        held.reads(&recorded.b, Walk::WIDEST, &nothing),
        [recorded.a, recorded.b]
    );
    let before = units(&*held, &nothing);
    let rated = with(&mint_with(&[transfer_fee(100)]));
    let again = held.reopen(&rated).unwrap().unwrap();
    // The pool held declares what it declared, on the chain as it is now.
    assert_eq!(units(&*held, &rated), before);
    assert_eq!(units(&*again, &rated), before.map(|units| units + 1_113));
}

/// The declines of a leg, each for its own reason: mints that are not the
/// pool's, a pool that does not trade, a swap the rate limiter charges.
#[test]
fn a_leg_is_declined_for_what_is_wrong_first() {
    let recorded = case("rate-limiter");
    let (chain, at, clock) = (recorded.chain.clone(), recorded.key, recorded.clock);
    let pool = open(&chain, at);
    let buy = request(&*pool, recorded.b, 1_000_000, 1_000);
    for (input, output) in [
        (key(9), recorded.a),
        (recorded.b, key(9)),
        (recorded.a, recorded.a),
        (recorded.b, recorded.b),
    ] {
        let odd = LegReq {
            input,
            output,
            ..buy
        };
        assert_eq!(
            pool.leg(&odd, &chain, &clock),
            Err(Decline::Layout("the mints are not the pool's"))
        );
    }
    let now = clock.unix_timestamp as u64;
    let decline = |written: &Chain, req: &LegReq| -> Option<Decline> {
        open(written, at).leg(req, written, &clock).err()
    };
    let sale = request(&*pool, recorded.a, 1_000_000, 1_000);
    for req in [&buy, &sale] {
        assert_eq!(
            decline(&chain.clone().patched(&at, 481, &[1]), req),
            Some(Decline::Layout("the pool is disabled"))
        );
        assert_eq!(
            decline(
                &chain.clone().patched(&at, 472, &(now + 1).to_le_bytes()),
                req
            ),
            Some(Decline::Layout("the pool is not open yet"))
        );
        assert_eq!(decline(&chain, req), None);
    }
    // Inside the limiter's window: no leg for the swap it charges, in
    // either mode, and a leg for the other.
    let inside = chain.clone().patched(&at, 472, &now.to_le_bytes());
    for mode in [Mode::ExactIn, Mode::ExactOut] {
        assert_eq!(
            decline(&inside, &LegReq { mode, ..buy }),
            Some(Decline::Layout("a swap inside the rate limiter's window"))
        );
        assert_eq!(decline(&inside, &LegReq { mode, ..sale }), None);
    }
}

// --- a pool opened again ---------------------------------------------------------

/// Everything a pool says on `chain`: its quotes each way and in each
/// mode, what it reads, and its legs.
fn said(pool: &dyn Pool, chain: &Chain, clock: &Clock) -> String {
    let pair = pool.pair();
    let mut all = Vec::new();
    for input in [pair.base.mint, pair.quote.mint] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            for amount in [0, 1, 1_000, 5_000_000, 1_000_000_000, u64::MAX / 3] {
                all.push(format!(
                    "{:?}",
                    ask(pool, chain, clock, input, amount, mode)
                ));
            }
            let leg: Result<Leg, Decline> = pool.leg(
                &LegReq {
                    recipient: OTHER_WALLET,
                    payer: PAYER,
                    mode,
                    ..request(pool, input, 1_000_000, 1_000)
                },
                chain,
                clock,
            );
            all.push(format!(
                "{leg:?} {:?} {:?}",
                pool.quotes_exact_out(&input),
                pool.reads(&input, Walk::WIDEST, chain)
            ));
        }
    }
    format!("{} {pair:?} {all:?}", pool.key())
}

/// The pool opened again from `first` and the pool opened from nothing,
/// on the same accounts: both a pool that says the same in everything, or
/// both the same refusal.
fn opened_again(
    first: &Arc<dyn Pool>,
    at: Address,
    chain: &Chain,
    clock: &Clock,
) -> Result<String, Refusal> {
    let again = first.reopen(chain).expect("the module opens a pool again");
    let fresh = MODULE.open(&Candidate::account(at), chain);
    match (again, fresh) {
        (Ok(again), Ok(fresh)) => {
            let says = said(&*again, chain, clock);
            assert_eq!(says, said(&*fresh, chain, clock));
            Ok(says)
        }
        (Err(again), Err(fresh)) => {
            assert_eq!(again, fresh);
            Err(again)
        }
        (again, fresh) => panic!(
            "opened again: {:?}, from nothing: {:?}",
            again.map(|_| ()),
            fresh.map(|_| ())
        ),
    }
}

/// **A pool opened again answers as one opened from nothing**, on the same
/// accounts: the same quotes, the same reads, the same legs. And it is the
/// accounts as they are now that are read: at another state of the pool's
/// account, under another owner, not held, or with a mint not held, both
/// answer the same pool or the same refusal. The pool it was opened from
/// still answers its own state.
#[test]
fn a_pool_opened_again_answers_as_one_opened_from_nothing() {
    let another_mint = key(0xB1);
    for name in ["only-b", "compounding-dynamic", "transfer-fee"] {
        let recorded = case(name);
        let (at, clock) = (recorded.key, recorded.clock);
        let chain = recorded.chain.clone().with(
            another_mint,
            TOKEN_2022_PROGRAM,
            &mint_with(&[transfer_fee(50)]),
        );
        let first = MODULE.open(&Candidate::account(at), &chain).unwrap();
        let told = said(&*first, &chain, &clock);
        assert_eq!(opened_again(&first, at, &chain, &clock), Ok(told.clone()));
        // The account written since, one way at a time: a swap's numbers,
        // the fee, the kind of pool, its mints. Each changes what the pool
        // says, and the pool opened again says what one opened from
        // nothing does.
        let state = PoolState::decode(&chain.held[&at].data).unwrap();
        let written = [
            (
                "the price and what it tracks",
                chain
                    .clone()
                    .patched(&at, 456, &(state.sqrt_price / 100 * 99).to_le_bytes())
                    .patched(&at, 680, &(state.token_a_amount / 2).to_le_bytes())
                    .patched(&at, 688, &(state.token_b_amount / 2).to_le_bytes()),
            ),
            (
                "the base fee",
                chain.clone().patched(&at, 8, &123_456_789u64.to_le_bytes()),
            ),
            (
                "the other fee mode",
                chain
                    .clone()
                    .patched(&at, 484, &[u8::from(state.collect_fee_mode == 0)]),
            ),
            ("disabled", chain.clone().patched(&at, 481, &[1])),
            (
                "another token a",
                chain.clone().patched(&at, 168, another_mint.as_ref()),
            ),
            (
                "another token b",
                chain.clone().patched(&at, 200, another_mint.as_ref()),
            ),
            ("other vaults", chain.clone().patched(&at, 232, &[0xD4; 64])),
        ];
        for (how, written) in &written {
            let now = opened_again(&first, at, written, &clock)
                .unwrap_or_else(|refusal| panic!("{name}, {how}: {refusal}"));
            assert_ne!(
                now,
                said(&*first, written, &clock),
                "{name}, {how}: nothing changed"
            );
            // The pool it was opened from still answers its own state.
            assert_eq!(said(&*first, &chain, &clock), told, "{name}, {how}");
        }
        // Opened again from a pool that was opened again, back at the
        // first state: nothing of the state between is left.
        let second = first.reopen(&written[4].1).unwrap().unwrap();
        assert_eq!(opened_again(&second, at, &chain, &clock), Ok(told.clone()));

        // A refusal for a refusal.
        let refused = |chain: Chain| opened_again(&first, at, &chain, &clock).err();
        assert!(matches!(
            refused(chain.clone().owned_by(&at, TOKEN_PROGRAM)),
            Some(Refusal::Degenerate(_))
        ));
        assert_eq!(
            refused(chain.clone().without(&at)),
            Some(Refusal::NotHeld(at))
        );
        assert_eq!(
            refused(chain.clone().knowing_absent(at)),
            Some(Refusal::Absent(at))
        );
        assert_eq!(
            refused(chain.clone().with(at, PROGRAM, &[0; 1_112])),
            Some(Refusal::Degenerate("the account is not a pool"))
        );
        assert_eq!(
            refused(chain.clone().patched(&at, 484, &[9])),
            Some(Refusal::Unsupported(
                "a kind of pool this module does not know"
            ))
        );
        for missing in [recorded.a, recorded.b] {
            assert_eq!(
                refused(chain.clone().without(&missing)),
                Some(Refusal::NotHeld(missing)),
                "{name}"
            );
        }
        assert_eq!(
            refused(chain.clone().owned_by(&recorded.b, SYSTEM_PROGRAM)),
            Some(Refusal::Degenerate("the mint is not a token program's"))
        );
        assert_eq!(refused(chain.clone()), None);
    }
}

/// **A quote reads no account but a mint that can come to stop or tax a
/// transfer.** A pool whose two mints are plain is quoted from what it
/// held when it was opened; one such mint is one read, and two are two,
/// the mint that goes in first. What the pool lists is its two mints:
/// what its quotes ask for, and what its legs' numbers are read off when
/// it is opened. Opening a pool, from nothing or again, reads its account
/// and its two mints, and a leg reads nothing.
#[test]
fn a_quote_reads_only_the_mints_that_can_stop_a_transfer() {
    let recorded = case("only-b");
    let (at, clock) = (recorded.key, recorded.clock);
    let plain = mint_with(&[(18, vec![0; 64])]);
    let stoppable = mint_with(&[pausable(false)]);
    let taxed = mint_with(&[transfer_fee(100)]);
    let with = |a: &[u8], b: &[u8]| {
        recorded
            .chain
            .clone()
            .with(recorded.a, TOKEN_2022_PROGRAM, a)
            .with(recorded.b, TOKEN_2022_PROGRAM, b)
    };
    let mut counts = Vec::new();
    for (name, chain, asked) in [
        ("as recorded", recorded.chain.clone(), vec![]),
        ("two plain Token-2022 mints", with(&plain, &plain), vec![]),
        (
            "token a can be paused",
            with(&stoppable, &plain),
            vec![recorded.a],
        ),
        (
            "token b withholds a fee",
            with(&plain, &taxed),
            vec![recorded.b],
        ),
        (
            "both can stop or tax",
            with(&taxed, &stoppable),
            vec![recorded.a, recorded.b],
        ),
    ] {
        MODULE.open(&Candidate::account(at), &chain).unwrap();
        assert_eq!(
            chain.asked(),
            [at, recorded.a, recorded.b],
            "{name}: opened"
        );
        let pool = open(&chain, at);
        pool.reopen(&chain).unwrap().unwrap();
        assert_eq!(
            chain.asked(),
            [at, recorded.a, recorded.b],
            "{name}: opened again"
        );
        for input in [recorded.a, recorded.b] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                ask(&*pool, &chain, &clock, input, 1_000_000, mode)
                    .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
                let mut in_order = asked.clone();
                if input == recorded.b {
                    in_order.reverse();
                }
                assert_eq!(chain.asked(), in_order, "{name}: {input}, {mode:?}");
            }
            assert_eq!(
                pool.reads(&input, Walk::WIDEST, &chain),
                [recorded.a, recorded.b],
                "{name}"
            );
            pool.leg(&request(&*pool, input, 1_000_000, 1_000), &chain, &clock)
                .unwrap();
            assert!(chain.asked().is_empty(), "{name}: a leg");
        }
        counts.push(asked.len());
    }
    assert_eq!(counts, [0, 0, 1, 1, 2]);
}

/// **A pool worked out answers as it reads, and reads nothing**
/// ([`check::worked_out`]): on every recorded case, and with its mints
/// under Token-2022, plain, that can be paused, paused, taxed, or calling a
/// program, either side.
#[test]
fn a_pool_worked_out_answers_as_it_reads_and_reads_nothing() {
    let mints = [
        mint_with(&[]),
        mint_with(&[pausable(false)]),
        mint_with(&[pausable(true)]),
        mint_with(&[transfer_fee(250)]),
        mint_with(&[hook(5)]),
    ];
    let amounts = [1, 1_000_000, 3_000_000_000];
    let mut priced = 0;
    for (name, ..) in POOLS {
        let recorded = case(name);
        let (at, clock) = (recorded.key, recorded.clock);
        let mut chains = vec![recorded.chain.clone()];
        if *name == "only-b" {
            for a in &mints {
                for b in &mints {
                    chains.push(
                        recorded
                            .chain
                            .clone()
                            .with(recorded.a, TOKEN_2022_PROGRAM, a)
                            .with(recorded.b, TOKEN_2022_PROGRAM, b),
                    );
                }
            }
        }
        for chain in &chains {
            let pool = open(chain, at);
            let held = check::worked_out(&*pool, &amounts, chain, &clock)
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            priced += held.priced;
        }
    }
    assert!(priced > 1_000, "{priced}");
}

/// **A pool derives no address.** Its account names its vaults, and the
/// program's two fixed accounts are constants: opening one, quoting it,
/// listing its reads and opening it again derive nothing. A leg derives
/// the wallets' two token accounts, each time it is built, and nothing
/// else.
#[test]
fn a_pool_derives_no_address_and_a_leg_the_wallets_two() {
    use dad_token::pda::count::derived;
    for name in [
        "only-b",
        "compounding-dynamic",
        "transfer-fee",
        "schedule-exponential-slot",
    ] {
        let recorded = case(name);
        let (chain, at, clock) = (&recorded.chain, recorded.key, recorded.clock);
        let mut before = derived();
        let mut since = || {
            let now = derived();
            let delta = now - before;
            before = now;
            delta
        };
        let first = MODULE.open(&Candidate::account(at), chain).unwrap();
        assert_eq!(since(), 0, "{name}: opened");
        let quotes = |pool: &dyn Pool| -> Vec<Result<Quoted, Refusal>> {
            [recorded.a, recorded.b]
                .into_iter()
                .flat_map(|input| {
                    [Mode::ExactIn, Mode::ExactOut]
                        .map(|mode| ask(pool, chain, &clock, input, 5_000_000, mode))
                })
                .collect()
        };
        let told = quotes(&*first);
        assert!(told.iter().any(Result::is_ok), "{name}");
        for input in [recorded.a, recorded.b] {
            first.reads(&input, Walk::WIDEST, chain);
        }
        let typed = DammV2Pool::at(at, chain).unwrap();
        typed.tracked_reserves().unwrap();
        typed.fee_bps(&recorded.a, &clock).unwrap();
        assert_eq!(since(), 0, "{name}: quoted and read");
        // Opened again, twice over.
        let again = first.reopen(chain).unwrap().unwrap();
        let again = again.reopen(chain).unwrap().unwrap();
        assert_eq!(quotes(&*again), told, "{name}");
        // At another state, and refused.
        first
            .reopen(&chain.clone().patched(&at, 8, &7_000_000u64.to_le_bytes()))
            .unwrap()
            .unwrap();
        assert!(first
            .reopen(&chain.clone().without(&recorded.a))
            .unwrap()
            .is_err());
        assert_eq!(since(), 0, "{name}: opened again");
        // A leg: the trader's token account of the input and the
        // recipient's of the output.
        for input in [recorded.a, recorded.b] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let req = LegReq {
                    mode,
                    recipient: OTHER_WALLET,
                    ..request(&*first, input, 1_000_000, 1_000)
                };
                again.leg(&req, chain, &clock).unwrap();
                assert_eq!(since(), 2, "{name}: a leg");
            }
        }
        // A leg that is declined derives nothing.
        let odd = LegReq {
            input: key(9),
            ..request(&*first, recorded.a, 1_000_000, 1_000)
        };
        assert!(again.leg(&odd, chain, &clock).is_err());
        assert_eq!(since(), 0, "{name}: declined");
    }
}

/// **The power of an exponential schedule is taken by squaring**, one bit
/// of the exponent at a time, as the program takes it: the truncations
/// fall in its order. A cliff of 564,144,099 over 10⁹, 1% off a period,
/// at its three hundredth period, is 27,666,131; by repeated
/// multiplication it would be 27,666,130. The bench holds the program to
/// the first (`an_exponential_schedule_is_the_programs_power_to_the_atom`
/// in `conformance/tests/meteora_damm_v2.rs`).
#[test]
fn the_power_of_a_schedule_is_taken_by_squaring() {
    assert_eq!(
        price::scheduled_fee(564_144_099, 300, 100, 300, true),
        Some(27_666_131)
    );
    // The other order of the truncations, on the same numbers.
    let base = (1u128 << 64) - (100u128 << 64) / 10_000;
    let mut repeated = 1u128 << 64;
    for _ in 0..300 {
        repeated = (repeated * base) >> 64;
    }
    assert_eq!((repeated * 564_144_099) >> 64, 27_666_130);
}

// --- the spot price ------------------------------------------------------------------

/// The amounts a pool is asked for at its spot rate: from an atom to more
/// than a balance holds twice.
const SPOT_LADDER: [u64; 11] = [
    1,
    7,
    1_000,
    123_457,
    1_000_000,
    10_000_000,
    1_000_000_000,
    50_000_000_000,
    500_000_000_000,
    7_000_000_000_000_000,
    u64::MAX / 2 + 1,
];

fn at_spot(
    pool: &dyn Pool,
    chain: &Chain,
    clock: &Clock,
    input: Address,
    amount: u64,
    mode: Mode,
) -> Result<u64, Refusal> {
    pool.at_spot(&Query {
        accounts: chain,
        clock,
        input,
        amount,
        mode,
        walk: Walk::WIDEST,
    })
}

/// `TransferFeeConfig` at `bps` with a ceiling of `maximum` atoms on the
/// fee, in both of its schedules.
fn capped_transfer_fee(bps: u16, maximum: u64) -> (u16, Vec<u8>) {
    let mut v = vec![0u8; 72];
    for _ in 0..2 {
        v.extend_from_slice(&0u64.to_le_bytes());
        v.extend_from_slice(&maximum.to_le_bytes());
        v.extend_from_slice(&bps.to_le_bytes());
    }
    (1, v)
}

/// What the mint of `key` withholds on a transfer at `epoch`, in basis
/// points, as the chain holds it: nothing for a mint of the token program,
/// or without the extension, or whose schedule withholds nothing.
fn withheld(chain: &Chain, key: &Address, epoch: u64) -> u128 {
    let mint = &chain.held[key];
    if mint.owner != TOKEN_2022_PROGRAM {
        return 0;
    }
    dad_token::mint::transfer_fee_config(&mint.data)
        .unwrap()
        .map(|fee| *fee.active(epoch))
        .filter(|schedule| schedule.charges())
        .map_or(0, |schedule| u128::from(schedule.transfer_fee_basis_points))
}

/// What a transfer of the mint of `key` leaves of an amount sent at
/// `epoch`, as the chain holds the mint and as the token program charges
/// it: all of it for a mint of the token program or without the
/// extension, nothing where the program has no fee for the amount.
fn left_of(chain: &Chain, key: &Address, epoch: u64) -> impl Fn(u64) -> u64 {
    let mint = &chain.held[key];
    let fee = if mint.owner == TOKEN_2022_PROGRAM {
        dad_token::mint::transfer_fee_config(&mint.data).unwrap()
    } else {
        None
    };
    move |sent| match &fee {
        Some(fee) => fee.after_fee_at(sent, Some(epoch)).unwrap_or(0),
        None => sent,
    }
}

/// **The pool held to the contract's page** on a ladder, between the
/// amounts it moves where one of its mints withholds
/// ([`check::spot_net`], given what each mint leaves of a transfer), and
/// between the trader's where none does ([`check::spot`]).
fn spot_held(
    pool: &dyn Pool,
    (input, output): (&Address, &Address),
    chain: &Chain,
    clock: &Clock,
) -> Result<check::SpotHeld, String> {
    let (arrives, received) = (
        left_of(chain, input, clock.epoch),
        left_of(chain, output, clock.epoch),
    );
    let plain = withheld(chain, input, clock.epoch) + withheld(chain, output, clock.epoch) == 0;
    let kept = check::Kept {
        input: &arrives,
        output: &received,
    };
    check::spot_net(
        pool,
        input,
        &SPOT_LADDER,
        Walk::WIDEST,
        chain,
        clock,
        (!plain).then_some(&kept),
    )
}

/// **What an amount is worth before a swap moves the pool is the pool's
/// price, the fee a swap is charged at the clock and what its mints
/// withhold of that amount**, on every recorded pool, each way: the
/// ladder is held to the contract's page ([`spot_held`]), and each answer
/// is held to the rate worked here by another road, in whole numbers,
/// from what the pool tells of itself ([`DammV2Pool::tracked_reserves`],
/// [`DammV2Pool::fee_numerator`]) and what its mints say: of the amount
/// sent, what its mint leaves; of that, the square of `√P` over 2¹²⁸ on a
/// position or the amounts tracked on a constant product, and
/// `(10⁹ − fee) / 10⁹`, rounded up once; and of that, what the other mint
/// leaves. Two of the recorded pools have a mint that withholds, at 1 %
/// and at 3 %.
#[test]
fn the_spot_answer_is_the_price_and_the_fee_of_every_recorded_pool() {
    use dad_num::U256;
    const Q64: u128 = 1 << 64;
    let mut total = check::SpotHeld::default();
    let (mut worked, mut positions, mut products, mut taxed) = (0, 0, 0, 0);
    for (name, ..) in POOLS {
        let recorded = case(name);
        let (chain, clock) = (&recorded.chain, recorded.clock);
        let pool = open(chain, recorded.key);
        let typed = DammV2Pool::at(recorded.key, chain).unwrap();
        for (input, output, a_to_b) in [
            (recorded.a, recorded.b, true),
            (recorded.b, recorded.a, false),
        ] {
            let held = spot_held(&*pool, (&input, &output), chain, &clock)
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            assert_eq!((held.answered, held.refused), (11, 0), "{name}");
            total.quoted += held.quoted;
            total.pinned += held.pinned;
            total.pointed += held.pointed;
            let fee = typed.fee_numerator(&input, &clock).unwrap().unwrap();
            let (transfer_in, transfer_out) = (
                withheld(chain, &input, clock.epoch),
                withheld(chain, &output, clock.epoch),
            );
            taxed += u32::from(transfer_in + transfer_out != 0);
            let (arrives, received) = (
                left_of(chain, &input, clock.epoch),
                left_of(chain, &output, clock.epoch),
            );
            let kept = u128::from(price::FEE_DENOMINATOR - fee);
            let whole = u128::from(price::FEE_DENOMINATOR);
            let tracked = typed.tracked_reserves().unwrap();
            // The rate as one whole number over another.
            let (over, under) = match tracked.curve {
                Curve::Concentrated { sqrt_price, .. } if a_to_b => {
                    positions += 1;
                    ((sqrt_price, sqrt_price), (Q64, Q64))
                }
                Curve::Concentrated { sqrt_price, .. } => {
                    positions += 1;
                    ((Q64, Q64), (sqrt_price, sqrt_price))
                }
                Curve::Compounding { a, b } => {
                    products += 1;
                    let (reserve_in, reserve_out) = if a_to_b { (a, b) } else { (b, a) };
                    ((u128::from(reserve_out), 1), (u128::from(reserve_in), 1))
                }
            };
            for amount in [1_000u64, 1_000_000, 1_000_000_000] {
                let worth = at_spot(&*pool, chain, &clock, input, amount, Mode::ExactIn).unwrap();
                if worth == u64::MAX {
                    continue;
                }
                // What arrives of the amount, at the rate: the pool
                // sends the least whole number that is no less, worked
                // in 256 bits where it fits; and what is left of that is
                // the answer.
                let arrived = u128::from(arrives(amount));
                let (Some(exact), Some(one)) = (
                    U256::mul3(arrived * kept, over.0, over.1),
                    U256::mul3(whole, under.0, under.1),
                ) else {
                    continue;
                };
                let sent = exact
                    .div_round(&one, true)
                    .and_then(|sent| sent.try_u128())
                    .and_then(|sent| u64::try_from(sent).ok())
                    .unwrap();
                assert_eq!(
                    worth,
                    received(sent),
                    "{name}: {amount} of {input}: {arrived} arrive and the pool sends {sent} at \
                     a fee of {fee}"
                );
                worked += 1;
            }
        }
    }
    assert_eq!(
        (
            total.quoted,
            total.pinned,
            total.pointed,
            worked,
            positions,
            products,
            taxed
        ),
        (274, 259, 38, 96, 26, 6, 4),
        "quotes held, pinned quotes held, amounts whose quotes pointed to the answer; answers \
         worked by hand, on positions and on constant products; ways across a mint that withholds"
    );
}

/// **A small swap is paid the spot rate**: a millionth of what the pool
/// holds of the token that goes in at its price (`L / √P` of token a,
/// `L · √P / 2¹²⁸` of token b, or what a constant product tracks) is
/// quoted the spot answer less a millionth of it and the atoms of a swap,
/// and no less. The atoms: what an atom of the input is worth, what a
/// unit of `√P` is worth in the output, and two of the output; and where
/// a mint withholds on a transfer, an atom more of the side it is on.
#[test]
fn a_swap_small_against_the_pool_is_paid_the_spot_rate() {
    use dad_num::U256;
    let mut met = 0;
    for (name, ..) in POOLS {
        let recorded = case(name);
        let (chain, clock) = (&recorded.chain, recorded.clock);
        let pool = open(chain, recorded.key);
        let tracked = DammV2Pool::at(recorded.key, chain)
            .unwrap()
            .tracked_reserves()
            .unwrap();
        for (input, a_to_b) in [(recorded.a, true), (recorded.b, false)] {
            let ceil = |n: U256, d: U256| {
                n.div_round(&d, true)
                    .and_then(|q| q.try_u128())
                    .unwrap_or(u128::MAX)
            };
            let (held_in, atom, unit) = match tracked.curve {
                Curve::Concentrated {
                    sqrt_price,
                    liquidity,
                    ..
                } => {
                    let square = U256::mul(sqrt_price, sqrt_price);
                    let one = U256::from_parts(1, 0);
                    if a_to_b {
                        (liquidity / sqrt_price, ceil(square, one), 1)
                    } else {
                        (
                            U256::mul(liquidity, sqrt_price).parts().0,
                            ceil(one, square),
                            ceil(U256::from(liquidity), square),
                        )
                    }
                }
                Curve::Compounding { a, b } => {
                    let (reserve_in, reserve_out) = if a_to_b { (a, b) } else { (b, a) };
                    (
                        u128::from(reserve_in),
                        u128::from(reserve_out.div_ceil(reserve_in)),
                        0,
                    )
                }
            };
            let Ok(amount) = u64::try_from(held_in / 1_000_000) else {
                continue;
            };
            if amount < 1_000 {
                continue;
            }
            let Ok(quoted) = ask(&*pool, chain, &clock, input, amount, Mode::ExactIn) else {
                continue;
            };
            let worth = at_spot(&*pool, chain, &clock, input, amount, Mode::ExactIn).unwrap();
            let output = if a_to_b { recorded.b } else { recorded.a };
            let taxed_in = u128::from(withheld(chain, &input, clock.epoch) != 0);
            let taxed_out = u128::from(withheld(chain, &output, clock.epoch) != 0);
            let atoms = atom * (1 + taxed_in) + unit + 2 + taxed_out;
            let bound = u128::from(worth.div_ceil(1_000_000)) + atoms;
            assert!(
                quoted.amount <= worth && u128::from(worth - quoted.amount) <= bound,
                "{name}: {amount} of {input} is quoted {} and worth {worth}, past {bound}",
                quoted.amount
            );
            met += 1;
        }
    }
    assert_eq!(met, 28, "the swaps a pool was deep enough for");
}

/// **What a mint withholds on a transfer is taken as it is charged at the
/// amount, on the way in and on the way out, its maximum with it.** On
/// the recorded pool with each mint in turn written to withhold:
///
/// - **nothing** (a rate of nothing, a maximum of nothing): the answer is
///   the pool's;
/// - **1 %, no maximum**: what an amount is worth is the pool's answer for
///   what arrives of it, less what the mint withholds of that; the ladder
///   is held to the contract's page between the amounts the pool moves,
///   and a quote comes within two parts in ten thousand of its answer;
/// - **1 % up to 1,000 atoms**: the same, with the fee as it is past its
///   maximum. A swap whose transfer is far past the 100,000 atoms the
///   maximum is reached at is paid no more than its answer, as every
///   swap is: taken at its basis points alone the fee would have put the
///   answer under the swap;
/// - **all of a transfer, up to 1,000 atoms**: nothing arrives of a
///   thousand atoms, which are worth nothing, and past them an amount is
///   worth what the pool pays for the rest. A swap is quoted there, and
///   paid no more than the answer;
/// - **all of a transfer, with no maximum**: nothing ever arrives, and
///   there is no rate, as there is no quote.
#[test]
fn what_a_mint_withholds_is_taken_at_the_amount_with_its_maximum() {
    let recorded = case("only-b");
    let (at, clock) = (recorded.key, recorded.clock);
    let plain = mint_with(&[(18, vec![0; 64])]);
    let with = |a: &[u8], b: &[u8]| {
        recorded
            .chain
            .clone()
            .with(recorded.a, TOKEN_2022_PROGRAM, a)
            .with(recorded.b, TOKEN_2022_PROGRAM, b)
    };
    let untaxed = with(&plain, &plain);
    let pools_own = open(&untaxed, at);
    let amounts = [
        1u64,
        100,
        1_000,
        99_000,
        100_001,
        10_000_000,
        1_000_000_000,
        u64::MAX / 2 + 1,
    ];
    let (mut worked, mut cut, mut quoted_under, mut spared) = (0, 0, 0, 0);
    let mut nothing_trades = 0;
    for taxed_mint in [recorded.a, recorded.b] {
        let on = |mint: Vec<u8>| {
            if taxed_mint == recorded.a {
                with(&mint, &plain)
            } else {
                with(&plain, &mint)
            }
        };
        // Nothing withheld: the pool's own answer.
        for free in [
            mint_with(&[transfer_fee(0)]),
            mint_with(&[capped_transfer_fee(100, 0)]),
        ] {
            let chain = on(free);
            let pool = open(&chain, at);
            for input in [recorded.a, recorded.b] {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    assert_eq!(
                        at_spot(&*pool, &chain, &clock, input, 1_000_000_000, mode),
                        at_spot(&*pools_own, &untaxed, &clock, input, 1_000_000_000, mode)
                    );
                }
            }
        }
        // A fee with no maximum, one with a maximum, and all of a
        // transfer up to a maximum.
        for (what, bps, mint) in [
            ("1 %", 100u128, mint_with(&[transfer_fee(100)])),
            (
                "1 % up to 1,000",
                100,
                mint_with(&[capped_transfer_fee(100, 1_000)]),
            ),
            (
                "all up to 1,000",
                10_000,
                mint_with(&[capped_transfer_fee(10_000, 1_000)]),
            ),
        ] {
            let chain = on(mint);
            let pool = open(&chain, at);
            for (input, output) in [(recorded.a, recorded.b), (recorded.b, recorded.a)] {
                let (arrives, received) = (
                    left_of(&chain, &input, clock.epoch),
                    left_of(&chain, &output, clock.epoch),
                );
                let own = |amount: u64, mode: Mode| {
                    at_spot(&*pools_own, &untaxed, &clock, input, amount, mode).unwrap()
                };
                for amount in amounts {
                    // Worth: what arrives, at the pool's rate, less what
                    // the other mint withholds of it.
                    let worth =
                        at_spot(&*pool, &chain, &clock, input, amount, Mode::ExactIn).unwrap();
                    let arrived = arrives(amount);
                    // What the pool would send past a u64 stays the most
                    // one holds: that much at least, whatever is withheld.
                    let by_hand = match arrived {
                        0 => 0,
                        _ => match own(arrived, Mode::ExactIn) {
                            u64::MAX => u64::MAX,
                            sent => received(sent),
                        },
                    };
                    assert_eq!(worth, by_hand, "{what}: {amount} of {input}");
                    worked += 1;
                    cut += u32::from(worth == u64::MAX);
                    // No swap is paid more, whatever the maximum spares.
                    if let Ok(paid) = ask(&*pool, &chain, &clock, input, amount, Mode::ExactIn) {
                        assert!(
                            paid.amount <= worth,
                            "{what}: {amount}: {} {worth}",
                            paid.amount
                        );
                        quoted_under += 1;
                        // At its basis points alone the fee would have
                        // put the answer under the swap, past the
                        // maximum.
                        let at_no_size = u128::from(own(amount, Mode::ExactIn)) * (10_000 - bps);
                        if what != "1 %" && u128::from(paid.amount) * 10_000 > at_no_size {
                            spared += 1;
                        }
                    }
                }
                // Cost: the least sent that leaves the pool what the
                // least it can send for the amount costs it.
                let cost =
                    at_spot(&*pool, &chain, &clock, input, 1_000_000, Mode::ExactOut).unwrap();
                let sent = (1_000_000..)
                    .find(|sent| received(*sent) >= 1_000_000)
                    .unwrap();
                let takes = own(sent, Mode::ExactOut);
                assert!(arrives(cost) >= takes, "{what}: {cost} {takes}");
                assert!(
                    cost == 0 || arrives(cost - 1) < takes,
                    "{what}: {cost} {takes}"
                );
                // And the ladder, between the amounts the pool moves.
                let held = spot_held(&*pool, (&input, &output), &chain, &clock)
                    .unwrap_or_else(|why| panic!("{what}, {taxed_mint}: {why}"));
                assert_eq!(held.answered, 11, "{what}");
                assert!(
                    what == "all up to 1,000" || held.nearest_ppm.is_some_and(|ppm| ppm <= 200),
                    "{what}: {held:?}"
                );
            }
        }
        // All of a transfer with no maximum: nothing trades across it. (A
        // schedule above that does not read, and its pool does not open.)
        for bps in [10_000] {
            let all = on(mint_with(&[transfer_fee(bps)]));
            let all_pool = open(&all, at);
            for input in [recorded.a, recorded.b] {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    for amount in amounts {
                        assert_eq!(
                            at_spot(&*all_pool, &all, &clock, input, amount, mode),
                            Err(Refusal::NoDepth),
                            "{bps}"
                        );
                    }
                }
                let quoted = ask(
                    &*all_pool,
                    &all,
                    &clock,
                    input,
                    1_000_000_000,
                    Mode::ExactIn,
                );
                assert!(quoted.is_err(), "{bps}");
            }
        }
        // Where nothing trades for the pool's own state (a position with
        // no liquidity), an amount no transfer can carry is not why: the
        // refusal is the one of any amount.
        // The same where the position is there and its range ends at the
        // price, so that nothing trades the way that would leave it.
        let capped = on(mint_with(&[capped_transfer_fee(100, 1_000)]));
        let price = recorded.chain.held[&at].data[456..472].to_vec();
        for state in [
            capped.clone().patched(&at, 360, &[0; 16]),
            capped.clone().patched(&at, 424, &price),
        ] {
            let pool = open(&state, at);
            let mut refused_ways = 0;
            for input in [recorded.a, recorded.b] {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    let refused = at_spot(&*pool, &state, &clock, input, 1_000, mode).err();
                    assert_eq!(
                        at_spot(&*pool, &state, &clock, input, u64::MAX, mode).err(),
                        refused
                    );
                    refused_ways += u32::from(refused.is_some());
                }
            }
            nothing_trades += refused_ways;
        }
    }
    assert_eq!(
        (worked, cut, quoted_under, spared, nothing_trades),
        (96, 6, 62, 26, 12),
        "answers worked by hand, and those past a u64; swaps quoted no more than their answer; \
         of those, swaps paid more than the fee at its basis points alone would have left; ways \
         and modes refused whatever the amount on a pool where nothing trades"
    );
}

/// `TransferFeeConfig` with two schedules and no ceiling on the fee:
/// `older` basis points until `epoch`, `newer` from it on.
fn scheduled_transfer_fee(older: u16, newer: u16, epoch: u64) -> (u16, Vec<u8>) {
    let mut v = vec![0u8; 72];
    for (from, bps) in [(0u64, older), (epoch, newer)] {
        v.extend_from_slice(&from.to_le_bytes());
        v.extend_from_slice(&u64::MAX.to_le_bytes());
        v.extend_from_slice(&bps.to_le_bytes());
    }
    (1, v)
}

/// **The rate takes what a mint withholds under the schedule in force at
/// the clock's epoch**, as a quote does. A mint is written to withhold
/// 1 % until the epoch after the recorded clock's and 3 % from it on. At
/// the recorded clock every amount is worth, and costs, what it does
/// across a mint that withholds 1 %; an epoch later, what it does across
/// one that withholds 3 %; each way, whichever mint it is. At each clock
/// the ladder is held to the contract's page, with a quote within two
/// parts in ten thousand of its answer: a rate from the other schedule
/// would be 2 % off the quotes, over them or under.
#[test]
fn what_a_mint_withholds_is_its_schedule_in_force_at_the_clock() {
    let recorded = case("only-b");
    let (at, clock) = (recorded.key, recorded.clock);
    let later = Clock {
        epoch: clock.epoch + 1,
        ..clock
    };
    let plain = mint_with(&[(18, vec![0; 64])]);
    let (mut same, mut held_at) = (0, 0);
    for taxed_mint in [recorded.a, recorded.b] {
        let on = |mint: Vec<u8>| {
            let (a, b) = if taxed_mint == recorded.a {
                (mint, plain.clone())
            } else {
                (plain.clone(), mint)
            };
            recorded
                .chain
                .clone()
                .with(recorded.a, TOKEN_2022_PROGRAM, &a)
                .with(recorded.b, TOKEN_2022_PROGRAM, &b)
        };
        let scheduled = on(mint_with(&[scheduled_transfer_fee(100, 300, later.epoch)]));
        let one = on(mint_with(&[transfer_fee(100)]));
        let three = on(mint_with(&[transfer_fee(300)]));
        let pool = open(&scheduled, at);
        let (at_one, at_three) = (open(&one, at), open(&three, at));
        for input in [recorded.a, recorded.b] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                for amount in SPOT_LADDER {
                    let now = at_spot(&*pool, &scheduled, &clock, input, amount, mode);
                    let then = at_spot(&*pool, &scheduled, &later, input, amount, mode);
                    assert!(now.is_ok() && then.is_ok(), "{amount}: {now:?} {then:?}");
                    assert_eq!(
                        now,
                        at_spot(&*at_one, &one, &clock, input, amount, mode),
                        "{amount} of {input}, {mode:?}, before the epoch"
                    );
                    assert_eq!(
                        then,
                        at_spot(&*at_three, &three, &later, input, amount, mode),
                        "{amount} of {input}, {mode:?}, from the epoch on"
                    );
                    same += u32::from(now == then);
                }
            }
            for when in [&clock, &later] {
                let output = if input == recorded.a {
                    recorded.b
                } else {
                    recorded.a
                };
                let held = spot_held(&*pool, (&input, &output), &scheduled, when)
                    .unwrap_or_else(|why| panic!("{taxed_mint}, epoch {}: {why}", when.epoch));
                assert_eq!(held.answered, 11);
                assert!(held.nearest_ppm.is_some_and(|ppm| ppm <= 200), "{held:?}");
                held_at += 1;
            }
        }
    }
    // Of the 88 answers, the two schedules share 20: the amounts of
    // which either withholds one atom or all (1 and 7 atoms), the amounts
    // worth an atom or two or costing one or none at either rate (1,000
    // atoms the way token a is the cheap side), and the largest amount
    // where it is worth or costs more than a u64 holds. They were 16
    // while the fee was taken at its basis points: a fee as it is charged
    // is a whole atom of a few.
    assert_eq!(
        (held_at, same),
        (8, 20),
        "ladders held at a clock, and answers the two schedules share"
    );
}

/// **The spot answer is refused as a quote is, for what is wrong first**,
/// and reads what a quote reads: each mint that can come to stop or tax a
/// transfer, the input's first, and nothing on a pool of two plain mints.
#[test]
fn the_spot_answer_is_refused_as_a_quote_is() {
    use dad_token::pda::count::derived;
    let recorded = case("only-b");
    let (chain, at, clock) = (recorded.chain.clone(), recorded.key, recorded.clock);
    let before = derived();
    // The same refusal, either way and in either mode.
    let same = |held: &Chain, clock: &Clock, amount: u64, what: &str| {
        let pool = open(held, at);
        for input in [recorded.a, recorded.b, key(9)] {
            let refusal = ask(&*pool, held, clock, input, amount, Mode::ExactIn)
                .err()
                .unwrap_or_else(|| panic!("{what}: quoted"));
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                assert_eq!(
                    at_spot(&*pool, held, clock, input, amount, mode),
                    Err(refusal.clone()),
                    "{what}: {input}, {mode:?}"
                );
            }
        }
    };
    same(&chain, &clock, 0, "zero");
    let by_slot = chain.held[&at].data[480] == 0;
    let now = if by_slot {
        clock.slot
    } else {
        clock.unix_timestamp as u64
    };
    for status in [1u8, 2, 3, 255] {
        same(
            &chain.clone().patched(&at, 481, &[status]),
            &clock,
            1_000_000,
            "disabled",
        );
    }
    same(
        &chain.clone().patched(&at, 472, &(now + 1).to_le_bytes()),
        &clock,
        1_000_000,
        "not open yet",
    );
    // A position with no liquidity, or no price.
    for (byte, len) in [(360, 16), (456, 16)] {
        same(
            &chain.clone().patched(&at, byte, &vec![0; len]),
            &clock,
            1_000_000,
            "no position",
        );
    }
    // A clock before 1970, on a pool that counts in seconds.
    let seconds = case("schedule-linear-time");
    let long_ago = Clock {
        unix_timestamp: -1,
        ..seconds.clock
    };
    let pool = open(&seconds.chain, seconds.key);
    for input in [seconds.a, seconds.b] {
        assert_eq!(
            at_spot(
                &*pool,
                &seconds.chain,
                &long_ago,
                input,
                1_000,
                Mode::ExactOut
            ),
            Err(Refusal::Degenerate("a clock before 1970"))
        );
    }
    // Inside the rate limiter's window a swap that gives token b has no
    // quote and no rate: its fee is a function of its size that the
    // module does not compute. One that gives token a has both.
    let limited = case("rate-limiter");
    let now = limited.clock.unix_timestamp as u64;
    let inside = limited
        .chain
        .clone()
        .patched(&limited.key, 472, &now.to_le_bytes());
    let pool = open(&inside, limited.key);
    let window = Refusal::Unsupported("a swap inside the rate limiter's window");
    assert_eq!(
        ask(
            &*pool,
            &inside,
            &limited.clock,
            limited.b,
            1_000,
            Mode::ExactIn
        ),
        Err(window.clone())
    );
    for mode in [Mode::ExactIn, Mode::ExactOut] {
        assert_eq!(
            at_spot(&*pool, &inside, &limited.clock, limited.b, 1_000, mode),
            Err(window.clone())
        );
        assert!(at_spot(&*pool, &inside, &limited.clock, limited.a, 1_000, mode).is_ok());
    }
    let held = check::spot(
        &*pool,
        &limited.b,
        &SPOT_LADDER,
        Walk::WIDEST,
        &inside,
        &limited.clock,
    )
    .unwrap();
    assert_eq!((held.answered, held.refused), (0, 11));
    // The mints: not held, another program's, paused, calling a program.
    let plain = mint_with(&[(18, vec![0; 64])]);
    let quiet = mint_with(&[pausable(false)]);
    let watched = chain
        .clone()
        .with(recorded.a, TOKEN_2022_PROGRAM, &quiet)
        .with(recorded.b, TOKEN_2022_PROGRAM, &quiet);
    let pool = open(&watched, at);
    for (what, broken) in [
        ("a mint not held", watched.clone().without(&recorded.a)),
        ("a mint absent", watched.clone().knowing_absent(recorded.b)),
        (
            "a mint another program's",
            watched.clone().owned_by(&recorded.a, TOKEN_PROGRAM),
        ),
        (
            "a mint paused",
            watched.clone().with(
                recorded.b,
                TOKEN_2022_PROGRAM,
                &mint_with(&[pausable(true)]),
            ),
        ),
        (
            "a mint that calls a program",
            watched
                .clone()
                .with(recorded.a, TOKEN_2022_PROGRAM, &mint_with(&[hook(7)])),
        ),
    ] {
        for input in [recorded.a, recorded.b] {
            let refusal = ask(&*pool, &broken, &clock, input, 1_000_000, Mode::ExactIn)
                .err()
                .unwrap_or_else(|| panic!("{what}: quoted"));
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                assert_eq!(
                    at_spot(&*pool, &broken, &clock, input, 1_000_000, mode),
                    Err(refusal.clone()),
                    "{what}: {input}, {mode:?}"
                );
            }
        }
    }
    // What it reads: what the quote of that direction reads, in its
    // order; nothing on two plain mints; and no address is derived.
    for (held, reads) in [
        (&chain, vec![]),
        (
            &chain
                .clone()
                .with(recorded.a, TOKEN_2022_PROGRAM, &plain)
                .with(recorded.b, TOKEN_2022_PROGRAM, &quiet),
            vec![recorded.b],
        ),
        (&watched, vec![recorded.a, recorded.b]),
    ] {
        let pool = open(held, at);
        for input in [recorded.a, recorded.b] {
            held.asked();
            ask(&*pool, held, &clock, input, 1_000_000, Mode::ExactIn).unwrap();
            let read = held.asked();
            let mut in_order = reads.clone();
            if input == recorded.b {
                in_order.reverse();
            }
            assert_eq!(read, in_order);
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                for amount in [1, 1_000_000, u64::MAX] {
                    at_spot(&*pool, held, &clock, input, amount, mode).unwrap();
                    assert_eq!(held.asked(), read, "{input}, {mode:?}");
                }
            }
        }
    }
    assert_eq!(derived(), before);
    // An amount the pool cannot fill, and one too small to be paid an
    // atom, have the rate all the same.
    let pool = open(&chain, at);
    for amount in [1, u64::MAX] {
        assert_eq!(
            ask(&*pool, &chain, &clock, recorded.a, amount, Mode::ExactIn),
            Err(Refusal::NoDepth)
        );
        assert!(at_spot(&*pool, &chain, &clock, recorded.a, amount, Mode::ExactIn).is_ok());
    }
}
