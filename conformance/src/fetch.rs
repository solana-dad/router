//! **Holding the executables the cases name**, by their hash: what the
//! `fetch` tool does, with the chain behind [`Programs`] so that the tool
//! is held to its words without a node.
//!
//! A case names each program by the SHA-256 of its executable, by the
//! slot of its deploy and by the length of the account its code is in.
//! Every case's record of every program is held to the chain's: two cases
//! that name one build must both name it as the chain has it. An
//! executable the chain serves under the hash a case names is kept as
//! `programs/<sha256>.so`, also where the chain's record of it is no
//! longer the case's (the same bytes deployed again, their account made
//! longer): the proofs of that case still run on the bytes it names, and
//! the tool fails all the same, because the case is to be recorded again.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{json, Value};
use solana_address::Address;

use crate::case::{cases, sha256, Case, Program};
use crate::rpc::{
    program_through, read_accounts, Fetched, Rpc, ACCOUNTS_A_REQUEST, LOADER_V2,
    PROGRAM_DATA_HEADER, UPGRADEABLE_LOADER,
};

/// Where a program is read from: a node, or a test's stand-in.
pub trait Programs {
    /// The program at `address` as the chain has it now, and its
    /// executable; `None` for a program the runtime has built in.
    fn program(&self, address: &Address) -> Result<Option<(Program, Vec<u8>)>, String>;
}

impl Programs for Rpc {
    fn program(&self, address: &Address) -> Result<Option<(Program, Vec<u8>)>, String> {
        Rpc::program(self, address)
    }
}

/// A build: a program's address, and the SHA-256 of an executable of it.
type Build = (Address, [u8; 32]);

/// A line the tool says: of a build that is held, or a complaint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub complaint: bool,
    pub text: String,
}

/// What a run of the tool said, and how many builds are not held or are
/// not the chain's any more: none, or the tool fails.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Report {
    pub lines: Vec<Line>,
    pub wrong: usize,
}

impl Report {
    fn say(&mut self, text: String) {
        self.lines.push(Line {
            complaint: false,
            text,
        });
    }

    fn complain(&mut self, text: String) {
        self.lines.push(Line {
            complaint: true,
            text,
        });
    }

    /// The tool's verdict: `Err` where a build is not held, or is not the
    /// chain's any more.
    pub fn verdict(&self) -> Result<(), String> {
        if self.wrong > 0 {
            return Err(format!(
                "{} builds are not held, or are not the chain's any more",
                self.wrong
            ));
        }
        Ok(())
    }
}

/// **Holds every executable the cases under `cases_dir` name**, in
/// `programs_dir`.
///
/// With a `chain`, every program is read from it, also one whose
/// executable is held, and every case's record of it is held to the
/// chain's. Without one nothing is read: the report says whether each
/// executable is held.
pub fn fetch(
    chain: Option<&dyn Programs>,
    cases_dir: &Path,
    programs_dir: &Path,
) -> Result<Report, String> {
    fetch_cases(chain, &cases(cases_dir, "")?, programs_dir)
}

/// Hold every case directory to a separately reviewed inventory. A seal
/// hashes sorted relative UTF-8 paths, each followed by a NUL and the
/// 32-byte SHA-256 of that file. Paths are scoped to one case directory.
pub fn verify_inventory(dir: &Path, inventory: &str) -> Result<(), String> {
    let mut expected = BTreeMap::new();
    for line in inventory
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split_whitespace().collect();
        let [kind @ ("case" | "support"), name, seal] = fields.as_slice() else {
            return Err(format!("bad case inventory line: {line}"));
        };
        let seal = crate::prove::unhex(seal).ok_or_else(|| format!("bad seal for {name}"))?;
        if expected.insert(*name, (*kind == "case", seal)).is_some() {
            return Err(format!("duplicate case in inventory: {name}"));
        }
    }
    if expected.is_empty() {
        return Err("empty case inventory".into());
    }
    for entry in std::fs::read_dir(dir).map_err(|why| format!("{}: {why}", dir.display()))? {
        let entry = entry.map_err(|why| why.to_string())?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|name| format!("non-text case name: {name:?}"))?;
        let (is_case, seal) = expected
            .remove(name.as_str())
            .ok_or_else(|| format!("{name}: not in the case inventory"))?;
        let path = entry.path();
        if !entry.file_type().map_err(|why| why.to_string())?.is_dir()
            || path.join("case.txt").is_file() != is_case
        {
            return Err(format!(
                "{name}: inventory expects a {}",
                if is_case {
                    "directory with case.txt"
                } else {
                    "support directory"
                }
            ));
        }
        if case_seal(&path)? != seal {
            return Err(format!("{name}: files do not match the reviewed case seal"));
        }
    }
    if let Some((name, _)) = expected.first_key_value() {
        return Err(format!("{name}: missing from the case directory"));
    }
    Ok(())
}

