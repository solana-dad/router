//! **What held accounts cost in memory**, beyond their own bytes.
//!
//! ```text
//! cargo run --release --bin memory [-- options]
//!
//!   --gib G        fills a store with G GiB of account data (default 1)
//!   --writes N     then replaces N accounts, one write each, twice
//!                  (default: as many as it holds)
//!   --mix LIST     the accounts' lengths and how many of each, as
//!                  `length:parts,length:parts` (default: see `MIX`)
//! ```
//!
//! A cap on memory counts bytes it can add up: the data of the accounts
//! held. The process is charged for more: the store's own entries, the
//! allocator's rounding of every block, and the holes that replacing
//! blocks leaves. This command measures that distance, so that a cap
//! stated in account bytes can be turned into one the operating system
//! would agree with.
//!
//! It fills a map with accounts, then does to it what a feed does:
//! replaces accounts one write at a time, on the thread that filled it
//! and then on another, drops the oldest half and admits others. After
//! each step it prints the data held, what was asked of the allocator and
//! what the process has resident.
//!
//! Three things decide the numbers, and each is printed or chosen:
//!
//! - the lengths of the accounts: the default mix is made up, and `--mix`
//!   takes the one of a real store;
//! - how full the map's table is: a table doubles when it fills, so the
//!   bytes beside the data move by half with a few more accounts. The
//!   table's capacity is printed with every step;
//! - the allocator: it is the system's here, and another has its own
//!   ratios.
//!
//! Everything the process holds besides the store is a few kilobytes: a
//! key is computed from the account's number, not kept in a list.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::process::ExitCode;
use std::sync::Arc;

use dad_perf::count::live_bytes;

/// **A made-up mix of accounts**: a length in bytes and how many parts in
/// a hundred have it. Most accounts are small and most bytes are in a few
/// large ones, as where a store holds balances next to the arrays of
/// concentrated-liquidity pools. The numbers are round and nobody's: a
/// measurement of a real store gives its own with `--mix`.
const MIX: [(usize, u32); 4] = [(200, 70), (500, 20), (1_000, 8), (10_000, 2)];

/// What a store keeps of an account besides its key.
struct Entry {
    data: Arc<[u8]>,
    /// The slot of the write.
    slot: u64,
    lamports: u64,
    /// Which program owns it, as its place in a table.
    owner: u16,
}

/// splitmix64 of `state`.
fn mixed(state: u64) -> u64 {
    let mut z = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The key of the account numbered `n`: the same every time it is asked,
/// so that no list of keys is held.
fn key_of(n: u64) -> [u8; 32] {
    let mut key = [0u8; 32];
    for (at, word) in key.chunks_mut(8).enumerate() {
        word.copy_from_slice(&mixed(n.wrapping_mul(4).wrapping_add(at as u64)).to_le_bytes());
    }
    key
}

/// The length of the account numbered `n`, drawn from `mix`.
fn len_of(n: u64, mix: &[(usize, u32)]) -> usize {
    let total: u64 = mix.iter().map(|(_, parts)| u64::from(*parts)).sum();
    let mut at = mixed(!n) % total.max(1);
    for (len, parts) in mix {
        if at < u64::from(*parts) {
            return *len;
        }
        at -= u64::from(*parts);
    }
    mix.first().map_or(0, |(len, _)| *len)
}

/// A mix as `length:parts,length:parts`.
fn mix_of(text: &str) -> Option<Vec<(usize, u32)>> {
    let mix: Vec<(usize, u32)> = text
        .split(',')
        .map(|class| {
            let (len, parts) = class.split_once(':')?;
            Some((len.trim().parse().ok()?, parts.trim().parse().ok()?))
        })
        .collect::<Option<_>>()?;
    let parts: u64 = mix.iter().map(|(_, parts)| u64::from(*parts)).sum();
    (parts > 0 && mix.iter().all(|(len, _)| *len > 0)).then_some(mix)
}

/// A line of `/proc/self/status`, in bytes. `None` where the system has
/// no such file.
fn status(field: &str) -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = text.lines().find(|line| line.starts_with(field))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib * 1_024)
}

fn mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / (1u64 << 20) as f64)
}

