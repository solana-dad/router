//! Identities, limits and bits of the wire: SPEC §2, §4, §5, §12, byte by byte.
//!
//! The keys are `[u8; 32]` and not `Address`: this crate depends on nothing,
//! and the program and the router each wrap them in their own type. The test
//! at the bottom decodes every base58 string of the SPEC and compares the
//! bytes, and re-derives `CONFIG_PDA` and `PROGRAM_DATA` from `PROGRAM_ID`.
//!
//! **The reference deploy.** The program is multi-deploy (SPEC §2.1): the
//! same ELF runs at N addresses, one per operator, and each uses the id the
//! runtime passes to it. [`PROGRAM_ID`], [`CONFIG_PDA`] and [`PROGRAM_DATA`]
//! are that deploy — the defaults of the router, the bench and the tests —
//! and the program does not compile them in: for another id the same three
//! derivations come from `crate::pda` (feature `alloc`).

// ---------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------

/// `DADMMjfNnY6z8H9h9RfHZ9tfarBySsj4Yb65qLyKJDAD`: the program id of the
/// reference deploy of `swap`, on chain on mainnet (its key is kept
/// outside this repo). The program does not read it: it uses the id the
/// runtime passes to it (SPEC §2.1).
pub const PROGRAM_ID: [u8; 32] = [
    180, 168, 111, 138, 152, 168, 109, 89, 60, 96, 26, 96, 89, 58, 225, 182, 224, 0, 250, 150, 197,
    236, 209, 215, 198, 236, 105, 158, 219, 126, 231, 78,
];

/// The seed of the config: the PDA `[b"config"]` under the program id of EVERY
/// deploy.
pub const CONFIG_SEED: &[u8] = b"config";

/// `6FnGsVD12kgwbjhdcqwVZZ2s53FXiTmj6hmt9nms4bww`: the config of the reference
/// deploy, bump [`CONFIG_BUMP`]. For another id: `pda::config_pda`.
pub const CONFIG_PDA: [u8; 32] = [
    78, 19, 193, 203, 167, 156, 158, 131, 69, 235, 203, 118, 106, 90, 139, 217, 60, 145, 94, 6, 65,
    44, 30, 125, 144, 235, 231, 155, 198, 91, 94, 146,
];

/// The canonical bump of [`CONFIG_PDA`]: 255, the first that
/// `find_program_address` tries, falls off the curve (the test verifies it).
/// It is the byte `INIT_CONFIG` writes at `OFF_CONFIG_BUMP` in the reference
/// config; another deploy has its own.
pub const CONFIG_BUMP: u8 = 255;

/// `CqscDvLFJpvqq1aro6e8fUhU4P6KuLQdhU6J6KfRScjx`: the `programdata` of the
/// reference deploy (PDA `[PROGRAM_ID]` under the upgradeable loader),
/// bump [`PROGRAM_DATA_BUMP`]. `INIT_CONFIG` reads the upgrade authority
/// from it; for another id: `pda::program_data`.
pub const PROGRAM_DATA: [u8; 32] = [
    175, 245, 168, 40, 150, 237, 122, 42, 105, 94, 18, 121, 11, 109, 157, 42, 183, 146, 127, 42,
    153, 40, 132, 57, 205, 31, 230, 183, 228, 40, 118, 207,
];

/// The canonical bump of [`PROGRAM_DATA`]: 255 falls on the curve, 254 does not.
pub const PROGRAM_DATA_BUMP: u8 = 254;

/// The literal tail the runtime appends to the seeds and the program id
/// before the sha256 of a derivation (`solana-address`, `PDA_MARKER`): the
/// program uses it in the ATA gates and in the config check, `crate::pda`
/// off chain.
pub const PDA_MARKER: &[u8; 21] = b"ProgramDerivedAddress";

/// `11111111111111111111111111111111`.
pub const SYSTEM_PROGRAM: [u8; 32] = [0; 32];

/// `TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA`.
pub const TOKEN_PROGRAM: [u8; 32] = [
    6, 221, 246, 225, 215, 101, 161, 147, 217, 203, 225, 70, 206, 235, 121, 172, 28, 180, 133, 237,
    95, 91, 55, 145, 58, 140, 245, 133, 126, 255, 0, 169,
];

/// `TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb`.
pub const TOKEN_2022_PROGRAM: [u8; 32] = [
    6, 221, 246, 225, 238, 117, 143, 222, 24, 66, 93, 188, 228, 108, 205, 218, 182, 26, 252, 77,
    131, 185, 13, 39, 254, 189, 249, 40, 216, 161, 139, 252,
];

