//! The module, from the outside: a registry's view of it, real curves of
//! mainnet opened from their accounts (`data/README.md`), and accounts
//! written by hand where a test needs a state the recorded ones do not
//! have.
//!
//! What a swap pays is proved against the venue's program in the
//! conformance bench. The questions here are the module's own: what it
//! refuses and why, which accounts it reads, which instruction it builds
//! for whom, what it declares beside it, and that it derives nothing but
//! a wallet's token accounts.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use dad_token::address::{RENT_SYSVAR, SYSTEM_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::pda;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, Inverse, Kind, LegReq,
    Mode, Moved, Named, Pool, Query, Refusal, Registry, Role, SignerBound, Venue, VenueId, Walk,
};
use dad_venue_raydium_launchlab::accounts::PoolState;
use dad_venue_raydium_launchlab::program::{self, AUTHORITY, EVENT_AUTHORITY, PROGRAM};
use dad_venue_raydium_launchlab::trade;
use dad_venue_raydium_launchlab::{LaunchLabPool, MODULE};

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

/// The rent of a byte at the slots of the cases.
const RATE: u64 = 2_575;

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
    fn without(&self, key: &Address) -> Chain {
        let mut less = self.clone();
        less.held.remove(key);
        less.absent.retain(|k| k != key);
        less
    }

    fn gone(&self, key: &Address) -> Chain {
        let mut less = self.without(key);
        less.absent.push(*key);
        less
    }

    fn written(&self, key: &Address, at: usize, bytes: &[u8]) -> Chain {
        let mut more = self.clone();
        let account = more.held.get_mut(key).unwrap();
        let mut data = account.data.to_vec();
        data[at..at + bytes.len()].copy_from_slice(bytes);
        account.data = Arc::from(data);
        more
    }
}

/// A recorded curve: the chain its case holds, its clock, and the curve's
/// address.
/// The length of the curve's fee vaults, as the one on chain says: each
/// curve recorded holds one of its two.
fn vault_len(chain: &Chain, vaults: &[Address; 2]) -> usize {
    vaults
        .iter()
        .find_map(|vault| chain.held.get(vault))
        .expect("a fee vault on chain")
        .data
        .len()
}

/// How many of `vaults` the chain says are not there.
fn lacking(chain: &Chain, vaults: &[Address]) -> u64 {
    vaults
        .iter()
        .filter(|vault| !chain.held.contains_key(vault))
        .count() as u64
}

fn recorded(name: &str) -> (Chain, Clock, Address) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name);
    let index = std::fs::read_to_string(dir.join("accounts.tsv")).unwrap();
    let mut chain = Chain::default();
    let mut clock = None;
    let mut pool = None;
    for line in index.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.as_slice() {
            ["clock", slot, unix, epoch] => {
                clock = Some(Clock {
                    slot: slot.parse().unwrap(),
                    unix_timestamp: unix.parse().unwrap(),
                    epoch: epoch.parse().unwrap(),
                })
            }
            [address, "absent"] => chain.absent.push(address.parse().unwrap()),
            [address, owner] => {
                let address: Address = address.parse().unwrap();
                let data = std::fs::read(dir.join(format!("{address}.bin"))).unwrap();
                let owner: Address = owner.parse().unwrap();
                if owner == PROGRAM && data.len() == PoolState::LEN {
                    pool = Some(address);
                }
                chain.held.insert(
                    address,
                    Account {
                        data: Arc::from(data),
                        owner,
                        lamports: 1,
                    },
                );
            }
            other => panic!("{name}: {other:?}"),
        }
    }
    // The `Rent` sysvar of the cases: 5,080 lamports a byte, a threshold
    // of one, and the share burnt.
    let mut rent = Vec::new();
    rent.extend_from_slice(&RATE.to_le_bytes());
    rent.extend_from_slice(&1f64.to_le_bytes());
    rent.push(50);
    chain.held.insert(
        RENT_SYSVAR,
        Account {
            data: Arc::from(rent),
            owner: Address::from_str_const("Sysvar1111111111111111111111111111111111111"),
            lamports: 1,
        },
    );
    (chain, clock.unwrap(), pool.unwrap())
}

fn opened(chain: &Chain, at: &Address) -> LaunchLabPool {
    LaunchLabPool::at(*at, chain).unwrap_or_else(|refusal| panic!("{at}: {refusal}"))
}

fn query<'a>(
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

fn request(
    pool: &LaunchLabPool,
    input: Address,
    amount_in: u64,
    amount_out: u64,
    mode: Mode,
) -> LegReq {
    LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: TRADER,
        input,
        output: pool.pair().other(&input).unwrap().mint,
        amount_in,
        amount_out,
        slippage_bps: 0,
        mode,
        walk_steps: None,
        walk: Walk::WIDEST,
    }
}