struct Store {
    held: HashMap<[u8; 32], Entry>,
    mix: Vec<(usize, u32)>,
    /// The accounts held are the ones numbered from `first` up to `next`.
    first: u64,
    next: u64,
    data: u64,
    /// What the process held from the allocator before the store.
    floor: u64,
    /// What it had resident then.
    resident_floor: u64,
}

impl Store {
    fn admit(&mut self, slot: u64) {
        let len = len_of(self.next, &self.mix);
        self.data += len as u64;
        self.held.insert(
            key_of(self.next),
            Entry {
                data: Arc::from(vec![slot as u8; len]),
                slot,
                lamports: 1,
                owner: (len % 24) as u16,
            },
        );
        self.next += 1;
    }

    /// A write replaces the account's block with a new one of its length,
    /// as a feed's write does. Which account is `draw`'s to say.
    fn write(&mut self, draw: u64, slot: u64) {
        let n = self.first + draw % (self.next - self.first).max(1);
        if let Some(entry) = self.held.get_mut(&key_of(n)) {
            entry.data = Arc::from(vec![slot as u8; entry.data.len()]);
            entry.slot = slot;
            entry.lamports += 1;
        }
    }

    /// Drops the oldest half of the accounts.
    fn drop_oldest_half(&mut self) {
        let until = self.first + (self.next - self.first) / 2;
        for n in self.first..until {
            if let Some(entry) = self.held.remove(&key_of(n)) {
                self.data -= entry.data.len() as u64;
                std::hint::black_box((entry.slot, entry.lamports, entry.owner));
            }
        }
        self.first = until;
    }

    fn report(&self, step: &str) {
        let asked = live_bytes().saturating_sub(self.floor);
        println!("{step}");
        println!(
            "  accounts {}, data {}, asked of the allocator {}",
            self.held.len(),
            mib(self.data),
            mib(asked)
        );
        let capacity = self.held.capacity();
        println!(
            "  the table has room for {capacity} accounts and is {:.0}% full",
            self.held.len() as f64 / capacity.max(1) as f64 * 100.0
        );
        if let Some(accounts) = std::num::NonZeroU64::new(self.held.len() as u64) {
            println!(
                "  a mean of {} bytes of data and {} bytes beside them an account: {:.3} of the \
                 data",
                self.data / accounts,
                asked.saturating_sub(self.data) / accounts,
                asked as f64 / self.data as f64
            );
        }
        match status("VmRSS:") {
            Some(resident) => {
                // What the process had resident before the store is not
                // the store's.
                let resident = resident.saturating_sub(self.resident_floor);
                // A ratio to nearly nothing says nothing.
                let of = |bytes: u64| {
                    if bytes < 1 << 20 {
                        "-".to_string()
                    } else {
                        format!("{:.3}", resident as f64 / bytes as f64)
                    }
                };
                println!(
                    "  resident {}: {} of the data, {} of what was asked",
                    mib(resident),
                    of(self.data),
                    of(asked),
                );
            }
            None => println!("  resident: not read on this system"),
        }
    }
}