/// `ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL`.
pub const ATA_PROGRAM: [u8; 32] = [
    140, 151, 37, 143, 78, 36, 137, 241, 187, 61, 16, 41, 20, 142, 13, 131, 11, 90, 19, 153, 218,
    255, 16, 132, 4, 142, 123, 216, 219, 233, 248, 89,
];

/// `So11111111111111111111111111111111111111112`.
pub const WSOL_MINT: [u8; 32] = [
    6, 155, 136, 87, 254, 171, 129, 132, 251, 104, 127, 99, 70, 24, 192, 53, 218, 196, 57, 220, 26,
    235, 59, 85, 152, 160, 240, 0, 0, 0, 0, 1,
];

/// `Sysvar1nstructions1111111111111111111111111`: read by `IX_GUARD`.
pub const SYSVAR_INSTRUCTIONS: [u8; 32] = [
    6, 167, 213, 23, 24, 123, 209, 102, 53, 218, 212, 4, 85, 253, 194, 192, 193, 36, 198, 143, 33,
    86, 117, 165, 219, 186, 203, 95, 8, 0, 0, 0,
];

/// `BPFLoaderUpgradeab1e11111111111111111111111`.
pub const BPF_LOADER_UPGRADEABLE: [u8; 32] = [
    2, 168, 246, 145, 78, 136, 161, 176, 226, 16, 21, 62, 247, 99, 174, 43, 0, 194, 185, 61, 22,
    193, 36, 210, 192, 83, 122, 16, 4, 128, 0, 0,
];

/// `BPFLoader1111111111111111111111111111111111` (the deprecated loader).
pub const BPF_LOADER_DEPRECATED: [u8; 32] = [
    2, 168, 246, 145, 78, 136, 161, 107, 189, 35, 149, 133, 95, 100, 4, 217, 180, 244, 86, 183,
    130, 27, 176, 20, 87, 73, 66, 140, 0, 0, 0, 0,
];

/// `BPFLoader2111111111111111111111111111111111`.
pub const BPF_LOADER: [u8; 32] = [
    2, 168, 246, 145, 78, 136, 161, 110, 57, 90, 225, 40, 148, 143, 250, 105, 86, 147, 55, 104, 24,
    221, 71, 67, 82, 33, 243, 198, 0, 0, 0, 0,
];

/// `LoaderV411111111111111111111111111111111111`.
pub const LOADER_V4: [u8; 32] = [
    5, 18, 180, 17, 81, 81, 227, 122, 173, 10, 139, 197, 211, 136, 46, 123, 127, 218, 76, 243, 210,
    192, 40, 200, 207, 131, 54, 24, 0, 0, 0, 0,
];

/// `ComputeBudget111111111111111111111111111111`.
pub const COMPUTE_BUDGET_PROGRAM: [u8; 32] = [
    3, 6, 70, 111, 229, 33, 23, 50, 255, 236, 173, 186, 114, 195, 155, 231, 188, 140, 229, 187,
    197, 247, 18, 107, 44, 67, 155, 58, 64, 0, 0, 0,
];

/// `AddressLookupTab1e1111111111111111111111111`.
pub const ADDRESS_LOOKUP_TABLE_PROGRAM: [u8; 32] = [
    2, 119, 166, 175, 151, 51, 155, 122, 200, 141, 24, 146, 201, 4, 70, 245, 0, 2, 48, 146, 102,
    246, 46, 83, 193, 24, 36, 73, 130, 0, 0, 0,
];

/// `Stake11111111111111111111111111111111111111`. A stake account is owned by
/// Stake: §6 skips it, so it has no box and the epilogue does not look at it,
/// and an `Authorize` does not move a lamport. It is never a venue.
pub const STAKE_PROGRAM: [u8; 32] = [
    6, 161, 216, 23, 145, 55, 84, 42, 152, 52, 55, 189, 254, 42, 122, 178, 85, 127, 83, 92, 138,
    120, 114, 43, 104, 164, 157, 192, 0, 0, 0, 0,
];

/// `Vote111111111111111111111111111111111111111`. Like Stake: `Withdraw` and
/// `Authorize` with the payer's signature, outside every box.
pub const VOTE_PROGRAM: [u8; 32] = [
    7, 97, 72, 29, 53, 116, 116, 187, 124, 77, 118, 36, 235, 211, 189, 179, 216, 53, 94, 115, 209,
    16, 67, 252, 13, 163, 83, 128, 0, 0, 0, 0,
];