fn case_seal(dir: &Path) -> Result<[u8; 32], String> {
    fn files(
        dir: &Path,
        prefix: &str,
        hashes: &mut BTreeMap<String, [u8; 32]>,
    ) -> Result<(), String> {
        for entry in std::fs::read_dir(dir).map_err(|why| format!("{}: {why}", dir.display()))? {
            let entry = entry.map_err(|why| why.to_string())?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|name| format!("non-text fixture path: {name:?}"))?;
            let key = format!("{prefix}{name}");
            let kind = entry.file_type().map_err(|why| why.to_string())?;
            if kind.is_dir() {
                files(&entry.path(), &format!("{key}/"), hashes)?;
            } else if kind.is_file() {
                let bytes = std::fs::read(entry.path()).map_err(|why| format!("{key}: {why}"))?;
                hashes.insert(key, sha256(&bytes));
            } else {
                return Err(format!("{key}: not a regular fixture file or directory"));
            }
        }
        Ok(())
    }
    let mut hashes = BTreeMap::new();
    files(dir, "", &mut hashes)?;
    let mut sealed = Vec::new();
    for (name, hash) in hashes {
        sealed.extend_from_slice(name.as_bytes());
        sealed.push(0);
        sealed.extend_from_slice(&hash);
    }
    Ok(sha256(&sealed))
}

/// The finalized view of the historical corpus. A live case can refresh
/// an existing record, never remove a case, a program or an account the
/// historical case followed. Cases without a separate record still have
/// to match the chain: a stale record is not an implicit exemption.
#[derive(Debug)]
pub struct LiveCases {
    pub cases: Vec<(String, Case)>,
    /// Program identities changed by the overlay, to be held to behavior
    /// evidence before a live check is accepted.
    pub changed: BTreeMap<Address, Program>,
}

pub fn live_cases(historical: &Path, live: &Path) -> Result<LiveCases, String> {
    let mut cases: BTreeMap<_, _> = cases(historical, "")?.into_iter().collect();
    if cases.is_empty() {
        return Err("no historical cases to check against the finalized chain".into());
    }
    let entries = std::fs::read_dir(live).map_err(|e| format!("{}: {e}", live.display()))?;
    let mut changed = BTreeMap::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("{}: {e}", live.display()))?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|name| format!("non-text live case name: {name:?}"))?;
        let old = cases
            .get_mut(&name)
            .ok_or_else(|| format!("{name}: live case has no historical counterpart"))?;
        let now = Case::load(&entry.path())?;
        if now.slot < old.slot {
            return Err(format!("{name}: live case predates the historical one"));
        }
        for (program, before) in &old.programs {
            let after = now
                .programs
                .get(program)
                .ok_or_else(|| format!("{name}: live case omits program {program}"))?;
            if after != before
                && changed
                    .insert(*program, *after)
                    .is_some_and(|other| other != *after)
            {
                return Err(format!("{name}: inconsistent live identity for {program}"));
            }
        }
        if now.programs.len() != old.programs.len() {
            return Err(format!("{name}: live case names additional programs"));
        }
        for account in old.accounts.keys().chain(&old.absent) {
            if !now.accounts.contains_key(account) && !now.absent.contains(account) {
                return Err(format!("{name}: live case omits account {account}"));
            }
        }
        *old = now;
    }
    Ok(LiveCases {
        cases: cases.into_iter().collect(),
        changed,
    })
}

