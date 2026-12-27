//! **A case**: the chain at one slot, as far as one pool's swaps read it.
//!
//! A case is a folder: `case.txt` names every account and program, and
//! `accounts/<address>.bin` holds each account's data as the chain had it.
//! A program's executable is not in the folder: the case names it by its
//! SHA-256, and it is fetched once into `programs/` (`fetch`).
//!
//! `case.txt` is lines of words. `#` starts a comment.
//!
//! ```text
//! slot     <slot>
//! clock    <slot> <epoch start> <epoch> <leader schedule epoch> <unix time>
//! rent     <lamports a byte>
//! account  <address> <owner> <lamports>
//! absent   <address>
//! program  <address> <loader> <deployed slot> <image bytes> <executable bytes> <sha256>
//! read-as  <address> <offset> <byte the chain had> <byte the proofs read>
//! ```
//!
//! `absent` is an address that was asked for at the slot and is not on
//! chain: a module is told so, where an address the case does not name is
//! one nobody asked about.
//!
//! `read-as` is written by hand after a recording, where the chain had a
//! switch of the pool's off and the proofs need it on: the account's file
//! keeps the chain's byte, and what loads the case reads the other. The
//! line says which byte it changes and from what, or the case does not
//! load.
//!
//! A program's image is the account the chain keeps its code in, as long
//! as the chain has it; its executable is the ELF inside, and what follows
//! the ELF in the image is zero.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use dad_token::address::{CLOCK_SYSVAR, RENT_SYSVAR};
use solana_address::Address;

/// An account as it was recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    pub owner: Address,
    pub lamports: u64,
    pub data: Vec<u8>,
}

/// A program as a case names it: where it is, and which executable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Program {
    pub loader: Address,
    /// The slot of the deploy the executable is of.
    pub deployed_slot: u64,
    /// The length of the account the chain keeps the code in: the program
    /// data account of an upgradeable program, the program's own account
    /// otherwise.
    pub image: u32,
    /// The executable's length.
    pub len: usize,
    pub sha256: [u8; 32],
}

/// The chain's clock at the slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockAt {
    pub slot: u64,
    pub epoch_start_timestamp: i64,
    pub epoch: u64,
    pub leader_schedule_epoch: u64,
    pub unix_timestamp: i64,
}

/// The chain at one slot, by value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Case {
    pub slot: u64,
    pub clock: ClockAt,
    /// What the chain charges to keep a byte rent-exempt, with its
    /// threshold at one: what the `Rent` sysvar holds today.
    pub rent_lamports_per_byte: u64,
    pub accounts: BTreeMap<Address, Recorded>,
    pub absent: Vec<Address>,
    pub programs: BTreeMap<Address, Program>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<[u8; 32]> {
    let digits = text.as_bytes();
    if digits.len() != 64 {
        return None;
    }
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = digit(digits[2 * i])? << 4 | digit(digits[2 * i + 1])?;
    }
    Some(out)
}

/// SHA-256 of `bytes`.
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    dad_wire::pda::sha256v(&[bytes])
}

impl Program {
    /// The image the runtime loads for the program, as the contract says
    /// it: a data account of this length behind an upgradeable program,
    /// the account itself otherwise.
    pub fn image(&self) -> dad_venue::Image {
        if self.loader == crate::rpc::UPGRADEABLE_LOADER {
            dad_venue::Image::Upgradeable(self.image)
        } else {
            dad_venue::Image::Account(self.image)
        }
    }

    /// The account the chain keeps the code of the program at `address` in,
    /// where that is not the program's own.
    pub fn data_account(&self, address: &Address) -> Option<Address> {
        let loader = crate::rpc::UPGRADEABLE_LOADER;
        let apart = self.loader == loader;
        apart
            .then(|| dad_token::pda::find(&[address.as_ref()], &loader))
            .flatten()
            .map(|(key, _)| key)
    }

    pub fn sha256_hex(&self) -> String {
        hex(&self.sha256)
    }