/// `Config1111111111111111111111111111111111111`.
pub const CONFIG_PROGRAM: [u8; 32] = [
    3, 6, 74, 163, 0, 47, 116, 220, 200, 110, 67, 49, 15, 12, 5, 42, 248, 197, 218, 39, 246, 16,
    64, 25, 163, 35, 239, 160, 0, 0, 0, 0,
];

/// `Ed25519SigVerify111111111111111111111111111`: a precompile, not a BPF
/// program — a CPI does not execute it, the row would only be noise.
pub const ED25519_PROGRAM: [u8; 32] = [
    3, 125, 70, 214, 124, 147, 251, 190, 18, 249, 66, 143, 131, 141, 64, 255, 5, 112, 116, 73, 39,
    244, 138, 100, 252, 202, 112, 68, 128, 0, 0, 0,
];

/// `KeccakSecp256k11111111111111111111111111111`: the other precompile.
pub const SECP256K1_PROGRAM: [u8; 32] = [
    4, 198, 252, 32, 240, 80, 204, 240, 85, 132, 215, 33, 28, 159, 140, 245, 158, 193, 71, 133,
    187, 22, 106, 30, 40, 48, 232, 18, 32, 0, 0, 0,
];

// ---------------------------------------------------------------------------
// Limits (SPEC §2)
// ---------------------------------------------------------------------------

/// The highest opcode generation this program understands.
pub const OPS_VER_MAX: u8 = 2;
/// The generation a route without `JIT` is written in: the one every
/// deployed executable reads (an executable of generation 1 refuses a 2
/// with `OpsVersionTooNew`). A `JIT` group is written in 2
/// ([`OPS_VER_JIT`]).
pub const OPS_VER_BASE: u8 = 1;
/// The generation of `JIT` (SPEC §4.6.1).
pub const OPS_VER_JIT: u8 = 2;
/// The fixed part of the header: tag, `ops_ver`, the three counts, `flags`,
/// `slack_budget_bps`, `deadline_unix`, `amount_in`.
pub const HEADER_LEN: usize = 20;
/// The fee tail, present ONLY with [`F_FEE_PRESENT`]: `fee_bps` (2),
/// `fee_acct_ix` (1), `reserved` (1). Routes without a fee — the majority —
/// do not pay for it: it is 4 bytes per transaction, and bytes bite before
/// CU do.
pub const HEADER_FEE_LEN: usize = 4;
pub const MAX_CLAIMS: usize = 16;
pub const MAX_STEPS: usize = 32;
pub const MAX_LITS: usize = 16;
/// The index of a meta is 6 bits: no account beyond the 64th can be named.
pub const MAX_ACCOUNTS: usize = 64;
pub const MAX_USER_ACCOUNTS: usize = 24;
pub const MAX_STEP_ACCOUNTS: usize = 64;
pub const MAX_STEP_DATA: usize = 4096;
/// The venue slots in the config. 105 and not 128 because `128 + 105 × 96 =
/// 10,208 B` fit under [`MAX_ACCOUNT_GROWTH`]: this way `INIT_CONFIG` allocates
/// and writes in a single instruction, and the "half-made config" state — an
/// account nobody can finish any more if the upgrade authority is lost — does
/// not exist (SPEC §12.4, §18.6). 17 venues have a canonical slot at the
/// time of writing: a sixfold margin even without ever reusing a slot.
pub const N_SLOTS_MAX: usize = 105;
/// How much a single instruction can grow an account's data: the runtime's
/// `MAX_PERMITTED_DATA_INCREASE`. It is the cap that keeps `INIT_CONFIG` to
/// a single step. This crate does not depend on pinocchio, so the number
/// lives here and `swap_program::admin` compares it at compile time with
/// the real one.
pub const MAX_ACCOUNT_GROWTH: usize = 10_240;
/// The cap of `config.max_fee_bps`: 10%.
pub const MAX_FEE_BPS_CAP: u16 = 1000;
/// The cap of every `*_slack_bps`: 100%.
pub const MAX_SLACK_BPS_CAP: u16 = 10_000;
/// The denominator of bps.
pub const BPS_DENOM: u64 = 10_000;
pub const LIT_LEN: usize = 32;

/// `ProgramError::Custom(SWAP_ERROR_BASE + n)`: "SW". A callee that fails
/// bubbles up with its own code (Token `InsufficientFunds` is `Custom(1)`);
/// without a range of our own a `1` would be ambiguous.
pub const SWAP_ERROR_BASE: u32 = 0x5357_0000;