/// The module says who it is, and a registry takes it beside nothing.
#[test]
fn the_module_says_what_its_venue_is() {
    let info = MODULE.info();
    assert_eq!(info.id, VenueId(5));
    assert_eq!(
        (info.name, info.label),
        ("RaydiumLaunchLab", "RaydiumLaunchpad")
    );
    // Every spelling today's quotes accept, and the label it had.
    for spelling in [
        "Raydium Launchpad",
        "launchpad",
        "launchlab",
        "RaydiumLaunchLab",
        "Raydium LaunchLab",
    ] {
        assert!(info.answers_to(spelling), "{spelling}");
    }
    assert_eq!(info.program, PROGRAM);
    assert_eq!(info.kind, Kind::Curve);
    assert_eq!(info.inverse, Inverse::Closed);
    assert!(info.pins_output.buy && info.pins_output.sell);
    assert_eq!(info.signer_bound_output, SignerBound::NEITHER);
    assert!(info.answers_to("raydium launchpad"));
    let registry = Registry::new([&MODULE as &'static dyn Venue]).unwrap();
    assert!(registry.by_name("LaunchLab").is_some());
    let row = MODULE.row().of(info).unwrap();
    assert_eq!(row.venue_id, 5);
    assert_eq!(row.active_rules().len(), 2);
}

/// **A curve opens from its account, its two configs and its mints**, and
/// a quote and a leg ask for nothing else but what `reads` lists; each
/// account it lacks is answered with its address, never with a default.
#[test]
fn every_account_a_curve_reads_is_asked_for_by_its_address() {
    for name in ["sol", "xstock", "taxed-quote"] {
        let (chain, clock, at) = recorded(name);
        let pool = opened(&chain, &at);
        let s = *pool.state();
        for needed in [
            at,
            s.global_config,
            s.platform_config,
            s.base_mint,
            s.quote_mint,
        ] {
            assert_eq!(
                LaunchLabPool::at(at, &chain.without(&needed)).err(),
                Some(Refusal::NotHeld(needed)),
                "{name}: {needed}"
            );
            assert_eq!(
                LaunchLabPool::at(at, &chain.gone(&needed)).err(),
                Some(Refusal::Absent(needed)),
                "{name}: {needed}"
            );
        }
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let reads = pool.reads(&input, Walk::WIDEST, &chain);
            chain.asked.borrow_mut().clear();
            let quoted = pool.quote(&query(&chain, &clock, input, 1_000_000_000, Mode::ExactIn));
            let req = request(&pool, input, 1_000_000_000, 1, Mode::ExactIn);
            pool.leg(&req, &chain, &clock).unwrap();
            for asked in chain.asked.borrow().iter() {
                assert!(
                    reads.contains(asked) || *asked == s.quote_mint,
                    "{name}: {asked} is read and not listed"
                );
            }
            // Each account of the list a quote reads, held no more.
            for listed in &reads {
                let less = chain.without(listed);
                let again = pool.quote(&query(&less, &clock, input, 1_000_000_000, Mode::ExactIn));
                if again != quoted {
                    assert_eq!(again, Err(Refusal::NotHeld(*listed)), "{name}: {listed}");
                }
            }
        }
    }
}

/// A curve under another owner is not one, and neither is a config.
#[test]
fn bytes_under_another_owner_are_not_a_curve() {
    let (chain, _, at) = recorded("sol");
    let pool = opened(&chain, &at);
    for owned in [at, pool.state().global_config, pool.state().platform_config] {
        let mut other = chain.clone();
        other.held.get_mut(&owned).unwrap().owner = TOKEN_PROGRAM;
        assert!(
            matches!(LaunchLabPool::at(at, &other), Err(Refusal::Degenerate(_))),
            "{owned}"
        );
    }
    // A curve's bytes cut short, or of another name.
    let short = chain.written(&at, 0, &[0]);
    assert!(matches!(
        LaunchLabPool::at(at, &short),
        Err(Refusal::Degenerate(_))
    ));
}

/// **What the curve's account and configs say that the module does not
/// know is refused**: a status, a migration, a curve kind.
#[test]
fn a_kind_the_module_does_not_know_is_refused() {
    let (chain, _, at) = recorded("sol");
    let pool = opened(&chain, &at);
    let global = pool.state().global_config;
    for (key, at_byte, byte) in [
        (at, 17, 3u8),
        (at, 20, 2),
        (global, 16, 1),
        (global, 16, 2),
        (global, 16, 3),
    ] {
        let written = chain.written(&key, at_byte, &[byte]);
        assert!(
            matches!(
                LaunchLabPool::at(at, &written),
                Err(Refusal::Unsupported(_))
            ),
            "{key} @{at_byte} = {byte}"
        );
    }
    // A config of another quote, and fees of the whole.
    let other_quote = chain.written(&global, 83, &[7; 32]);
    assert!(matches!(
        LaunchLabPool::at(at, &other_quote),
        Err(Refusal::Degenerate(_))
    ));
    let whole = chain.written(
        &pool.state().platform_config,
        104,
        &1_000_000u64.to_le_bytes(),
    );
    assert!(matches!(pool.rates(&whole), Err(Refusal::Degenerate(_))));
}

/// **A curve that is not raising has no quote and no leg**: complete and
/// waiting for its migration, or migrated. It says which, and the migrated
/// one what it raised.
#[test]
fn a_curve_that_does_not_raise_has_no_quote_and_no_leg() {
    let (chain, clock, at) = recorded("migrated");
    let pool = opened(&chain, &at);
    assert_eq!(pool.state().status, 2);
    let (sol_chain, sol_clock, sol_at) = recorded("sol");
    let complete = sol_chain.written(&sol_at, 17, &[1]);
    let waiting = opened(&complete, &sol_at);
    let raised = pool.state().total_quote_fund_raising;
    assert_eq!(pool.moved(), Moved::Landed { raised });
    assert_eq!(waiting.moved(), Moved::Waits);
    assert_eq!(opened(&sol_chain, &sol_at).moved(), Moved::Unsaid);
    for (pool, chain, clock, why) in [
        (&pool, &chain, &clock, "the curve migrated"),
        (
            &waiting,
            &complete,
            &sol_clock,
            "the curve is complete and waits for its migration",
        ),
    ] {
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                assert_eq!(
                    pool.quote(&query(chain, clock, input, 1_000, mode)),
                    Err(Refusal::Inactive(why))
                );
                assert_eq!(
                    pool.leg(&request(pool, input, 1_000, 1, mode), chain, clock),
                    Err(Decline::Layout(why))
                );
            }
        }
    }
}

