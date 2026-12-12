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
use dad_token::pda;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, Image, Inverse, Kind, Leg,
    LegReq, Mode, PinsOutput, Pool, Query, Quoted, Refusal, Registry, Role, SignerBound, Venue,
    VenueId, Walk,
};
use dad_venue_raydium_v4::accounts::AmmInfo;
use dad_venue_raydium_v4::price::Fee;
use dad_venue_raydium_v4::program::{self, AUTHORITY, PROGRAM};
use dad_venue_raydium_v4::{Reserves, V4Pool, MODULE};

/// A vault of a recorded pool: its address and its bytes.
type Vault = (&'static str, &'static [u8]);
/// A recorded pool: a name, its address, its bytes, its coin vault and its
/// pc vault, and the clock they were read at.
type Recorded = (
    &'static str,
    &'static str,
    &'static [u8],
    Vault,
    Vault,
    (u64, i64, u64),
);
const POOLS: &[Recorded] = &include!("data/cases.in");

/// What the program answered: what it paid or took and the fee, or the
/// label of the module's refusal.
type Answer = Result<(u64, u64), &'static str>;
/// A swap the program ran in the conformance bench (`data/swaps.in`).
type Swap = (
    &'static str,
    &'static [(u8, usize, &'static [u8])],
    i64,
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

/// A recorded pool, as the chain held all a swap reads of it: the chain,
/// the pool's address, its two vaults and its two mints.
struct Case {
    chain: Chain,
    key: Address,
    state: AmmInfo,
    /// The clock of the slot it was recorded at.
    clock: Clock,
}

impl Case {
    fn coin(&self) -> Address {
        self.state.coin_mint
    }

    fn pc(&self) -> Address {
        self.state.pc_mint
    }

    /// The account a patch of `data/swaps.in` is written into.
    fn account(&self, which: u8) -> Address {
        match which {
            0 => self.key,
            1 => self.state.coin_vault,
            2 => self.state.pc_vault,
            other => panic!("no account {other}"),
        }
    }
}