// ---------------------------------------------------------------------------
// Tags (SPEC §3)
// ---------------------------------------------------------------------------

pub const TAG_SWAP: u8 = 0x01;
pub const TAG_INIT_CONFIG: u8 = 0xA0;
pub const TAG_SET_VENUE: u8 = 0xA1;
pub const TAG_TOMBSTONE_VENUE: u8 = 0xA2;
pub const TAG_SET_PARAMS: u8 = 0xA3;
pub const TAG_PROPOSE_ADMIN: u8 = 0xA4;
pub const TAG_ACCEPT_ADMIN: u8 = 0xA5;
/// The pause alone: the one admin instruction that writes the pause flag
/// after `INIT_CONFIG` (SPEC §12.4).
pub const TAG_SET_PAUSE: u8 = 0xA6;

// ---------------------------------------------------------------------------
// Header (SPEC §4.1)
// ---------------------------------------------------------------------------

/// The fee is taken on the input (`src_ix` of step 0); without it, on the output.
pub const F_FEE_ON_INPUT: u8 = 1 << 0;
pub const F_FEE_PRESENT: u8 = 1 << 1;
/// The sibling instructions AFTER ours do not touch the user's accounts (§9).
/// The guard runs anyway unless the deploy's config turns it off
/// (`CFG_IX_GUARD_OFF`); there the flag asks for it on this instruction.
pub const F_IX_GUARD: u8 = 1 << 2;
/// Three `sol_log_compute_units_` (end of prelude, loop, epilogue).
pub const F_EMIT_CU: u8 = 1 << 4;
/// bit3 (an early design put a `t22_gate_present` there; it does not exist) and bit5-7.
pub const F_RESERVED: u8 = !(F_FEE_ON_INPUT | F_FEE_PRESENT | F_IX_GUARD | F_EMIT_CU);

// ---------------------------------------------------------------------------
// Claims (SPEC §4.2)
// ---------------------------------------------------------------------------

/// `bal0 == 0` required.
pub const CF_FRESH: u8 = 1 << 0;
/// `mint_ix` and `ata_bump` follow: the account is the canonical ATA of that mint.
pub const CF_ATA_GATE: u8 = 1 << 1;
/// The claim enters the coverage (§5 point 10).
pub const CF_BOUNDARY: u8 = 1 << 2;
/// `owner_lit_ix` follows: a third-party token account, owned by the wallet in the literal.
pub const CF_RECIPIENT: u8 = 1 << 3;

/// bit4-5: the FORM of `hi`. The cap of the box is almost never a free
/// number — it is `i64::MAX` on a destination, an intermediate or the
/// payer, `0` on an exact-out source, `lo` on an exact-in source — and
/// saying so in two bits instead of eight bytes takes 8 B off every claim
/// that has one of those forms: −24 B on a typical three-claim route, −32
/// with an intermediate.
///
/// The four values of the two bits, with the byte that `cflags & CF_HI_MASK` gives:
///
/// | bit4-5 | byte | form | `hi` |
/// |--:|--:|---|---|
/// | 0 | `0x00` | [`CF_HI_EXPLICIT`] | the 8 bytes after `lo` |
/// | 1 | `0x10` | [`CF_HI_MAX`] | `i64::MAX` |
/// | 2 | `0x20` | [`CF_HI_ZERO`] | `0` |
/// | 3 | `0x30` | [`CF_HI_EQ_LO`] | `lo` |
///
/// **Only one form is canonical** ([`crate::wire::hi_form`]): the first that
/// expresses `[lo, hi]` in the order `MAX`, `ZERO`, `EQ_LO`, and `EXPLICIT`
/// only if none of the three expresses it. Two cases admit two: `[0, 0]` is
/// `ZERO` and not `EQ_LO`, `[i64::MAX, i64::MAX]` is `MAX` and not `EQ_LO`. Any
/// other form, even between two implicit ones, is `MalformedWire` at parse.
pub const CF_HI_MASK: u8 = 0x30;
/// `hi` is written out in full, in the 8 bytes after `lo`. It is the
/// GENERAL form, the only one that expresses any cap: a hybrid claim
/// "spend between 1 and 10 SOL" is this one, and pays
/// its 8 bytes. It is zero because a bare `cflags` is an explicit claim.
pub const CF_HI_EXPLICIT: u8 = 0 << 4;
/// `hi == i64::MAX`: no cap.
pub const CF_HI_MAX: u8 = 1 << 4;
/// `hi == 0`: the account cannot go up.
pub const CF_HI_ZERO: u8 = 2 << 4;
/// `hi == lo`: the delta is exact.
pub const CF_HI_EQ_LO: u8 = 3 << 4;
pub const CF_RESERVED: u8 = 0xC0;

