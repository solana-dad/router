//! Admin instructions (SPEC §12.4). Parse, check the signer, check the config, then
//! apply the command. The runtime program address scopes authorization and state to
//! this deploy.

use dad_wire::admin::{AdminIx, Params};
use dad_wire::config::{ConfigMut, ConfigView, CONFIG_LEN};
use dad_wire::consts::{
    BPF_LOADER_UPGRADEABLE, CONFIG_LAYOUT_VERSION, CONFIG_SEED, N_SLOTS_MAX, SYSTEM_PROGRAM,
};
use dad_wire::SwapError::{self, *};
use pinocchio::sysvars::{rent::Rent, Sysvar};
use pinocchio::AccountView;

use crate::acct::{as_address, data, is_config_of, is_zero_key, key, key_eq, owner};
use crate::{cpi, sys};

/// Maximum account growth in one instruction, including an Allocate CPI.
pub const MAX_GROWTH: usize = pinocchio::account::MAX_PERMITTED_DATA_INCREASE;

// Keep the wire constant equal to the runtime limit.

const _: () = assert!(MAX_GROWTH == dad_wire::consts::MAX_ACCOUNT_GROWTH);

const _: () = assert!(CONFIG_LEN <= MAX_GROWTH);

/// Upgradeable loader ProgramData header: tag, slot, and optional authority.
const PD_TAG: u32 = 3;
const PD_AUTH_SOME: usize = 12;
const PD_AUTH: usize = 13;

pub fn run(
    program_id: &[u8; 32],
    accounts: &mut [AccountView],
    data_in: &[u8],
) -> Result<(), SwapError> {
    match AdminIx::parse(data_in)? {
        AdminIx::InitConfig(p) => init_config(program_id, accounts, &p),
        AdminIx::AcceptAdmin => {
            let signer = signer(accounts)?;
            let mut cfg = config_mut(accounts, program_id)?;
            let pending = *cfg.view().pending_admin();
            if is_zero_key(&pending) || !key_eq(&pending, &signer) {
                return Err(Unauthorized);
            }
            cfg.set_admin(&signer);
            cfg.set_pending_admin(&[0; 32]);
            Ok(())
        }
        ix => {
            let signer = signer(accounts)?;
            let mut cfg = config_mut(accounts, program_id)?;
            if !key_eq(cfg.view().admin(), &signer) {
                return Err(Unauthorized);
            }
            match ix {
                AdminIx::SetVenue { slot, row } => {
                    // Exclude this deploy from its own venue registry.
                    cfg.view().check_set_venue(slot, &row, program_id)?;
                    let n = cfg.view().n_slots();
                    if !cfg.set_row(slot as usize, &row) {
                        return Err(BadAdminArgs);
                    }
                    if slot as u16 == n {
                        cfg.set_n_slots(n + 1);
                    }
                    Ok(())
                }
                AdminIx::TombstoneVenue { slot } => {
                    let n = (cfg.view().n_slots() as usize).min(N_SLOTS_MAX);
                    if slot as usize >= n {
                        return Err(BadAdminArgs);
                    }
                    match cfg.view().row(slot as usize) {
                        Some(r) if !r.is_tombstone() => {}
                        _ => return Err(VenueTombstoned),
                    }
                    cfg.tombstone(slot as usize);
                    Ok(())
                }
                AdminIx::SetParams(p) => {
                    // Everything but the pause, which only `SET_PAUSE` writes.
                    p.validate_update()?;
                    cfg.update_params(&p);
                    Ok(())
                }
                AdminIx::SetPause { paused } => {
                    cfg.set_paused(paused);
                    Ok(())
                }
                AdminIx::ProposeAdmin { new_admin } => {
                    cfg.set_pending_admin(&new_admin);
                    Ok(())
                }

                AdminIx::InitConfig(_) | AdminIx::AcceptAdmin => Err(BadTag),
            }
        }
    }
}

