//! Fixed layout for the 32 KiB runtime heap (SPEC §15). Keep the largest buffers and
//! CPI arrays out of the 4 KiB stack frames.

use core::mem::{align_of, size_of};

use dad_wire::consts::{MAX_ACCOUNTS, MAX_STEP_ACCOUNTS, MAX_STEP_DATA, MAX_USER_ACCOUNTS};
use dad_wire::event::EVENT_MAX_LEN;
use pinocchio::cpi::CpiAccount;
use pinocchio::instruction::InstructionAccount;

pub const IDENT_LEN: usize = 165 - 72;

pub const IS_NATIVE_IN_IDENT: usize = 109 - 72;

/// Scratch space for one step’s predicates.
pub const MAX_PREDS: usize = u8::MAX as usize;

pub const K_PAYER: u8 = 0;
pub const K_TOKEN: u8 = 1;
pub const K_SYSTEM: u8 = 2;
pub const K_RECIPIENT: u8 = 3;

/// One snapshot of a protected account, with its claim and identity.
#[repr(C)]
pub struct Entry {
    pub bal0: u64,

    pub lam0: u64,

    pub lo: i64,
    pub hi: i64,

    pub mint: [u8; 32],

    pub ident: [u8; IDENT_LEN],

    pub ix: u8,
    pub kind: u8,

    pub declared: u8,

    pub tp: u8,

    pub gated: u8,
    pub mint_ix: u8,

    pub owner_lit: u8,
}

/// CPI scratch space for venue instructions.
#[repr(C)]
pub struct CpiArea {
    pub ix: [[u64; 2]; MAX_STEP_ACCOUNTS],
    pub acc: [[u64; 7]; MAX_STEP_ACCOUNTS],
}

/// The complete arena for an invocation.
#[repr(C)]
pub struct Arena {
    pub users: [Entry; MAX_USER_ACCOUNTS],

    pub u_of: [u8; MAX_ACCOUNTS],
    pub cpi: CpiArea,

    pub data: [u8; MAX_STEP_DATA],

    pub preds: [[u8; 32]; MAX_PREDS],

    pub event: [u8; EVENT_MAX_LEN],
}

/// The runtime heap capacity, in bytes.
pub const HEAP_LEN: usize = 32 * 1024;

pub const HEAP_MARGIN: usize = 8 * 1024;

const _: () = {
    assert!(size_of::<InstructionAccount<'static>>() == 16);
    assert!(size_of::<CpiAccount<'static>>() == 56);
    assert!(align_of::<InstructionAccount<'static>>() <= 8);
    assert!(align_of::<CpiAccount<'static>>() <= 8);
    assert!(size_of::<Entry>() == 168);
    assert!(align_of::<Arena>() <= 8);
    assert!(size_of::<Arena>() + HEAP_MARGIN <= HEAP_LEN);
};

/// Borrow the invocation’s arena. The host substitutes aligned local storage for
/// tests.
#[inline(always)]
pub fn arena() -> &'static mut Arena {
    #[cfg(target_os = "solana")]
    {
        // SAFETY: no_allocator leaves the runtime heap unused. The arena fits and is
        // aligned; there must be only one live arena borrow.

        unsafe { &mut *(pinocchio::entrypoint::HEAP_START_ADDRESS as *mut Arena) }
    }
    #[cfg(not(target_os = "solana"))]
    {
        static mut HOST: [u64; HEAP_LEN / 8] = [0; HEAP_LEN / 8];
        // SAFETY: The host backing storage is aligned and large enough for Arena.
        unsafe { &mut *(core::ptr::addr_of_mut!(HOST) as *mut Arena) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::offset_of;

    #[test]
    fn the_arena_fits_the_heap_with_margin() {
        let size = size_of::<Arena>();
        assert!(size + HEAP_MARGIN <= HEAP_LEN, "arena {size} B");

        assert_eq!(offset_of!(Arena, users), 0);
        assert_eq!(offset_of!(Arena, u_of), 24 * 168);
        assert_eq!(offset_of!(Arena, cpi), 24 * 168 + 64);
        assert_eq!(size_of::<CpiArea>(), 4_608);
        assert_eq!(offset_of!(Arena, data), 4_096 + 4_608);
        assert_eq!(offset_of!(Arena, preds), 8_704 + 4_096);
        assert_eq!(offset_of!(Arena, event), 12_800 + 255 * 32);
        assert_eq!(size, 20_960 + EVENT_MAX_LEN + 5);
        assert_eq!(offset_of!(Arena, event) % 8, 0);
    }

    #[test]
    fn an_entry_keeps_its_fields_where_the_layout_says() {
        assert_eq!(offset_of!(Entry, bal0), 0);
        assert_eq!(offset_of!(Entry, lam0), 8);
        assert_eq!(offset_of!(Entry, mint), 32);
        assert_eq!(offset_of!(Entry, ident), 64);
        assert_eq!(offset_of!(Entry, ix), 64 + IDENT_LEN);
        assert_eq!(IDENT_LEN, 93);

        assert_eq!(IS_NATIVE_IN_IDENT, 109 - 72);
    }
}
