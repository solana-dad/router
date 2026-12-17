//! **A program's executable, out of the account the chain keeps it in.**
//!
//! A program under the upgradeable loader keeps its code in a data
//! account of its own, at an address derived from the program's
//! ([`program_data`]): a header of [`PROGRAM_DATA_HEADER`] bytes (the
//! account's kind, the slot of the deploy, who may upgrade it), then the
//! executable, then zeros up to the length the account was made with. A
//! program under the older loaders keeps its code in its own account,
//! with no header. An upgrade writes the data account and leaves the
//! program's own account as it was: the build a program runs is read from
//! its data.
//!
//! The executable is the ELF up to the end of its section headers, the
//! last thing an ELF holds, or, for an ELF with no section header table
//! (as SBPF v3 programs are deployed), up to the end of its program
//! headers and their segments; what follows it in the account must be zero ([`executable`]). It is named by its SHA-256, as a module names the
//! builds it was proved on ([`dad_venue::ProgramBuild`]) and as the bench
//! names the executables it runs.

use dad_venue::{Address, Image};

/// The bytes of a program's data account before its executable: the
/// account's kind (4), the slot of the deploy (8), and who may upgrade it
/// (1, and 32 where someone may).
pub const PROGRAM_DATA_HEADER: usize = 45;

/// The kind a program's data account says it is, in its first four bytes.
const PROGRAM_DATA_KIND: u32 = 3;

/// The shortest ELF: its header.
const ELF_HEADER: usize = 0x40;

/// **Which account holds a program's executable.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Holder {
    /// The program's data account, behind its header: the upgradeable
    /// loader.
    ProgramData,
    /// The program's own account, the executable alone: the older
    /// loaders, whose programs cannot be upgraded.
    Program,
}

impl Holder {
    /// Where a program whose image a module declares as `image` keeps its
    /// code.
    pub const fn of(image: Image) -> Holder {
        match image {
            Image::Upgradeable(_) => Holder::ProgramData,
            Image::Account(_) => Holder::Program,
        }
    }
}

/// **The data account of `program`** under the upgradeable loader: the
/// address derived from the program's own, which the loader writes the
/// program's code into. `None` in the case, of probability 2⁻²⁵⁶, where
/// no bump of the derivation falls off the curve.
pub fn program_data(program: &Address) -> Option<Address> {
    let loader = dad_wire::consts::BPF_LOADER_UPGRADEABLE;
    dad_wire::pda::find_program_address(&[program.as_ref()], &loader)
        .map(|(key, _)| Address::new_from_array(key))
}

/// SHA-256 of `bytes`.
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    dad_wire::pda::sha256v(&[bytes])
}

/// **Why an account does not read as a program's executable.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unreadable {
    /// Shorter than a data account's header, or of another kind.
    NotProgramData,
    /// No ELF header where the executable starts.
    NotElf,
    /// The ELF's section headers (or, without them, its segments) end
    /// past the account's bytes.
    Cut,
    /// Bytes other than zero after the ELF's end.
    PastTheElf,
}

impl Unreadable {
    /// What it is, in a few words.
    pub const fn words(self) -> &'static str {
        match self {
            Unreadable::NotProgramData => "not a program's data account",
            Unreadable::NotElf => "no executable where its code starts",
            Unreadable::Cut => "an executable cut short",
            Unreadable::PastTheElf => "bytes past the executable",
        }
    }
}

/// **The executable a program runs**, by its SHA-256.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Executable {
    /// SHA-256 of the executable, without the header or the zeros after
    /// it.
    pub sha256: [u8; 32],
    /// The executable's length; `None` where the build was known by the
    /// slot of its deploy ([`crate::Guard::headed`]).
    pub len: Option<usize>,
    /// The slot of the deploy, as the data account's header says it;
    /// `None` for a program of the older loaders.
    pub deployed_slot: Option<u64>,
    /// The length of the account it was read from: what a transaction
    /// loads for the program's code.
    pub image: usize,
}

/// **The slot of the deploy** a data account's header says: its first
/// twelve bytes. `None` for bytes that are not a data account's header.
pub fn deployed_slot(header: &[u8]) -> Option<u64> {
    let kind = u32::from_le_bytes(header.get(..4)?.try_into().ok()?);
    if kind != PROGRAM_DATA_KIND {
        return None;
    }
    Some(u64::from_le_bytes(header.get(4..12)?.try_into().ok()?))
}

