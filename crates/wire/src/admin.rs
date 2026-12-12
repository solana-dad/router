//! The seven admin instructions (SPEC §12.4): fixed-length data, one
//! encoder and one parser for each.
//!
//! The parser checks only tag and length (`BadAdminArgs`), and that the
//! pause's one byte is a yes or a no; the limits of the parameters are in
//! [`Params::validate`] and [`Params::validate_update`], and the checks of a
//! row in
//! [`crate::config::ConfigView::check_set_venue`], so the program does
//! `Unauthorized` first, then the arguments.

use crate::consts::*;
use crate::error::SwapError;

pub const INIT_CONFIG_LEN: usize = 47;
pub const SET_VENUE_LEN: usize = 98;
pub const TOMBSTONE_VENUE_LEN: usize = 2;
pub const SET_PARAMS_LEN: usize = 47;
pub const PROPOSE_ADMIN_LEN: usize = 33;
pub const ACCEPT_ADMIN_LEN: usize = 1;
pub const SET_PAUSE_LEN: usize = 2;

/// The parameters of `INIT_CONFIG` and `SET_PARAMS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Params {
    pub fee_authority: [u8; 32],
    /// `≤ MAX_FEE_BPS_CAP` (1000).
    pub max_fee_bps: u16,
    /// `≤ 10000`.
    pub max_slack_bps: u16,
    /// Only `PAUSED`, `FEE_PINNED` and `IX_GUARD_OFF`; `PAUSED` only in
    /// `INIT_CONFIG` ([`Params::validate_update`]).
    pub flags: u16,
    pub t22_denied_ext: u64,
}

impl Params {
    /// The limits of SPEC §12.1: outside them ⇒ `BadAdminArgs`.
    ///
    /// Plus one more: `FEE_PINNED` with a zero `fee_authority` is a pin that
    /// cannot be enforced (on the payer no account satisfies it, on a token
    /// account it is satisfied by an account nobody holds the key of). A flag
    /// that cannot be honored is not a policy.
    pub const fn validate(&self) -> Result<(), SwapError> {
        if self.max_fee_bps > MAX_FEE_BPS_CAP
            || self.max_slack_bps > MAX_SLACK_BPS_CAP
            || self.flags & !CFG_FLAGS_KNOWN != 0
        {
            return Err(SwapError::BadAdminArgs);
        }
        if self.flags & CFG_FEE_PINNED != 0 && is_zero(&self.fee_authority) {
            return Err(SwapError::BadAdminArgs);
        }
        Ok(())
    }

    /// The limits of `SET_PARAMS`: those of [`Params::validate`], and no
    /// `PAUSED`. A pause touches only the pause, and only `SET_PAUSE` writes
    /// it after `INIT_CONFIG`: `SET_PARAMS` keeps the pause it finds, and
    /// one that names the pause is refused rather than half obeyed.
    pub const fn validate_update(&self) -> Result<(), SwapError> {
        if self.flags & CFG_PAUSED != 0 {
            return Err(SwapError::BadAdminArgs);
        }
        self.validate()
    }

    fn encode_into(&self, tag: u8) -> [u8; 47] {
        let mut b = [0u8; 47];
        b[0] = tag;
        b[1..33].copy_from_slice(&self.fee_authority);
        b[33..35].copy_from_slice(&self.max_fee_bps.to_le_bytes());
        b[35..37].copy_from_slice(&self.max_slack_bps.to_le_bytes());
        b[37..39].copy_from_slice(&self.flags.to_le_bytes());
        b[39..47].copy_from_slice(&self.t22_denied_ext.to_le_bytes());
        b
    }

    fn parse_with(tag: u8, data: &[u8]) -> Result<Params, SwapError> {
        let b: &[u8; 47] = data.try_into().map_err(|_| SwapError::BadAdminArgs)?;
        if b[0] != tag {
            return Err(SwapError::BadTag);
        }
        let mut fee_authority = [0u8; 32];
        fee_authority.copy_from_slice(&b[1..33]);
        Ok(Params {
            fee_authority,
            max_fee_bps: u16::from_le_bytes([b[33], b[34]]),
            max_slack_bps: u16::from_le_bytes([b[35], b[36]]),
            flags: u16::from_le_bytes([b[37], b[38]]),
            t22_denied_ext: u64::from_le_bytes([
                b[39], b[40], b[41], b[42], b[43], b[44], b[45], b[46],
            ]),
        })
    }
}