    /// **Whether the chain still has the program as the case names it**:
    /// the same executable, of the same deploy, in an account as long.
    /// A build deployed again changes the first two; a data account made
    /// longer changes the image a transaction is charged for, and nothing
    /// of the executable.
    pub fn is_the_chains(&self, on_chain: &Program) -> Result<(), String> {
        if on_chain.sha256 != self.sha256 {
            return Err(format!(
                "names the build {} (deployed at slot {}); the chain runs {} (deployed at slot \
                 {})",
                self.sha256_hex(),
                self.deployed_slot,
                on_chain.sha256_hex(),
                on_chain.deployed_slot
            ));
        }
        if on_chain != self {
            return Err(format!(
                "names the build the chain runs, deployed at slot {} in an account of {} bytes; \
                 the chain has it deployed at slot {} in one of {}",
                self.deployed_slot, self.image, on_chain.deployed_slot, on_chain.image
            ));
        }
        Ok(())
    }

    /// Where the executable is kept under `programs`: a file named by its
    /// hash.
    pub fn file(&self, programs: &Path) -> PathBuf {
        programs.join(format!("{}.so", self.sha256_hex()))
    }

    /// Keeps `executable` under `programs`, whole at any moment: written
    /// under a name of its own, then given the one it is read by, so that
    /// whoever reads the file meanwhile (a test beside the one that records)
    /// reads the one there was or this one, never a part.
    pub fn keep(&self, programs: &Path, executable: &[u8]) -> Result<(), String> {
        static KEPT: AtomicU64 = AtomicU64::new(0);
        let path = self.file(programs);
        let part = programs.join(format!(
            "{}.{}-{}.part",
            self.sha256_hex(),
            std::process::id(),
            KEPT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&part, executable)
            .and_then(|()| std::fs::rename(&part, &path))
            .map_err(|e| {
                let _ = std::fs::remove_file(&part);
                format!("{}: {e}", path.display())
            })
    }

    /// The executable from `programs`, held to the hash and the length the
    /// case names.
    pub fn executable(&self, programs: &Path) -> Result<Vec<u8>, String> {
        let path = self.file(programs);
        let bytes = std::fs::read(&path).map_err(|e| {
            format!(
                "{}: {e}: the executable is not fetched (run `cargo run --bin fetch`)",
                path.display()
            )
        })?;
        if bytes.len() != self.len || sha256(&bytes) != self.sha256 {
            return Err(format!(
                "{}: not the executable the case names",
                path.display()
            ));
        }
        Ok(bytes)
    }
}

/// A line a case has once.
fn once<T>(slot: &mut Option<T>, value: T, at: &dyn Fn() -> String) -> Result<(), String> {
    if slot.replace(value).is_some() {
        return Err(format!("{}: a line the case has already", at()));
    }
    Ok(())
}

impl Case {
    /// The case in the folder `dir`.
    pub fn load(dir: &Path) -> Result<Case, String> {
        let manifest = dir.join("case.txt");
        let text = std::fs::read_to_string(&manifest)
            .map_err(|e| format!("{}: {e}", manifest.display()))?;
        let mut slot = None;
        let mut clock = None;
        let mut rent = None;
        let mut accounts = BTreeMap::new();
        let mut absent = Vec::new();
        let mut programs = BTreeMap::new();
        for (n, line) in text.lines().enumerate() {
            let at = || format!("{}:{}", manifest.display(), n + 1);
            let words: Vec<&str> = line
                .split('#')
                .next()
                .unwrap_or("")
                .split_whitespace()
                .collect();
            let key = |word: &str| {
                word.parse::<Address>()
                    .map_err(|_| format!("{}: `{word}` is not an address", at()))
            };
            let number = |word: &str| {
                word.parse::<u64>()
                    .map_err(|_| format!("{}: `{word}` is not a number", at()))
            };
            let signed = |word: &str| {
                word.parse::<i64>()
                    .map_err(|_| format!("{}: `{word}` is not a number", at()))
            };
            match words.as_slice() {
                [] => {}
                ["slot", n] => once(&mut slot, number(n)?, &at)?,
                ["clock", slot, start, epoch, leader, unix] => once(
                    &mut clock,
                    ClockAt {
                        slot: number(slot)?,
                        epoch_start_timestamp: signed(start)?,
                        epoch: number(epoch)?,
                        leader_schedule_epoch: number(leader)?,
                        unix_timestamp: signed(unix)?,
                    },
                    &at,
                )?,
                ["rent", per_byte] => once(&mut rent, number(per_byte)?, &at)?,
                ["account", address, owner, lamports] => {
                    let address = key(address)?;
                    let path = dir.join("accounts").join(format!("{address}.bin"));
                    let data =
                        std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                    let recorded = Recorded {
                        owner: key(owner)?,
                        lamports: number(lamports)?,
                        data,
                    };
                    if accounts.insert(address, recorded).is_some() {
                        return Err(format!("{}: {address} twice", at()));
                    }
                }
                ["absent", address] => {
                    let address = key(address)?;
                    if absent.contains(&address) {
                        return Err(format!("{}: {address} twice", at()));
                    }
                    absent.push(address);
                }
                ["read-as", address, offset, had, reads] => {
                    let address = key(address)?;
                    let byte = |word: &str| {
                        word.parse::<u8>()
                            .map_err(|_| format!("{}: `{word}` is not a byte", at()))
                    };
                    let (had, reads) = (byte(had)?, byte(reads)?);
                    let offset = number(offset)? as usize;
                    let there = accounts
                        .get_mut(&address)
                        .and_then(|account: &mut Recorded| account.data.get_mut(offset))
                        .filter(|byte| **byte == had)
                        .ok_or_else(|| {
                            format!("{}: {address} has no {had} at byte {offset}", at())
                        })?;
                    *there = reads;
                }
                ["program", address, loader, deployed, image, len, hash] => {
                    let program = Program {
                        loader: key(loader)?,
                        deployed_slot: number(deployed)?,
                        image: u32::try_from(number(image)?)
                            .map_err(|_| format!("{}: an image of `{image}` bytes", at()))?,
                        len: number(len)? as usize,
                        sha256: unhex(hash)
                            .ok_or_else(|| format!("{}: `{hash}` is not a SHA-256", at()))?,
                    };
                    if programs.insert(key(address)?, program).is_some() {
                        return Err(format!("{}: a program twice", at()));
                    }
                }
                _ => return Err(format!("{}: `{line}` is not a line of a case", at())),
            }
        }
        // An address is one thing: an account, a program, or absent. The
        // chain's clock and rent are the case's own lines.
        for address in accounts.keys() {
            if programs.contains_key(address)
                || absent.contains(address)
                || *address == CLOCK_SYSVAR
                || *address == RENT_SYSVAR
            {
                return Err(format!(
                    "{}: {address} is an account and something else",
                    manifest.display()
                ));
            }
        }
        if let Some(address) = absent.iter().find(|address| programs.contains_key(address)) {
            return Err(format!(
                "{}: {address} is absent and a program",
                manifest.display()
            ));
        }
        let missing = |what: &str| format!("{}: no `{what}` line", manifest.display());
        Ok(Case {
            slot: slot.ok_or_else(|| missing("slot"))?,
            clock: clock.ok_or_else(|| missing("clock"))?,
            rent_lamports_per_byte: rent.ok_or_else(|| missing("rent"))?,
            accounts,
            absent,
            programs,
        })
    }