/// The fixed part of a claim: `acct_ix`, `cflags`, `lo`.
pub const CLAIM_BASE_LEN: usize = 10;
/// The 8 bytes of `hi`, present only with [`CF_HI_EXPLICIT`].
pub const CLAIM_HI_LEN: usize = 8;

// ---------------------------------------------------------------------------
// Steps and metas (SPEC §4.4, §4.8)
// ---------------------------------------------------------------------------

/// The fixed part of a step.
pub const STEP_BASE_LEN: usize = 16;
/// bit7 of `kind_slot`: builtin step; bit0-6 the type or the slot.
pub const KIND_BUILTIN: u8 = 0x80;
pub const KIND_VALUE_MASK: u8 = 0x7F;

pub const BUILTIN_UNWRAP_WSOL: u8 = 0;
pub const BUILTIN_WRAP_SOL: u8 = 1;

/// Meta: bit0-5 index, bit6 signer, bit7 writable.
pub const META_INDEX_MASK: u8 = 0x3F;
pub const META_SIGNER: u8 = 1 << 6;
pub const META_WRITABLE: u8 = 1 << 7;

// ---------------------------------------------------------------------------
// Patches (SPEC §4.5)
// ---------------------------------------------------------------------------

/// The measured `actual_out` of the previous hop (or the seed, at hop 0).
pub const PS_RUNNING_IN: u8 = 0;
/// The per-leg floor, computed by the program.
pub const PS_HOP_MIN_OUT: u8 = 1;
/// A u64 that travels in the patch.
pub const PS_CONST: u8 = 2;
pub const PS_SOURCE_MASK: u8 = 0x0F;
pub const PS_XOR: u8 = 1 << 4;
/// The value written is the source's divided by a divisor that travels in
/// the patch, after the mask (and the value, never both): the running amount
/// rounded down, the per-leg floor rounded up. For a venue that counts in
/// lots (SPEC §4.5).
pub const PS_DIV: u8 = 1 << 5;
pub const PS_RESERVED: u8 = 0xC0;

pub const PATCH_BASE_LEN: usize = 11;
/// The bytes of the blob that a patch writes.
pub const PATCH_SPAN: usize = 8;

// ---------------------------------------------------------------------------
// Predicates (SPEC §4.6): append-only
// ---------------------------------------------------------------------------

