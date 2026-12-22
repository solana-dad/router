//! **No quote pays more than the ceiling a market publishes for its pool.**
//!
//! A search passes over a pool whose ceiling is no more than what it has in
//! hand ([`Spot::ceiling`], [`Ladder::ceiling`]): a ceiling under a quote
//! hides the pool that pays the most. Every module's recorded pools, both
//! ways, at amounts between the powers of two a ladder is read at, at the
//! state's own clock and at clocks after it.

use dad_conformance::spot::pools;
use dad_conformance::{proof, prove, Bench};
use dad_search::market::{Ladder, Spot};
use dad_venue::{Address, Clock, Mode, Pool, Query, Role, Venue, Walk};

/// The clocks a state is asked at, slots and seconds after its own.
const AFTER: [(u64, i64); 5] = [(0, 0), (1, 0), (2, 1), (3, 1), (216_000, 86_400)];

/// What the vault the pool's account names for `mint` holds, as a market
/// reads it; 0 where it names none.
fn deep(venue: &dyn Venue, bench: &Bench, pool: &dyn Pool, mint: &Address) -> u64 {
    let account = bench.account(&pool.key());
    let named = account.and_then(|account| venue.names(Role::Pool, &account.data));
    let vault = named.and_then(|named| {
        let mut sides = named.mints.iter().zip(named.vaults);
        sides.find(|(named, _)| *named == mint)?.1
    });
    vault
        .and_then(|vault| dad_token::account::balance(&bench.chain(), &vault).ok())
        .unwrap_or(0)
}

/// The amounts asked: each power of two and seven between it and the next.
fn amounts() -> impl Iterator<Item = u64> {
    (0..60u32).flat_map(|shift| (8..16u64).map(move |part| (part << shift) >> 3))
}

#[test]
fn no_recorded_pool_pays_more_than_its_published_ceilings() {
    let modules = prove::modules();
    let swept: Vec<Swept> = std::thread::scope(|scope| {
        // Every fourth module each, so that a family of large pools is not
        // one thread's.
        let threads: Vec<_> = (0..4)
            .map(|first| {
                let mine = modules.iter().skip(first).step_by(4);
                scope.spawn(move || mine.map(|&(folder, venue)| sweep(folder, venue)).collect())
            })
            .collect();
        let swept = threads.into_iter().map(|thread| thread.join().unwrap());
        swept.flat_map(|swept: Vec<Swept>| swept).collect()
    });
    let spots: u32 = swept.iter().map(|swept| swept.spots).sum();
    let ladders: u32 = swept.iter().map(|swept| swept.ladders).sum();
    let over: Vec<String> = swept.into_iter().flat_map(|swept| swept.over).collect();
    // A sweep that read no pool would hold nothing.
    assert!(
        spots > 600 && ladders > 300,
        "{spots} spots, {ladders} ladders"
    );
    assert!(
        over.is_empty(),
        "{} quotes over a ceiling:\n{}",
        over.len(),
        over[..over.len().min(20)].join("\n")
    );
}

/// What a sweep of a module's recorded pools read: how many ways had a spot
/// and a ladder, and every quote over one.
#[derive(Default)]
struct Swept {
    spots: u32,
    ladders: u32,
    over: Vec<String>,
}

fn sweep(folder: &str, venue: &'static dyn Venue) -> Swept {
    let mut swept = Swept::default();
    for (name, case, bench) in proof::each_recorded(&format!("{folder}-")) {
        let (chain, clock) = (bench.chain(), bench.clock());
        for pool in pools(venue, &case, &bench).into_iter().flatten() {
            let pair = pool.pair();
            let (base, quote) = (pair.base.mint, pair.quote.mint);
            for (input, output) in [(base, quote), (quote, base)] {
                let spot = Spot::of(&*pool, &chain, &clock, input);
                if !spot.known() {
                    continue;
                }
                let held = deep(venue, &bench, &*pool, &output);
                let ladder = Ladder::of(&*pool, &chain, &clock, input, spot, held);
                swept.spots += 1;
                swept.ladders += u32::from(ladder.known());
                for (slots, seconds) in AFTER {
                    let then = Clock {
                        slot: clock.slot + slots,
                        unix_timestamp: clock.unix_timestamp + seconds,
                        epoch: clock.epoch,
                    };
                    for amount in amounts() {
                        let Ok(quoted) = pool.quote(&Query {
                            accounts: &chain,
                            clock: &then,
                            input,
                            amount,
                            mode: Mode::ExactIn,
                            walk: Walk::WIDEST,
                        }) else {
                            continue;
                        };
                        let bounds = [
                            ("spot", spot.ceiling(amount)),
                            ("ladder", ladder.ceiling(amount)),
                        ];
                        for (kind, bound) in bounds {
                            if bound.is_some_and(|bound| quoted.amount > bound) {
                                let paid = quoted.amount;
                                swept.over.push(format!(
                                    "{name}: {amount} of {input} {slots} slots on paid {paid}, over its {kind}'s {bound:?}"
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    swept
}