    /// **Writes the case into the folder `dir`**, which it makes. The
    /// folder then holds the case's accounts and nothing an earlier
    /// recording left.
    ///
    /// A recording that cannot be written leaves the folder as it was.
    /// What is there is looked at before anything is touched: `accounts`
    /// is a folder of the case's own, and holds files and nothing else,
    /// or the case is not saved. The new accounts are written beside the
    /// old ones, and take their place only once they are all there.
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let accounts = dir.join("accounts");
        let said = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());
        match std::fs::symlink_metadata(&accounts) {
            Ok(there) if there.is_dir() => {
                for entry in std::fs::read_dir(&accounts).map_err(|e| said(&accounts, e))? {
                    let entry = entry.map_err(|e| said(&accounts, e))?;
                    let kind = entry.file_type().map_err(|e| said(&entry.path(), e))?;
                    if !kind.is_file() {
                        return Err(format!(
                            "{}: not a file: a case's accounts are files, and the case is not \
                             saved over anything else",
                            entry.path().display()
                        ));
                    }
                }
            }
            Ok(_) => {
                return Err(format!(
                    "{}: not a folder of the case's own: the case is not saved through a link \
                     or over a file",
                    accounts.display()
                ));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(said(&accounts, e)),
        }
        std::fs::create_dir_all(dir).map_err(|e| said(dir, e))?;
        let beside = |name: &str| dir.join(format!("{name}.{}", std::process::id()));
        let (fresh, manifest, old) = (
            beside("accounts.new"),
            beside("case.txt.new"),
            beside("accounts.old"),
        );
        let written = self.write(&fresh, &manifest);
        if written.is_err() {
            let _ = std::fs::remove_dir_all(&fresh);
            let _ = std::fs::remove_file(&manifest);
            return written;
        }
        // The old accounts go, the new take their place, then the lines
        // that name them.
        let had = accounts.exists();
        if had {
            std::fs::rename(&accounts, &old).map_err(|e| said(&accounts, e))?;
        }
        std::fs::rename(&fresh, &accounts).map_err(|e| said(&fresh, e))?;
        let named = dir.join("case.txt");
        std::fs::rename(&manifest, &named).map_err(|e| said(&named, e))?;
        if had {
            std::fs::remove_dir_all(&old).map_err(|e| said(&old, e))?;
        }
        Ok(())
    }