/// **A curve's account names its pair, says whether it trades and is
/// found from either mint**, before the curve is opened, and each answer
/// is held to the curve opened from it (`check::bytes`): on the curves
/// recorded raising and migrated, and on one written complete. The bytes
/// of a config, or of a status the module does not know, say nothing.
#[test]
fn a_curves_account_names_its_pair_says_whether_it_trades_and_is_found() {
    let (sol_chain, sol_clock, sol_at) = recorded("sol");
    let mut states: Vec<(&str, Chain, Clock, Address, bool)> = ["sol", "xstock", "taxed-quote"]
        .into_iter()
        .map(|name| {
            let (chain, clock, at) = recorded(name);
            (name, chain, clock, at, true)
        })
        .collect();
    let (chain, clock, at) = recorded("migrated");
    states.push(("migrated", chain, clock, at, false));
    let complete = sol_chain.written(&sol_at, 17, &[1]);
    states.push(("complete", complete, sol_clock, sol_at, false));
    for (name, chain, clock, at, trades) in &states {
        let pool = opened(chain, at);
        check::bytes(&MODULE, &pool, chain, clock).unwrap_or_else(|why| panic!("{name}: {why}"));
        let data = &chain.held[at].data[..];
        let state = pool.state();
        assert_eq!(
            MODULE.names(Role::Pool, data),
            Some(Named {
                mints: [state.base_mint, state.quote_mint],
                vaults: [Some(state.base_vault), Some(state.quote_vault)],
            }),
            "{name}"
        );
        assert_eq!(MODULE.trading(Role::Pool, data), Some(*trades), "{name}");
        for mint in [state.base_mint, state.quote_mint] {
            let scans = MODULE.scan(&mint);
            assert_eq!(
                scans
                    .iter()
                    .filter(|scan| scan.matches(&PROGRAM, data))
                    .count(),
                1,
                "{name}: {mint}"
            );
            assert!(
                !scans.iter().any(|scan| scan.matches(&TOKEN_PROGRAM, data)),
                "{name}"
            );
        }
        assert!(!MODULE
            .scan(&key(9))
            .iter()
            .any(|scan| scan.matches(&PROGRAM, data)));
        assert_eq!(MODULE.names(Role::Config, data), None, "{name}");
        assert_eq!(MODULE.trading(Role::Config, data), None, "{name}");
    }
    for status in [3, 255] {
        let unknown = sol_chain.written(&sol_at, 17, &[status]);
        assert_eq!(
            MODULE.trading(Role::Pool, &unknown.held[&sol_at].data),
            None
        );
    }
}

/// Zero is answered before anything else; a mint that is not the curve's
/// is not the pool.
#[test]
fn zero_and_another_mint_are_answered_first() {
    let (chain, clock, at) = recorded("sol");
    let pool = opened(&chain, &at);
    let empty = Chain::default();
    assert!(matches!(
        pool.quote(&query(&empty, &clock, key(9), 0, Mode::ExactOut)),
        Err(Refusal::Degenerate(_))
    ));
    assert_eq!(
        pool.quote(&query(&chain, &clock, key(9), 5, Mode::ExactIn)),
        Err(Refusal::NotThePool)
    );
    let mut req = request(&pool, WRAPPED_SOL_MINT, 5, 1, Mode::ExactIn);
    req.output = key(9);
    assert!(matches!(
        pool.leg(&req, &chain, &clock),
        Err(Decline::Layout(_))
    ));
}