pub const OP_PRICE_LIMIT: u8 = 0;
pub const OP_IMPACT: u8 = 1;
pub const OP_DATA_CHANGED: u8 = 2;
/// `JIT` (generation 2): the venue step is a candidate of a group, priced by
/// the program at execution (SPEC §4.6.1, [`crate::jit`]).
pub const OP_JIT: u8 = 3;
/// Known opcodes: `op >= OP_COUNT` is `UnknownOpcode`.
pub const OP_COUNT: u8 = 4;
/// The generation of each opcode, by index: it must be `<= ops_ver`.
pub const OP_GENERATION: [u8; OP_COUNT as usize] = [1, 1, 1, 2];
/// `JIT` kernel 1: a constant product of two reserves, a fee on the input
/// and one on the output, each in parts per million.
pub const JIT_KERNEL_CP: u8 = 1;
/// `JIT` kernel 2: a constant product whose fees are charged as Pump.fun's
/// curves, PumpSwap's pools and LaunchLab's curves charge them
/// ([`crate::jit::curve_quote`]). Its terms, two each: the input reserve,
/// the most the venue takes, the output reserve, the most its product pays
/// before fees (a cap without terms is none); a term byte's bit7 reads its
/// eight bytes as an `i64`. `fee_in_ppm` holds the first two shares of
/// the fee in basis points (low and high half), `fee_out_ppm` the third
/// and the mode (bits 16-23); modes 4 and 5 hold one rate in millionths
/// in `fee_in_ppm`.
pub const JIT_KERNEL_CURVE: u8 = 2;
/// `JIT` kernel 3: one turn of concentrated liquidity that stays in the
/// range the pool held at the quote (`dad_num::cl::in_range_exact_in`).
/// Its terms: term 0 reads `√P` and term 1 `L`, each a `u128` LE; the
/// fifth term's first two bytes are the literal holding the range (`lower`
/// then `upper`, two `u128` LE) and the direction (1: token A in); its third
/// byte 1 is the position form (Meteora DAMM v2: `L` in Q64, the fee a
/// numerator over 10⁹, the third term what the pool tracks of the output).
pub const JIT_KERNEL_CL: u8 = 3;
/// Kernel 4: a Meteora DLMM pair's bins, from its active bin
/// (`dad_num::bins`).
pub const JIT_KERNEL_BINS: u8 = 4;
/// The bin arrays kernel 4 reads, at most.
pub const JIT_BIN_ARRAYS: usize = 3;
/// A bit of a `JIT` predicate's `max_legs` byte: the instruction's last
/// literal holds the split's shares (four `u64`, in the candidates' order),
/// which the program runs where they pay at least what its own sharing
/// does (SPEC §4.6.1).
pub const JIT_SPLIT_SHARES: u8 = 0x80;
/// The ticks kernel 3's walk form may cross (SPEC §4.6.1).
pub const JIT_WALK_TICKS: usize = 2;
/// A walk form's literal that is none: no second tick.
pub const JIT_NO_LIT: u8 = 0xFF;
/// The reserve terms of a `JIT` predicate: four for the input reserve,
/// then four for the output reserve.
pub const JIT_TERMS: usize = 8;
/// A term: the account byte (`0` = absent; bit0-5 the index, bit6 the
/// term is subtracted), then the offset of a `u64` LE in its data.
pub const JIT_TERM_BYTES: usize = 3;
/// The term byte's bit that subtracts it.
pub const JIT_TERM_NEG: u8 = 0x40;
/// The bits of a term byte that must be zero.
pub const JIT_TERM_RESERVED: u8 = 0x80;
/// The body of a `JIT` predicate: kernel, `max_legs`, the two fees (`u32`
/// ppm each), the terms.
pub const JIT_BODY_LEN: usize = 1 + 1 + 4 + 4 + JIT_TERMS * JIT_TERM_BYTES;
/// The candidates of one group, at most.
pub const MAX_JIT_MEMBERS: usize = 4;
/// What a fee is a part of: a million.
pub const JIT_PPM: u32 = 1_000_000;
/// What kernel 3's position form (Meteora DAMM v2) has its fee over.
pub const JIT_POSITION_FEE_DEN: u32 = 1_000_000_000;
/// The bytes of the `u128` that `PRICE_LIMIT` reads at `off`.
pub const PRICE_LIMIT_SPAN: usize = 16;

// ---------------------------------------------------------------------------
// Coverage (SPEC §5 point 10): masks; a missing bit `b` is `Coverage(b)`
// ---------------------------------------------------------------------------

pub const COV_DST_FLOOR: u16 = 1 << 0;
pub const COV_SRC_CAP: u16 = 1 << 1;
pub const COV_DST_ATA: u16 = 1 << 2;
pub const COV_SRC_ATA: u16 = 1 << 3;
pub const COV_PAYER_LAM: u16 = 1 << 4;
pub const COV_DEADLINE: u16 = 1 << 5;
pub const COV_IX_GUARD: u16 = 1 << 6;
pub const COV_T22_GATE: u16 = 1 << 7;
/// Bit 8 is not accumulated: a step with a zero rate already fails at parse.
pub const COV_BIT_ZERO_RATE: u8 = 8;
/// The bits always required; `IX_GUARD` and `T22_GATE` are added when needed.
pub const COV_ALWAYS: u16 =
    COV_DST_FLOOR | COV_SRC_CAP | COV_DST_ATA | COV_SRC_ATA | COV_PAYER_LAM | COV_DEADLINE;

// ---------------------------------------------------------------------------
// Config (SPEC §12)
// ---------------------------------------------------------------------------

pub const CFG_PAUSED: u16 = 1 << 0;
pub const CFG_FEE_PINNED: u16 = 1 << 1;
/// The deploy turns the instruction guard off (SPEC §9): without this flag
/// every `SWAP` runs the guard, whether or not the instruction asks for it.
pub const CFG_IX_GUARD_OFF: u16 = 1 << 2;
pub const CFG_FLAGS_KNOWN: u16 = CFG_PAUSED | CFG_FEE_PINNED | CFG_IX_GUARD_OFF;
/// The version of the config layout (SPEC §12.1). **2**: byte 114, reserved
/// in version 1, carries the bump of the config (`OFF_CONFIG_BUMP`), with
/// which the program verifies at every instruction that the account is the
/// PDA `[b"config"]` of ITS OWN id (SPEC §5 point 2). A version 1 config
/// has no bump: none was ever written on chain.
pub const CONFIG_LAYOUT_VERSION: u16 = 2;

