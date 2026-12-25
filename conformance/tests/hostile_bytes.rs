//! **The public modules on hostile bytes.** Every account a recorded
//! case holds that a venue's program owns is given bytes it was never
//! written with: cut at many lengths, a field of eight bytes set to all
//! ones or to nothing, a byte set at random. The venue is then asked
//! what it reads of the account and the pool is opened and quoted both
//! ways, as a feed that writes those bytes would have it. A module may
//! refuse or decline; it never panics.
//!
//! `DAD_HOSTILE_ROUNDS` sets how many bytes are set at random in each
//! account (64 by default).

use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use dad_conformance::case::Case;
use dad_conformance::proof::cases_dir;
use dad_conformance::route::public;
use dad_venue::{
    Account, Accounts, Address, Candidate, Clock, Held, Mode, Query, Role, Venue, Walk,
};

struct Map<'a>(&'a BTreeMap<Address, Account>, &'a [Address]);

impl Accounts for Map<'_> {
    fn get(&self, key: &Address) -> Held {
        match self.0.get(key) {
            Some(account) => Held::Present(account.clone()),
            None if self.1.contains(key) => Held::Absent,
            None => Held::NotHeld,
        }
    }
}

/// A small generator of its own: the same bytes on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// The ways `data` is spoiled: cuts, eight-byte fields, random bytes.
fn spoiled(data: &[u8], rounds: usize, rng: &mut Rng) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let len = data.len();
    let step = (len / 64).max(1);
    for cut in (0..len).step_by(step).chain([len.saturating_sub(1)]) {
        out.push((format!("cut at {cut}"), data[..cut].to_vec()));
    }
    let fields = len / 8;
    let every = (fields / 160).max(1);
    for field in (0..fields).step_by(every) {
        for (word, fill) in [("ones", 0xFFu8), ("zero", 0u8), ("high", 0x80)] {
            let mut d = data.to_vec();
            d[field * 8..field * 8 + 8].fill(fill);
            out.push((format!("{word} at {}", field * 8), d));
        }
    }
    if len > 0 {
        for _ in 0..rounds {
            let at = (rng.next() % len as u64) as usize;
            let mut d = data.to_vec();
            d[at] = rng.next() as u8;
            out.push((format!("byte {at} = {}", d[at]), d));
        }
    }
    out
}

/// What a venue is asked of one state: what it reads of every account of
/// its own, and every pool of its own opened and quoted both ways.
fn ask(
    venue: &dyn Venue,
    accounts: &BTreeMap<Address, Account>,
    absent: &[Address],
    clock: &Clock,
) {
    let held = Map(accounts, absent);
    let info = venue.info();
    for (key, account) in accounts {
        let Some(role) = info.role(&account.owner, &account.data) else {
            continue;
        };
        for pair in 0..venue.pairs(&account.data).clamp(1, 4) {
            let _ = venue.names_pair(role, &account.data, pair);
        }
        let _ = venue.trading(role, &account.data);
        let _ = venue.pool_of(role, &account.data);
        if role != Role::Pool {
            continue;
        }
        // The first pairs of an account that trades several.
        let mut candidates: Vec<Candidate> = (0..venue.pairs(&account.data).clamp(1, 4))
            .map(|pair| Candidate {
                pair,
                ..Candidate::account(*key)
            })
            .collect();
        for (mint, a) in accounts {
            if dad_token::address::is_token_program(&a.owner) {
                candidates.extend(venue.derive(mint).into_iter().filter(|c| c.pool == *key));
            }
        }
        for candidate in candidates {
            let Ok(pool) = venue.open(&candidate, &held) else {
                continue;
            };
            let pair = pool.pair();
            for input in [pair.base.mint, pair.quote.mint] {
                let _ = pool.reads(&input, Walk::WIDEST, &held);
                for amount in [1, 1_000_000, u64::MAX / 2, u64::MAX] {
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        let q = Query {
                            accounts: &held,
                            clock,
                            input,
                            amount,
                            mode,
                            walk: Walk::WIDEST,
                        };
                        let _ = pool.quote(&q);
                        let _ = pool.at_spot(&q);
                        let _ = pool.small_trade_bound(&q);
                    }
                }
            }
        }
    }
}

/// Every account of the case `name` that a venue's program owns, spoiled
/// each way, and the venue asked of each: how many states were asked, and
/// the panics.
fn spoil(name: &str, venues: &[&dyn Venue], rounds: usize) -> (usize, Vec<String>) {
    let mut panics: Vec<String> = Vec::new();
    let mut tried = 0usize;
    let case = Case::load(&cases_dir().join(name)).unwrap();
    let clock = Clock {
        slot: case.clock.slot,
        unix_timestamp: case.clock.unix_timestamp,
        epoch: case.clock.epoch,
    };
    let base: BTreeMap<Address, Account> = case
        .accounts
        .iter()
        .map(|(k, r)| {
            (
                *k,
                Account {
                    data: Arc::from(r.data.clone()),
                    owner: r.owner,
                    lamports: r.lamports,
                },
            )
        })
        .collect();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ name.len() as u64);
    for venue in venues {
        let program = venue.info().program;
        let own: Vec<Address> = base
            .iter()
            .filter(|(_, a)| a.owner == program)
            .map(|(k, _)| *k)
            .collect();
        for key in own {
            let data = base[&key].data.to_vec();
            for (how, bytes) in spoiled(&data, rounds, &mut rng) {
                let mut accounts = base.clone();
                let mut account = accounts[&key].clone();
                account.data = Arc::from(bytes);
                accounts.insert(key, account);
                tried += 1;
                let run = catch_unwind(AssertUnwindSafe(|| {
                    ask(*venue, &accounts, &case.absent, &clock)
                }));
                if let Err(payload) = run {
                    let why = payload
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                        .unwrap_or_default();
                    panics.push(format!(
                        "{}: case {name}, account {key}, {how}: {why}",
                        venue.info().name
                    ));
                }
            }
        }
    }
    (tried, panics)
}

/// The cases are shared among the machine's cores: each is spoiled by a
/// generator of its own, so the states asked are the same on any number.
#[test]
fn a_module_never_panics_on_bytes_it_was_not_written() {
    let rounds = std::env::var("DAD_HOSTILE_ROUNDS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(64);
    let venues: Vec<&dyn Venue> = public().to_vec();
    let mut names: Vec<_> = std::fs::read_dir(cases_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().join("case.txt").exists())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    std::panic::set_hook(Box::new(|_| {}));
    let next = AtomicUsize::new(0);
    let ask_cases = || {
        let mut asked = Vec::new();
        while let Some(name) = names.get(next.fetch_add(1, Ordering::Relaxed)) {
            asked.push((name, spoil(name, &venues, rounds)));
        }
        asked
    };
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let mut asked: Vec<_> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..cores).map(|_| scope.spawn(ask_cases)).collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap())
            .collect()
    });
    let _ = std::panic::take_hook();
    assert_eq!(asked.len(), names.len(), "every case is asked, once");
    asked.sort();
    let tried: usize = asked.iter().map(|(_, (tried, _))| tried).sum();
    let panics: Vec<String> = asked.into_iter().flat_map(|(_, (_, said))| said).collect();
    println!("{tried} states asked, {} panics", panics.len());
    for line in panics.iter().take(200) {
        println!("{line}");
    }
    assert!(panics.is_empty(), "{} panics", panics.len());
}

#[test]
fn defect() {
    panic!("a defect");
}
