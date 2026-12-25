//! **The `swap` program's admin instructions, and a module's row.**
//!
//! A protocol is registered in a deploy's config by its 96-byte row,
//! written with `SET_VENUE`. The row comes from the module's own
//! declaration ([`Venue::row`] for the venue [`Venue::info`] names), and
//! nothing else. This crate writes the instructions a deploy's admin signs,
//! and compares a module's row with a row a config holds, byte for byte.
//!
//! It reads no key, signs nothing and sends nothing: what it makes is
//! instructions and bytes, and whoever holds the authority signs them
//! elsewhere.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

use dad_venue::{AccountMeta, Address, Instruction, RowError, Venue};
use dad_wire::admin::{
    encode_init_config, encode_set_params, encode_set_pause, encode_set_venue, Params,
};
use dad_wire::config::{ConfigView, ROW_LEN, ROW_RESERVED, RULE_LEN};
use dad_wire::consts::{MAX_FLOOR_RULES, SYSTEM_PROGRAM};
use dad_wire::SwapError;

/// The slots of a config: rows are added at `n_slots`, below this.
pub use dad_wire::consts::N_SLOTS_MAX;

/// **The 96-byte row of `venue`**, as its module declares it.
pub fn row(venue: &dyn Venue) -> Result<[u8; ROW_LEN], RowError> {
    venue.row().of(venue.info()).map(|row| row.encode())
}

/// **The accounts of a deploy** of the `swap` program at `program`: its
/// config and the loader's data account of its executable, both derived
/// from the program's address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deploy {
    pub program: Address,
    pub config: Address,
    pub programdata: Address,
}

impl Deploy {
    pub fn at(program: Address) -> Deploy {
        let (config, _) = dad_wire::pda::config_pda(program.as_array());
        let (programdata, _) = dad_wire::pda::program_data(program.as_array());
        Deploy {
            program,
            config: Address::new_from_array(config),
            programdata: Address::new_from_array(programdata),
        }
    }

    /// **`INIT_CONFIG`**: creates the config with `params`, signed and paid
    /// by `authority`, the program's upgrade authority, which becomes the
    /// config's admin. Parameters the program refuses are refused here.
    pub fn init_config(
        &self,
        authority: Address,
        params: &Params,
    ) -> Result<Instruction, SwapError> {
        params.validate()?;
        Ok(Instruction {
            program_id: self.program,
            accounts: vec![
                AccountMeta::new(authority, true),
                AccountMeta::new(self.config, false),
                AccountMeta::new_readonly(Address::new_from_array(SYSTEM_PROGRAM), false),
                AccountMeta::new_readonly(self.programdata, false),
            ],
            data: encode_init_config(params).to_vec(),
        })
    }

    /// **`SET_VENUE`**: `row` in `slot`, signed by the config's `admin`. A
    /// new row goes at the config's `n_slots` ([`next_slot`]).
    pub fn set_venue(&self, admin: Address, slot: u8, row: &[u8; ROW_LEN]) -> Instruction {
        Instruction {
            program_id: self.program,
            accounts: vec![
                AccountMeta::new(admin, true),
                AccountMeta::new(self.config, false),
            ],
            data: encode_set_venue(slot, row).to_vec(),
        }
    }

    /// **`SET_PAUSE`**: pauses the deploy's swaps, or resumes them, signed
    /// by the config's `admin`. It writes the pause and nothing else; the
    /// admin instructions keep working while swaps are paused.
    pub fn set_pause(&self, admin: Address, paused: bool) -> Instruction {
        Instruction {
            program_id: self.program,
            accounts: vec![
                AccountMeta::new(admin, true),
                AccountMeta::new(self.config, false),
            ],
            data: encode_set_pause(paused).to_vec(),
        }
    }

    /// **`SET_PARAMS`**: the fee authority, the two ceilings, the flags but
    /// the pause, and the Token-2022 denylist, signed by the config's
    /// `admin`. The pause stays as it is: parameters that name it are
    /// refused here, as the program refuses them.
    pub fn set_params(&self, admin: Address, params: &Params) -> Result<Instruction, SwapError> {
        params.validate_update()?;
        Ok(Instruction {
            program_id: self.program,
            accounts: vec![
                AccountMeta::new(admin, true),
                AccountMeta::new(self.config, false),
            ],
            data: encode_set_params(params).to_vec(),
        })
    }
}