/// An all-zero key: "nobody".
const fn is_zero(k: &[u8; 32]) -> bool {
    let mut i = 0;
    while i < 32 {
        if k[i] != 0 {
            return false;
        }
        i += 1;
    }
    true
}

/// A parsed admin instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdminIx {
    InitConfig(Params),
    /// The raw row: its checks belong to `ConfigView::check_set_venue`.
    SetVenue {
        slot: u8,
        row: [u8; 96],
    },
    TombstoneVenue {
        slot: u8,
    },
    SetParams(Params),
    /// Zero cancels the proposal.
    ProposeAdmin {
        new_admin: [u8; 32],
    },
    AcceptAdmin,
    /// Sets or clears the pause, and nothing else.
    SetPause {
        paused: bool,
    },
}

impl AdminIx {
    /// Unknown admin tag (or empty data) ⇒ `BadTag`; wrong length
    /// ⇒ `BadAdminArgs`.
    pub fn parse(data: &[u8]) -> Result<AdminIx, SwapError> {
        match data.first() {
            Some(&TAG_INIT_CONFIG) => parse_init_config(data).map(AdminIx::InitConfig),
            Some(&TAG_SET_VENUE) => {
                parse_set_venue(data).map(|(slot, row)| AdminIx::SetVenue { slot, row })
            }
            Some(&TAG_TOMBSTONE_VENUE) => {
                parse_tombstone_venue(data).map(|slot| AdminIx::TombstoneVenue { slot })
            }
            Some(&TAG_SET_PARAMS) => parse_set_params(data).map(AdminIx::SetParams),
            Some(&TAG_PROPOSE_ADMIN) => {
                parse_propose_admin(data).map(|new_admin| AdminIx::ProposeAdmin { new_admin })
            }
            Some(&TAG_ACCEPT_ADMIN) => parse_accept_admin(data).map(|()| AdminIx::AcceptAdmin),
            Some(&TAG_SET_PAUSE) => {
                parse_set_pause(data).map(|paused| AdminIx::SetPause { paused })
            }
            _ => Err(SwapError::BadTag),
        }
    }
}

// --- encoder --------------------------------------------------------------

/// `[0xA0][fee_authority 32][max_fee_bps u16][max_slack_bps u16][flags u16][t22_denied_ext u64]`.
pub fn encode_init_config(p: &Params) -> [u8; INIT_CONFIG_LEN] {
    p.encode_into(TAG_INIT_CONFIG)
}

/// `[0xA1][slot u8][row 96 B]`.
pub fn encode_set_venue(slot: u8, row: &[u8; 96]) -> [u8; SET_VENUE_LEN] {
    let mut b = [0u8; SET_VENUE_LEN];
    b[0] = TAG_SET_VENUE;
    b[1] = slot;
    b[2..].copy_from_slice(row);
    b
}

/// `[0xA2][slot u8]`.
pub fn encode_tombstone_venue(slot: u8) -> [u8; TOMBSTONE_VENUE_LEN] {
    [TAG_TOMBSTONE_VENUE, slot]
}

/// Like `INIT_CONFIG`, tag `0xA3`.
pub fn encode_set_params(p: &Params) -> [u8; SET_PARAMS_LEN] {
    p.encode_into(TAG_SET_PARAMS)
}

/// `[0xA4][new_admin 32]`.
pub fn encode_propose_admin(new_admin: &[u8; 32]) -> [u8; PROPOSE_ADMIN_LEN] {
    let mut b = [0u8; PROPOSE_ADMIN_LEN];
    b[0] = TAG_PROPOSE_ADMIN;
    b[1..].copy_from_slice(new_admin);
    b
}

/// `[0xA5]`.
pub fn encode_accept_admin() -> [u8; ACCEPT_ADMIN_LEN] {
    [TAG_ACCEPT_ADMIN]
}