/// **The executable in `code`**: the ELF up to the end of its section
/// headers (`e_shoff + e_shentsize · e_shnum`), with nothing but zeros
/// after it. An ELF with no section header table (`e_shoff` 0, as SBPF v3
/// programs are deployed) ends where the last of its program headers or
/// of the segments they place in the file ends.
pub fn executable(code: &[u8]) -> Result<&[u8], Unreadable> {
    if code.len() < ELF_HEADER || !code.starts_with(b"\x7fELF") {
        return Err(Unreadable::NotElf);
    }
    let u64_at = |at: usize| {
        code.get(at..at + 8)
            .and_then(|b| b.try_into().ok())
            .map(u64::from_le_bytes)
    };
    let u16_at = |at: usize| {
        code.get(at..at + 2)
            .and_then(|b| b.try_into().ok())
            .map(|b| u64::from(u16::from_le_bytes(b)))
    };
    let (Some(shoff), Some(shentsize), Some(shnum)) = (u64_at(0x28), u16_at(0x3a), u16_at(0x3c))
    else {
        return Err(Unreadable::NotElf);
    };
    let end = if shoff == 0 {
        segments_end(code, &u64_at, &u16_at)
    } else {
        shentsize
            .checked_mul(shnum)
            .and_then(|headers| shoff.checked_add(headers))
    };
    let end = end
        .and_then(|end| usize::try_from(end).ok())
        .filter(|end| *end <= code.len())
        .ok_or(Unreadable::Cut)?;
    if code[end..].iter().any(|b| *b != 0) {
        return Err(Unreadable::PastTheElf);
    }
    Ok(&code[..end])
}

/// Where an ELF with no section header table ends: past its program headers
/// (`e_phoff + e_phentsize · e_phnum`) and every segment they place in the
/// file (`p_offset + p_filesz`). `None` where a number overflows, or a
/// program header is past the bytes.
fn segments_end(
    code: &[u8],
    u64_at: &dyn Fn(usize) -> Option<u64>,
    u16_at: &dyn Fn(usize) -> Option<u64>,
) -> Option<u64> {
    let (phoff, phentsize, phnum) = (u64_at(0x20)?, u16_at(0x36)?, u16_at(0x38)?);
    let mut end = phentsize.checked_mul(phnum)?.checked_add(phoff)?;
    for i in 0..phnum {
        let at = usize::try_from(phentsize.checked_mul(i)?.checked_add(phoff)?).ok()?;
        if at.checked_add(0x28)? > code.len() {
            return None;
        }
        let (offset, filesz) = (u64_at(at + 0x08)?, u64_at(at + 0x20)?);
        end = end.max(offset.checked_add(filesz)?);
    }
    Some(end)
}