/// Check the complete live corpus on a finalized node, with one marker
/// batch on either side of the byte-exact executable reads.
pub fn fetch_finalized(
    rpc: &Rpc,
    cases: &[(String, Case)],
    programs_dir: &Path,
) -> Result<Report, String> {
    fetch_finalized_through(
        &|method, params| rpc.call(method, params),
        cases,
        programs_dir,
    )
}

type Call<'a> = dyn Fn(&str, Value) -> Result<Value, String> + 'a;

struct AnchoredRead<'a> {
    call: &'a Call<'a>,
    expected: &'a BTreeMap<Address, Program>,
    floor: Cell<u64>,
}

impl Programs for AnchoredRead<'_> {
    fn program(&self, address: &Address) -> Result<Option<(Program, Vec<u8>)>, String> {
        program_through(
            &|method, mut params| {
                let floor = self.floor.get();
                params[1]["minContextSlot"] = json!(floor);
                let result = (self.call)(method, params)?;
                self.floor.set(context_at_least(&result, floor)?);
                Ok(result)
            },
            address,
            "finalized",
            Some(&self.expected[address]),
        )
    }
}

fn context_at_least(result: &Value, floor: u64) -> Result<u64, String> {
    result["context"]["slot"]
        .as_u64()
        .filter(|slot| *slot >= floor && *slot != 0)
        .ok_or_else(|| format!("no finalized context at or after slot {floor}"))
}

/// One response for all markers: canonical ProgramData for an upgradeable
/// executable, the executable account itself for an immutable legacy loader.
/// The former cannot replace executable bytes without recording a deploy
/// slot; its length is also observed, for extension without a deploy.
fn anchors(
    call: &Call<'_>,
    expected: &BTreeMap<Address, Program>,
    floor: u64,
) -> Result<(u64, Vec<Fetched>), String> {
    if expected.is_empty() || expected.len() > ACCOUNTS_A_REQUEST {
        return Err(format!(
            "{} program markers cannot be observed in one finalized request",
            expected.len()
        ));
    }
    let keys = expected
        .iter()
        .map(|(address, program)| match program.loader {
            UPGRADEABLE_LOADER => program
                .data_account(address)
                .ok_or_else(|| format!("{address}: no canonical ProgramData address")),
            LOADER_V2 => Ok(*address),
            loader => Err(format!("{address}: loader {loader} cannot be anchored")),
        })
        .collect::<Result<Vec<_>, _>>()?;
    if keys.iter().collect::<BTreeSet<_>>().len() != keys.len() {
        return Err("two programs use the same finalized marker".into());
    }
    let names: Vec<_> = keys.iter().map(Address::to_string).collect();
    let result = call(
        "getMultipleAccounts",
        json!([names, {
            "encoding": "base64", "commitment": "finalized", "minContextSlot": floor,
            "dataSlice": {"offset": 0, "length": PROGRAM_DATA_HEADER},
        }]),
    )?;
    let slot = context_at_least(&result, floor)?;
    let (_, accounts) = read_accounts(&result, keys.len())?;
    let mut markers = Vec::with_capacity(keys.len());
    for (i, ((address, program), account)) in expected.iter().zip(accounts).enumerate() {
        let mut marker =
            account.ok_or_else(|| format!("{address}: missing finalized marker at slot {slot}"))?;
        let space = result["value"][i]["space"].as_u64();
        let correct = marker.owner == program.loader
            && space == Some(u64::from(program.image))
            && marker.data.len() == PROGRAM_DATA_HEADER.min(program.image as usize)
            && if program.loader == UPGRADEABLE_LOADER {
                !marker.executable
                    && marker.data.get(..4) == Some(&3u32.to_le_bytes())
                    && marker.data.get(4..12) == Some(&program.deployed_slot.to_le_bytes())
                    && program.deployed_slot <= slot
            } else {
                marker.executable && program.deployed_slot == 0
            };
        if !correct {
            return Err(format!("{address}: finalized marker at slot {slot} does not match the recorded deployment (slot {}, image {})", program.deployed_slot, program.image));
        }
        // Someone adding lamports to the account does not change its code.
        marker.lamports = 0;
        markers.push(marker);
    }
    Ok((slot, markers))
}