/// **The leg is the program's instruction**: its eighteen accounts with
/// the wallet's own two token accounts and the curve's fee vaults, the
/// request's limit, zero included, where the program reads it, and the
/// input where the leg says. And what the descriptor says of the venue
/// holds on it, each way, for the trader and for another wallet.
#[test]
fn the_leg_is_the_programs_instruction_and_the_descriptor_holds() {
    for name in ["sol", "xstock", "taxed-quote"] {
        let (chain, clock, at) = recorded(name);
        let pool = opened(&chain, &at);
        let pair = pool.pair();
        for (input, buy) in [(pair.quote.mint, true), (pair.base.mint, false)] {
            let quoted = pool
                .quote(&query(&chain, &clock, input, 1_000_000_000, Mode::ExactIn))
                .or_else(|_| pool.quote(&query(&chain, &clock, input, 1_000_000, Mode::ExactIn)));
            let Ok(quoted) = quoted else {
                // A curve that sold nothing buys nothing back.
                assert_eq!(pool.state().real_base, 0, "{name}");
                continue;
            };
            let amount = if pool
                .quote(&query(&chain, &clock, input, 1_000_000_000, Mode::ExactIn))
                .is_ok()
            {
                1_000_000_000
            } else {
                1_000_000
            };
            let req = request(&pool, input, amount, quoted.amount, Mode::ExactIn);
            check::descriptor(&MODULE, &pool, &req, &OTHER_WALLET, &chain, &clock)
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            let leg = pool
                .leg(
                    &LegReq {
                        amount_out: 0,
                        ..req
                    },
                    &chain,
                    &clock,
                )
                .unwrap();
            let gives = pair.side(&input).unwrap();
            let receives = pair.other(&input).unwrap();
            let source = pda::ata(&TRADER, &gives.token_program, &gives.mint).unwrap();
            let destination = pda::ata(&TRADER, &receives.token_program, &receives.mint).unwrap();
            assert_eq!((leg.source, leg.destination), (source, destination));
            let (base_account, quote_account) = if buy {
                (destination, source)
            } else {
                (source, destination)
            };
            let s = pool.state();
            let named: Vec<(Address, bool, bool)> = leg
                .swap
                .accounts
                .iter()
                .map(|m| (m.pubkey, m.is_signer, m.is_writable))
                .collect();
            assert_eq!(
                named,
                [
                    (TRADER, true, true),
                    (AUTHORITY, false, false),
                    (s.global_config, false, false),
                    (s.platform_config, false, false),
                    (at, false, true),
                    (base_account, false, true),
                    (quote_account, false, true),
                    (s.base_vault, false, true),
                    (s.quote_vault, false, true),
                    (pair.base.mint, false, false),
                    (pair.quote.mint, false, false),
                    (pair.base.token_program, false, false),
                    (pair.quote.token_program, false, false),
                    (EVENT_AUTHORITY, false, false),
                    (PROGRAM, false, false),
                    (SYSTEM_PROGRAM, false, false),
                    (
                        program::platform_fee_vault(&s.platform_config, &s.quote_mint).unwrap(),
                        false,
                        true
                    ),
                    (
                        program::creator_fee_vault(&s.creator, &s.quote_mint).unwrap(),
                        false,
                        true
                    ),
                ],
                "{name}"
            );
            let word = |at: u16| {
                let at = usize::from(at);
                u64::from_le_bytes(leg.swap.data[at..at + 8].try_into().unwrap())
            };
            assert_eq!(
                (word(trade::FIRST_AMOUNT_AT), word(trade::SECOND_AMOUNT_AT)),
                (amount, 0),
                "{name}"
            );
            assert_eq!(leg.amount_in_at, Some(trade::FIRST_AMOUNT_AT));
            // The fee vault the chain lacks is created with the
            // trader's lamports: its rent, and nothing to pay ahead.
            let vaults = [pool.platform_fee_vault(), pool.creator_fee_vault()];
            let rent = dad_token::rent::exempt(vault_len(&chain, &vaults), RATE);
            assert_eq!(
                (leg.payer_rent, leg.before.len()),
                (rent * lacking(&chain, &vaults), 0),
                "{name}"
            );
        }
    }
}

