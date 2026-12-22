//! **Recording a case**: one pool and what its swaps read, at one slot,
//! from a node: what the `record` tool does, and what the proof of a new
//! build records again at a fresh slot ([`crate::prove`]).
//!
//! The pool is opened by its venue's module, quoted both ways over a
//! ladder of amounts, and a leg is built for each quote: every account the
//! module asks for or names in an instruction is read from the chain,
//! again and again until one request, which is one slot, answers for all
//! of them. What the chain does not have at that slot is written down as
//! absent. Each program is named by the hash of its executable, which is
//! kept in the programs folder and not in the case.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use dad_token::address::{
    ASSOCIATED_TOKEN_PROGRAM, CLOCK_SYSVAR, RENT_SYSVAR, TOKEN_2022_PROGRAM, TOKEN_PROGRAM,
};
use dad_venue::{
    Account, Accounts, Address, Clock, Decline, Held, LegReq, Mode, Pool, Query, Refusal, Venue,
    Walk,
};

use crate::bench::{wallet, WALLETS};
use crate::case::{Case, ClockAt, Recorded};
use crate::local::Source;
use crate::pairs::{held_of, named_by};
use crate::rpc::Fetched;

/// The amounts a pool is asked for, each way and in each mode.
const LADDER: [u64; 8] = [
    1,
    1_000,
    100_000,
    10_000_000,
    1_000_000_000,
    20_000_000_000,
    500_000_000_000,
    10_000_000_000_000,
];

/// One answer of the chain: every address asked, at one slot.
struct Snapshot {
    accounts: BTreeMap<Address, Option<Fetched>>,
}

impl Accounts for Snapshot {
    fn get(&self, key: &Address) -> Held {
        match self.accounts.get(key) {
            Some(Some(account)) => Held::Present(Account {
                data: Arc::from(account.data.as_slice()),
                owner: account.owner,
                lamports: account.lamports,
            }),
            Some(None) => Held::Absent,
            None => Held::NotHeld,
        }
    }
}

fn clock_of(snapshot: &Snapshot) -> Result<ClockAt, String> {
    let data = match snapshot.accounts.get(&CLOCK_SYSVAR) {
        Some(Some(account)) if account.data.len() >= 40 => &account.data,
        _ => return Err("the chain's clock was not read".into()),
    };
    let word = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
    Ok(ClockAt {
        slot: word(0),
        epoch_start_timestamp: word(8) as i64,
        epoch: word(16),
        leader_schedule_epoch: word(24),
        unix_timestamp: word(32) as i64,
    })
}

/// The pool `address` names for `venue`: the account itself, or the pool
/// the venue keeps for that mint.
fn open(
    venue: &'static dyn Venue,
    address: &Address,
    snapshot: &Snapshot,
) -> Result<Arc<dyn Pool>, Refusal> {
    let mut first = None;
    for candidate in named_by(venue, address, snapshot) {
        match venue.open(&candidate, snapshot) {
            Ok(pool) => return Ok(pool),
            Err(refusal) => {
                // An account to read comes before a pool that is not one.
                if first.is_none() || matches!(refusal, Refusal::NotHeld(_)) {
                    first = Some(refusal);
                }
            }
        }
    }
    Err(first.expect("one candidate at least"))
}

/// What one pass over a snapshot found: every address the module asks
/// for or names, and the pool once it opens.
struct Wanted {
    keys: BTreeSet<Address>,
    pool: Option<Arc<dyn Pool>>,
}

/// Every address the module asks for or names for `address`'s pool on
/// this snapshot, and the pool once it opens.
fn wanted(
    venue: &'static dyn Venue,
    address: &Address,
    snapshot: &Snapshot,
    clock: &Clock,
) -> Result<Wanted, String> {
    let mut keys = BTreeSet::new();
    let pool = match open(venue, address, snapshot) {
        Ok(pool) => pool,
        Err(Refusal::NotHeld(key)) => {
            keys.insert(key);
            // The pool's own account, for a venue found by its mint.
            keys.extend(venue.derive(address).into_iter().map(|c| c.pool));
            return Ok(Wanted { keys, pool: None });
        }
        Err(refusal) => return Err(format!("{address}: {refusal}")),
    };
    keys.insert(pool.key());
    asks(&*pool, snapshot, clock, &mut keys);
    // Every other pair of its account whose two mints are held.
    let there = |key: &Address| matches!(snapshot.accounts.get(key), Some(Some(_)));
    if let Held::Present(account) = snapshot.get(&pool.key()) {
        let mut pairs = held_of(venue, &pool.key(), &account.data, there);
        // One pair is the pool opened above, by its mint where it takes one.
        pairs.retain(|_| venue.pairs(&account.data) > 1);
        for pair in pairs {
            match venue.open(&pair, snapshot) {
                Ok(pool) => asks(&*pool, snapshot, clock, &mut keys),
                Err(refusal) => return Err(format!("{address}, {}: {refusal}", pair.pair)),
            }
        }
    }
    // The wallets are the bench's own.
    for who in 0..WALLETS {
        keys.remove(&wallet(who));
    }
    Ok(Wanted {
        keys,
        pool: Some(pool),
    })
}

