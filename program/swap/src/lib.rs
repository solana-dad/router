//! The swap program (SPEC.md): hold account deltas, per-leg rates, shared slack and
//! final account identity. The prelude validates, exec invokes the route, and the
//! epilogue checks its effects. The entrypoint accepts at most 64 accounts and uses a
//! fixed heap arena.

#![no_std]

#[cfg(test)]
extern crate std;

use dad_wire::admin::AdminIx;
use dad_wire::consts::{TAG_INIT_CONFIG, TAG_SET_PAUSE, TAG_SWAP};
use dad_wire::event::EventWriter;
use dad_wire::{SwapError, SwapView};
use pinocchio::{
    error::ProgramError, no_allocator, nostd_panic_handler, program_entrypoint, AccountView,
    Address, ProgramResult,
};

pub mod acct;
pub mod admin;
pub mod cpi;
pub mod epilogue;
pub mod exec;
pub mod heap;
pub mod ixguard;
pub mod math;
pub mod prelude;
pub mod sys;
pub mod tlv;

program_entrypoint!(process, 64);
no_allocator!();
nostd_panic_handler!();

/// Use a distinct custom error range so callers can distinguish swap errors from venue
/// errors.
#[inline(always)]
fn custom(e: SwapError) -> ProgramError {
    ProgramError::Custom(e.code())
}

/// The runtime program address scopes the config and admin operations to this deploy.
/// The library’s reference address is not consulted on chain.
pub fn process(program_id: &Address, accounts: &mut [AccountView], data: &[u8]) -> ProgramResult {
    let id = program_id.as_array();
    match data.first() {
        Some(&TAG_SWAP) => swap(id, accounts, data),
        Some(&t) if (TAG_INIT_CONFIG..=TAG_SET_PAUSE).contains(&t) => {
            admin::run(id, accounts, data)
        }
        _ => Err(SwapError::BadTag),
    }
    .map_err(custom)
}

/// Decode the instruction without touching accounts. Host tests use this same parser.
#[derive(Debug)]
pub enum Decoded<'a> {
    Swap(SwapView<'a>),
    Admin(AdminIx),
}

pub fn decode(data: &[u8], n_accounts: usize) -> Result<Decoded<'_>, SwapError> {
    match data.first() {
        Some(&TAG_SWAP) => SwapView::parse(data, n_accounts).map(Decoded::Swap),
        Some(&t) if (TAG_INIT_CONFIG..=TAG_SET_PAUSE).contains(&t) => {
            AdminIx::parse(data).map(Decoded::Admin)
        }
        _ => Err(SwapError::BadTag),
    }
}

/// Run the swap pipeline (SPEC §§4–11).
#[inline(never)]
fn swap(program_id: &[u8; 32], accounts: &[AccountView], data: &[u8]) -> Result<(), SwapError> {
    // Check the tag, operation version, header and stream layout.
    let v = SwapView::parse(data, accounts.len())?;
    let a = heap::arena();
    let (cfg, p) = prelude::run(&v, program_id, accounts, a)?;
    let heap::Arena {
        users,
        cpi,
        data: buf,
        preds,
        event,
        ..
    } = a;
    let users = &users[..p.n_users];
    let mut ev = EventWriter::new(event, v.n_steps()).ok_or(SwapError::MalformedWire)?;
    let mut w = exec::Work { cpi, buf, preds };
    let out = exec::run(&v, accounts, &cfg, users, &p, &mut w, &mut ev)?;
    epilogue::run(&v, accounts, users)?;
    ev.set_amount_in(v.amount_in());
    ev.set_fee(out.fee);
    ev.set_slack_used(v.slack_budget_bps() - out.slack_left);
    sys::log_data(ev.as_bytes());
    if v.emit_cu() {
        sys::log_cu();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_wire::consts::{TAG_ACCEPT_ADMIN, TAG_SET_VENUE};

    #[test]
    fn the_tag_dispatches_and_point_1_answers_first() {
        assert!(matches!(decode(&[], 2), Err(SwapError::BadTag)));
        assert!(matches!(decode(&[0x02], 2), Err(SwapError::BadTag)));
        assert!(matches!(decode(&[0xA7], 2), Err(SwapError::BadTag)));
        assert!(matches!(
            decode(&[TAG_SET_PAUSE, 1], 2),
            Ok(Decoded::Admin(AdminIx::SetPause { paused: true }))
        ));
        assert!(matches!(
            decode(&[TAG_SWAP], 2),
            Err(SwapError::MalformedWire)
        ));
        assert!(matches!(
            decode(&[TAG_SWAP, 3], 2),
            Err(SwapError::OpsVersionTooNew)
        ));
        assert!(matches!(
            decode(&[TAG_ACCEPT_ADMIN], 2),
            Ok(Decoded::Admin(AdminIx::AcceptAdmin))
        ));
        assert!(matches!(
            decode(&[TAG_ACCEPT_ADMIN, 0], 2),
            Err(SwapError::BadAdminArgs)
        ));
        assert!(matches!(
            decode(&[TAG_SET_VENUE, 0], 2),
            Err(SwapError::BadAdminArgs)
        ));
        assert_eq!(custom(SwapError::BadTag), ProgramError::Custom(0x5357_0001));
    }

    #[test]
    fn a_well_formed_wire_reaches_the_prelude() {
        use dad_wire::encode::SwapBuilder;
        use dad_wire::wire::AcctMeta;
        let mut b = SwapBuilder::new(1_000, 2_000_000_000);
        b.venue_step(
            0,
            2,
            3,
            4,
            &[AcctMeta::new(2, true, false), AcctMeta::new(3, true, false)],
            &[0; 8],
        );
        let wire = b.encode_unchecked();
        match decode(&wire, 5) {
            Ok(Decoded::Swap(v)) => {
                assert_eq!((v.n_steps(), v.amount_in()), (1, 1_000));
            }
            other => panic!("{other:?}"),
        }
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