    /// The case's accounts into the new folder `accounts`, and its lines
    /// into the file `manifest`.
    fn write(&self, accounts: &Path, manifest: &Path) -> Result<(), String> {
        let _ = std::fs::remove_dir_all(accounts);
        std::fs::create_dir(accounts).map_err(|e| format!("{}: {e}", accounts.display()))?;
        let mut text = String::new();
        text.push_str(&format!("slot     {}\n", self.slot));
        let c = &self.clock;
        text.push_str(&format!(
            "clock    {} {} {} {} {}\n",
            c.slot, c.epoch_start_timestamp, c.epoch, c.leader_schedule_epoch, c.unix_timestamp
        ));
        text.push_str(&format!("rent     {}\n", self.rent_lamports_per_byte));
        for (address, account) in &self.accounts {
            text.push_str(&format!(
                "account  {address} {} {}\n",
                account.owner, account.lamports
            ));
            let path = accounts.join(format!("{address}.bin"));
            std::fs::write(&path, &account.data).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        for address in &self.absent {
            text.push_str(&format!("absent   {address}\n"));
        }
        for (address, program) in &self.programs {
            text.push_str(&format!(
                "program  {address} {} {} {} {} {}\n",
                program.loader,
                program.deployed_slot,
                program.image,
                program.len,
                program.sha256_hex()
            ));
        }
        std::fs::write(manifest, text).map_err(|e| format!("{}: {e}", manifest.display()))
    }
}

/// The cases under `dir` whose folder's name starts with `prefix`, in the
/// order of their names.
pub fn cases(dir: &Path, prefix: &str) -> Result<Vec<(String, Case)>, String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().join("case.txt").is_file())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with(prefix) && !of_a_longer_venue(name, prefix))
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|name| Case::load(&dir.join(&name)).map(|case| (name, case)))
        .collect()
}