/// **The executable `data` holds**, as `holder` keeps it: read and hashed.
pub fn read(holder: Holder, data: &[u8]) -> Result<Executable, Unreadable> {
    let (deployed_slot, code) = match holder {
        Holder::ProgramData => {
            let slot = deployed_slot(data).ok_or(Unreadable::NotProgramData)?;
            let code = data
                .get(PROGRAM_DATA_HEADER..)
                .ok_or(Unreadable::NotProgramData)?;
            (Some(slot), code)
        }
        Holder::Program => (None, data),
    };
    let elf = executable(code)?;
    Ok(Executable {
        sha256: sha256(elf),
        len: Some(elf.len()),
        deployed_slot,
        image: data.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use dad_testkit::deploy::{executable as made_up, program_data as data_account};

    /// **The executable is the ELF alone**: the header and the zeros of a
    /// longer account are not hashed, so a build has one hash in an
    /// account of any length, whoever may upgrade it, and the same hash
    /// as the program's own account under an older loader.
    #[test]
    fn a_build_is_hashed_without_the_header_and_the_zeros_after_it() {
        let elf = made_up(1_000, 7);
        let exact = read(Holder::ProgramData, &data_account(&elf, 10, 0)).unwrap();
        let roomy = read(Holder::ProgramData, &data_account(&elf, 10, 4_096)).unwrap();
        let mut upgradable = data_account(&elf, 10, 0);
        upgradable[12] = 1;
        upgradable[13..45].fill(9);
        let with_authority = read(Holder::ProgramData, &upgradable).unwrap();
        let old_loader = read(Holder::Program, &elf).unwrap();
        assert_eq!(exact.sha256, sha256(&elf));
        assert_eq!(
            [roomy.sha256, with_authority.sha256, old_loader.sha256],
            [exact.sha256; 3]
        );
        assert_eq!(
            (exact.len, exact.image, roomy.image),
            (Some(1_000), 1_045, 5_141)
        );
        assert_eq!(
            (exact.deployed_slot, old_loader.deployed_slot),
            (Some(10), None)
        );
        // Another build, deployed at another slot: another hash.
        let other = read(
            Holder::ProgramData,
            &data_account(&made_up(1_000, 8), 11, 0),
        )
        .unwrap();
        assert_ne!(other.sha256, exact.sha256);
        assert_eq!(other.deployed_slot, Some(11));
    }

    /// What is not a build is said so, never hashed as one: a short or
    /// foreign header, no ELF, section headers past the bytes, and bytes
    /// past the executable; and no input panics.
    #[test]
    fn what_is_not_a_build_is_said_so() {
        let elf = made_up(200, 1);
        let mut foreign = data_account(&elf, 5, 0);
        foreign[0] = 2;
        let mut past = data_account(&elf, 5, 8);
        *past.last_mut().unwrap() = 1;
        let mut cut = elf.clone();
        cut[0x3c..0x3e].copy_from_slice(&1u16.to_le_bytes());
        let mut wrapping = elf.clone();
        wrapping[0x28..0x30].copy_from_slice(&u64::MAX.to_le_bytes());
        for (data, holder, why) in [
            (
                &[3, 0, 0, 0][..],
                Holder::ProgramData,
                Unreadable::NotProgramData,
            ),
            (
                &foreign[..],
                Holder::ProgramData,
                Unreadable::NotProgramData,
            ),
            (&[0; 300][..], Holder::Program, Unreadable::NotElf),
            (&elf[..63], Holder::Program, Unreadable::NotElf),
            (&cut[..], Holder::Program, Unreadable::Cut),
            (&wrapping[..], Holder::Program, Unreadable::Cut),
            (&past[..], Holder::ProgramData, Unreadable::PastTheElf),
        ] {
            assert_eq!(read(holder, data), Err(why), "{}", why.words());
        }
        // A data account with its header and no code is no ELF.
        assert_eq!(
            read(Holder::ProgramData, &data_account(&[], 5, 0)),
            Err(Unreadable::NotElf)
        );
        for len in 0..80 {
            let bytes: Vec<u8> = (0..len).map(|i| (i * 37) as u8).collect();
            let _ = read(Holder::ProgramData, &bytes);
            let _ = read(Holder::Program, &bytes);
            let _ = deployed_slot(&bytes);
        }
    }

    /// **An ELF with no section header table** (`e_shoff` 0, as SBPF v3
    /// programs are deployed) ends with the
    /// last of its program headers and their segments: hashed up to there,
    /// the zeros after it not; a segment past the bytes is cut, and a byte
    /// past the last segment is not a build.
    #[test]
    fn an_elf_without_section_headers_ends_with_its_segments() {
        let mut elf = vec![0u8; 1_000];
        elf[..4].copy_from_slice(b"\x7fELF");
        elf[0x20..0x28].copy_from_slice(&64u64.to_le_bytes());
        elf[0x36..0x38].copy_from_slice(&56u16.to_le_bytes());
        elf[0x38..0x3a].copy_from_slice(&2u16.to_le_bytes());
        let mut segment = |at: usize, offset: u64, filesz: u64| {
            elf[at + 0x08..at + 0x10].copy_from_slice(&offset.to_le_bytes());
            elf[at + 0x20..at + 0x28].copy_from_slice(&filesz.to_le_bytes());
        };
        segment(64, 176, 300);
        segment(120, 476, 400);
        elf[176..876].fill(5);
        let read_ = read(Holder::ProgramData, &data_account(&elf, 7, 512)).unwrap();
        assert_eq!(read_.sha256, sha256(&elf[..876]));
        assert_eq!((read_.len, read_.deployed_slot), (Some(876), Some(7)));
        let mut past = elf.clone();
        past[900] = 1;
        assert_eq!(read(Holder::Program, &past), Err(Unreadable::PastTheElf));
        let mut cut = elf.clone();
        cut[120 + 0x20..120 + 0x28].copy_from_slice(&4_000u64.to_le_bytes());
        assert_eq!(read(Holder::Program, &cut), Err(Unreadable::Cut));
        let mut wrapping = elf.clone();
        wrapping[120 + 0x08..120 + 0x10].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(read(Holder::Program, &wrapping), Err(Unreadable::Cut));
        let mut headers_out = elf;
        headers_out[0x20..0x28].copy_from_slice(&990u64.to_le_bytes());
        assert_eq!(read(Holder::Program, &headers_out), Err(Unreadable::Cut));
    }

    /// The slot of a deploy is read from a header alone, as a slice of
    /// the account gives it.
    #[test]
    fn the_slot_of_a_deploy_is_read_from_the_header_alone() {
        let data = data_account(&made_up(100, 3), 459_932_378, 0);
        assert_eq!(
            deployed_slot(&data[..PROGRAM_DATA_HEADER]),
            Some(459_932_378)
        );
        assert_eq!(deployed_slot(&data[..12]), Some(459_932_378));
        assert_eq!(deployed_slot(&data[..11]), None);
        assert_eq!(deployed_slot(&made_up(100, 3)), None);
    }

    /// A program's data account is where the upgradeable loader derives
    /// it, from the program's address alone: for the `swap` program's
    /// reference deploy, the address its wire names.
    #[test]
    fn a_programs_data_account_is_derived_from_its_address() {
        let swap = Address::new_from_array(dad_wire::consts::PROGRAM_ID);
        assert_eq!(
            program_data(&swap),
            Some(Address::new_from_array(dad_wire::consts::PROGRAM_DATA))
        );
        assert_ne!(
            program_data(&Address::new_from_array([1; 32])),
            program_data(&swap)
        );
    }
}