/// `[0xA6][paused u8]`: 1 pauses, 0 resumes.
pub fn encode_set_pause(paused: bool) -> [u8; SET_PAUSE_LEN] {
    [TAG_SET_PAUSE, paused as u8]
}

// --- parser ---------------------------------------------------------------

pub fn parse_init_config(data: &[u8]) -> Result<Params, SwapError> {
    Params::parse_with(TAG_INIT_CONFIG, data)
}

pub fn parse_set_venue(data: &[u8]) -> Result<(u8, [u8; 96]), SwapError> {
    let b: &[u8; SET_VENUE_LEN] = data.try_into().map_err(|_| SwapError::BadAdminArgs)?;
    if b[0] != TAG_SET_VENUE {
        return Err(SwapError::BadTag);
    }
    let mut row = [0u8; 96];
    row.copy_from_slice(&b[2..]);
    Ok((b[1], row))
}

pub fn parse_tombstone_venue(data: &[u8]) -> Result<u8, SwapError> {
    let b: &[u8; TOMBSTONE_VENUE_LEN] = data.try_into().map_err(|_| SwapError::BadAdminArgs)?;
    if b[0] != TAG_TOMBSTONE_VENUE {
        return Err(SwapError::BadTag);
    }
    Ok(b[1])
}

pub fn parse_set_params(data: &[u8]) -> Result<Params, SwapError> {
    Params::parse_with(TAG_SET_PARAMS, data)
}

pub fn parse_propose_admin(data: &[u8]) -> Result<[u8; 32], SwapError> {
    let b: &[u8; PROPOSE_ADMIN_LEN] = data.try_into().map_err(|_| SwapError::BadAdminArgs)?;
    if b[0] != TAG_PROPOSE_ADMIN {
        return Err(SwapError::BadTag);
    }
    let mut k = [0u8; 32];
    k.copy_from_slice(&b[1..]);
    Ok(k)
}

pub fn parse_accept_admin(data: &[u8]) -> Result<(), SwapError> {
    let b: &[u8; ACCEPT_ADMIN_LEN] = data.try_into().map_err(|_| SwapError::BadAdminArgs)?;
    if b[0] != TAG_ACCEPT_ADMIN {
        return Err(SwapError::BadTag);
    }
    Ok(())
}