fn case(name: &str) -> Case {
    let (_, pool, bytes, coin_vault, pc_vault, (slot, unix_timestamp, epoch)) = POOLS
        .iter()
        .find(|recorded| recorded.0 == name)
        .unwrap_or_else(|| panic!("no recorded pool {name}"));
    let at = |s: &str| s.parse::<Address>().unwrap();
    let state = AmmInfo::decode(bytes).unwrap();
    assert_eq!(
        (state.coin_vault, state.pc_vault),
        (at(coin_vault.0), at(pc_vault.0)),
        "{name}"
    );
    Case {
        chain: Chain::default()
            .with(at(pool), PROGRAM, bytes)
            .with(state.coin_vault, TOKEN_PROGRAM, coin_vault.1)
            .with(state.pc_vault, TOKEN_PROGRAM, pc_vault.1),
        key: at(pool),
        state,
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

fn ata(owner: &Address, mint: &Address) -> Address {
    pda::ata(owner, &TOKEN_PROGRAM, mint).unwrap()
}

/// The balance a token account's bytes state.
fn balance(chain: &Chain, vault: &Address) -> u64 {
    u64::from_le_bytes(chain.held[vault].data[64..72].try_into().unwrap())
}

// --- what the program paid ---------------------------------------------------------

/// **Every swap the program ran in the bench is the module's quote**, on
/// the same accounts at the same clock: what it paid or took and the fee;
/// and where the module had no number there, it has none here for the
/// same reason. The pools are as recorded and with their fees owed, their
/// fee, their status, the time they open at and their vaults written.
#[test]
fn the_programs_answers_are_the_modules_quotes() {
    let (mut numbers, mut refusals) = (0, 0);
    let mut on = HashMap::new();
    for (name, patches, unix_timestamp, coin_in, exact_in, amount, answer) in SWAPS {
        let recorded = case(name);
        let mut chain = recorded.chain.clone();
        for (which, at, bytes) in *patches {
            chain = chain.patched(&recorded.account(*which), *at, bytes);
        }
        let pool = open(&chain, recorded.key);
        let clock = Clock {
            unix_timestamp: *unix_timestamp,
            ..recorded.clock
        };
        let input = if *coin_in {
            recorded.coin()
        } else {
            recorded.pc()
        };
        let mode = if *exact_in {
            Mode::ExactIn
        } else {
            Mode::ExactOut
        };
        let quoted = ask(&*pool, &chain, &clock, input, *amount, mode);
        let what = format!("{name} {patches:?} {unix_timestamp} {input} {amount} {mode:?}");
        match answer {
            Ok((paid, fee)) => {
                assert_eq!(
                    quoted,
                    Ok(Quoted {
                        amount: *paid,
                        fee_amount: *fee,
                        fee_mint: input,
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
    assert_eq!((numbers, refusals), (804, 546));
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
        "RaydiumV4",
        "raydium v4",
        "Raydium-V4",
        "Raydium AMM v4",
        "raydium amm",
        "ammv4",
        "v4",
        "Raydium",
    ] {
        assert!(registry.by_name(spelling).is_some(), "{spelling}");
    }
    // `Raydium` alone names this venue, as requests have always meant
    // it; Raydium's other venues are named by their own.
    assert!(registry.by_name("raydium cpmm").is_none());
    assert!(registry.by_name("raydium clmm").is_none());
    assert!(registry.by_program(&PROGRAM).is_some());
    let recorded = case("sol-usdc");
    let pool = &recorded.chain.held[&recorded.key];
    let role = |owner: &Address, data: &[u8]| registry.roles(owner, data).next().map(|(_, r)| r);
    assert_eq!(role(&PROGRAM, &pool.data), Some(Role::Pool));
    // The program's accounts have no first bytes of their own: a pool is
    // told by its owner and its length. Another program's account of that
    // length, a pool cut short or grown, a vault.
    assert_eq!(role(&TOKEN_PROGRAM, &pool.data), None);
    assert_eq!(role(&PROGRAM, &pool.data[..751]), None);
    assert_eq!(role(&PROGRAM, &[&pool.data[..], &[0]].concat()), None);
    assert_eq!(role(&PROGRAM, &[]), None);
    let vault = &recorded.chain.held[&recorded.state.coin_vault];
    assert_eq!(role(&TOKEN_PROGRAM, &vault.data), None);
}

/// **What the module says of its venue**, spelled out: a registry, a
/// search and an assembler read these and nothing else.
#[test]
fn what_the_module_says_of_its_venue() {
    let info = MODULE.info();
    assert_eq!(info.id, VenueId(2));
    assert_eq!((info.name, info.label), ("RaydiumV4", "Raydium AMM V4"));
    assert_eq!(info.program, PROGRAM);
    assert_eq!(info.image, Image::Upgradeable(1_406_429));
    assert!(info.also_loads.is_empty());
    assert_eq!(info.kind, Kind::Vaults);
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
        (PROGRAM, &[][..], Some(752))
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
    assert_eq!(builds, [(PROGRAM, 445_763_204, [0x38, 0x49, 0xae, 0xce])]);
    let row = MODULE.row();
    assert_eq!((row.max_slack_bps, row.max_impact_bps), (10_000, 500));
    let rules: Vec<(u8, [u8; 8], u16, u8, u16)> = row
        .rules
        .iter()
        .map(|r| (r.disc_len, r.disc, r.data_len, r.mode_off, r.min_off))
        .collect();
    assert_eq!(
        rules,
        [
            (1, [9, 0, 0, 0, 0, 0, 0, 0], 17, 255, 9),
            (1, [16, 0, 0, 0, 0, 0, 0, 0], 17, 255, 9),
        ]
    );
    // The venue finds no pool from a mint: a pool is found by its address.
    assert!(MODULE.derive(&WRAPPED_SOL_MINT).is_empty());
}

// --- opening a pool ----------------------------------------------------------------

/// A pool of mainnet: its two mints in its own order, both under the
/// token program, neither native, and opened by reading its own account
/// and no other.
#[test]
fn a_real_pool_opens_from_its_account() {
    let recorded = case("sol-usdc");
    let pool = MODULE
        .open(&Candidate::account(recorded.key), &recorded.chain)
        .unwrap();
    assert_eq!(recorded.chain.asked(), [recorded.key]);
    assert_eq!(pool.key(), recorded.key);
    assert!(std::ptr::eq(pool.info(), MODULE.info()));
    let pair = pool.pair();
    let usdc: Address = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"
        .parse()
        .unwrap();
    assert_eq!((pair.base.mint, pair.quote.mint), (WRAPPED_SOL_MINT, usdc));
    for side in [pair.base, pair.quote] {
        assert_eq!((side.token_program, side.native), (TOKEN_PROGRAM, false));
    }
    for input in [pair.base.mint, pair.quote.mint] {
        assert!(pool.quotes_exact_out(&input));
    }
    // The same pool as its own type, with what the contract does not
    // ask: the fee and the reserves.
    let typed = V4Pool::at(recorded.key, &recorded.chain).unwrap();
    assert_eq!(
        typed.fee(),
        Fee {
            numerator: 25,
            denominator: 10_000
        }
    );
    assert_eq!(
        typed.tracked_reserves(&recorded.chain),
        Ok(Reserves {
            coin: 107_056_238_534_694,
            pc: 8_124_611_451_983,
            coin_vault: 107_056_238_534_694,
            pc_vault: 8_124_611_451_983,
        })
    );
    // Every recorded pool opens, whatever its state: the one that is not
    // open yet and the one with a frozen vault too.
    for (name, ..) in POOLS {
        let recorded = case(name);
        let pool = open(&recorded.chain, recorded.key);
        assert_eq!(
            (pool.pair().base.mint, pool.pair().quote.mint),
            (recorded.coin(), recorded.pc()),
            "{name}"
        );
    }
}

/// What is not a pool is not opened, each for its own reason.
#[test]
fn a_pool_is_opened_only_from_what_reads_as_one() {
    let recorded = case("sol-usdc");
    let (chain, at) = (&recorded.chain, recorded.key);
    assert_eq!(
        refused(&Chain::default(), at),
        Refusal::NotHeld(at),
        "nothing held"
    );
    assert_eq!(
        refused(&chain.clone().knowing_absent(at), at),
        Refusal::Absent(at)
    );
    assert!(matches!(
        refused(&chain.clone().owned_by(&at, TOKEN_PROGRAM), at),
        Refusal::Degenerate(_)
    ));
    let pool = chain.held[&at].data.to_vec();
    for other in [&pool[..751], &[&pool[..], &[0]].concat()[..], &[]] {
        assert_eq!(
            refused(&chain.clone().with(at, PROGRAM, other), at),
            Refusal::Degenerate("the account is not a pool")
        );
    }
    // An account the program never made a pool, and statuses it does not
    // have.
    assert_eq!(
        refused(&chain.clone().patched(&at, 0, &0u64.to_le_bytes()), at),
        Refusal::Degenerate("the account was never made a pool")
    );
    for status in [8u64, 9, 255, 256, u64::MAX] {
        assert_eq!(
            refused(&chain.clone().patched(&at, 0, &status.to_le_bytes()), at),
            Refusal::Unsupported("a status of the pool this module does not know"),
            "{status}"
        );
    }
    // Every status the program has but that one opens, whether it swaps
    // or not.
    for status in 1u64..=7 {
        open(&chain.clone().patched(&at, 0, &status.to_le_bytes()), at);
    }
    // A pool of one mint has no direction to ask it for.
    let coin = chain.held[&at].data[400..432].to_vec();
    assert_eq!(
        refused(&chain.clone().patched(&at, 432, &coin), at),
        Refusal::Degenerate("the pool's two mints are one")
    );
    // A nonce that gives the program no address, or is not one byte.
    for nonce in [255u64, 256, 254 + 256, u64::MAX] {
        assert_eq!(
            refused(&chain.clone().patched(&at, 8, &nonce.to_le_bytes()), at),
            Refusal::Degenerate("the pool's nonce gives its vaults no authority"),
            "{nonce}"
        );
    }
    // Opening reads neither a vault nor a mint: none need be held.
    let alone = Chain::default().with(at, PROGRAM, &pool);
    open(&alone, at);
}

// --- a quote -----------------------------------------------------------------------

/// The refusals of a quote, each for its own reason, in the order the
/// module meets them.
#[test]
fn a_quote_is_refused_for_what_is_wrong_first() {
    let recorded = case("sol-usdc");
    let (chain, at, clock) = (recorded.chain.clone(), recorded.key, recorded.clock);
    let (coin, pc) = (recorded.coin(), recorded.pc());
    let pool = open(&chain, at);
    // Zero is no swap, whatever else is asked.
    for (input, mode) in [
        (coin, Mode::ExactIn),
        (pc, Mode::ExactOut),
        (key(9), Mode::ExactOut),
    ] {
        assert_eq!(
            ask(&*pool, &chain, &clock, input, 0, mode),
            Err(Refusal::Degenerate("zero amount"))
        );
    }
    // A mint that is not the pool's, before anything is read.
    assert_eq!(
        ask(&*pool, &Chain::default(), &clock, key(9), 1, Mode::ExactIn),
        Err(Refusal::NotThePool)
    );
    // The status and the time, before a vault is read.
    let empty = Chain::default();
    for status in 2u64..=5 {
        let written = chain.clone().patched(&at, 0, &status.to_le_bytes());
        let pool = open(&written, at);
        for (input, mode) in [(coin, Mode::ExactIn), (pc, Mode::ExactOut)] {
            assert_eq!(
                ask(&*pool, &empty, &clock, input, 1_000_000, mode),
                Err(Refusal::Inactive("the pool's status does not swap")),
                "{status}"
            );
        }
        assert_eq!(
            ask(&*pool, &empty, &clock, key(9), 1, Mode::ExactIn),
            Err(Refusal::NotThePool)
        );
    }
    // Waiting for its first trade: from the second it opens at, and not
    // one before. A clock before 1970 is before any time a pool opens at.
    let now = clock.unix_timestamp;
    let waiting = |opens: u64| {
        chain
            .clone()
            .patched(&at, 0, &7u64.to_le_bytes())
            .patched(&at, 224, &opens.to_le_bytes())
    };
    for (opens, at_clock, is_open) in [
        (now as u64, now, true),
        (now as u64 - 1, now, true),
        (0, now, true),
        (now as u64 + 1, now, false),
        (now as u64 + 1, now + 1, true),
        (u64::MAX, now, false),
        (u64::MAX, i64::MAX, false),
        (1, -1, false),
        (0, -1, false),
        (0, 0, true),
    ] {
        let written = waiting(opens);
        let pool = open(&written, at);
        let quoted = ask(
            &*pool,
            &written,
            &Clock {
                unix_timestamp: at_clock,
                ..clock
            },
            pc,
            1_000_000,
            Mode::ExactIn,
        );
        if is_open {
            assert!(quoted.is_ok(), "{opens} at {at_clock}: {quoted:?}");
        } else {
            assert_eq!(
                quoted,
                Err(Refusal::Inactive("the pool is not open yet")),
                "{opens} at {at_clock}"
            );
        }
    }
    // A fee that is the whole swap, before a vault is read.
    for (numerator, denominator) in [(10_000u64, 10_000u64), (10_001, 10_000), (1, 0), (0, 0)] {
        let written = chain
            .clone()
            .patched(&at, 176, &numerator.to_le_bytes())
            .patched(&at, 184, &denominator.to_le_bytes());
        let pool = open(&written, at);
        assert_eq!(
            ask(&*pool, &empty, &clock, pc, 1_000_000, Mode::ExactIn),
            Err(Refusal::Degenerate(
                "the pool's swap fee is the whole swap or more"
            )),
            "{numerator}/{denominator}"
        );
    }
    // The vaults, the coin's first: not held, not on chain, not a token
    // account, of another mint, frozen.
    let (coin_vault, pc_vault) = (recorded.state.coin_vault, recorded.state.pc_vault);
    let buy = |chain: &Chain| ask(&*pool, chain, &clock, pc, 1_000_000, Mode::ExactIn);
    assert_eq!(
        buy(&chain.clone().without(&coin_vault).without(&pc_vault)),
        Err(Refusal::NotHeld(coin_vault))
    );
    for vault in [coin_vault, pc_vault] {
        assert_eq!(
            buy(&chain.clone().without(&vault)),
            Err(Refusal::NotHeld(vault))
        );
        assert_eq!(
            buy(&chain.clone().knowing_absent(vault)),
            Err(Refusal::Absent(vault))
        );
        // The program trades the token program's accounts and no other:
        // the same bytes under another program are no vault.
        for owner in [SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, PROGRAM] {
            assert!(matches!(
                buy(&chain.clone().owned_by(&vault, owner)),
                Err(Refusal::Degenerate(_))
            ));
        }
        // A mint, an account cut short, one never initialized.
        for (bytes, len) in [(vec![0u8; 82], 82usize), (vec![0; 164], 164)] {
            assert_eq!(bytes.len(), len);
            assert_eq!(
                buy(&chain.clone().with(vault, TOKEN_PROGRAM, &bytes)),
                Err(Refusal::Degenerate(
                    "a vault of the pool is not a token account"
                ))
            );
        }
        assert_eq!(
            buy(&chain.clone().patched(&vault, 108, &[0])),
            Err(Refusal::Degenerate(
                "a vault of the pool is not a token account"
            ))
        );
        // A vault somebody else holds is not the pool's to pay out of.
        assert_eq!(
            buy(&chain.clone().patched(&vault, 32, &[9; 32])),
            Err(Refusal::Degenerate(
                "a vault of the pool is not its authority's"
            ))
        );
        assert_eq!(
            buy(&chain.clone().patched(&vault, 0, &[9; 32])),
            Err(Refusal::Degenerate(
                "a vault of the pool is of another mint"
            ))
        );
        assert_eq!(
            buy(&chain.clone().patched(&vault, 108, &[2])),
            Err(Refusal::Inactive("a vault of the pool is frozen"))
        );
    }
    // The coin's vault with the pc's bytes: a vault of the other mint.
    let pc_bytes = chain.held[&pc_vault].data.to_vec();
    assert_eq!(
        buy(&chain.clone().with(coin_vault, TOKEN_PROGRAM, &pc_bytes)),
        Err(Refusal::Degenerate(
            "a vault of the pool is of another mint"
        ))
    );
    // An empty side has no depth, either way and in either mode.
    for vault in [coin_vault, pc_vault] {
        let drained = chain.clone().patched(&vault, 64, &0u64.to_le_bytes());
        for (input, mode) in [
            (coin, Mode::ExactIn),
            (pc, Mode::ExactIn),
            (coin, Mode::ExactOut),
            (pc, Mode::ExactOut),
        ] {
            assert_eq!(
                ask(&*pool, &drained, &clock, input, 1_000, mode),
                Err(Refusal::NoDepth)
            );
        }
    }
    // All the pool holds of the output, and more; and an input that buys
    // nothing.
    let reserve = balance(&chain, &pc_vault);
    for want in [reserve, reserve + 1, u64::MAX] {
        assert_eq!(
            ask(&*pool, &chain, &clock, coin, want, Mode::ExactOut),
            Err(Refusal::NoDepth),
            "{want}"
        );
    }
    for tiny in [1u64, 10] {
        assert_eq!(
            ask(&*pool, &chain, &clock, coin, tiny, Mode::ExactIn),
            Err(Refusal::NoDepth)
        );
    }
    // An input that would carry its vault past the most a balance can be,
    // to the atom.
    let room = u64::MAX - balance(&chain, &coin_vault);
    assert!(ask(&*pool, &chain, &clock, coin, room, Mode::ExactIn).is_ok());
    assert_eq!(
        ask(&*pool, &chain, &clock, coin, room + 1, Mode::ExactIn),
        Err(Refusal::NoDepth)
    );
}

/// **The reserves are the vaults less the fees the pool owes**, to the
/// atom: what a swap is priced on, and not what the vaults hold.
#[test]
fn the_reserves_are_the_vaults_less_the_fees_owed() {
    let recorded = case("fees-owed");
    let (chain, at, clock) = (recorded.chain.clone(), recorded.key, recorded.clock);
    let (coin_vault, pc_vault) = (recorded.state.coin_vault, recorded.state.pc_vault);
    assert_eq!(
        (
            recorded.state.need_take_pnl_coin,
            recorded.state.need_take_pnl_pc
        ),
        (36_043_749_944, 11_491_289)
    );
    let typed = V4Pool::at(at, &chain).unwrap();
    let held = (balance(&chain, &coin_vault), balance(&chain, &pc_vault));
    assert_eq!(
        typed.tracked_reserves(&chain),
        Ok(Reserves {
            coin: held.0 - 36_043_749_944,
            pc: held.1 - 11_491_289,
            coin_vault: held.0,
            pc_vault: held.1,
        })
    );
    // A quote is priced on them: the same swap on what the vaults hold is
    // another number.
    let sale = ask(
        &typed,
        &chain,
        &clock,
        recorded.coin(),
        50_000_000_000,
        Mode::ExactIn,
    )
    .unwrap();
    let on = |reserve_in: u64, reserve_out: u64| {
        dad_venue_raydium_v4::price::exact_in(50_000_000_000, reserve_in, reserve_out, typed.fee())
            .unwrap()
            .amount
    };
    assert_eq!(
        sale.amount,
        on(held.0 - 36_043_749_944, held.1 - 11_491_289)
    );
    assert_ne!(sale.amount, on(held.0, held.1));
    // The fees owed are the pool's account's: written, the reserves move
    // with them, and a vault that holds less than it owes does not read.
    for (owed_coin, owed_pc) in [(0u64, 0u64), (1, 2), (held.0, held.1)] {
        let written = chain
            .clone()
            .patched(&at, 192, &owed_coin.to_le_bytes())
            .patched(&at, 200, &owed_pc.to_le_bytes());
        let reserves = V4Pool::at(at, &written)
            .unwrap()
            .tracked_reserves(&written)
            .unwrap();
        assert_eq!(
            (reserves.coin, reserves.pc),
            (held.0 - owed_coin, held.1 - owed_pc)
        );
    }
    let owing = Err(Refusal::Degenerate(
        "a vault holds less than the fees the pool owes",
    ));
    for (byte, vault_holds) in [(192, held.0), (200, held.1)] {
        for owed in [vault_holds + 1, u64::MAX] {
            let written = chain.clone().patched(&at, byte, &owed.to_le_bytes());
            let pool = V4Pool::at(at, &written).unwrap();
            assert_eq!(pool.tracked_reserves(&written), owing, "{byte}: {owed}");
            assert_eq!(
                ask(
                    &pool,
                    &written,
                    &clock,
                    recorded.pc(),
                    1_000_000,
                    Mode::ExactIn
                )
                .map(|_| ()),
                owing.clone().map(|_: Reserves| ()),
                "{byte}: {owed}"
            );
        }
    }
    // The reserves are read from the vaults as the caller holds them now.
    assert_eq!(
        typed.tracked_reserves(&chain.clone().without(&pc_vault)),
        Err(Refusal::NotHeld(pc_vault))
    );
    assert_eq!(
        typed.tracked_reserves(&chain.clone().patched(&coin_vault, 108, &[2])),
        Err(Refusal::Inactive("a vault of the pool is frozen"))
    );
}

/// **The fee a swap is charged**, as the opened pool tells it: the pool's
/// own fraction, and in basis points rounded up, for a mint of the pool
/// that trades at the clock.
#[test]
fn a_pool_tells_its_fee() {
    let recorded = case("sol-usdc");
    let (chain, at, clock) = (recorded.chain.clone(), recorded.key, recorded.clock);
    let pool = V4Pool::at(at, &chain).unwrap();
    for input in [recorded.coin(), recorded.pc()] {
        assert_eq!(pool.fee_bps(&input, &clock), Ok(Some(25)));
    }
    assert_eq!(pool.fee_bps(&key(9), &clock), Err(Refusal::NotThePool));
    // The fee is the one a quote charges: of a million atoms, a quarter of
    // a hundredth, and of 1,000,001 an atom more.
    for (amount, fee) in [(1_000_000u64, 2_500u64), (1_000_001, 2_501)] {
        let quoted = ask(&pool, &chain, &clock, recorded.pc(), amount, Mode::ExactIn).unwrap();
        assert_eq!((quoted.fee_amount, quoted.fee_mint), (fee, recorded.pc()));
    }
    // Written fractions: under a basis point is one.
    for (numerator, denominator, bps) in [
        (0u64, 10_000u64, 0u64),
        (1, 400, 25),
        (25, 100_000, 3),
        (1, 1_000_000, 1),
        (9_999, 10_000, 9_999),
    ] {
        let written = chain
            .clone()
            .patched(&at, 176, &numerator.to_le_bytes())
            .patched(&at, 184, &denominator.to_le_bytes());
        let pool = V4Pool::at(at, &written).unwrap();
        assert_eq!(
            pool.fee(),
            Fee {
                numerator,
                denominator
            }
        );
        assert_eq!(pool.fee_bps(&recorded.pc(), &clock), Ok(Some(bps)));
    }
    // A pool that does not trade has no fee to tell, and neither has one
    // whose fee is the whole swap.
    let disabled = chain.clone().patched(&at, 0, &2u64.to_le_bytes());
    assert_eq!(
        V4Pool::at(at, &disabled)
            .unwrap()
            .fee_bps(&recorded.pc(), &clock),
        Err(Refusal::Inactive("the pool's status does not swap"))
    );
    let not_open = case("not-open");
    assert_eq!(
        V4Pool::at(not_open.key, &not_open.chain)
            .unwrap()
            .fee_bps(&not_open.pc(), &not_open.clock),
        Err(Refusal::Inactive("the pool is not open yet"))
    );
    let whole = chain.clone().patched(&at, 176, &10_000u64.to_le_bytes());
    assert_eq!(
        V4Pool::at(at, &whole)
            .unwrap()
            .fee_bps(&recorded.pc(), &clock),
        Err(Refusal::Degenerate(
            "the pool's swap fee is the whole swap or more"
        ))
    );
}

/// **A quote reads the pool's two vaults and nothing else**, the coin's
/// first, and derives no address. What the pool lists is what its quotes
/// ask for. Opening a pool, from nothing or again, reads its own account
/// alone, and a leg reads nothing.
#[test]
fn a_quote_reads_the_two_vaults_and_derives_none() {
    use dad_token::pda::count::derived;
    for name in ["sol-usdc", "fees-owed", "waiting", "huge-coin"] {
        let recorded = case(name);
        let (chain, at, clock) = (&recorded.chain, recorded.key, recorded.clock);
        let vaults = [recorded.state.coin_vault, recorded.state.pc_vault];
        let before = derived();
        MODULE.open(&Candidate::account(at), chain).unwrap();
        assert_eq!(chain.asked(), [at], "{name}: opened");
        let pool = open(chain, at);
        pool.reopen(chain).unwrap().unwrap();
        assert_eq!(chain.asked(), [at], "{name}: opened again");
        for input in [recorded.coin(), recorded.pc()] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                // Priced or with no depth at this size, a quote has read
                // both vaults.
                let quoted = ask(&*pool, chain, &clock, input, 1_000_000, mode);
                assert!(
                    matches!(quoted, Ok(_) | Err(Refusal::NoDepth)),
                    "{name}: {quoted:?}"
                );
                assert_eq!(chain.asked(), vaults, "{name}: {input}, {mode:?}");
            }
            assert_eq!(pool.reads(&input, Walk::WIDEST, chain), vaults, "{name}");
            assert!(chain.asked().is_empty(), "{name}: listing reads nothing");
        }
        assert_eq!(derived(), before, "{name}: nothing derived so far");
        for input in [recorded.coin(), recorded.pc()] {
            pool.leg(&request(&*pool, input, 1_000_000, 1_000), chain, &clock)
                .unwrap();
            assert!(chain.asked().is_empty(), "{name}: a leg");
        }
        // The wallet's two token accounts, for each of the two legs.
        assert_eq!(derived(), before + 4, "{name}: two legs");
    }
}

// --- a leg -------------------------------------------------------------------------

/// **A leg, account by account**: the token program, the pool, its
/// authority and its two vaults as its account names them, the wallet's
/// two token accounts, and the two amounts as the mode says.
#[test]
fn a_leg_names_the_pools_side_and_the_wallets_side() {
    let recorded = case("fees-owed");
    let (chain, at, clock) = (&recorded.chain, recorded.key, recorded.clock);
    let (coin, pc) = (recorded.coin(), recorded.pc());
    let pool = open(chain, at);
    for (input, output) in [(pc, coin), (coin, pc)] {
        let req = request(&*pool, input, 1_000_000, 500_000);
        chain.asked();
        let leg = pool.leg(&req, chain, &clock).unwrap();
        assert!(chain.asked().is_empty());
        let (source, destination) = (ata(&TRADER, &input), ata(&TRADER, &output));
        assert_eq!(leg.swap.program_id, PROGRAM);
        let metas: Vec<(Address, bool, bool)> = leg
            .swap
            .accounts
            .iter()
            .map(|m| (m.pubkey, m.is_signer, m.is_writable))
            .collect();
        assert_eq!(
            metas,
            [
                (TOKEN_PROGRAM, false, false),
                (at, false, true),
                (AUTHORITY, false, false),
                (recorded.state.coin_vault, false, true),
                (recorded.state.pc_vault, false, true),
                (source, false, true),
                (destination, false, true),
                (TRADER, true, false),
            ]
        );
        // The tag of an exact input, the input, and the least to receive:
        // 1% under what the request expects.
        assert_eq!(leg.swap.data.len(), 17);
        assert_eq!(leg.swap.data[0], 16);
        assert_eq!(leg.swap.data[1..9], 1_000_000u64.to_le_bytes());
        assert_eq!(leg.swap.data[9..], 495_000u64.to_le_bytes());
        assert_eq!(leg.amount_in_at, Some(1));
        assert_eq!((leg.source, leg.destination), (source, destination));
        assert_eq!(
            (leg.input_token_program, leg.output_token_program),
            (TOKEN_PROGRAM, TOKEN_PROGRAM)
        );
        assert!(leg.before.is_empty());
        assert_eq!((leg.payer_rent, leg.compute_units), (0, 20_000));
        let accounts: Vec<(Address, Address, Address, Address)> = leg
            .token_accounts
            .iter()
            .map(|t| (t.address, t.owner, t.mint, t.token_program))
            .collect();
        assert_eq!(
            accounts,
            [
                (source, TRADER, input, TOKEN_PROGRAM),
                (destination, TRADER, output, TOKEN_PROGRAM),
            ]
        );
        // With the output pinned: the other tag, the most to give first
        // and the output second, and no place for another input.
        let pinned = pool
            .leg(
                &LegReq {
                    mode: Mode::ExactOut,
                    ..req
                },
                chain,
                &clock,
            )
            .unwrap();
        assert_eq!(pinned.swap.accounts, leg.swap.accounts);
        assert_eq!(pinned.swap.data[0], 17);
        assert_eq!(pinned.swap.data[1..9], 1_010_000u64.to_le_bytes());
        assert_eq!(pinned.swap.data[9..], 500_000u64.to_le_bytes());
        assert_eq!(pinned.amount_in_at, None);
        assert_eq!(pinned.token_accounts, leg.token_accounts);
        check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, chain, &clock).unwrap();
    }
    // The limit is the request's own, zero included: the program takes a
    // minimum of zero.
    for input in [pc, coin] {
        for (slippage_bps, min) in [(10_000u32, 0u64), (0, 1_000), (100, 990)] {
            let req = LegReq {
                slippage_bps,
                ..request(&*pool, input, 1_000, 1_000)
            };
            let leg = pool.leg(&req, chain, &clock).unwrap();
            assert_eq!(leg.swap.data[9..], min.to_le_bytes(), "{input}");
        }
    }
    // Another wallet is paid into its own token account, and another
    // payer changes nothing of the swap: the trader signs alone.
    let own = pool
        .leg(&request(&*pool, pc, 1_000_000, 1_000), chain, &clock)
        .unwrap();
    let other = LegReq {
        recipient: OTHER_WALLET,
        payer: PAYER,
        ..request(&*pool, pc, 1_000_000, 1_000)
    };
    let leg = pool.leg(&other, chain, &clock).unwrap();
    let theirs = ata(&OTHER_WALLET, &coin);
    assert_eq!((leg.source, leg.destination), (own.source, theirs));
    assert_eq!(leg.swap.accounts[6].pubkey, theirs);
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

/// The declines of a leg, each for its own reason: the mints, then the
/// pool's status and the time it opens at. A leg reads no vault: one that
/// is frozen, or not held, does not stop it.
#[test]
fn a_leg_is_declined_for_what_is_wrong_first() {
    let recorded = case("sol-usdc");
    let (chain, at, clock) = (recorded.chain.clone(), recorded.key, recorded.clock);
    let (coin, pc) = (recorded.coin(), recorded.pc());
    let pool = open(&chain, at);
    let good = request(&*pool, pc, 1_000_000, 1_000);
    let leg = |pool: &dyn Pool, req: &LegReq, clock: &Clock| -> Result<Leg, Decline> {
        pool.leg(req, &Chain::default(), clock)
    };
    assert!(leg(&*pool, &good, &clock).is_ok());
    for odd in [
        LegReq {
            input: key(9),
            ..good
        },
        LegReq {
            output: key(9),
            ..good
        },
        LegReq { output: pc, ..good },
        LegReq {
            input: coin,
            output: coin,
            ..good
        },
    ] {
        assert_eq!(
            leg(&*pool, &odd, &clock).err(),
            Some(Decline::Layout("the mints are not the pool's"))
        );
    }
    for status in 2u64..=5 {
        let written = chain.clone().patched(&at, 0, &status.to_le_bytes());
        let pool = open(&written, at);
        assert_eq!(
            leg(&*pool, &good, &clock).err(),
            Some(Decline::Layout("the pool's status does not swap")),
            "{status}"
        );
        // The mints are said first.
        assert_eq!(
            leg(
                &*pool,
                &LegReq {
                    input: key(9),
                    ..good
                },
                &clock
            )
            .err(),
            Some(Decline::Layout("the mints are not the pool's"))
        );
    }
    let not_open = case("not-open");
    let waiting = open(&not_open.chain, not_open.key);
    let req = request(&*waiting, not_open.pc(), 1_000, 1);
    assert_eq!(
        leg(&*waiting, &req, &not_open.clock).err(),
        Some(Decline::Layout("the pool is not open yet"))
    );
    let opens = not_open.state.pool_open_time as i64;
    for (at_clock, built) in [(opens - 1, false), (opens, true), (opens + 1, true)] {
        let clock = Clock {
            unix_timestamp: at_clock,
            ..not_open.clock
        };
        assert_eq!(leg(&*waiting, &req, &clock).is_ok(), built, "{at_clock}");
    }
    // The pool with a frozen vault has its leg: a leg reads no vault.
    let frozen = case("frozen-vault");
    let pool = open(&frozen.chain, frozen.key);
    assert!(leg(
        &*pool,
        &request(&*pool, frozen.pc(), 1_000, 1),
        &frozen.clock
    )
    .is_ok());
    assert_eq!(
        ask(
            &*pool,
            &frozen.chain,
            &frozen.clock,
            frozen.pc(),
            1_000,
            Mode::ExactIn
        ),
        Err(Refusal::Inactive("a vault of the pool is frozen"))
    );
}

// --- a pool opened again -----------------------------------------------------------

/// Everything a pool says on `chain` at `clock`: its pair, its reads, a
/// quote and a leg each way and in each mode.
fn said(pool: &dyn Pool, chain: &Chain, clock: &Clock) -> String {
    let pair = pool.pair();
    let mut out = format!("{:?} {pair:?}", pool.key());
    for input in [pair.base.mint, pair.quote.mint, key(9)] {
        out += &format!(" {:?}", pool.reads(&input, Walk::WIDEST, chain));
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            out += &format!(" {:?}", ask(pool, chain, clock, input, 1_000_000, mode));
            let req = LegReq {
                trader: TRADER,
                recipient: OTHER_WALLET,
                payer: PAYER,
                input,
                output: pair.other(&input).map_or(key(9), |side| side.mint),
                amount_in: 1_000_000,
                amount_out: 1_000,
                slippage_bps: 100,
                mode,
                walk_steps: None,
                walk: Walk::WIDEST,
            };
            out += &format!(" {:?}", pool.leg(&req, chain, clock));
        }
    }
    out
}

/// **The pool opened again from `first`, and the pool opened from
/// nothing, on the same accounts**: both a pool that says the same in
/// everything, or both the same refusal.
fn opened_again(first: &Arc<dyn Pool>, chain: &Chain, clock: &Clock) -> Result<String, Refusal> {
    let again = first.reopen(chain).expect("the module opens a pool again");
    let fresh = MODULE.open(&Candidate::account(first.key()), chain);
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

/// **A pool opened again answers as one opened from nothing**, on the
/// same accounts: the same quotes, the same reads, the same legs. And it
/// is the account as it is now that is read: at another state of it,
/// under another owner, not held, both answer the same pool or the same
/// refusal. The authority that was derived for another nonce is not
/// carried over to a nonce it is not the authority of. The pool it was
/// opened from still answers its own state.
#[test]
fn a_pool_opened_again_answers_as_one_opened_from_nothing() {
    let other_nonce = (0..program::AUTHORITY_NONCE)
        .rev()
        .find(|nonce| program::authority(*nonce).is_some())
        .unwrap();
    let third_nonce = (0..other_nonce)
        .rev()
        .find(|nonce| program::authority(*nonce).is_some())
        .unwrap();
    let mut changed = 0;
    for name in ["sol-usdc", "fees-owed", "waiting"] {
        let recorded = case(name);
        let (chain, at, clock) = (recorded.chain.clone(), recorded.key, recorded.clock);
        let first = open(&chain, at);
        let told = said(&*first, &chain, &clock);
        assert_eq!(
            opened_again(&first, &chain, &clock),
            Ok(told.clone()),
            "{name}"
        );

        // The account written since, one way at a time: its status, the
        // time it opens at, its fee, the fees it owes, its vaults, its
        // mints, its nonce.
        let written: Vec<(&str, Chain)> = vec![
            (
                "disabled",
                chain.clone().patched(&at, 0, &2u64.to_le_bytes()),
            ),
            (
                "waiting, a second from open",
                chain.clone().patched(&at, 0, &7u64.to_le_bytes()).patched(
                    &at,
                    224,
                    &(clock.unix_timestamp as u64 + 1).to_le_bytes(),
                ),
            ),
            (
                "another fee",
                chain.clone().patched(&at, 176, &100u64.to_le_bytes()),
            ),
            (
                "fees owed",
                chain
                    .clone()
                    .patched(
                        &at,
                        192,
                        &(balance(&chain, &recorded.state.coin_vault) / 2).to_le_bytes(),
                    )
                    .patched(
                        &at,
                        200,
                        &(balance(&chain, &recorded.state.pc_vault) / 3).to_le_bytes(),
                    ),
            ),
            (
                "the vaults the other way round",
                chain
                    .clone()
                    .patched(&at, 336, recorded.state.pc_vault.as_ref())
                    .patched(&at, 368, recorded.state.coin_vault.as_ref()),
            ),
            ("another coin", chain.clone().patched(&at, 400, &[0xC1; 32])),
            (
                "another nonce",
                chain.clone().patched(&at, 8, &other_nonce.to_le_bytes()),
            ),
        ];
        for (how, written) in &written {
            let now = opened_again(&first, written, &clock)
                .unwrap_or_else(|refusal| panic!("{name}, {how}: {refusal}"));
            assert_ne!(now, said(&*first, written, &clock), "{name}, {how}");
            changed += 1;
            // The pool it was opened from still answers its own state.
            assert_eq!(said(&*first, &chain, &clock), told, "{name}, {how}");
        }

        // Opened again from a pool of another nonce, at the first nonce,
        // at the same one and at a third: the authority is the one of
        // the nonce the account states now.
        let (_, renonced) = &written[6];
        let second = first.reopen(renonced).unwrap().unwrap();
        let names = |pool: &Arc<dyn Pool>, chain: &Chain| {
            pool.leg(&request(&**pool, recorded.pc(), 1_000, 1), chain, &clock)
                .unwrap()
                .swap
                .accounts[2]
                .pubkey
        };
        assert_eq!(names(&first, &chain), AUTHORITY);
        assert_eq!(
            names(&second, renonced),
            program::authority(other_nonce).unwrap()
        );
        assert_eq!(opened_again(&second, &chain, &clock), Ok(told.clone()));
        assert!(opened_again(&second, renonced, &clock).is_ok());
        let third = chain.clone().patched(&at, 8, &third_nonce.to_le_bytes());
        assert!(opened_again(&second, &third, &clock).is_ok());
        assert_eq!(
            names(&second.reopen(&third).unwrap().unwrap(), &third),
            program::authority(third_nonce).unwrap()
        );
        for (how, written) in &written {
            assert!(
                opened_again(&second, written, &clock).is_ok(),
                "{name}, {how}, from another nonce"
            );
        }

        // A refusal for a refusal.
        let refused = |chain: Chain| opened_again(&first, &chain, &clock).err();
        assert!(matches!(
            refused(chain.clone().owned_by(&at, TOKEN_PROGRAM)),
            Some(Refusal::Degenerate(_))
        ));
        assert_eq!(
            refused(chain.clone().without(&at)),
            Some(Refusal::NotHeld(at)),
            "{name}"
        );
        assert_eq!(
            refused(chain.clone().knowing_absent(at)),
            Some(Refusal::Absent(at)),
            "{name}"
        );
        assert_eq!(
            refused(chain.clone().with(at, PROGRAM, &[0; 751])),
            Some(Refusal::Degenerate("the account is not a pool")),
            "{name}"
        );
        assert_eq!(
            refused(chain.clone().patched(&at, 0, &0u64.to_le_bytes())),
            Some(Refusal::Degenerate("the account was never made a pool")),
            "{name}"
        );
        assert_eq!(
            refused(chain.clone().patched(&at, 0, &9u64.to_le_bytes())),
            Some(Refusal::Unsupported(
                "a status of the pool this module does not know"
            )),
            "{name}"
        );
        assert_eq!(
            refused(chain.clone().patched(&at, 8, &255u64.to_le_bytes())),
            Some(Refusal::Degenerate(
                "the pool's nonce gives its vaults no authority"
            )),
            "{name}"
        );
        let coin = chain.held[&at].data[400..432].to_vec();
        assert_eq!(
            refused(chain.clone().patched(&at, 432, &coin)),
            Some(Refusal::Degenerate("the pool's two mints are one")),
            "{name}"
        );
        // Opening again reads the pool's account and no vault.
        let alone = Chain::default().with(at, PROGRAM, &chain.held[&at].data);
        assert!(opened_again(&first, &alone, &clock).is_ok(), "{name}");
    }
    assert_eq!(changed, 21);
}

/// **A pool derives an address once, and only where its nonce is not the
/// one every pool on chain has.** Opening a pool of that nonce, quoting
/// it, listing its reads and opening it again derive nothing. A pool of
/// another nonce derives its authority when it is opened, and no more
/// when it is opened again at that nonce. A leg derives the wallet's two
/// token accounts, each time it is built, and nothing else.
#[test]
fn a_pool_derives_an_address_once() {
    use dad_token::pda::count::derived;
    let other_nonce = (0..program::AUTHORITY_NONCE)
        .rev()
        .find(|nonce| program::authority(*nonce).is_some())
        .unwrap();
    for name in ["sol-usdc", "fees-owed", "huge-coin"] {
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
        let quotes = |pool: &dyn Pool, chain: &Chain| -> Vec<Result<Quoted, Refusal>> {
            [recorded.coin(), recorded.pc()]
                .into_iter()
                .flat_map(|input| {
                    [Mode::ExactIn, Mode::ExactOut]
                        .map(|mode| ask(pool, chain, &clock, input, 5_000_000, mode))
                })
                .collect()
        };
        let told = quotes(&*first, chain);
        assert!(told.iter().any(Result::is_ok), "{name}");
        for input in [recorded.coin(), recorded.pc()] {
            first.reads(&input, Walk::WIDEST, chain);
        }
        let typed = V4Pool::at(at, chain).unwrap();
        typed.tracked_reserves(chain).unwrap();
        typed.fee_bps(&recorded.pc(), &clock).unwrap();
        assert_eq!(since(), 0, "{name}: quoted and read");
        // Opened again, twice over; at another state; and refused.
        let again = first.reopen(chain).unwrap().unwrap();
        let again = again.reopen(chain).unwrap().unwrap();
        assert_eq!(quotes(&*again, chain), told, "{name}");
        first
            .reopen(&chain.clone().patched(&at, 176, &30u64.to_le_bytes()))
            .unwrap()
            .unwrap();
        assert!(first.reopen(&chain.clone().without(&at)).unwrap().is_err());
        assert_eq!(since(), 0, "{name}: opened again");
        // A leg: the trader's token account of the input and the
        // recipient's of the output.
        for input in [recorded.coin(), recorded.pc()] {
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
            ..request(&*first, recorded.coin(), 1_000_000, 1_000)
        };
        assert!(again.leg(&odd, chain, &clock).is_err());
        assert_eq!(since(), 0, "{name}: declined");

        // Another nonce: its authority is derived when the pool is
        // opened, from nothing or from a pool of the first nonce, and
        // carried over from then on.
        let renonced = chain.clone().patched(&at, 8, &other_nonce.to_le_bytes());
        MODULE.open(&Candidate::account(at), &renonced).unwrap();
        assert_eq!(since(), 1, "{name}: another nonce, opened");
        let second = first.reopen(&renonced).unwrap().unwrap();
        assert_eq!(since(), 1, "{name}: another nonce, from the first");
        let second = second.reopen(&renonced).unwrap().unwrap();
        second
            .reopen(&renonced.clone().patched(&at, 176, &30u64.to_le_bytes()))
            .unwrap()
            .unwrap();
        quotes(&*second, &renonced);
        assert_eq!(since(), 0, "{name}: another nonce, opened again");
        // Back at the nonce of the constant: nothing to derive.
        second.reopen(chain).unwrap().unwrap();
        assert_eq!(since(), 0, "{name}: back to the first nonce");
    }
}

/// **A pinned output whose input would carry its vault past the most a
/// balance can be has no price.** The vault takes the whole input, fee
/// included: the guard is on the vault's balance, not on the reserve the
/// pool prices on, which is less by the fees the pool owes; and on the
/// input the swap takes, not on the output it pins. The coin's vault of
/// the pool that owes fees is written to hold all but half of what the
/// pool owes out of it short of the most a balance can be, and the pool is
/// asked for pinned outputs of its pc until it prices none.
///
/// The bench cannot show the program's answer: the build of the token
/// program its cases run lets a balance wrap, and runs such a swap. On a
/// chain, where a mint's balances add up to its supply, no wallet holds
/// such an input.
#[test]
fn a_pinned_output_that_would_carry_its_vault_past_a_balance_has_no_price() {
    let recorded = case("fees-owed");
    let (at, clock) = (recorded.key, recorded.clock);
    let (coin, coin_vault) = (recorded.coin(), recorded.state.coin_vault);
    let owed = recorded.state.need_take_pnl_coin;
    let held = u64::MAX - owed / 2;
    let chain = recorded
        .chain
        .clone()
        .patched(&coin_vault, 64, &held.to_le_bytes());
    let pool = open(&chain, at);
    let typed = V4Pool::at(at, &chain).unwrap();
    let reserves = typed.tracked_reserves(&chain).unwrap();
    assert_eq!((reserves.coin_vault, reserves.coin), (held, held - owed));
    let priced = |want: u64| ask(&*pool, &chain, &clock, coin, want, Mode::ExactOut);
    let taken = |want: u64| {
        dad_venue_raydium_v4::price::exact_out(want, reserves.coin, reserves.pc, typed.fee())
            .unwrap()
            .amount
    };
    // The largest pinned output it prices, by halving.
    let (mut yes, mut no) = (1u64, reserves.pc);
    assert!(priced(yes).is_ok() && priced(no).is_err());
    while no - yes > 1 {
        let middle = yes + (no - yes) / 2;
        if priced(middle).is_ok() {
            yes = middle;
        } else {
            no = middle;
        }
    }
    assert_eq!(priced(no), Err(Refusal::NoDepth));
    // The last output priced takes an input the vault can hold; one atom
    // more of output takes one that carries the vault past the most a
    // balance can be, where the reserve priced on, and the vault with the
    // output added, would still hold it.
    assert!(held.checked_add(taken(yes)).is_some(), "{yes}");
    assert!(held.checked_add(taken(no)).is_none(), "{no}");
    assert!(reserves.coin.checked_add(taken(no)).is_some(), "{no}");
    assert!(held.checked_add(no).is_some(), "{no}");

    // And to the atom: one pinned output, a thousand atoms of the pc, and
    // the coin's vault written at each balance by halving, to the first
    // where the input the output takes carries the vault one past the most
    // a balance can be. There the output has no price, and at the balance
    // an atom under it, where the vault ends exactly at that most, it has.
    let want = 1_000;
    let at_balance = |held: u64| {
        let chain = recorded
            .chain
            .clone()
            .patched(&coin_vault, 64, &held.to_le_bytes());
        let typed = V4Pool::at(at, &chain).unwrap();
        let reserves = typed.tracked_reserves(&chain).unwrap();
        let taken =
            dad_venue_raydium_v4::price::exact_out(want, reserves.coin, reserves.pc, typed.fee())
                .unwrap()
                .amount;
        let priced = ask(
            &*open(&chain, at),
            &chain,
            &clock,
            coin,
            want,
            Mode::ExactOut,
        );
        (priced, u128::from(held) + u128::from(taken))
    };
    let most = u128::from(u64::MAX);
    let (mut fits, mut passes) = (u64::MAX / 2, u64::MAX);
    assert!(at_balance(fits).1 <= most && at_balance(passes).1 > most);
    while passes - fits > 1 {
        let middle = fits + (passes - fits) / 2;
        if at_balance(middle).1 <= most {
            fits = middle;
        } else {
            passes = middle;
        }
    }
    let (priced, sum) = at_balance(passes);
    assert_eq!(sum, most + 1, "one past the most, at {passes}");
    assert_eq!(priced, Err(Refusal::NoDepth), "at {passes}");
    let (priced, sum) = at_balance(fits);
    assert_eq!(sum, most, "the most, at {fits}");
    assert!(priced.is_ok(), "at {fits}: {priced:?}");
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

/// **What an amount is worth before a swap moves the pool is the two
/// reserves the swap is priced on and the fee's fraction**, on every
/// recorded pool, each way: the ladder is held to the contract's page
/// ([`check::spot`]: no quote beats it, linear, one rate both ways, one
/// answer whatever the amount), and each answer is the rate worked here by
/// another road, from what the pool tells of itself. The two pools that
/// do not trade (not open yet, a frozen vault) refuse every amount as
/// their quotes do.
#[test]
fn the_spot_answer_is_the_reserves_and_the_fee_on_every_recorded_pool() {
    let mut total = check::SpotHeld::default();
    let mut worked = 0;
    for (name, ..) in POOLS {
        let recorded = case(name);
        let (chain, clock) = (&recorded.chain, recorded.clock);
        let pool = open(chain, recorded.key);
        for (input, coin_in) in [(recorded.coin(), true), (recorded.pc(), false)] {
            let held = check::spot(&*pool, &input, &SPOT_LADDER, Walk::WIDEST, chain, &clock)
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            total.answered += held.answered;
            total.quoted += held.quoted;
            total.pinned += held.pinned;
            total.refused += held.refused;
            if held.answered == 0 {
                assert!(matches!(*name, "not-open" | "frozen-vault"), "{name}");
                assert_eq!(
                    at_spot(&*pool, chain, &clock, input, 1_000, Mode::ExactIn).err(),
                    ask(&*pool, chain, &clock, input, 1_000, Mode::ExactIn).err(),
                    "{name}"
                );
                continue;
            }
            let typed = V4Pool::at(recorded.key, chain).unwrap();
            let Reserves { coin, pc, .. } = typed.tracked_reserves(chain).unwrap();
            let (reserve_in, reserve_out) = if coin_in { (coin, pc) } else { (pc, coin) };
            let Fee {
                numerator,
                denominator,
            } = typed.fee();
            let kept = u128::from(denominator - numerator);
            for amount in SPOT_LADDER {
                // The products fit a u128 up to the largest amount but one.
                let Some(product) = u128::from(amount)
                    .checked_mul(kept)
                    .and_then(|x| x.checked_mul(u128::from(reserve_out)))
                else {
                    continue;
                };
                let rate_in = u128::from(reserve_in) * u128::from(denominator);
                let worth = u64::try_from(product.div_ceil(rate_in)).unwrap_or(u64::MAX);
                assert_eq!(
                    at_spot(&*pool, chain, &clock, input, amount, Mode::ExactIn),
                    Ok(worth),
                    "{name}: {amount} of {input}"
                );
                let Some(product) = u128::from(amount)
                    .checked_mul(u128::from(denominator))
                    .and_then(|x| x.checked_mul(u128::from(reserve_in)))
                else {
                    continue;
                };
                let cost = product / (u128::from(reserve_out) * kept);
                assert_eq!(
                    at_spot(&*pool, chain, &clock, input, amount, Mode::ExactOut),
                    Ok(u64::try_from(cost).unwrap_or(u64::MAX)),
                    "{name}: {amount} of the output for {input}"
                );
                worked += 1;
            }
        }
    }
    assert_eq!(
        (
            total.answered,
            total.quoted,
            total.pinned,
            total.refused,
            worked
        ),
        (154, 110, 101, 44, 152),
        "answered, quotes held, pinned quotes held, refused; answers worked by hand"
    );
}

/// **A small swap is paid the spot rate**: on every recorded pool deep
/// enough to have such a swap, a millionth of the reserve it pays into is
/// quoted the spot answer less a millionth of it, what an atom of the
/// input is worth (the fee is rounded up by one) and an atom of the
/// output (rounded down), and no less.
#[test]
fn a_swap_small_against_the_pool_is_paid_the_spot_rate() {
    let mut met = 0;
    for (name, ..) in POOLS {
        let recorded = case(name);
        let (chain, clock) = (&recorded.chain, recorded.clock);
        let pool = open(chain, recorded.key);
        let Ok(Reserves { coin, pc, .. }) = V4Pool::at(recorded.key, chain)
            .unwrap()
            .tracked_reserves(chain)
        else {
            continue;
        };
        for (input, reserve_in, reserve_out) in
            [(recorded.coin(), coin, pc), (recorded.pc(), pc, coin)]
        {
            let amount = reserve_in / 1_000_000;
            if amount < 1_000 {
                continue;
            }
            let Ok(quoted) = ask(&*pool, chain, &clock, input, amount, Mode::ExactIn) else {
                continue;
            };
            let worth = at_spot(&*pool, chain, &clock, input, amount, Mode::ExactIn).unwrap();
            let bound = worth.div_ceil(1_000_000) + reserve_out.div_ceil(reserve_in) + 1;
            assert!(
                quoted.amount <= worth && worth - quoted.amount <= bound,
                "{name}: {amount} of {input} is quoted {} and worth {worth}",
                quoted.amount
            );
            met += 1;
        }
    }
    assert_eq!(met, 11, "the swaps a pool was deep enough for");
}

/// **The spot answer is refused as a quote is, for what is wrong first**,
/// and reads what a quote reads: nothing for an amount of zero, a mint
/// that is not the pool's, a status that does not swap and a fee of the
/// whole swap; then the two vaults, the coin's first. An empty side, and a
/// vault of the input at the most a balance can be, have nothing to trade
/// at any amount.
#[test]
fn the_spot_answer_is_refused_as_a_quote_is() {
    use dad_token::pda::count::derived;
    let recorded = case("sol-usdc");
    let (chain, at, clock) = (recorded.chain.clone(), recorded.key, recorded.clock);
    let (coin, pc) = (recorded.coin(), recorded.pc());
    let (coin_vault, pc_vault) = (recorded.state.coin_vault, recorded.state.pc_vault);
    let empty = Chain::default();
    // Both answers of a pool on a chain, for each mint and each mode.
    let same = |pool: &dyn Pool, held: &Chain, amount: u64, what: &str| {
        for input in [coin, pc, key(9)] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let refusal = ask(pool, held, &clock, input, amount, mode)
                    .err()
                    .unwrap_or_else(|| panic!("{what}: quoted"));
                assert_eq!(
                    at_spot(pool, held, &clock, input, amount, mode),
                    Err(refusal),
                    "{what}: {input}, {mode:?}"
                );
            }
        }
    };
    let pool = open(&chain, at);
    let before = derived();
    // Zero, and a stranger's mint: nothing is read.
    same(&*pool, &empty, 0, "zero");
    assert_eq!(
        at_spot(&*pool, &empty, &clock, key(9), 5, Mode::ExactOut),
        Err(Refusal::NotThePool)
    );
    assert!(empty.asked().is_empty());
    // The status, the time and the fee, before a vault is read.
    for status in 2u64..=5 {
        let written = chain.clone().patched(&at, 0, &status.to_le_bytes());
        same(&*open(&written, at), &empty, 1_000_000, "a status");
    }
    let waits = chain.clone().patched(&at, 0, &7u64.to_le_bytes()).patched(
        &at,
        224,
        &u64::MAX.to_le_bytes(),
    );
    same(&*open(&waits, at), &empty, 1_000_000, "not open yet");
    for (numerator, denominator) in [(10_000u64, 10_000u64), (10_001, 10_000), (1, 0), (0, 0)] {
        let written = chain
            .clone()
            .patched(&at, 176, &numerator.to_le_bytes())
            .patched(&at, 184, &denominator.to_le_bytes());
        same(
            &*open(&written, at),
            &empty,
            1_000_000,
            "a fee of the whole",
        );
    }
    assert!(empty.asked().is_empty());
    // The vaults.
    same(
        &*pool,
        &chain.clone().without(&coin_vault).without(&pc_vault),
        1_000_000,
        "no vault held",
    );
    for vault in [coin_vault, pc_vault] {
        for (what, broken) in [
            ("not held", chain.clone().without(&vault)),
            ("absent", chain.clone().knowing_absent(vault)),
            (
                "another program's",
                chain.clone().owned_by(&vault, TOKEN_2022_PROGRAM),
            ),
            (
                "a mint",
                chain.clone().with(vault, TOKEN_PROGRAM, &[0u8; 82]),
            ),
            (
                "another holder's",
                chain.clone().patched(&vault, 32, &[9; 32]),
            ),
            ("another mint's", chain.clone().patched(&vault, 0, &[9; 32])),
            ("frozen", chain.clone().patched(&vault, 108, &[2])),
        ] {
            let held = &broken;
            for input in [coin, pc] {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    let refusal = ask(&*pool, held, &clock, input, 1_000_000, mode).unwrap_err();
                    assert!(!matches!(refusal, Refusal::NoDepth), "{what}");
                    assert_eq!(
                        at_spot(&*pool, held, &clock, input, 1_000_000, mode),
                        Err(refusal),
                        "{what}: {input}, {mode:?}"
                    );
                }
            }
        }
        // A side with nothing: no rate either way.
        let drained = chain.clone().patched(&vault, 64, &0u64.to_le_bytes());
        same(&*pool, &drained, 1_000, "an empty side");
        assert_eq!(
            at_spot(&*pool, &drained, &clock, coin, u64::MAX, Mode::ExactOut),
            Err(Refusal::NoDepth)
        );
    }
    // A vault at the most a balance can be takes no atom more: nothing
    // trades into it, and the other way has its rate.
    let full = chain
        .clone()
        .patched(&coin_vault, 64, &u64::MAX.to_le_bytes());
    for mode in [Mode::ExactIn, Mode::ExactOut] {
        assert_eq!(
            at_spot(&*pool, &full, &clock, coin, 1, mode),
            Err(Refusal::NoDepth)
        );
        assert_eq!(
            ask(&*pool, &full, &clock, coin, 1_000_000, mode),
            Err(Refusal::NoDepth)
        );
        assert!(at_spot(&*pool, &full, &clock, pc, 1, mode).is_ok());
    }
    // An amount the pool cannot fill has its rate all the same, and an
    // amount too small to be paid an atom.
    let reserve = balance(&chain, &pc_vault);
    assert_eq!(
        ask(&*pool, &chain, &clock, coin, reserve, Mode::ExactOut),
        Err(Refusal::NoDepth)
    );
    assert!(at_spot(&*pool, &chain, &clock, coin, reserve, Mode::ExactOut).is_ok());
    assert_eq!(
        ask(&*pool, &chain, &clock, coin, 1, Mode::ExactIn),
        Err(Refusal::NoDepth)
    );
    assert_eq!(
        at_spot(&*pool, &chain, &clock, coin, 1, Mode::ExactIn),
        Ok(1)
    );
    // What it read: the two vaults, the coin's first, as a quote; and no
    // address was derived for any of this.
    chain.asked();
    for input in [coin, pc] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            at_spot(&*pool, &chain, &clock, input, 1_000_000, mode).unwrap();
            assert_eq!(chain.asked(), [coin_vault, pc_vault], "{input}, {mode:?}");
        }
    }
    assert_eq!(derived(), before);
}

/// **A pool worked out answers as it reads, and reads nothing**
/// ([`check::worked_out`]), on every recorded pool: those that do not
/// trade are refused as they read.
#[test]
fn a_pool_worked_out_answers_as_it_reads_and_reads_nothing() {
    let mut priced = 0;
    for (name, ..) in POOLS {
        let recorded = case(name);
        let pool = open(&recorded.chain, recorded.key);
        let amounts = [1, 1_000_000, 5_000_000_000, u64::MAX];
        let held = check::worked_out(&*pool, &amounts, &recorded.chain, &recorded.clock)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        priced += u32::from(held.priced > 0);
    }
    assert!(priced > 3, "{priced}");
}
