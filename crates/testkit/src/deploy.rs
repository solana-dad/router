//! **A made-up deploy of the `swap` program**, as the chain would hold
//! it: its config (no row unless asked, not paused unless asked) and its
//! program data, holding a made-up build of its own.
//!
//! A router routes through the deploy it is told to use and reads both
//! accounts before it says it is ready; a test that wants a router ready
//! gives it these, and accepts the made-up build by its hash
//! ([`build`], for `swap.accept_builds`). The executable is no program:
//! an ELF header whose section headers, none, end where its bytes do.

use dad_source::Read;
use dad_venue::{Account, Address, VenueRow};
use dad_wire::admin::Params;
use dad_wire::config::{ConfigMut, CANONICAL_T22_DENIED, CONFIG_LEN};
use dad_wire::consts::{BPF_LOADER_UPGRADEABLE, CFG_PAUSED, CONFIG_SEED};

use crate::accounts::account;

/// The bytes of a program's data account before its code: the account's
/// kind, the slot of the deploy, who may upgrade it.
pub const PROGRAM_DATA_HEADER: usize = 45;

/// The shortest ELF: its header.
const ELF_HEADER: usize = 0x40;

/// The length of the kit's build, and the byte it is filled with.
const KIT_BUILD: (usize, u8) = (4_096, 0x6b);

/// **A made-up executable** of `len` bytes (its header at least): an ELF
/// header whose section headers, none of them, end at `len`, then `fill`.
/// Two fills are two builds.
pub fn executable(len: usize, fill: u8) -> Vec<u8> {
    let len = len.max(ELF_HEADER);
    let mut elf = vec![fill; len];
    elf[..ELF_HEADER].fill(0);
    elf[..4].copy_from_slice(b"\x7fELF");
    elf[0x28..0x30].copy_from_slice(&(len as u64).to_le_bytes());
    elf[0x3a..0x3c].copy_from_slice(&64u16.to_le_bytes());
    elf
}

/// SHA-256 of `bytes`: how a build is named.
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    dad_wire::pda::sha256v(&[bytes])
}

/// **The bytes of a program's data account** holding `executable`,
/// deployed at `slot`, nobody allowed to upgrade it, and `room` zeros
/// after the code, as a deploy made with room to grow has.
pub fn program_data(executable: &[u8], slot: u64, room: usize) -> Vec<u8> {
    let mut data = Vec::with_capacity(PROGRAM_DATA_HEADER + executable.len() + room);
    data.extend_from_slice(&3u32.to_le_bytes());
    data.extend_from_slice(&slot.to_le_bytes());
    data.resize(PROGRAM_DATA_HEADER, 0);
    data.extend_from_slice(executable);
    data.resize(data.len() + room, 0);
    data
}

/// **The kit's build**, by its hash: what `swap.accept_builds` lists for
/// a router to accept the kit's deploy.
pub fn build() -> [u8; 32] {
    sha256(&executable(KIT_BUILD.0, KIT_BUILD.1))
}

/// **The bytes of a config** of the deploy at `program`: `rows` in its
/// first slots, paused or not, the canonical denials of Token-2022, fees
/// up to the program's ceiling.
pub fn config(program: &Address, rows: &[VenueRow], paused: bool) -> Vec<u8> {
    let bump = Deploy::of(*program).bump;
    let mut data = vec![0u8; CONFIG_LEN];
    if let Some(mut config) = ConfigMut::new(&mut data) {
        config.init(&[0xad; 32], bump);
        config.set_params(&Params {
            fee_authority: [0xad; 32],
            max_fee_bps: 1_000,
            max_slack_bps: 10_000,
            flags: if paused { CFG_PAUSED } else { 0 },
            t22_denied_ext: CANONICAL_T22_DENIED,
        });
        for (slot, row) in rows.iter().enumerate() {
            config.set_row(slot, &row.encode());
        }
        config.set_n_slots(rows.len() as u16);
    }
    data
}

/// **A deploy of the `swap` program**: the program, and the two accounts
/// derived from it that a router reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deploy {
    pub program: Address,
    /// Its `[b"config"]`.
    pub config: Address,
    /// The account the upgradeable loader keeps its code in.
    pub data: Address,
    bump: u8,
}

impl Deploy {
    /// The deploy at `program`.
    pub fn of(program: Address) -> Deploy {
        let bytes = program.to_bytes();
        let (config, bump) = dad_wire::pda::find_program_address(&[CONFIG_SEED], &bytes)
            .expect("a bump for the config");
        let (data, _) = dad_wire::pda::find_program_address(&[&bytes], &BPF_LOADER_UPGRADEABLE)
            .expect("a bump for the program data");
        Deploy {
            program,
            config: Address::new_from_array(config),
            data: Address::new_from_array(data),
            bump,
        }
    }

    /// The reference deploy: where a router's `swap.program` points
    /// unless told otherwise.
    pub fn reference() -> Deploy {
        Deploy::of(Address::new_from_array(dad_wire::consts::PROGRAM_ID))
    }

    /// Its config, owned by the program, with `rows`, paused or not.
    pub fn config_account(&self, rows: &[VenueRow], paused: bool) -> Account {
        account(
            self.program,
            config(&self.program, rows, paused),
            72_000_000,
        )
    }

    /// Its program data, holding `executable` deployed at `slot`.
    pub fn data_account(&self, executable: &[u8], slot: u64) -> Account {
        account(
            Address::new_from_array(BPF_LOADER_UPGRADEABLE),
            program_data(executable, slot, 0),
            1_000_000_000,
        )
    }

    /// Its program data, holding the kit's build ([`build`]).
    pub fn kit_data(&self, slot: u64) -> Account {
        self.data_account(&executable(KIT_BUILD.0, KIT_BUILD.1), slot)
    }

    /// **What a router reads of it at its start**, at `slot`: a config of
    /// no row, not paused, and the program data of the kit's build.
    pub fn reads(&self, slot: u64) -> Vec<Read> {
        vec![
            Read {
                key: self.config,
                slot,
                account: Some(self.config_account(&[], false)),
            },
            Read {
                key: self.data,
                slot,
                account: Some(self.kit_data(slot)),
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use dad_wire::config::ConfigView;

    /// The reference deploy's accounts are those its wire names; its
    /// config reads with the rows and the pause it was made with; its
    /// program data holds the kit's build after its header.
    #[test]
    fn the_reference_deploy_is_the_one_its_wire_names() {
        let d = Deploy::reference();
        assert_eq!(d.config.to_bytes(), dad_wire::consts::CONFIG_PDA);
        assert_eq!(d.data.to_bytes(), dad_wire::consts::PROGRAM_DATA);
        let data = config(&d.program, &[], true);
        let view = ConfigView::new(&data).expect("a config's length");
        assert!(view.paused() && view.n_slots() == 0);
        assert_eq!(view.config_bump(), dad_wire::consts::CONFIG_BUMP);
        let code = d.kit_data(9).data;
        assert_eq!(
            sha256(&code[PROGRAM_DATA_HEADER..]),
            build(),
            "the kit's build is the code after the header"
        );
    }
}