/// A byte other than 0 or 1 is `BadAdminArgs`: one reading per instruction.
pub fn parse_set_pause(data: &[u8]) -> Result<bool, SwapError> {
    let b: &[u8; SET_PAUSE_LEN] = data.try_into().map_err(|_| SwapError::BadAdminArgs)?;
    if b[0] != TAG_SET_PAUSE {
        return Err(SwapError::BadTag);
    }
    match b[1] {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(SwapError::BadAdminArgs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> Params {
        Params {
            fee_authority: [9; 32],
            max_fee_bps: 1000,
            max_slack_bps: 10_000,
            flags: CFG_PAUSED | CFG_FEE_PINNED,
            t22_denied_ext: crate::config::CANONICAL_T22_DENIED,
        }
    }

    #[test]
    fn every_admin_ix_round_trips_at_its_length() {
        let p = params();
        let ix = encode_init_config(&p);
        assert_eq!(ix.len(), 47);
        assert_eq!(AdminIx::parse(&ix), Ok(AdminIx::InitConfig(p)));
        let ix = encode_set_params(&p);
        assert_eq!(ix[0], 0xA3);
        assert_eq!(AdminIx::parse(&ix), Ok(AdminIx::SetParams(p)));
        let row = [5u8; 96];
        let ix = encode_set_venue(7, &row);
        assert_eq!(ix.len(), 98);
        assert_eq!(AdminIx::parse(&ix), Ok(AdminIx::SetVenue { slot: 7, row }));
        let ix = encode_tombstone_venue(3);
        assert_eq!(AdminIx::parse(&ix), Ok(AdminIx::TombstoneVenue { slot: 3 }));
        let ix = encode_propose_admin(&[4; 32]);
        assert_eq!(ix.len(), 33);
        assert_eq!(
            AdminIx::parse(&ix),
            Ok(AdminIx::ProposeAdmin { new_admin: [4; 32] })
        );
        assert_eq!(
            AdminIx::parse(&encode_accept_admin()),
            Ok(AdminIx::AcceptAdmin)
        );
        for paused in [false, true] {
            let ix = encode_set_pause(paused);
            assert_eq!(ix, [0xA6, paused as u8]);
            assert_eq!(AdminIx::parse(&ix), Ok(AdminIx::SetPause { paused }));
        }
        // The layout of INIT_CONFIG, byte by byte.
        let ix = encode_init_config(&p);
        assert_eq!(ix[0], 0xA0);
        assert_eq!(&ix[1..33], &[9; 32]);
        assert_eq!(ix[33..35], 1000u16.to_le_bytes());
        assert_eq!(ix[35..37], 10_000u16.to_le_bytes());
        assert_eq!(ix[37..39], 3u16.to_le_bytes());
        assert_eq!(ix[39..47], 0x4240u64.to_le_bytes());
    }

    #[test]
    fn a_wrong_length_is_bad_admin_args() {
        let mut long = std::vec::Vec::from(encode_init_config(&params()));
        long.push(0);
        assert_eq!(AdminIx::parse(&long), Err(SwapError::BadAdminArgs));
        assert_eq!(AdminIx::parse(&long[..46]), Err(SwapError::BadAdminArgs));
        assert_eq!(AdminIx::parse(&[0xA1, 0]), Err(SwapError::BadAdminArgs));
        assert_eq!(AdminIx::parse(&[0xA2]), Err(SwapError::BadAdminArgs));
        assert_eq!(AdminIx::parse(&[0xA4; 32]), Err(SwapError::BadAdminArgs));
        assert_eq!(AdminIx::parse(&[0xA5, 0]), Err(SwapError::BadAdminArgs));
        assert_eq!(AdminIx::parse(&[]), Err(SwapError::BadTag));
        assert_eq!(AdminIx::parse(&[0xA6]), Err(SwapError::BadAdminArgs));
        assert_eq!(AdminIx::parse(&[0xA6, 2]), Err(SwapError::BadAdminArgs));
        assert_eq!(AdminIx::parse(&[0xA6, 1, 0]), Err(SwapError::BadAdminArgs));
        assert_eq!(AdminIx::parse(&[0xA7]), Err(SwapError::BadTag));
        assert_eq!(AdminIx::parse(&[0x01]), Err(SwapError::BadTag));
        assert_eq!(
            parse_set_params(&encode_init_config(&params())),
            Err(SwapError::BadTag)
        );
    }

    #[test]
    fn params_limits() {
        assert_eq!(params().validate(), Ok(()));
        let e = Err(SwapError::BadAdminArgs);
        assert_eq!(
            Params {
                max_fee_bps: 1001,
                ..params()
            }
            .validate(),
            e
        );
        assert_eq!(
            Params {
                max_slack_bps: 10_001,
                ..params()
            }
            .validate(),
            e
        );
        assert_eq!(
            Params {
                flags: 8,
                ..params()
            }
            .validate(),
            e
        );
        assert_eq!(
            Params {
                flags: CFG_IX_GUARD_OFF,
                ..params()
            }
            .validate(),
            Ok(())
        );
        // `SET_PARAMS` never names the pause: only `SET_PAUSE` writes it.
        assert_eq!(params().validate_update(), e);
        assert_eq!(
            Params {
                flags: CFG_FEE_PINNED | CFG_IX_GUARD_OFF,
                ..params()
            }
            .validate_update(),
            Ok(())
        );
        assert_eq!(
            Params {
                max_fee_bps: 1001,
                flags: 0,
                ..params()
            }
            .validate_update(),
            e
        );
        // A pin to nobody is not a policy: on the payer no account
        // satisfies it, on a token account it is satisfied by an account
        // nobody holds the key of.
        assert_eq!(
            Params {
                fee_authority: [0; 32],
                flags: CFG_FEE_PINNED,
                ..params()
            }
            .validate(),
            e
        );
        // Without the pin a zero authority is just an unused field.
        assert_eq!(
            Params {
                fee_authority: [0; 32],
                flags: CFG_PAUSED,
                ..params()
            }
            .validate(),
            Ok(())
        );
    }
}
