//! **The venue's row in the `swap` program's config.**
//!
//! The `swap` program is generic: it knows no venue. A route's step may
//! invoke a program only if the deploy's config has a row for it, and the
//! row says what the program lets that step do: how much of the route's
//! slack a leg on this venue may take, whether the leg may carry a price
//! impact bound, and where in the venue's instruction a minimum output is a
//! real minimum (so the program may write the leg's floor there).
//!
//! A module declares the row its venue needs. The admin of a deploy writes
//! it (`SET_VENUE`), in a slot that is never reused; until then the venue
//! is served on direct single-pool swaps only.

pub use dad_wire::config::{FloorRule, VenueRow};
/// The constants a row is written with.
pub use dad_wire::consts::{
    CAP_EXACT_OUT_PINNED, CAP_INTRA_CPI_CUSTODY, MAX_FLOOR_RULES, MAX_SLACK_BPS_CAP, MODE_NONE,
};

use crate::info::Info;

/// What a module declares of its venue's row. The program id and the
/// venue's number come from its [`Info`]; the slot is the deploy's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    /// The most of a route's slack a leg on this venue may take, in bps.
    pub max_slack_bps: u16,
    /// The ceiling of a leg's price-impact bound, in bps. 0: none allowed.
    pub max_impact_bps: u16,
    /// The row's capability bits ([`CAP_EXACT_OUT_PINNED`],
    /// [`CAP_INTRA_CPI_CUSTODY`]), as the deploy's config carries them.
    /// [`CAP_EXACT_OUT_PINNED`] is informative on chain and is not read
    /// here: what a venue pins is [`Info::pins_output`], and nothing else.
    pub caps: u8,
    /// Where a minimum output in the venue's instruction data is a real
    /// minimum, by discriminator. At most [`MAX_FLOOR_RULES`].
    pub rules: &'static [FloorRule],
}

/// A row that cannot be written as declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowError {
    /// More rules than a row holds.
    TooManyRules,
    /// The program refuses the row, by the name of its error: a program it
    /// never takes as a venue, or a row that is not well formed.
    Refused(&'static str),
}

impl std::fmt::Display for RowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RowError::TooManyRules => write!(f, "more rules than a row holds"),
            RowError::Refused(name) => write!(f, "the swap program refuses it: {name}"),
        }
    }
}

impl std::error::Error for RowError {}

impl Row {
    /// The row as the chain holds it, for the venue `info` names, checked
    /// with the `swap` program's own rule for a row of its reference
    /// deploy.
    pub fn of(&self, info: &Info) -> Result<VenueRow, RowError> {
        let mut rules = [FloorRule::default(); MAX_FLOOR_RULES];
        let slots = rules
            .get_mut(..self.rules.len())
            .ok_or(RowError::TooManyRules)?;
        slots.copy_from_slice(self.rules);
        let row = VenueRow {
            program_id: info.program.to_bytes(),
            venue_id: info.id.0,
            max_slack_bps: self.max_slack_bps,
            max_impact_bps: self.max_impact_bps,
            caps: self.caps,
            // At most `MAX_FLOOR_RULES` (3) by the check above.
            n_rules: self.rules.len() as u8,
            rules,
        };
        dad_wire::config::validate_row(&row.encode()).map_err(|e| RowError::Refused(e.name()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::info::{Image, Inverse, Kind, PinsOutput, SignerBound, VenueId};
    use dad_wire::consts::CAP_RESERVED;
    use solana_address::Address;

    fn info(program: Address) -> Info {
        Info {
            id: VenueId(128),
            name: "Example",
            label: "Example",
            aliases: &[],
            program,
            image: Image::Account(100),
            also_loads: &[],
            kind: Kind::Vaults,
            inverse: Inverse::Closed,
            pins_output: PinsOutput {
                buy: true,
                sell: true,
            },
            signer_bound_output: SignerBound::NEITHER,
            watch: &[],
            proved: &[],
            words: crate::Words::OF_ITS_KIND,
        }
    }

    const fn rule(disc: u8) -> FloorRule {
        FloorRule {
            disc_len: 1,
            disc: [disc, 0, 0, 0, 0, 0, 0, 0],
            data_len: 17,
            mode_off: MODE_NONE,
            mode_val: 0,
            zero_off: 0,
            zero_len: 0,
            min_off: 9,
        }
    }

    static TWO_RULES: [FloorRule; 2] = [rule(1), rule(2)];
    static THREE_RULES: [FloorRule; MAX_FLOOR_RULES] = [rule(1), rule(2), rule(3)];
    static FOUR_RULES: [FloorRule; MAX_FLOOR_RULES + 1] = [rule(1), rule(2), rule(3), rule(4)];

    fn row(rules: &'static [FloorRule]) -> Row {
        Row {
            max_slack_bps: 300,
            max_impact_bps: 250,
            caps: CAP_EXACT_OUT_PINNED,
            rules,
        }
    }

    #[test]
    fn a_row_is_written_as_declared_and_reads_back() {
        let program = Address::new_from_array([9; 32]);
        let written = row(&TWO_RULES).of(&info(program)).unwrap();
        assert_eq!(written.program_id, [9; 32]);
        assert_eq!(written.venue_id, 128);
        assert_eq!(written.max_slack_bps, 300);
        assert_eq!(written.max_impact_bps, 250);
        assert_eq!(written.caps, CAP_EXACT_OUT_PINNED);
        assert_eq!(written.active_rules(), &TWO_RULES);
        // The bytes a deploy's admin writes decode to the same row.
        assert_eq!(VenueRow::decode(&written.encode()), written);
    }

    #[test]
    fn a_row_with_no_rule_is_a_row() {
        let written = row(&[]).of(&info(Address::new_from_array([9; 32])));
        assert_eq!(written.map(|r| r.n_rules), Ok(0));
    }

    /// On the border: as many rules as a row holds are written, one more
    /// is refused.
    #[test]
    fn a_row_holds_three_rules_and_not_four() {
        let program = info(Address::new_from_array([9; 32]));
        let full = row(&THREE_RULES).of(&program).unwrap();
        assert_eq!(full.active_rules(), &THREE_RULES);
        assert_eq!(row(&FOUR_RULES).of(&program), Err(RowError::TooManyRules));
    }

    /// The program's own checks, reached through the module's declaration:
    /// a program it never takes as a venue, a reserved bit, a slack over
    /// the whole.
    #[test]
    fn what_the_program_would_refuse_is_refused_with_its_name() {
        let program = Address::new_from_array([9; 32]);
        // The zero key is the System program.
        assert_eq!(
            row(&TWO_RULES).of(&info(Address::default())),
            Err(RowError::Refused("ProgramDenylisted"))
        );
        let reserved_bit = Row {
            caps: CAP_RESERVED & 1,
            ..row(&TWO_RULES)
        };
        assert_eq!(
            reserved_bit.of(&info(program)),
            Err(RowError::Refused("BadAdminArgs"))
        );
        let too_slack = Row {
            max_slack_bps: MAX_SLACK_BPS_CAP + 1,
            ..row(&TWO_RULES)
        };
        assert_eq!(
            too_slack.of(&info(program)),
            Err(RowError::Refused("BadAdminArgs"))
        );
        let at_the_cap = Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            ..row(&TWO_RULES)
        };
        assert!(at_the_cap.of(&info(program)).is_ok());
    }
}