/// **A missing fee vault is the payer's rent**: the swap creates it with
/// the trader's lamports, and the leg declares its rent exactly where the
/// caller holds what decides it, as a ceiling where the trader pays and
/// the caller does not, and has another payer send it to the trader first.
/// A caller that does not hold what decides it has no leg for another
/// payer, and is told which account it lacks.
#[test]
fn a_missing_fee_vault_is_the_payers_rent() {
    for name in ["sol", "xstock", "taxed-quote"] {
        let (chain, clock, at) = recorded(name);
        let pool = opened(&chain, &at);
        let input = pool.pair().quote.mint;
        let vaults = [pool.platform_fee_vault(), pool.creator_fee_vault()];
        let len = vault_len(&chain, &vaults);
        let at_rate = |rate: u64| dad_token::rent::exempt(len, rate);
        let lacked = lacking(&chain, &vaults);
        let req = request(&pool, input, 1_000_000, 1, Mode::ExactIn);
        let sponsored = LegReq {
            payer: PAYER,
            ..req
        };
        let present = pool.leg(&req, &chain, &clock).unwrap();
        for missing in [vec![vaults[0]], vec![vaults[1]], vaults.to_vec()] {
            let mut less = chain.clone();
            for vault in &missing {
                less = less.gone(vault);
            }
            let count = lacking(&less, &vaults);
            let leg = pool.leg(&req, &less, &clock).unwrap();
            assert_eq!(leg.payer_rent, at_rate(RATE) * count, "{name}");
            assert!(leg.before.is_empty(), "{name}");
            assert_eq!(leg.rent_ahead, 0, "{name}");
            assert_eq!(
                leg.compute_units > present.compute_units,
                count > lacked,
                "{name}"
            );
            let theirs = pool.leg(&sponsored, &less, &clock).unwrap();
            assert_eq!(theirs.payer_rent, leg.payer_rent, "{name}");
            assert_eq!(theirs.before.len(), 1, "{name}");
            // Paid ahead to the trader, all of it.
            assert_eq!(theirs.rent_ahead, leg.payer_rent, "{name}");
            let pay = &theirs.before[0];
            assert_eq!(pay.program_id, SYSTEM_PROGRAM);
            assert_eq!(
                pay.accounts
                    .iter()
                    .map(|m| (m.pubkey, m.is_signer, m.is_writable))
                    .collect::<Vec<_>>(),
                [(PAYER, true, true), (TRADER, false, true)]
            );
            assert_eq!(pay.data[4..12], leg.payer_rent.to_le_bytes(), "{name}");
            // The rate not held: a ceiling for the trader, nothing for
            // another payer.
            let no_rate = less.without(&RENT_SYSVAR);
            assert_eq!(
                pool.leg(&req, &no_rate, &clock).unwrap().payer_rent,
                at_rate(dad_token::rent::LAMPORTS_PER_BYTE_CEILING) * count
            );
            assert_eq!(
                pool.leg(&sponsored, &no_rate, &clock),
                Err(Decline::NotHeld(RENT_SYSVAR))
            );
        }
        // A vault not held: budgeted as missing for the trader, named for
        // another payer.
        for vault in vaults {
            let unknown = chain.without(&vault);
            let other = vaults.into_iter().find(|v| *v != vault).unwrap();
            assert_eq!(
                pool.leg(&req, &unknown, &clock).unwrap().payer_rent,
                at_rate(RATE) * (1 + lacking(&chain, &[other]))
            );
            assert_eq!(
                pool.leg(&sponsored, &unknown, &clock),
                Err(Decline::NotHeld(vault))
            );
        }
    }
}

/// **A pinned buy of more than the curve has left has no leg**: the
/// program fills it in part, and the trader would receive less than it
/// pinned.
#[test]
fn a_pinned_buy_past_what_is_left_has_no_leg() {
    let (chain, clock, at) = recorded("sol");
    let pool = opened(&chain, &at);
    let left = pool.curve().left().unwrap();
    let input = pool.pair().quote.mint;
    assert!(pool
        .quote(&query(&chain, &clock, input, left, Mode::ExactOut))
        .is_ok());
    assert_eq!(
        pool.quote(&query(&chain, &clock, input, left + 1, Mode::ExactOut)),
        Err(Refusal::NoDepth)
    );
    let ok = request(&pool, input, u64::MAX / 4, left, Mode::ExactOut);
    assert!(pool.leg(&ok, &chain, &clock).is_ok());
    let past = request(&pool, input, u64::MAX / 4, left + 1, Mode::ExactOut);
    assert!(matches!(
        pool.leg(&past, &chain, &clock),
        Err(Decline::Layout(_))
    ));
    // With the input pinned the program takes what all of it costs and
    // pays what is left: no full-fill quote, but a budget quote and a leg.
    let all = pool
        .curve()
        .buy_exact_out(&pool.rates(&chain).unwrap(), left)
        .unwrap()
        .taken;
    assert_eq!(
        pool.quote(&query(&chain, &clock, input, all + 1, Mode::ExactIn)),
        Err(Refusal::NoDepth)
    );
    let (paid, quote) = pool
        .quote_with_budget(&query(&chain, &clock, input, all * 2, Mode::ExactIn))
        .unwrap();
    assert_eq!((paid, quote.amount), (all, left));
    assert!(pool
        .leg(
            &request(&pool, input, all + 1, 1, Mode::ExactIn),
            &chain,
            &clock
        )
        .is_ok());
}