/// **The slot a new row takes** in `config`: its `n_slots`, while that is
/// below [`N_SLOTS_MAX`]. A slot is never reused: a removed row stays a
/// tombstone.
pub fn next_slot(config: &[u8]) -> Result<u8, &'static str> {
    let view = ConfigView::new(config).ok_or("not a config")?;
    let slot = usize::from(view.n_slots());
    if slot >= N_SLOTS_MAX {
        return Err("the config's slots are all taken");
    }
    u8::try_from(slot).map_err(|_| "the config's slots are all taken")
}

/// **The row `config` holds in `slot`**, if the slot is below its
/// `n_slots`.
pub fn held_row(config: &[u8], slot: usize) -> Option<[u8; ROW_LEN]> {
    let view = ConfigView::new(config)?;
    if slot >= usize::from(view.n_slots()) {
        return None;
    }
    view.row(slot).map(|row| *row.bytes())
}

/// **The live slot of `program`'s row** in `config`, if it has one.
pub fn slot_of(config: &[u8], program: &Address) -> Option<usize> {
    ConfigView::new(config)?.slot_of(program.as_array())
}

/// A byte where a held row is not the module's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Difference {
    /// From the start of the row.
    pub offset: usize,
    /// The row's field the byte is in.
    pub field: &'static str,
    pub module: u8,
    pub held: u8,
}

/// **Every byte where `held` is not `module`'s row**, in order. None:
/// the rows are the same.
pub fn differences(module: &[u8; ROW_LEN], held: &[u8; ROW_LEN]) -> Vec<Difference> {
    module
        .iter()
        .zip(held)
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(offset, (&module, &held))| Difference {
            offset,
            field: field(offset),
            module,
            held,
        })
        .collect()
}

/// **The field of a row at `offset`**, as the program's config lays it out.
pub fn field(offset: usize) -> &'static str {
    const RULES: [&str; MAX_FLOOR_RULES] = ["rule 0", "rule 1", "rule 2"];
    match offset {
        0..32 => "program id",
        32..34 => "venue id",
        34..36 => "max slack bps",
        36..38 => "max impact bps",
        38 => "caps",
        39 => "number of rules",
        40..ROW_RESERVED => RULES[(offset - 40) / RULE_LEN],
        _ => "reserved",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_difference_names_its_byte_and_field() {
        let module = [0u8; ROW_LEN];
        assert!(differences(&module, &module).is_empty());
        let mut held = module;
        held[33] = 1;
        held[40 + RULE_LEN] = 2;
        held[ROW_LEN - 1] = 3;
        assert_eq!(
            differences(&module, &held),
            [
                Difference {
                    offset: 33,
                    field: "venue id",
                    module: 0,
                    held: 1
                },
                Difference {
                    offset: 58,
                    field: "rule 1",
                    module: 0,
                    held: 2
                },
                Difference {
                    offset: 95,
                    field: "reserved",
                    module: 0,
                    held: 3
                },
            ]
        );
        assert_eq!(field(31), "program id");
        assert_eq!(field(38), "caps");
        assert_eq!(field(39), "number of rules");
        assert_eq!(field(ROW_RESERVED - 1), "rule 2");
        assert_eq!(field(ROW_RESERVED), "reserved");
    }

    /// The pause is its own instruction, signed by the admin; parameters
    /// that would write the pause are refused before they are signed.
    #[test]
    fn the_pause_is_its_own_instruction_and_the_parameters_leave_it_alone() {
        let deploy = Deploy::at(Address::new_from_array([42; 32]));
        let admin = Address::new_from_array([7; 32]);
        for paused in [true, false] {
            let ix = deploy.set_pause(admin, paused);
            assert_eq!(ix.data, [0xA6, u8::from(paused)]);
            assert_eq!(
                ix.accounts,
                [
                    AccountMeta::new(admin, true),
                    AccountMeta::new(deploy.config, false)
                ]
            );
        }
        let params = Params {
            fee_authority: [0; 32],
            max_fee_bps: 0,
            max_slack_bps: 100,
            flags: dad_wire::consts::CFG_IX_GUARD_OFF,
            t22_denied_ext: dad_wire::config::CANONICAL_T22_DENIED,
        };
        let ix = deploy.set_params(admin, &params).unwrap();
        assert_eq!(ix.data, encode_set_params(&params));
        let pausing = Params {
            flags: dad_wire::consts::CFG_PAUSED,
            ..params
        };
        assert_eq!(
            deploy.set_params(admin, &pausing),
            Err(SwapError::BadAdminArgs)
        );
    }
}

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