/// Informational: the venue has a pinned-output instruction.
pub const CAP_EXACT_OUT_PINNED: u8 = 1 << 1;
/// The venue holds custody between two CPIs: refused (`VenueNotAllowed`).
pub const CAP_INTRA_CPI_CUSTODY: u8 = 1 << 2;
pub const CAP_RESERVED: u8 = !(CAP_EXACT_OUT_PINNED | CAP_INTRA_CPI_CUSTODY);

pub const MAX_FLOOR_RULES: usize = 3;
/// `mode_off == MODE_NONE`: the rule does not look at a mode byte.
pub const MODE_NONE: u8 = 0xFF;
pub const MAX_ZERO_LEN: u8 = 16;
pub const MAX_DISC_LEN: u8 = 8;

// ---------------------------------------------------------------------------
// Token, Token-2022 and native instructions the program emits or reads
// (SPEC §4.8, §6, §7.1, §8, §9, §11.1)
// ---------------------------------------------------------------------------

/// The base length of a token account (and the point where `account_type` starts).
pub const TOKEN_ACCOUNT_LEN: usize = 165;
pub const TA_MINT: usize = 0;
pub const TA_OWNER: usize = 32;
pub const TA_AMOUNT: usize = 64;
pub const TA_STATE: usize = 108;
/// `data[72..165]`: delegate, state, is_native, delegated_amount,
/// close_authority. The identity snapshot (§6).
pub const TA_IDENTITY: core::ops::Range<usize> = 72..165;
pub const TA_STATE_INITIALIZED: u8 = 1;
pub const TA_STATE_FROZEN: u8 = 2;
/// The `account_type` byte of Token-2022, at 165: 1 mint, 2 account.
pub const ACCOUNT_TYPE_OFF: usize = 165;
pub const ACCOUNT_TYPE_MINT: u8 = 1;
pub const ACCOUNT_TYPE_ACCOUNT: u8 = 2;
/// The length of a Token or Token-2022 multisig: never a token account
/// (SPEC §6), whatever its bytes read as.
pub const MULTISIG_LEN: usize = 355;
/// The TLV extensions start right after `account_type`.
pub const TLV_START: usize = 166;
pub const MINT_DECIMALS_OFF: usize = 44;

pub const EXT_DEFAULT_ACCOUNT_STATE: u16 = 6;
pub const EXT_NON_TRANSFERABLE: u16 = 9;
pub const EXT_PERMANENT_DELEGATE: u16 = 12;
pub const EXT_TRANSFER_HOOK: u16 = 14;
/// The ACCOUNT extensions allowed (§11.1): TransferFeeAmount, ImmutableOwner,
/// NonTransferableAccount, TransferHookAccount (with `value[0] == 0`),
/// PausableAccount.
pub const ACCOUNT_EXT_ALLOWED: [u16; 5] = [2, 7, 13, 15, 27];
pub const EXT_TRANSFER_HOOK_ACCOUNT: u16 = 15;

/// Token `TransferChecked`.
pub const TOKEN_IX_TRANSFER_CHECKED: u8 = 12;
/// Token `CloseAccount` (exception (b) of `IX_GUARD`).
pub const TOKEN_IX_CLOSE_ACCOUNT: u8 = 9;
/// Token `SyncNative`.
pub const TOKEN_IX_SYNC_NATIVE: u8 = 17;
/// p-token `UnwrapLamports`: `[45, 1, amount u64]` = `Some(amount)`.
pub const TOKEN_IX_UNWRAP_LAMPORTS: u8 = 45;
/// System `Transfer`: u32 LE discriminant 2.
pub const SYSTEM_IX_TRANSFER: u32 = 2;

#[cfg(test)]
#[allow(clippy::needless_range_loop)]
mod tests {
    use super::*;

    /// Minimal base58 decoding, for the test only: no dependency.
    fn b58(s: &str) -> [u8; 32] {
        const ALPHA: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
        let mut n = [0u8; 32]; // big-endian
        for c in s.bytes() {
            let mut carry = ALPHA.iter().position(|&a| a == c).expect("base58") as u32;
            for b in n.iter_mut().rev() {
                carry += (*b as u32) * 58;
                *b = carry as u8;
                carry >>= 8;
            }
            assert_eq!(carry, 0, "{s} over 32 bytes");
        }
        n
    }