fn signer(accounts: &[AccountView]) -> Result<[u8; 32], SwapError> {
    match accounts.first() {
        Some(a) if a.is_signer() => Ok(*key(a)),
        _ => Err(Unauthorized),
    }
}

/// Require a writable config of this deploy and a layout the program can write.
fn config_mut<'a>(
    accounts: &'a mut [AccountView],
    program_id: &[u8; 32],
) -> Result<ConfigMut<'a>, SwapError> {
    let c = accounts.get_mut(1).ok_or(BadConfig)?;
    if !key_eq(owner(c), program_id) || c.data_len() != CONFIG_LEN || !c.is_writable() {
        return Err(BadConfig);
    }
    let bump = {
        let v = ConfigView::new(data(c)).ok_or(BadConfig)?;
        if v.layout_version() != CONFIG_LAYOUT_VERSION {
            return Err(BadConfig);
        }
        v.config_bump()
    };
    if !is_config_of(c, bump, program_id) {
        return Err(BadConfig);
    }
    // SAFETY: The config view above is no longer live; no other reference aliases
    // these bytes.
    ConfigMut::new(unsafe { c.borrow_unchecked_mut() }).ok_or(BadConfig)
}

/// Only the upgrade authority may initialize. Derive the canonical config and
/// ProgramData addresses for this deploy. Top up, allocate, and assign the config PDA
/// so an existing balance does not prevent initialization.
fn init_config(
    program_id: &[u8; 32],
    accounts: &mut [AccountView],
    p: &Params,
) -> Result<(), SwapError> {
    let admin = signer(accounts)?;

    if !accounts[0].is_writable() {
        return Err(BadPayer);
    }
    let (config_key, bump) =
        sys::find_program_address(&[CONFIG_SEED], program_id).ok_or(BadConfig)?;
    {
        let c = accounts.get(1).ok_or(BadConfig)?;
        if !key_eq(key(c), &config_key) || !c.is_writable() {
            return Err(BadConfig);
        }
        // The config PDA must still be owned by System and have no data.

        if !is_zero_key(owner(c)) || c.data_len() != 0 {
            return Err(AlreadyInitialized);
        }
    }

    let pd = accounts.get(3).ok_or(Unauthorized)?;
    let (pd_key, _) =
        sys::find_program_address(&[program_id], &BPF_LOADER_UPGRADEABLE).ok_or(Unauthorized)?;
    let d = data(pd);
    let tag_ok = d.get(..4) == Some(&PD_TAG.to_le_bytes()[..]);
    let auth_ok =
        d.get(PD_AUTH_SOME) == Some(&1) && d.get(PD_AUTH..PD_AUTH + 32) == Some(&admin[..]);
    if !key_eq(key(pd), &pd_key)
        || !key_eq(owner(pd), &BPF_LOADER_UPGRADEABLE)
        || !tag_ok
        || !auth_ok
    {
        return Err(Unauthorized);
    }
    match accounts.get(2) {
        Some(s) if key_eq(key(s), &SYSTEM_PROGRAM) => {}
        _ => return Err(BadAdminArgs),
    }
    p.validate()?;

    let rent = Rent::get()
        .and_then(|r| r.try_minimum_balance(CONFIG_LEN))
        .map_err(|_| ArithmeticOverflow)?;
    {
        let (head, rest) = accounts.split_at(1);
        let (payer, cfg) = (&head[0], &rest[0]);
        let have = cfg.lamports();
        if have < rent {
            cpi::system_transfer(payer, cfg, rent - have);
        }
        cpi::allocate_config(cfg, CONFIG_LEN as u64, bump);
        cpi::assign_config(cfg, as_address(program_id), bump);
    }
    // The account has been allocated and assigned; initialize its config bytes.

    let cfg = &mut accounts[1];
    // SAFETY: No other reference to the config data is live.
    let mut c = ConfigMut::new(unsafe { cfg.borrow_unchecked_mut() }).ok_or(BadConfig)?;
    c.init(&admin, bump);
    c.set_params(p);
    Ok(())
}
