//! Direct runtime system calls and inert host substitutes. Host tests do not invoke
//! the runtime.

use dad_wire::consts::{CONFIG_SEED, PDA_MARKER};

/// Log the compute units remaining using the runtime log syscall.
#[inline(always)]
pub fn log_cu() {
    #[cfg(target_os = "solana")]
    // SAFETY: The syscall takes no arguments.
    unsafe {
        pinocchio::syscalls::sol_log_compute_units_()
    }
}

/// Log one event field with sol_log_data.
#[inline(always)]
pub fn log_data(field: &[u8]) {
    #[cfg(target_os = "solana")]
    {
        let fields: [&[u8]; 1] = [field];
        // SAFETY: Pass a valid array of slices with the ABI expected by the syscall.
        unsafe { pinocchio::syscalls::sol_log_data(fields.as_ptr() as *const u8, 1) }
    }
    #[cfg(not(target_os = "solana"))]
    core::hint::black_box(field);
}

/// Hash slices as a concatenation without copying to an intermediate buffer.
#[inline(always)]
pub fn sha256v(fields: &[&[u8]], out: &mut [u8; 32]) {
    #[cfg(target_os = "solana")]
    // SAFETY: The input is a valid slice array and the output has 32 writable bytes.
    unsafe {
        pinocchio::syscalls::sol_sha256(
            fields.as_ptr() as *const u8,
            fields.len() as u64,
            out.as_mut_ptr(),
        );
    }
    // The host substitute does not implement SHA-256. Use a sentinel, not the all-zero
    // key.

    #[cfg(not(target_os = "solana"))]
    {
        let _ = core::hint::black_box(fields);
        out.fill(0xFF);
    }
}

/// Hash a single slice.
#[inline(always)]
pub fn sha256(bytes: &[u8], out: &mut [u8; 32]) {
    sha256v(&[bytes], out);
}

/// Derive an address from four seeds, then the program ID and the PDA marker. This
/// hashes only; it does not test whether the address lies on the curve.
#[inline(always)]
pub fn program_address_unchecked(seeds: &[&[u8]; 4], program_id: &[u8; 32], out: &mut [u8; 32]) {
    let fields: [&[u8]; 6] = [
        seeds[0], seeds[1], seeds[2], seeds[3], program_id, PDA_MARKER,
    ];
    sha256v(&fields, out);
}

/// Check the supplied config address using the seed, stored bump and current deploy
/// ID. Initialization finds the canonical bump.
#[inline(always)]
pub fn config_address(bump: u8, program_id: &[u8; 32], out: &mut [u8; 32]) {
    let mut seeds = [0u8; CONFIG_SEED.len() + 1];
    seeds[..CONFIG_SEED.len()].copy_from_slice(CONFIG_SEED);
    seeds[CONFIG_SEED.len()] = bump;
    let fields: [&[u8]; 3] = [&seeds, program_id, PDA_MARKER];
    sha256v(&fields, out);
}

#[inline(never)]
pub fn find_program_address(seeds: &[&[u8]], program_id: &[u8; 32]) -> Option<([u8; 32], u8)> {
    #[cfg(target_os = "solana")]
    {
        let mut out = [0u8; 32];
        let mut bump = 0u8;
        // SAFETY: The seed slice array and program ID are valid. The outputs have room
        // for the address and bump.
        let rc = unsafe {
            pinocchio::syscalls::sol_try_find_program_address(
                seeds.as_ptr() as *const u8,
                seeds.len() as u64,
                program_id.as_ptr(),
                out.as_mut_ptr(),
                &mut bump as *mut u8,
            )
        };
        (rc == 0).then_some((out, bump))
    }
    #[cfg(not(target_os = "solana"))]
    {
        let _ = core::hint::black_box((seeds, program_id));
        None
    }
}