/// Adds every address the swaps of `pool` read and name on this snapshot.
fn asks(pool: &dyn Pool, snapshot: &Snapshot, clock: &Clock, keys: &mut BTreeSet<Address>) {
    let pair = pool.pair();
    for (input, output) in [(pair.base, pair.quote), (pair.quote, pair.base)] {
        keys.extend([input.mint, input.token_program]);
        // Each wallet's own token account of the mint, which a leg names
        // where the module builds one: also where it builds none on the
        // state recorded, and a proof moves the state to where it does.
        for who in 0..WALLETS {
            keys.extend(dad_token::pda::ata(
                &wallet(who),
                &input.token_program,
                &input.mint,
            ));
        }
        keys.extend(pool.reads(&input.mint, Walk::WIDEST, snapshot));
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            for amount in LADDER {
                let quoted = pool.quote(&Query {
                    accounts: snapshot,
                    clock,
                    input: input.mint,
                    amount,
                    mode,
                    walk: Walk::WIDEST,
                });
                let (amount_in, amount_out, walk_steps) = match (quoted, mode) {
                    (Ok(quoted), Mode::ExactIn) => (amount, quoted.amount, quoted.walk_steps),
                    (Ok(quoted), Mode::ExactOut) => (quoted.amount, amount, quoted.walk_steps),
                    (Err(Refusal::NotHeld(key)), _) => {
                        keys.insert(key);
                        continue;
                    }
                    // What a module refuses, a proof sends all the same,
                    // for one atom, to see the program refuse it: what
                    // that leg names is part of the case.
                    (Err(_), Mode::ExactIn) => (amount, 1, None),
                    (Err(_), Mode::ExactOut) => continue,
                };
                // Each of the bench's wallets trades: a venue that picks
                // an account from the wallet's bytes names another for
                // each.
                for who in 0..WALLETS {
                    let leg = pool.leg(
                        &LegReq {
                            trader: wallet(who),
                            recipient: wallet(who),
                            payer: wallet(who),
                            input: input.mint,
                            output: output.mint,
                            amount_in,
                            amount_out,
                            slippage_bps: 0,
                            mode,
                            walk_steps,
                            walk: Walk::WIDEST,
                        },
                        snapshot,
                        clock,
                    );
                    match leg {
                        Ok(leg) => {
                            for ix in leg.before.iter().chain([&leg.swap]) {
                                keys.insert(ix.program_id);
                                keys.extend(ix.accounts.iter().map(|meta| meta.pubkey));
                            }
                            for account in &leg.token_accounts {
                                keys.extend([account.address, account.mint, account.token_program]);
                            }
                        }
                        Err(Decline::NotHeld(key)) => {
                            keys.insert(key);
                        }
                        Err(_) => {}
                    }
                }
            }
        }
    }
}