    #[test]
    fn every_key_is_the_base58_of_the_spec() {
        let table: &[(&str, [u8; 32])] = &[
            ("DADMMjfNnY6z8H9h9RfHZ9tfarBySsj4Yb65qLyKJDAD", PROGRAM_ID),
            ("6FnGsVD12kgwbjhdcqwVZZ2s53FXiTmj6hmt9nms4bww", CONFIG_PDA),
            ("CqscDvLFJpvqq1aro6e8fUhU4P6KuLQdhU6J6KfRScjx", PROGRAM_DATA),
            ("11111111111111111111111111111111", SYSTEM_PROGRAM),
            ("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", TOKEN_PROGRAM),
            (
                "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb",
                TOKEN_2022_PROGRAM,
            ),
            ("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL", ATA_PROGRAM),
            ("So11111111111111111111111111111111111111112", WSOL_MINT),
            (
                "Sysvar1nstructions1111111111111111111111111",
                SYSVAR_INSTRUCTIONS,
            ),
            (
                "BPFLoaderUpgradeab1e11111111111111111111111",
                BPF_LOADER_UPGRADEABLE,
            ),
            (
                "BPFLoader1111111111111111111111111111111111",
                BPF_LOADER_DEPRECATED,
            ),
            ("BPFLoader2111111111111111111111111111111111", BPF_LOADER),
            ("LoaderV411111111111111111111111111111111111", LOADER_V4),
            (
                "ComputeBudget111111111111111111111111111111",
                COMPUTE_BUDGET_PROGRAM,
            ),
            (
                "AddressLookupTab1e1111111111111111111111111",
                ADDRESS_LOOKUP_TABLE_PROGRAM,
            ),
            ("Stake11111111111111111111111111111111111111", STAKE_PROGRAM),
            ("Vote111111111111111111111111111111111111111", VOTE_PROGRAM),
            (
                "Config1111111111111111111111111111111111111",
                CONFIG_PROGRAM,
            ),
            (
                "Ed25519SigVerify111111111111111111111111111",
                ED25519_PROGRAM,
            ),
            (
                "KeccakSecp256k11111111111111111111111111111",
                SECP256K1_PROGRAM,
            ),
        ];
        for (s, bytes) in table {
            assert_eq!(b58(s), *bytes, "{s}");
        }
    }

    #[test]
    fn limits_and_bits_are_the_spec() {
        assert_eq!((HEADER_LEN, HEADER_FEE_LEN), (20, 24 - 20));
        assert_eq!((CLAIM_BASE_LEN, CLAIM_HI_LEN), (10, 18 - 10));
        // The slots and the growth cap are a single constraint: the whole
        // config must fit in one `INIT_CONFIG` (`config.rs` asserts it at
        // compile time, here one reads the number).
        assert_eq!((N_SLOTS_MAX, MAX_ACCOUNT_GROWTH), (105, 10_240));
        assert_eq!(F_RESERVED, 0b1110_1000);
        assert_eq!(
            CF_RESERVED & (CF_FRESH | CF_ATA_GATE | CF_BOUNDARY | CF_RECIPIENT | CF_HI_MASK),
            0
        );
        // The four forms of `hi` all fit in the two bits, and there are four.
        assert_eq!(
            CF_HI_EXPLICIT | CF_HI_MAX | CF_HI_ZERO | CF_HI_EQ_LO,
            CF_HI_MASK
        );
        assert_eq!(CF_HI_EXPLICIT, 0);
        assert_eq!(CAP_RESERVED, 0b1111_1001);
        assert_eq!(SWAP_ERROR_BASE, 0x5357_0000);
        assert_eq!(COV_ALWAYS, 0b0011_1111);
    }

    // --- the derivations: `crate::pda`, which has its own SHA-256 and curve tests ---

    #[test]
    fn the_curve_check_knows_the_base_point() {
        // The base point of ed25519 (y = 4/5) is on the curve; a real PDA is not.
        let mut base = [0x66u8; 32];
        base[0] = 0x58;
        assert!(crate::pda::is_on_curve(&base));
        assert!(!crate::pda::is_on_curve(&CONFIG_PDA));
    }

    #[test]
    fn config_pda_and_program_data_are_derived_from_the_program_id() {
        use crate::pda::find_program_address;
        assert_eq!(
            find_program_address(&[CONFIG_SEED], &PROGRAM_ID),
            Some((CONFIG_PDA, CONFIG_BUMP))
        );
        assert_eq!(
            find_program_address(&[&PROGRAM_ID], &BPF_LOADER_UPGRADEABLE),
            Some((PROGRAM_DATA, PROGRAM_DATA_BUMP))
        );
        assert_eq!(PDA_MARKER, b"ProgramDerivedAddress");
    }
}