/// **What a leg is declared at**, by its parts: on the curve quoted in
/// wrapped SOL, whose two fee vaults the program finds, at their
/// addresses and at those of the bare seeds, at five tries past the first
/// in all, whose platform and creator are both paid and whose creator's
/// vault is not on chain yet, a buy with its input pinned is the swap,
/// five tries, two fees paid into vaults, a fill in part and the
/// creator's vault created, and the wallets' two accounts at their costliest: 6
/// units for the transfer of wrapped SOL from the trader's, under SPL
/// Token, and 1 for the delegate it can clear, nothing for the coin's to
/// it, also under SPL Token, and 29 for each account the program reads; and each fee vault the swap
/// creates adds its creation.
#[test]
fn a_leg_is_declared_at_the_sum_of_its_parts() {
    let (chain, clock, at) = recorded("sol");
    let pool = opened(&chain, &at);
    let input = pool.pair().quote.mint;
    let buy = pool
        .leg(
            &request(&pool, input, 1_000_000, 1, Mode::ExactIn),
            &chain,
            &clock,
        )
        .unwrap();
    let wallets = 6 + 1 + 2 * 29;
    // The creator's vault is not on chain: the swap creates it.
    let creation = 11_400;
    assert_eq!(
        buy.compute_units,
        47_200 + 5 * 1_500 + 2 * 1_900 + 2_800 + wallets + creation
    );
    let pinned = pool
        .leg(
            &request(&pool, input, u64::MAX / 4, 1_000, Mode::ExactOut),
            &chain,
            &clock,
        )
        .unwrap();
    assert_eq!(
        pinned.compute_units,
        47_200 + 5 * 1_500 + 2 * 1_900 + 250 + wallets + creation
    );
    let less = chain.gone(&pool.platform_fee_vault());
    let created = pool
        .leg(
            &request(&pool, input, 1_000_000, 1, Mode::ExactIn),
            &less,
            &clock,
        )
        .unwrap();
    assert_eq!(created.compute_units, buy.compute_units + creation);
}

/// **A followed curve derives nothing**: a quote derives no address and
/// allocates nothing a caller sees; opening it again keeps the fee vaults
/// it derived, and is the curve opened from the venue.
#[test]
fn a_followed_curve_derives_nothing() {
    let (chain, clock, at) = recorded("xstock");
    let pool = opened(&chain, &at);
    let before = pda::count::derived();
    for input in [pool.pair().quote.mint, pool.pair().base.mint] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            let _ = pool.quote(&query(&chain, &clock, input, 1_000_000, mode));
        }
    }
    let again = Pool::reopen(&pool, &chain).unwrap().unwrap();
    assert_eq!(
        pda::count::derived(),
        before,
        "a quote or a reopening derived an address"
    );
    let fresh = MODULE.open(&Candidate::account(at), &chain).unwrap();
    for input in [pool.pair().quote.mint, pool.pair().base.mint] {
        let q = query(&chain, &clock, input, 1_000_000, Mode::ExactIn);
        assert_eq!(again.quote(&q), fresh.quote(&q));
    }
    // A curve whose account names another creator derives its vault again.
    let other = chain.written(&at, 333, &[7; 32]);
    let moved = Pool::reopen(&pool, &other).unwrap().unwrap();
    assert!(pda::count::derived() > before);
    let leg = moved.leg(
        &request(&pool, pool.pair().quote.mint, 1_000_000, 1, Mode::ExactIn),
        &other,
        &clock,
    );
    assert_eq!(
        leg.unwrap().swap.accounts[17].pubkey,
        program::creator_fee_vault(&key(7), &pool.state().quote_mint).unwrap()
    );
}

/// **The coin's curve in wrapped SOL is derived from the coin**; the
/// curve's two configs and its account are told for what they are.
#[test]
fn a_coin_gives_its_curve_in_wrapped_sol() {
    let (chain, _, at) = recorded("sol");
    let pool = opened(&chain, &at);
    let candidates = MODULE.derive(&pool.pair().base.mint);
    assert_eq!(candidates, [Candidate::of_mint(at, pool.pair().base.mint)]);
    let info = MODULE.info();
    for (address, role) in [
        (at, Role::Pool),
        (pool.state().global_config, Role::Config),
        (pool.state().platform_config, Role::Config),
    ] {
        let account = &chain.held[&address];
        assert_eq!(info.role(&account.owner, &account.data), Some(role));
    }
    // The migrated curve's successor is the pool its case holds, of the
    // program the module says; the curve's bytes under that program are
    // none of this venue's.
    let (migrated_chain, _, migrated_at) = recorded("migrated");
    let migrated = opened(&migrated_chain, &migrated_at);
    let (program_of_it, successor) = migrated.successor().unwrap();
    assert_eq!(migrated_chain.held[&successor].owner, program_of_it);
    let account = &chain.held[&at];
    assert_eq!(info.role(&program_of_it, &account.data), None);
}