fn run() -> Result<(), String> {
    let (mut gib, mut writes, mut mix) = (1.0f64, None, MIX.to_vec());
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} takes a value"));
        match arg.as_str() {
            "--gib" => {
                gib = value()?
                    .parse()
                    .ok()
                    .filter(|gib: &f64| gib.is_finite() && *gib > 0.0)
                    .ok_or("--gib takes a number above zero")?;
            }
            "--writes" => {
                writes = Some(
                    value()?
                        .parse::<u64>()
                        .map_err(|_| "--writes takes a number")?,
                );
            }
            "--mix" => {
                mix = mix_of(&value()?).ok_or("--mix takes `length:parts,length:parts`")?;
            }
            other => return Err(format!("`{other}` is not an option")),
        }
    }
    let target = (gib * (1u64 << 30) as f64) as u64;
    let mut store = Store {
        held: HashMap::new(),
        mix,
        first: 0,
        next: 0,
        data: 0,
        floor: live_bytes(),
        resident_floor: status("VmRSS:").unwrap_or(0),
    };
    println!(
        "an entry is {} bytes beside its 32-byte key; the allocator is the system's; the mix is \
         {}",
        std::mem::size_of::<Entry>(),
        store
            .mix
            .iter()
            .map(|(len, parts)| format!("{len}:{parts}"))
            .collect::<Vec<_>>()
            .join(",")
    );

    let mut slot = 0u64;
    while store.data < target {
        slot += 1;
        store.admit(slot);
    }
    store.report("filled");

    let writes = writes.unwrap_or(store.held.len() as u64);
    for _ in 0..writes {
        slot += 1;
        store.write(mixed(slot), slot);
    }
    store.report(&format!(
        "after {writes} writes on the thread that filled it"
    ));

    // A feed writes on a thread of its own: its new blocks come from where
    // that thread allocates, and the old ones go back to where they came
    // from.
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..writes {
                slot += 1;
                store.write(mixed(slot), slot);
            }
        });
    });
    store.report(&format!("after {writes} writes on another thread"));

    store.drop_oldest_half();
    store.report("after the oldest half was dropped");
    while store.data < target {
        slot += 1;
        store.admit(slot);
    }
    store.report("after as many bytes were admitted again");

    store.held.clear();
    store.held.shrink_to_fit();
    store.data = 0;
    store.report("after everything was dropped");
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("memory: {why}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mix_is_lengths_and_parts() {
        assert_eq!(
            mix_of("200:70, 10000:2"),
            Some(vec![(200, 70), (10_000, 2)])
        );
        assert_eq!(mix_of("165:1"), Some(vec![(165, 1)]));
        for bad in ["", "200", "200:", ":3", "0:5", "200:0", "200:1,", "a:b"] {
            assert_eq!(mix_of(bad), None, "{bad}");
        }
    }

    /// The default mix is a hundred parts, and an account's length is one
    /// of the mix's, in about the mix's shares.
    #[test]
    fn an_accounts_length_is_drawn_from_the_mix() {
        assert_eq!(MIX.iter().map(|(_, parts)| parts).sum::<u32>(), 100);
        let mut seen = [0u32; MIX.len()];
        for n in 0..100_000 {
            let len = len_of(n, &MIX);
            let class = MIX.iter().position(|(of, _)| *of == len).unwrap();
            seen[class] += 1;
            assert_eq!(len_of(n, &MIX), len);
        }
        for ((_, parts), seen) in MIX.iter().zip(seen) {
            let expected = parts * 1_000;
            assert!(
                seen.abs_diff(expected) < expected / 10 + 100,
                "{seen} of {expected}"
            );
        }
    }

    #[test]
    fn an_account_has_a_key_of_its_own_every_time() {
        let keys: std::collections::HashSet<[u8; 32]> = (0..10_000).map(key_of).collect();
        assert_eq!(keys.len(), 10_000);
        assert_eq!(key_of(7), key_of(7));
    }

    /// **The store's bookkeeping is the store's own**: after admitting,
    /// writing and dropping half, the data it says it holds is what its
    /// entries hold, and the half dropped is the oldest.
    #[test]
    fn the_data_counted_is_the_data_held() {
        let mut store = Store {
            held: HashMap::new(),
            mix: MIX.to_vec(),
            first: 0,
            next: 0,
            data: 0,
            floor: 0,
            resident_floor: 0,
        };
        for slot in 0..1_000 {
            store.admit(slot);
        }
        let held = |store: &Store| -> u64 {
            store
                .held
                .values()
                .map(|entry| entry.data.len() as u64)
                .sum()
        };
        assert_eq!((store.held.len(), store.data), (1_000, held(&store)));
        for slot in 0..500 {
            store.write(mixed(slot), 2_000 + slot);
        }
        assert_eq!((store.held.len(), store.data), (1_000, held(&store)));
        assert!(store.held.values().any(|entry| entry.slot >= 2_000));
        store.drop_oldest_half();
        assert_eq!((store.held.len(), store.data), (500, held(&store)));
        assert!(!store.held.contains_key(&key_of(499)));
        assert!(store.held.contains_key(&key_of(500)));
        // A write lands on an account that is still held.
        store.write(0, 9_000);
        assert_eq!(store.held[&key_of(500)].slot, 9_000);
    }
}