/// **Whether `name` is a case of another venue than the one `prefix`
/// names**: `saros-dlmm-sol-usdc` starts with `saros-`, and is a case of
/// `venues/saros-dlmm`, not of `venues/saros`. A prefix that is not a
/// venue's, `""` or `saros-sol-`, keeps every case it starts.
fn of_a_longer_venue(name: &str, prefix: &str) -> bool {
    let venues = Path::new(env!("CARGO_MANIFEST_DIR")).join("../venues");
    let Ok(folders) = std::fs::read_dir(venues) else {
        return false;
    };
    let prefixes: Vec<String> = folders
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .map(|folder| format!("{folder}-"))
        .collect();
    prefixes.iter().any(|own| own == prefix)
        && prefixes.iter().any(|longer| {
            longer.len() > prefix.len()
                && longer.starts_with(prefix)
                && name.starts_with(longer.as_str())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("dad-conformance-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn a_case() -> Case {
        Case {
            slot: 469_070_360,
            clock: ClockAt {
                slot: 469_070_361,
                epoch_start_timestamp: 1_794_000_000,
                epoch: 1_085,
                leader_schedule_epoch: 1_086,
                unix_timestamp: 1_794_099_999,
            },
            rent_lamports_per_byte: 5_080,
            accounts: [
                (
                    key(1),
                    Recorded {
                        owner: key(9),
                        lamports: 11_649_120,
                        data: vec![1, 2, 3],
                    },
                ),
                (
                    key(2),
                    Recorded {
                        owner: key(9),
                        lamports: 1,
                        data: vec![],
                    },
                ),
            ]
            .into(),
            absent: vec![key(3)],
            programs: [(
                key(9),
                Program {
                    loader: key(10),
                    deployed_slot: 459_932_378,
                    image: 48,
                    len: 3,
                    sha256: sha256(b"abc"),
                },
            )]
            .into(),
        }
    }

    /// A case is read back as it was written, account by account.
    #[test]
    fn a_case_is_read_back_as_it_was_written() {
        let dir = scratch("round-trip");
        let case = a_case();
        case.save(&dir).unwrap();
        assert_eq!(Case::load(&dir), Ok(case.clone()));
        let text = std::fs::read_to_string(dir.join("case.txt")).unwrap();
        assert!(text.contains("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
        // A comment and a blank line are not lines of a case; anything
        // else that is not one is refused, with where it is.
        std::fs::write(dir.join("case.txt"), format!("# a pool\n\n{text}")).unwrap();
        assert!(Case::load(&dir).is_ok());
        std::fs::write(dir.join("case.txt"), format!("{text}accounts 1 2\n")).unwrap();
        let refused = Case::load(&dir).unwrap_err();
        assert!(
            refused.contains("case.txt:8") && refused.contains("not a line"),
            "{refused}"
        );
        // A hash is 64 hexadecimal digits, and an image fits the number
        // the runtime counts it in.
        let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        for bad in [
            &hash[..63],
            &format!("{hash}0"),
            &hash.replace('b', "g"),
            &hash.replace("ba", "\u{e9}"),
        ] {
            std::fs::write(dir.join("case.txt"), text.replace(hash, bad)).unwrap();
            let refused = Case::load(&dir).unwrap_err();
            assert!(refused.contains("is not a SHA-256"), "{bad}: {refused}");
        }
        std::fs::write(
            dir.join("case.txt"),
            text.replace(" 48 3 ", " 4294967296 3 "),
        )
        .unwrap();
        assert!(Case::load(&dir).unwrap_err().contains("an image of"));
        // A line the case has once is not given twice, and an address is
        // one thing.
        for twice in ["slot     1\n", "rent     1\n", "clock    1 2 3 4 5\n"] {
            std::fs::write(dir.join("case.txt"), format!("{text}{twice}")).unwrap();
            let refused = Case::load(&dir).unwrap_err();
            assert!(refused.contains("has already"), "{twice}: {refused}");
        }
        let both = [
            (format!("absent   {}\n", key(3)), "twice"),
            (
                format!("absent   {}\n", key(1)),
                "an account and something else",
            ),
            (format!("absent   {}\n", key(9)), "absent and a program"),
            // The chain's clock and its rent are lines of their own.
            (
                format!("account  {CLOCK_SYSVAR} {} 1\n", key(10)),
                "an account and something else",
            ),
            (
                format!("account  {RENT_SYSVAR} {} 1\n", key(10)),
                "an account and something else",
            ),
            (
                format!("program  {} {} 1 48 3 {hash}\n", key(2), key(10)),
                "an account and something else",
            ),
        ];
        for sysvar in [CLOCK_SYSVAR, RENT_SYSVAR] {
            std::fs::write(dir.join("accounts").join(format!("{sysvar}.bin")), b"").unwrap();
        }
        for (line, why) in both {
            std::fs::write(dir.join("case.txt"), format!("{text}{line}")).unwrap();
            let refused = Case::load(&dir).unwrap_err();
            assert!(refused.contains(why), "{line}: {refused}");
        }
        // A recording over an older one leaves nothing of the older: an
        // account this case does not have, and whatever else is there.
        let strays = [
            format!("{}.bin", key(77)),
            "notes.bin".to_string(),
            format!("{}.txt", key(1)),
            key(2).to_string(),
        ]
        .map(|name| dir.join("accounts").join(name));
        for stray in &strays {
            std::fs::write(stray, b"old").unwrap();
        }
        case.save(&dir).unwrap();
        for stray in &strays {
            assert!(!stray.exists(), "{}", stray.display());
        }
        assert_eq!(
            std::fs::read_dir(dir.join("accounts")).unwrap().count(),
            case.accounts.len()
        );
        assert_eq!(Case::load(&dir), Ok(case));
        // An account's data is its file's: without the file, no case.
        std::fs::write(dir.join("case.txt"), &text).unwrap();
        std::fs::remove_file(dir.join("accounts").join(format!("{}.bin", key(2)))).unwrap();
        assert!(Case::load(&dir).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// **A case that cannot be saved leaves the folder as it was.** A
    /// folder among the old accounts, where a file of the new case would
    /// go, stops the save before anything of the old recording is
    /// touched; so does an `accounts` that is a link to somewhere else,
    /// and what it points to keeps its files.
    #[test]
    fn a_case_that_is_not_saved_leaves_the_old_one_whole() {
        let dir = scratch("not-saved");
        let old = a_case();
        old.save(&dir).unwrap();
        let mut new = a_case();
        new.accounts.remove(&key(1));
        new.accounts.insert(
            key(5),
            Recorded {
                owner: key(9),
                lamports: 7,
                data: vec![5; 9],
            },
        );
        // Where the new case's own account would be written.
        let in_the_way = dir.join("accounts").join(format!("{}.bin", key(5)));
        std::fs::create_dir(&in_the_way).unwrap();
        let refused = new.save(&dir).unwrap_err();
        assert!(refused.contains("not a file"), "{refused}");
        assert!(refused.contains(&key(5).to_string()), "{refused}");
        std::fs::remove_dir(&in_the_way).unwrap();
        assert_eq!(Case::load(&dir), Ok(old.clone()));
        // A folder of notes among the accounts: the same, and it is kept.
        let notes = dir.join("accounts").join("notes");
        std::fs::create_dir(&notes).unwrap();
        std::fs::write(notes.join("why.txt"), b"kept").unwrap();
        assert!(new.save(&dir).unwrap_err().contains("not a file"));
        assert_eq!(std::fs::read(notes.join("why.txt")).unwrap(), b"kept");
        std::fs::remove_dir_all(&notes).unwrap();
        assert_eq!(Case::load(&dir), Ok(old));
        // Nothing of a save that failed is left beside the case.
        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(left.len(), 2, "{left:?}");
        // With nothing in the way the new case takes the old one's place.
        new.save(&dir).unwrap();
        assert_eq!(Case::load(&dir), Ok(new.clone()));
        assert!(!dir
            .join("accounts")
            .join(format!("{}.bin", key(1)))
            .exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// An `accounts` that is a link is not the case's own folder: the
    /// case is not saved through it, and the folder it points to keeps
    /// every file it had. A link among the accounts is not a file either.
    #[cfg(unix)]
    #[test]
    fn a_case_is_not_saved_through_a_link() {
        use std::os::unix::fs::symlink;
        let dir = scratch("link");
        let elsewhere = scratch("link-elsewhere");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("report.txt"), b"somebody's").unwrap();
        symlink(&elsewhere, dir.join("accounts")).unwrap();
        let refused = a_case().save(&dir).unwrap_err();
        assert!(
            refused.contains("not a folder of the case's own"),
            "{refused}"
        );
        assert_eq!(
            std::fs::read(elsewhere.join("report.txt")).unwrap(),
            b"somebody's"
        );
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 1);
        std::fs::remove_file(dir.join("accounts")).unwrap();
        // A link among a case's accounts.
        a_case().save(&dir).unwrap();
        let link = dir.join("accounts").join("stray.bin");
        symlink(elsewhere.join("report.txt"), &link).unwrap();
        assert!(a_case().save(&dir).unwrap_err().contains("not a file"));
        assert!(link.symlink_metadata().is_ok());
        assert_eq!(
            std::fs::read(elsewhere.join("report.txt")).unwrap(),
            b"somebody's"
        );
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&elsewhere).unwrap();
    }

    /// An executable is the one the case names, by its hash and its
    /// length, or it is not loaded.
    #[test]
    fn an_executable_is_held_to_its_hash() {
        let dir = scratch("programs");
        std::fs::create_dir_all(&dir).unwrap();
        let program = a_case().programs[&key(9)];
        assert_eq!(
            program.file(&dir).file_name().unwrap().to_str().unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad.so"
        );
        let not_fetched = program.executable(&dir).unwrap_err();
        assert!(not_fetched.contains("not fetched"), "{not_fetched}");
        std::fs::write(program.file(&dir), b"abc").unwrap();
        assert_eq!(program.executable(&dir), Ok(b"abc".to_vec()));
        std::fs::write(program.file(&dir), b"abd").unwrap();
        assert!(program
            .executable(&dir)
            .unwrap_err()
            .contains("not the executable"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// **An executable kept again is whole for whoever reads it
    /// meanwhile**, and leaves nothing else in the folder.
    ///
    /// Red (the file written in place): a reader finds a part of it, "not
    /// the executable the case names".
    #[test]
    fn an_executable_kept_again_is_read_whole() {
        let dir = scratch("kept-again");
        std::fs::create_dir_all(&dir).unwrap();
        let bytes = vec![7u8; 1 << 20];
        let program = Program {
            sha256: sha256(&bytes),
            len: bytes.len(),
            ..a_case().programs[&key(9)]
        };
        program.keep(&dir, &bytes).unwrap();
        std::thread::scope(|s| {
            let again = s.spawn(|| {
                for _ in 0..200 {
                    program.keep(&dir, &bytes).unwrap();
                }
            });
            while !again.is_finished() {
                assert!(program.executable(&dir).unwrap() == bytes);
            }
        });
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The chain has a program as a case names it while the executable,
    /// its deploy and the account it is in are the same.
    #[test]
    fn a_program_is_the_chains_to_the_slot_and_to_the_byte() {
        let program = a_case().programs[&key(9)];
        assert_eq!(program.is_the_chains(&program), Ok(()));
        let mut another = program;
        another.sha256[31] ^= 1;
        another.deployed_slot += 5;
        let refused = program.is_the_chains(&another).unwrap_err();
        assert!(refused.contains("the chain runs"), "{refused}");
        // The same bytes deployed again, or their account made longer.
        for change in [
            |p: &mut Program| p.deployed_slot += 1,
            |p: &mut Program| p.image += 10_240,
            |p: &mut Program| p.loader = crate::rpc::UPGRADEABLE_LOADER,
        ] {
            let mut moved = program;
            change(&mut moved);
            let refused = program.is_the_chains(&moved).unwrap_err();
            assert!(
                refused.contains("names the build the chain runs"),
                "{refused}"
            );
        }
    }

    /// A program's image is its data account's length behind an
    /// upgradeable program, and the program's own account otherwise.
    #[test]
    fn an_image_is_the_account_the_code_is_in() {
        let mut program = a_case().programs[&key(9)];
        program.image = 1_700_205;
        assert_eq!(program.image(), dad_venue::Image::Account(1_700_205));
        program.loader = crate::rpc::UPGRADEABLE_LOADER;
        assert_eq!(program.image(), dad_venue::Image::Upgradeable(1_700_205));
    }

    /// The cases of a folder, by the start of their names, in order.
    #[test]
    fn cases_are_found_by_the_start_of_their_names() {
        let dir = scratch("cases");
        for name in ["clmm-b", "clmm-a", "pumpfun-a"] {
            a_case().save(&dir.join(name)).unwrap();
        }
        std::fs::create_dir_all(dir.join("clmm-not-a-case")).unwrap();
        let found: Vec<String> = cases(&dir, "clmm-")
            .unwrap()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(found, ["clmm-a", "clmm-b"]);
        assert_eq!(cases(&dir, "").unwrap().len(), 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