/// Nothing panics on bytes of any length or content, in the place of the
/// curve or of either config.
#[test]
fn no_bytes_make_the_module_panic() {
    let (chain, clock, at) = recorded("taxed-quote");
    let pool = opened(&chain, &at);
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for target in [at, pool.state().global_config, pool.state().platform_config] {
        let len = chain.held[&target].data.len();
        for _ in 0..2_000 {
            let mut data = chain.held[&target].data.to_vec();
            for _ in 0..(next() % 8 + 1) {
                let at_byte = (next() as usize) % len;
                data[at_byte] = next() as u8;
            }
            if next() % 5 == 0 {
                data.truncate((next() as usize) % (len + 1));
            }
            for role in [Role::Pool, Role::Config] {
                let _ = MODULE.names(role, &data);
                let _ = MODULE.trading(role, &data);
            }
            let mut written = chain.clone();
            written.held.get_mut(&target).unwrap().data = Arc::from(data);
            if let Ok(curve) = LaunchLabPool::at(at, &written) {
                for input in [curve.pair().quote.mint, curve.pair().base.mint] {
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        let amount = next();
                        let _ = curve.quote(&query(&written, &clock, input, amount, mode));
                        let _ = curve.leg(
                            &request(&curve, input, amount, next(), mode),
                            &written,
                            &clock,
                        );
                    }
                }
            }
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

/// **The spot answer is held to the contract's page** ([`check::spot`],
/// and [`check::spot_net`] between the amounts the curve itself moves
/// where a mint withholds), on the recorded curves, each way: no quote
/// pays more than its answer nor a pinned one takes less, the answers are
/// one rate rounded once, the curve's own quotes point to it, and a curve
/// that sold nothing has nothing to buy back at any amount. What each mint
/// leaves of a transfer is read from the mint, by the token program's own
/// arithmetic.
#[test]
fn the_spot_answer_is_held_to_the_contracts_page() {
    let mut all = Vec::new();
    for name in ["sol", "xstock", "taxed-quote"] {
        let (chain, clock, at) = recorded(name);
        let pool = opened(&chain, &at);
        let pair = pool.pair();
        let fee = |side: &dad_venue::Side| {
            dad_token::mint::transfer_fee(&chain, &side.mint, &side.token_program).unwrap()
        };
        let (coin_fee, quote_fee) = (fee(&pair.base), fee(&pair.quote));
        let leaves = |fee: &Option<dad_token::fee::TransferFeeConfig>, sent: u64| match fee {
            Some(fee) => fee.amount_after_fee(sent, clock.epoch).unwrap(),
            None => sent,
        };
        let coin = |sent: u64| leaves(&coin_fee, sent);
        let quote = |sent: u64| leaves(&quote_fee, sent);
        for (input, kept) in [
            (
                pair.quote.mint,
                check::Kept {
                    input: &quote,
                    output: &coin,
                },
            ),
            (
                pair.base.mint,
                check::Kept {
                    input: &coin,
                    output: &quote,
                },
            ),
        ] {
            let held = check::spot_net(
                &pool,
                &input,
                &spot_ladder(),
                Walk::WIDEST,
                &chain,
                &clock,
                Some(&kept),
            )
            .unwrap_or_else(|why| panic!("{name}, {input} in: {why}"));
            all.push((
                held.answered,
                held.quoted,
                held.pinned,
                held.refused,
                held.pointed,
            ));
        }
    }
    assert_eq!(
        all,
        [
            (58, 32, 45, 0, 10),
            (0, 0, 0, 58, 0),
            (58, 29, 45, 0, 6),
            (58, 18, 20, 0, 0),
            (58, 28, 45, 0, 14),
            (58, 15, 17, 0, 0),
        ]
    );
}

/// **The spot answer reads what a quote reads and derives nothing**, and
/// is refused as a quote is for what the curve is: a curve that does not
/// raise, a config not held, a mint that is not the curve's.
#[test]
fn the_spot_answer_reads_what_a_quote_reads() {
    let (chain, clock, at) = recorded("xstock");
    let pool = opened(&chain, &at);
    let before = pda::count::derived();
    for input in [pool.pair().quote.mint, pool.pair().base.mint] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            chain.asked.borrow_mut().clear();
            let _ = pool.quote(&query(&chain, &clock, input, 1_000_000, mode));
            let quoted: Vec<Address> = chain.asked.borrow().clone();
            chain.asked.borrow_mut().clear();
            pool.at_spot(&query(&chain, &clock, input, 1_000_000, mode))
                .unwrap();
            assert_eq!(*chain.asked.borrow(), quoted, "{input}, {mode:?}");
            let config = pool.state().platform_config;
            assert_eq!(
                pool.at_spot(&query(
                    &chain.without(&config),
                    &clock,
                    input,
                    1_000_000,
                    mode
                )),
                Err(Refusal::NotHeld(config))
            );
        }
    }
    assert_eq!(pda::count::derived(), before);
    assert_eq!(
        pool.at_spot(&query(&chain, &clock, key(9), 1, Mode::ExactIn)),
        Err(Refusal::NotThePool)
    );
    let (migrated_chain, migrated_clock, migrated_at) = recorded("migrated");
    let migrated = opened(&migrated_chain, &migrated_at);
    assert_eq!(
        migrated.at_spot(&query(
            &migrated_chain,
            &migrated_clock,
            migrated.pair().quote.mint,
            1,
            Mode::ExactOut
        )),
        Err(Refusal::Inactive("the curve migrated"))
    );
}