/// **Records the case of `address`'s pool for the module named `venue`**
/// (by the name of its folder in `venues/`, its venue's name or label, as
/// [`crate::local::module`] finds it)
/// into `folder`, its programs' executables into `programs`, with the
/// accounts `also` names read at the same slot: from a node, or from
/// any other source that has the programs.
pub fn record(
    rpc: &dyn Source,
    venue: &str,
    address: &str,
    also: &[String],
    folder: &Path,
    programs: &Path,
) -> Result<(), String> {
    // By the name of its folder, its venue's name or label, or an alias.
    let (_, venue) = crate::local::module(venue)?;
    let address: Address = address
        .parse()
        .map_err(|_| format!("`{address}` is not an address"))?;
    let info = venue.info();

    // What every case holds: the chain's clock and rent, the programs a
    // swap's transaction calls around the venue's own.
    let mut keys: BTreeSet<Address> = [
        address,
        CLOCK_SYSVAR,
        RENT_SYSVAR,
        TOKEN_PROGRAM,
        TOKEN_2022_PROGRAM,
        ASSOCIATED_TOKEN_PROGRAM,
        info.program,
    ]
    .into();
    keys.extend(info.also_loads.iter().map(|(program, _)| *program));
    // What a proof of the case reads and the module does not name.
    for address in also {
        keys.insert(
            address
                .parse()
                .map_err(|_| format!("`{address}` is not an address"))?,
        );
    }

    let mut rounds = 0;
    let (slot, snapshot, pool) = loop {
        rounds += 1;
        if rounds > 12 {
            return Err("the accounts asked for do not settle".into());
        }
        let asked: Vec<Address> = keys.iter().copied().collect();
        let (slot, fetched) = rpc.read(&asked)?;
        let snapshot = Snapshot {
            accounts: asked.into_iter().zip(fetched).collect(),
        };
        let at = clock_of(&snapshot)?;
        let clock = Clock {
            slot: at.slot,
            unix_timestamp: at.unix_timestamp,
            epoch: at.epoch,
        };
        let found = wanted(venue, &address, &snapshot, &clock)?;
        if found.keys.is_subset(&keys) {
            let pool = found.pool.ok_or("the pool does not open")?;
            break (slot, snapshot, pool);
        }
        keys.extend(found.keys);
    };

    // The rate, then the threshold: the bench charges the rate on every
    // byte, which is the chain's rule while the threshold is one.
    let rent = match snapshot.accounts.get(&RENT_SYSVAR) {
        Some(Some(account)) if account.data.len() >= 16 => {
            if account.data[8..16] != 1f64.to_le_bytes() {
                return Err("the chain's rent has another threshold than one".into());
            }
            u64::from_le_bytes(account.data[..8].try_into().unwrap())
        }
        _ => return Err("the chain's rent was not read".into()),
    };
    // The bench's wallets own nothing on the bench's chain: a token
    // account somebody made for one of them on the real chain would be
    // recorded as theirs.
    for (key, account) in &snapshot.accounts {
        let Some(account) = account else { continue };
        let owned = dad_token::account::decode(&account.data, &account.owner).is_some_and(|_| {
            (0..WALLETS).any(|who| account.data[32..64] == wallet(who).to_bytes())
        });
        if owned {
            return Err(format!(
                "{key}: a token account of one of the bench's wallets is on chain"
            ));
        }
    }
    let mut case = Case {
        slot,
        clock: clock_of(&snapshot)?,
        rent_lamports_per_byte: rent,
        accounts: BTreeMap::new(),
        absent: Vec::new(),
        programs: BTreeMap::new(),
    };
    std::fs::create_dir_all(programs).map_err(|e| format!("{}: {e}", programs.display()))?;
    for (key, account) in &snapshot.accounts {
        let Some(account) = account else {
            case.absent.push(*key);
            continue;
        };
        if *key == CLOCK_SYSVAR || *key == RENT_SYSVAR {
            continue;
        }
        if account.executable {
            // The runtime's own programs have no executable to keep.
            if let Some((program, executable)) = rpc.program(key)? {
                // The program is read after the accounts: it is the
                // build the chain ran at their slot only if it was
                // deployed by then.
                if program.deployed_slot > slot {
                    return Err(format!(
                        "{key}: deployed at slot {}, after the accounts were read at {slot}: \
                         record again",
                        program.deployed_slot
                    ));
                }
                let path = program.file(programs);
                std::fs::write(&path, &executable)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                case.programs.insert(*key, program);
            }
            continue;
        }
        case.accounts.insert(
            *key,
            Recorded {
                owner: account.owner,
                lamports: account.lamports,
                data: account.data.clone(),
            },
        );
    }
    // A program's data account is what the case names the program by.
    let code: BTreeSet<Address> = (case.programs.iter())
        .filter_map(|(address, program)| program.data_account(address))
        .collect();
    case.accounts.retain(|key, _| !code.contains(key));
    case.save(folder)?;
    let bytes: usize = case.accounts.values().map(|a| a.data.len()).sum();
    println!(
        "{}: {} `{}` at slot {slot}, in {rounds} rounds: {} accounts ({bytes} bytes), {} absent, \
         {} programs",
        folder.display(),
        info.label,
        pool.key(),
        case.accounts.len(),
        case.absent.len(),
        case.programs.len()
    );
    Ok(())
}