fn fetch_finalized_through(
    call: &Call<'_>,
    cases: &[(String, Case)],
    programs_dir: &Path,
) -> Result<Report, String> {
    let mut expected = BTreeMap::new();
    for (name, case) in cases {
        for (address, program) in &case.programs {
            if expected
                .insert(*address, *program)
                .is_some_and(|earlier| earlier != *program)
            {
                return Err(format!(
                    "{name}: {address} does not name the same deployment in every live case"
                ));
            }
        }
    }
    let (start, initial) = anchors(call, &expected, 0)?;
    let scan = AnchoredRead {
        call,
        expected: &expected,
        floor: Cell::new(start),
    };
    let mut report = fetch_cases(Some(&scan), cases, programs_dir)?;
    let (finish, final_markers) = anchors(call, &expected, scan.floor.get())?;
    if let Some((address, _)) = expected
        .keys()
        .zip(initial.iter().zip(&final_markers))
        .find(|(_, (a, b))| a != b)
    {
        return Err(format!(
            "{address}: finalized marker changed during the scan ({start} to {finish})"
        ));
    }
    report.say(format!(
        "{} programs anchored together at finalized slot {finish} (scan began at {start})",
        expected.len()
    ));
    Ok(report)
}

fn fetch_cases(
    chain: Option<&dyn Programs>,
    cases: &[(String, Case)],
    programs_dir: &Path,
) -> Result<Report, String> {
    std::fs::create_dir_all(programs_dir)
        .map_err(|e| format!("{}: {e}", programs_dir.display()))?;
    // Each build once, with every case that names it and how it names it.
    let mut wanted: BTreeMap<Build, Vec<(Program, String)>> = BTreeMap::new();
    for (name, case) in cases {
        for (address, program) in &case.programs {
            wanted
                .entry((*address, program.sha256))
                .or_default()
                .push((*program, name.clone()));
        }
    }
    let mut report = Report::default();
    // The chain is asked once for an address, however many builds of it
    // the cases name.
    let mut read: BTreeMap<Address, (Program, Vec<u8>)> = BTreeMap::new();
    for ((address, hash), named) in &wanted {
        let (first, first_case) = &named[0];
        // Held under the hash, at the length every case gives it.
        let held = named
            .iter()
            .all(|(program, _)| program.executable(programs_dir).is_ok());
        let Some(chain) = chain else {
            if held {
                report.say(format!("{address}: {} held", first.sha256_hex()));
            } else {
                report.complain(format!(
                    "{address}: {} is not held ({first_case} names it): set DAD_CONFORMANCE_RPC \
                     to a node's URL to fetch it",
                    first.sha256_hex()
                ));
                report.wrong += 1;
            }
            continue;
        };
        if !read.contains_key(address) {
            let Some(on_chain) = chain.program(address)? else {
                return Err(format!(
                    "{address}: the runtime's own, and {first_case} names an executable"
                ));
            };
            read.insert(*address, on_chain);
        }
        let (on_chain, executable) = &read[address];
        // Every case's own record, not the first one's for all of them.
        let mut differs = false;
        for (program, case) in named {
            if let Err(why) = program.is_the_chains(on_chain) {
                report.complain(format!("{address}: {case} {why}"));
                differs = true;
            }
        }
        report.wrong += usize::from(differs);
        // The chain serves the bytes the cases name: they are kept,
        // whatever else of the chain's record moved.
        let serves = on_chain.sha256 == *hash && sha256(executable) == *hash;
        if !serves && !differs {
            // A node gave the right metadata with other bytes. Fail even
            // if the historical executable is already held locally.
            report.complain(format!(
                "{address}: the chain's record names {} and its executable is another",
                first.sha256_hex()
            ));
            report.wrong += 1;
        } else if held {
            if !differs {
                report.say(format!(
                    "{address}: {} held, and the chain's",
                    first.sha256_hex()
                ));
            }
        } else if serves {
            first.keep(programs_dir, executable)?;
            report.say(format!(
                "{address}: {} fetched, {} bytes",
                first.sha256_hex(),
                executable.len()
            ));
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::case::ClockAt;
    use std::path::PathBuf;

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "dad-conformance-fetch-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The chain of a test: each program with its executable.
    struct Stand(BTreeMap<Address, (Program, Vec<u8>)>);

    impl Programs for Stand {
        fn program(&self, address: &Address) -> Result<Option<(Program, Vec<u8>)>, String> {
            self.0
                .get(address)
                .cloned()
                .map(Some)
                .ok_or_else(|| format!("{address}: not on chain"))
        }
    }

    fn program_of(executable: &[u8], deployed_slot: u64, image: u32) -> Program {
        Program {
            loader: crate::rpc::UPGRADEABLE_LOADER,
            deployed_slot,
            image,
            len: executable.len(),
            sha256: sha256(executable),
        }
    }

    /// A case that names `programs` and nothing else.
    fn case_of(programs: &[(Address, Program)]) -> Case {
        Case {
            slot: 469_000_000,
            clock: ClockAt {
                slot: 469_000_000,
                epoch_start_timestamp: 1_794_000_000,
                epoch: 1_085,
                leader_schedule_epoch: 1_086,
                unix_timestamp: 1_794_099_999,
            },
            rent_lamports_per_byte: 5_080,
            accounts: BTreeMap::new(),
            absent: Vec::new(),
            programs: programs.iter().copied().collect(),
        }
    }

    const VENUE: &[u8] = b"the venue's executable";
    const TOKEN: &[u8] = b"the token program's";

    /// Two cases that name the same two builds as the chain has them.
    fn two_cases(dir: &Path) -> (Program, Program, Stand) {
        let venue = program_of(VENUE, 459_932_378, 1_700_205);
        let token = program_of(TOKEN, 419_472_000, 134_080);
        for name in ["pool-a", "pool-b"] {
            case_of(&[(key(1), venue), (key(2), token)])
                .save(&dir.join(name))
                .unwrap();
        }
        let chain = Stand(
            [
                (key(1), (venue, VENUE.to_vec())),
                (key(2), (token, TOKEN.to_vec())),
            ]
            .into(),
        );
        (venue, token, chain)
    }

    fn complaints(report: &Report) -> Vec<&str> {
        report
            .lines
            .iter()
            .filter(|line| line.complaint)
            .map(|line| line.text.as_str())
            .collect()
    }

    #[test]
    fn an_inventory_requires_the_case_directory_and_its_manifest() {
        let history = scratch("inventory-history");
        let case = case_of(&[(key(1), program_of(VENUE, 100, 1000))]);
        let dir = history.join("pool-a");
        case.save(&dir).unwrap();
        let inventory = format!(
            "case pool-a {}\n",
            crate::prove::hex(&case_seal(&dir).unwrap())
        );
        verify_inventory(&history, &inventory).unwrap();
        std::fs::remove_file(dir.join("case.txt")).unwrap();
        assert!(verify_inventory(&history, &inventory)
            .unwrap_err()
            .contains("with case.txt"));
        case.save(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(verify_inventory(&history, &inventory)
            .unwrap_err()
            .contains("missing"));
    }

    #[test]
    fn an_account_byte_cannot_change_under_the_same_program_record() {
        let live = scratch("inventory-live");
        let mut case = case_of(&[(key(1), program_of(VENUE, 100, 1000))]);
        case.accounts.insert(
            key(7),
            crate::case::Recorded {
                owner: key(1),
                lamports: 1,
                data: vec![1, 2, 3],
            },
        );
        let dir = live.join("pool-a");
        case.save(&dir).unwrap();
        let inventory = format!(
            "case pool-a {}\n",
            crate::prove::hex(&case_seal(&dir).unwrap())
        );
        verify_inventory(&live, &inventory).unwrap();
        std::fs::write(
            dir.join("accounts").join(format!("{}.bin", key(7))),
            [1, 0, 3],
        )
        .unwrap();
        assert_eq!(Case::load(&dir).unwrap().programs, case.programs);
        assert!(verify_inventory(&live, &inventory)
            .unwrap_err()
            .contains("reviewed case seal"));
    }

    #[test]
    fn an_upgrade_after_a_full_read_fails_the_finalized_scan() {
        let files = scratch("anchored-programs");
        let mut elf = vec![0; 64];
        elf[..4].copy_from_slice(b"\x7fELF");
        elf[0x28] = 64;
        let upgradable = program_of(&elf, 81, (PROGRAM_DATA_HEADER + elf.len()) as u32);
        let mut legacy = program_of(&elf, 0, elf.len() as u32);
        legacy.loader = LOADER_V2;
        let address = key(1);
        let pd = upgradable.data_account(&address).unwrap();
        let mut program = 2u32.to_le_bytes().to_vec();
        program.extend_from_slice(pd.as_ref());
        let mut data = vec![0; PROGRAM_DATA_HEADER];
        data[..4].copy_from_slice(&3u32.to_le_bytes());
        data[4..12].copy_from_slice(&81u64.to_le_bytes());
        data.extend_from_slice(&elf);
        let corpus = vec![(
            "pool".into(),
            case_of(&[(address, upgradable), (key(2), legacy)]),
        )];
        let account = |bytes: &[u8], owner: Address, executable: bool, slice: bool| {
            let shown = if slice {
                &bytes[..PROGRAM_DATA_HEADER.min(bytes.len())]
            } else {
                bytes
            };
            json!({"owner": owner.to_string(), "executable": executable, "lamports": 1,
                "data": [dad_tx::wire::base64(shown), "base64"], "space": bytes.len()})
        };
        for upgrade in [false, true] {
            let reads = Cell::new(0u64);
            let node = |method: &str, params: Value| {
                assert_eq!(method, "getMultipleAccounts");
                assert_eq!(params[1]["commitment"], "finalized");
                let i = reads.get();
                reads.set(i + 1);
                let slice = params[1].get("dataSlice").is_some();
                assert_eq!(slice, i == 0 || i == 4);
                assert_eq!(params[1]["minContextSlot"], if i == 0 { 0 } else { 99 + i });
                let mut now = data.clone();
                if upgrade && i >= 3 {
                    now[4..12].copy_from_slice(&104u64.to_le_bytes());
                }
                let values = params[0]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|key_value| {
                        let asked: Address = key_value.as_str().unwrap().parse().unwrap();
                        if asked == address {
                            account(&program, UPGRADEABLE_LOADER, true, slice)
                        } else if asked == pd {
                            account(&now, UPGRADEABLE_LOADER, false, slice)
                        } else {
                            assert_eq!(asked, key(2));
                            account(&elf, LOADER_V2, true, slice)
                        }
                    })
                    .collect::<Vec<_>>();
                if slice {
                    assert_eq!(values.len(), 2);
                }
                Ok(json!({"context": {"slot": 100 + i}, "value": values}))
            };
            let report = fetch_finalized_through(&node, &corpus, &files);
            assert_eq!(
                reads.get(),
                5,
                "the upgrade must be detected by the final batch"
            );
            if upgrade {
                assert!(report.unwrap_err().contains("finalized marker at slot 104"));
            } else {
                let report = report.unwrap();
                report.verdict().unwrap();
                assert!(report
                    .lines
                    .iter()
                    .any(|line| line.text.contains("together at finalized slot 104")));
            }
        }
        assert!(context_at_least(&json!({"context":{"slot": 9}}), 10).is_err());
        assert!(context_at_least(&json!({}), 10).is_err());
    }

    #[test]
    fn live_cases_cannot_drop_a_case_or_a_program_that_must_be_checked() {
        let (history, live, programs) = (
            scratch("live-history"),
            scratch("live-records"),
            scratch("live-executables"),
        );
        let (old, token, mut chain) = two_cases(&history);
        old.keep(&programs, VENUE).unwrap();
        token.keep(&programs, TOKEN).unwrap();
        let next = b"the venue deployed again";
        let current = program_of(next, old.deployed_slot + 1, old.image);
        chain.0.insert(key(1), (current, next.to_vec()));
        let updated = case_of(&[(key(1), current), (key(2), token)]);
        updated.save(&live.join("pool-a")).unwrap();
        let check = || {
            fetch_cases(
                Some(&chain),
                &live_cases(&history, &live).unwrap().cases,
                &programs,
            )
            .unwrap()
        };
        let partial = check();
        assert_eq!(partial.wrong, 1);
        assert!(complaints(&partial)[0].contains("pool-b names the build"));
        case_of(&[(key(1), current)])
            .save(&live.join("pool-b"))
            .unwrap();
        assert!(live_cases(&history, &live)
            .unwrap_err()
            .contains("pool-b: live case omits program"));
        updated.save(&live.join("pool-b")).unwrap();
        check().verdict().unwrap();
        // The successful live check did not replace any retained bytes.
        for name in ["pool-a", "pool-b"] {
            assert_eq!(
                Case::load(&history.join(name)).unwrap().programs[&key(1)],
                old
            );
        }
        assert_eq!(old.executable(&programs).unwrap(), VENUE);
        fetch(None, &history, &programs).unwrap().verdict().unwrap();
        std::fs::write(old.file(&programs), b"corrupt retained bytes").unwrap();
        assert!(fetch(None, &history, &programs).unwrap().verdict().is_err());
    }

    #[test]
    fn live_fetch_cannot_substitute_cached_bytes_or_accept_an_unknown_deploy() {
        let (history, live, programs) = (
            scratch("unexpected-history"),
            scratch("unexpected-live"),
            scratch("unexpected-executables"),
        );
        let (venue, _, mut chain) = two_cases(&history);
        venue.keep(&programs, VENUE).unwrap();
        chain.0.insert(key(1), (venue, b"other bytes".to_vec()));
        let records = live_cases(&history, &live).unwrap().cases;
        let corrupt = fetch_cases(Some(&chain), &records, &programs).unwrap();
        assert_eq!(corrupt.wrong, 1);
        assert!(complaints(&corrupt)[0].contains("its executable is another"));
        for (next, bytes) in [
            (
                program_of(VENUE, venue.deployed_slot + 1, venue.image),
                VENUE,
            ),
            (
                program_of(b"unrecorded", venue.deployed_slot + 1, venue.image),
                b"unrecorded",
            ),
        ] {
            chain.0.insert(key(1), (next, bytes.to_vec()));
            assert!(fetch_cases(Some(&chain), &records, &programs)
                .unwrap()
                .verdict()
                .is_err());
        }
    }

    /// Every executable the cases name is fetched under its hash, once,
    /// and then held; without a chain the tool says whether each is held
    /// and fails where one is not.
    #[test]
    fn the_executables_are_fetched_by_their_hash_and_then_held() {
        let (cases, programs) = (scratch("held-cases"), scratch("held-programs"));
        let (venue, token, chain) = two_cases(&cases);
        // Nothing held, no chain: both are missing, and nothing is read.
        let report = fetch(None, &cases, &programs).unwrap();
        assert_eq!(report.wrong, 2);
        assert!(report.verdict().unwrap_err().starts_with("2 builds"));
        assert!(complaints(&report)[0].contains("is not held (pool-a names it)"));
        // With the chain: fetched, each file named by its hash.
        let report = fetch(Some(&chain), &cases, &programs).unwrap();
        assert_eq!((report.wrong, report.verdict()), (0, Ok(())));
        assert_eq!(report.lines.len(), 2, "{report:?}");
        assert!(report
            .lines
            .iter()
            .all(|line| line.text.contains("fetched")));
        assert_eq!(std::fs::read(venue.file(&programs)).unwrap(), VENUE);
        assert_eq!(std::fs::read(token.file(&programs)).unwrap(), TOKEN);
        assert_eq!(std::fs::read_dir(&programs).unwrap().count(), 2);
        // Again: held, and the chain's; and held without a chain.
        let report = fetch(Some(&chain), &cases, &programs).unwrap();
        assert_eq!(report.wrong, 0);
        assert!(report
            .lines
            .iter()
            .all(|line| line.text.ends_with("held, and the chain's")));
        let report = fetch(None, &cases, &programs).unwrap();
        assert_eq!((report.wrong, complaints(&report).len()), (0, 0));
        for dir in [cases, programs] {
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    /// **Every case's record is held to the chain's**, not the first
    /// case's for all: a case that names the build the chain runs at
    /// another deploy slot and in an account of another length fails the
    /// tool, whichever case it is by name.
    #[test]
    fn every_case_that_names_a_build_is_held_to_the_chains_record() {
        for stale in ["pool-a", "pool-b"] {
            let (cases, programs) = (scratch("stale-cases"), scratch("stale-programs"));
            let (venue, token, chain) = two_cases(&cases);
            // The same hash, another deploy and another length.
            let old = Program {
                deployed_slot: 459_000_000,
                image: 1_690_000,
                ..venue
            };
            case_of(&[(key(1), old), (key(2), token)])
                .save(&cases.join(stale))
                .unwrap();
            let report = fetch(Some(&chain), &cases, &programs).unwrap();
            assert_eq!(report.wrong, 1, "{stale}: {report:?}");
            assert_eq!(
                complaints(&report),
                [format!(
                    "{}: {stale} names the build the chain runs, deployed at slot 459000000 in \
                     an account of 1690000 bytes; the chain has it deployed at slot 459932378 \
                     in one of 1700205",
                    key(1)
                )],
                "{stale}"
            );
            assert!(report.verdict().is_err(), "{stale}");
            for dir in [cases, programs] {
                std::fs::remove_dir_all(dir).unwrap();
            }
        }
    }

    /// **An executable the chain serves under the hash a case names is
    /// kept**, also where the tool fails because the account around it
    /// changed: its account made longer, or the same bytes deployed
    /// again. The tool says so, fails, and the proofs of the case still
    /// have the bytes it names.
    #[test]
    fn an_executable_is_kept_when_only_the_account_around_it_changed() {
        for change in [
            |p: &mut Program| p.image += 10_240,
            |p: &mut Program| p.deployed_slot += 1,
        ] {
            let (cases, programs) = (scratch("longer-cases"), scratch("longer-programs"));
            let (venue, token, mut chain) = two_cases(&cases);
            change(&mut chain.0.get_mut(&key(1)).unwrap().0);
            let report = fetch(Some(&chain), &cases, &programs).unwrap();
            // Both cases name it as it was: both are said, one build.
            assert_eq!(report.wrong, 1, "{report:?}");
            assert_eq!(complaints(&report).len(), 2);
            assert!(complaints(&report)
                .iter()
                .all(|said| said.contains("names the build the chain runs")));
            assert!(report.verdict().is_err());
            assert_eq!(std::fs::read(venue.file(&programs)).unwrap(), VENUE);
            assert_eq!(std::fs::read(token.file(&programs)).unwrap(), TOKEN);
            assert_eq!(venue.executable(&programs), Ok(VENUE.to_vec()));
            // Held, it is still said not to be the chain's.
            let report = fetch(Some(&chain), &cases, &programs).unwrap();
            assert_eq!((report.wrong, complaints(&report).len()), (1, 2));
            for dir in [cases, programs] {
                std::fs::remove_dir_all(dir).unwrap();
            }
        }
    }

    /// A chain that runs another build serves no executable the case
    /// names: nothing is kept under the case's hash, and the tool fails.
    #[test]
    fn another_build_on_the_chain_is_not_kept_as_the_cases() {
        let (cases, programs) = (scratch("moved-cases"), scratch("moved-programs"));
        let (venue, token, mut chain) = two_cases(&cases);
        let newer: &[u8] = b"the venue's next executable";
        chain.0.insert(
            key(1),
            (program_of(newer, 470_000_000, 1_700_205), newer.to_vec()),
        );
        let report = fetch(Some(&chain), &cases, &programs).unwrap();
        assert_eq!((report.wrong, complaints(&report).len()), (1, 2));
        assert!(complaints(&report)[0].contains("the chain runs"));
        assert!(!venue.file(&programs).exists());
        assert_eq!(std::fs::read(token.file(&programs)).unwrap(), TOKEN);
        assert_eq!(std::fs::read_dir(&programs).unwrap().count(), 1);
        // A stand-in that lies about its bytes is not believed either:
        // what is kept under a hash hashes to it.
        let (cases, programs) = (scratch("lied-cases"), scratch("lied-programs"));
        let (venue, _, mut chain) = two_cases(&cases);
        chain.0.get_mut(&key(1)).unwrap().1 = newer.to_vec();
        let report = fetch(Some(&chain), &cases, &programs).unwrap();
        assert_eq!(report.wrong, 1, "{report:?}");
        assert!(complaints(&report)[0].ends_with("its executable is another"));
        assert!(!venue.file(&programs).exists());
        // A program the runtime has built in has no executable to name.
        let builtin = Stand(BTreeMap::new());
        assert!(fetch(Some(&builtin), &cases, &programs).is_err());
        for dir in [cases, programs] {
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}