/// **A pinned buy of more than the curve has left has no leg, whatever
/// the caller holds**: the curve's own account says what is left, and
/// the leg reads nothing else to decline it but the coin's mint where
/// the coin withholds a fee, which it names where it is not held. Without
/// a config the curve's quotes read, the buy past what is left has no leg
/// all the same; on a coin that withholds, an output under what is left
/// whose transfer needs more than is left is one too.
#[test]
fn a_pinned_buy_past_what_is_left_has_no_leg_whatever_the_caller_holds() {
    for name in ["sol", "taxed-quote"] {
        let (chain, clock, at) = recorded(name);
        let pool = opened(&chain, &at);
        let left = pool.curve().left().unwrap();
        let s = *pool.state();
        let input = pool.pair().quote.mint;
        let past = request(&pool, input, u64::MAX / 4, left + 1, Mode::ExactOut);
        for config in [s.global_config, s.platform_config] {
            assert!(
                matches!(
                    pool.leg(&past, &chain.without(&config), &clock),
                    Err(Decline::Layout(_))
                ),
                "{name}: {config} not held"
            );
        }
        let coin = pool.pair().base.mint;
        let fee =
            dad_token::mint::transfer_fee(&chain, &coin, &pool.pair().base.token_program).unwrap();
        if let Some(fee) = fee {
            // What leaves the vault for all that is left to arrive is
            // more than is left: no leg, and the mint is read for it.
            let short = fee.after_fee_at(left, Some(clock.epoch)).unwrap() + 1;
            let req = request(&pool, input, u64::MAX / 4, short, Mode::ExactOut);
            assert!(short <= left, "{name}");
            assert!(
                matches!(pool.leg(&req, &chain, &clock), Err(Decline::Layout(_))),
                "{name}: {short} pinned"
            );
            let without = chain.without(&coin).without(&s.global_config);
            assert_eq!(
                pool.leg(&req, &without, &clock),
                Err(Decline::NotHeld(coin)),
                "{name}: the coin's mint not held"
            );
        }
    }
}

/// **A curve worked out answers as it reads, and reads nothing**
/// ([`check::worked_out`]), and so does the curve a quote leaves: on every
/// recorded curve, one of a quote that withholds among them.
#[test]
fn a_curve_worked_out_answers_as_it_reads_and_reads_nothing() {
    let amounts = [1, 1_000_000, 5_000_000_000, 90_000_000_000, u64::MAX];
    let mut priced = Vec::new();
    for case in
        std::fs::read_dir(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data")).unwrap()
    {
        let path = case.unwrap().path();
        if !path.join("accounts.tsv").exists() {
            continue;
        }
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        let (chain, clock, at) = recorded(&name);
        let pool = opened(&chain, &at);
        let held = check::worked_out(&pool, &amounts, &chain, &clock)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        priced.push((name, held.priced > 0));
    }
    for name in ["sol", "xstock", "taxed-quote"] {
        assert!(priced.contains(&(name.to_owned(), true)), "{priced:?}");
    }
    // Fees of the whole swap: refused as they read.
    let (mut chain, clock, at) = recorded("sol");
    let config = opened(&chain, &at).state().global_config;
    let held = chain.held.get_mut(&config).unwrap();
    let mut data = held.data.to_vec();
    data[27..35].copy_from_slice(&1_000_000u64.to_le_bytes());
    held.data = Arc::from(data);
    let pool = opened(&chain, &at);
    let held = check::worked_out(&pool, &amounts, &chain, &clock).unwrap();
    assert_eq!(held.priced, 0);
}

/// **The fee vaults are shared**, the curve's other accounts are not: what
/// another curve's swap pays into them moves no quote of this one, and one
/// that goes is the leg's to see then, with the curve opened before.
///
/// Red (none shared, the trait's default): each swap of any curve of a
/// platform opened every curve of it again.
#[test]
fn the_fee_vaults_are_shared_and_what_they_hold_moves_no_quote() {
    for name in ["sol", "xstock", "taxed-quote"] {
        let (chain, clock, at) = recorded(name);
        let pool = opened(&chain, &at);
        let input = pool.pair().quote.mint;
        let vaults = [pool.platform_fee_vault(), pool.creator_fee_vault()];
        for key in pool.reads(&input, Walk::WIDEST, &chain).iter().chain([&at]) {
            assert_eq!(pool.shared(key), vaults.contains(key), "{name} {key}");
        }
        let query = |chain: &Chain| {
            pool.quote(&Query {
                accounts: chain,
                clock: &clock,
                input,
                amount: 1_000_000,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            })
            .unwrap()
        };
        let there: Vec<Address> = (vaults.iter().copied())
            .filter(|vault| chain.held.contains_key(vault))
            .collect();
        assert!(!there.is_empty(), "{name}");
        let req = request(&pool, input, 1_000_000, 1, Mode::ExactIn);
        let rent = pool.leg(&req, &chain, &clock).unwrap().payer_rent;
        for vault in there {
            let paid = chain.written(&vault, 64, &77_777_777u64.to_le_bytes());
            assert_eq!(query(&paid), query(&chain), "{name}");
            assert_eq!(pool.leg(&req, &paid, &clock).unwrap().payer_rent, rent);
            let gone = chain.gone(&vault);
            assert!(pool.leg(&req, &gone, &clock).unwrap().payer_rent > rent);
        }
    }
}
