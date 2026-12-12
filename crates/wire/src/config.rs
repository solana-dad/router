//! The config of `swap` (SPEC §12): a zero-copy layout of 10,208 B, the
//! venue rows, the min-out rules, the denylist.
//!
//! The program reads it with [`ConfigView`] and writes it with [`ConfigMut`];
//! the router builds its canonical rows with [`VenueRow::encode`]. The
//! `SET_VENUE` checks live here and not in the program, so that the router
//! can run them on the rows it proposes before signing them: in SPEC order
//! in [`ConfigView::check_set_venue`], piecewise in [`check_program_id_for`]
//! and [`check_row_form`].
//!
//! **Per deploy.** The program is multi-deploy (SPEC §2.1): each address
//! has its own config, and the two places that name "the program itself" —
//! the `SET_VENUE` denylist and the config bump — take the id of the deploy.
//! The forms without `_for` are those of the reference deploy
//! (`consts::PROGRAM_ID`).

use crate::bytes::{put, ref_at, u16_at, u64_at};
use crate::consts::*;
use crate::error::SwapError;
use crate::event::BUILTIN_TAG_BASE;
use crate::wire::{spans_overlap, PatchSource, Step};

// ---------------------------------------------------------------------------
// Layout (SPEC §12.1)
// ---------------------------------------------------------------------------

pub const OFF_ADMIN: usize = 0;
pub const OFF_PENDING_ADMIN: usize = 32;
pub const OFF_FEE_AUTHORITY: usize = 64;
pub const OFF_MAX_FEE_BPS: usize = 96;
pub const OFF_MAX_SLACK_BPS: usize = 98;
pub const OFF_FLAGS: usize = 100;
pub const OFF_N_SLOTS: usize = 102;
pub const OFF_T22_DENIED_EXT: usize = 104;
pub const OFF_LAYOUT_VERSION: usize = 112;
/// The canonical bump of the `[b"config"]` PDA under the id of the deploy:
/// `INIT_CONFIG` writes it and it never changes. The program redoes the
/// derivation with it on every instruction (SPEC §5 point 2, §12.1): since layout 2.
pub const OFF_CONFIG_BUMP: usize = 114;
/// `[u8; 13]` reserved, zero.
pub const OFF_RESERVED: usize = 115;
pub const OFF_ROWS: usize = 128;
pub const ROW_LEN: usize = 96;
pub const CONFIG_LEN: usize = OFF_ROWS + N_SLOTS_MAX * ROW_LEN;

const _: () = assert!(CONFIG_LEN == 10_208);
// The whole config fits in a single instruction: `INIT_CONFIG` allocates and
// writes in one step, and a half-made config does not exist (SPEC §12.4).
const _: () = assert!(CONFIG_LEN <= MAX_ACCOUNT_GROWTH);

// VenueRow (SPEC §12.2)
pub const ROW_PROGRAM_ID: usize = 0;
pub const ROW_VENUE_ID: usize = 32;
pub const ROW_MAX_SLACK_BPS: usize = 34;
pub const ROW_MAX_IMPACT_BPS: usize = 36;
pub const ROW_CAPS: usize = 38;
pub const ROW_N_RULES: usize = 39;
pub const ROW_RULES: usize = 40;
pub const RULE_LEN: usize = 18;
/// `[u8; 2]` reserved at the end of the row.
pub const ROW_RESERVED: usize = ROW_RULES + MAX_FLOOR_RULES * RULE_LEN;

const _: () = assert!(ROW_RESERVED + 2 == ROW_LEN);

/// The canonical mask of the denied Token-2022 extensions (SPEC §7.1):
/// DefaultAccountState (6, if Frozen), NonTransferable (9), TransferHook (14,
/// if armed). NOT PermanentDelegate (12): denying it would exclude the xStocks.
pub const CANONICAL_T22_DENIED: u64 = (1 << 6) | (1 << 9) | (1 << 14);

// ---------------------------------------------------------------------------
// FloorRule (SPEC §12.3)
// ---------------------------------------------------------------------------

/// Where a `HOP_MIN_OUT` is a true minimum: per instruction discriminator,
/// not per venue, because the exact-out forms of the venues reuse the same
/// offsets with another meaning (a floor inside an input cap).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FloorRule {
    /// 1..=8.
    pub disc_len: u8,
    pub disc: [u8; 8],
    /// 0 = any `D`.
    pub data_len: u16,
    /// `MODE_NONE` (0xFF) = no mode byte.
    pub mode_off: u8,
    pub mode_val: u8,
    pub zero_off: u8,
    /// 0 = no zero zone; `≤ 16`.
    pub zero_len: u8,
    /// The offset of the `HOP_MIN_OUT` patch that the rule admits.
    pub min_off: u16,
}

impl FloorRule {
    pub fn encode(&self) -> [u8; RULE_LEN] {
        let mut b = [0u8; RULE_LEN];
        b[0] = self.disc_len;
        b[1..9].copy_from_slice(&self.disc);
        b[9..11].copy_from_slice(&self.data_len.to_le_bytes());
        b[11] = self.mode_off;
        b[12] = self.mode_val;
        b[13] = self.zero_off;
        b[14] = self.zero_len;
        b[15..17].copy_from_slice(&self.min_off.to_le_bytes());
        b
    }

    /// Reads the fields; byte 17 (reserved) is checked by [`check_row_form`].
    pub fn decode(b: &[u8; RULE_LEN]) -> FloorRule {
        let mut disc = [0u8; 8];
        disc.copy_from_slice(&b[1..9]);
        FloorRule {
            disc_len: b[0],
            disc,
            data_len: u16::from_le_bytes([b[9], b[10]]),
            mode_off: b[11],
            mode_val: b[12],
            zero_off: b[13],
            zero_len: b[14],
            min_off: u16::from_le_bytes([b[15], b[16]]),
        }
    }

    /// The rule matches the data `d` of the step (SPEC §12.3). A malformed
    /// rule (`disc_len` outside 1..=8) matches nothing; a byte that the
    /// rule reads and that `d` does not have makes it not match.
    pub fn matches(&self, d: &[u8]) -> bool {
        let dl = self.disc_len as usize;
        if dl == 0 || dl > MAX_DISC_LEN as usize {
            return false;
        }
        if d.get(..dl) != self.disc.get(..dl) {
            return false;
        }
        if self.data_len != 0 && d.len() != self.data_len as usize {
            return false;
        }
        if self.mode_off != MODE_NONE && d.get(self.mode_off as usize) != Some(&self.mode_val) {
            return false;
        }
        if self.zero_len != 0 {
            let z = self.zero_off as usize;
            match d.get(z..z + self.zero_len as usize) {
                Some(s) if s.iter().all(|&b| b == 0) => {}
                _ => return false,
            }
        }
        true
    }

    /// The bytes that the rule reads, as `[start, end)` ranges:
    /// discriminator, mode byte, zero zone. An empty range
    /// (`start == end`) is a part that the rule does not have.
    pub fn reads(&self) -> [(usize, usize); 3] {
        let disc = (0, self.disc_len as usize);
        let mode = if self.mode_off == MODE_NONE {
            (0, 0)
        } else {
            (self.mode_off as usize, self.mode_off as usize + 1)
        };
        let z = self.zero_off as usize;
        let zero = (z, z + self.zero_len as usize);
        [disc, mode, zero]
    }

    /// True if `[start, start+len)` touches a byte that the rule reads.
    pub fn touched_by(&self, start: usize, len: usize) -> bool {
        self.reads()
            .iter()
            .any(|&(a, b)| spans_overlap(a, b - a, start, len))
    }

    /// The rule admits a `HOP_MIN_OUT` at `off` on the data `d`, with the
    /// patches of the step at `patch_offs` (each writes 8 bytes): it matches,
    /// its `min_off` is `off`, and no patch touches what it reads (so the
    /// rule also holds on the data AFTER the patches).
    pub fn admits_min_out<I>(&self, d: &[u8], off: u16, patch_offs: I) -> bool
    where
        I: IntoIterator<Item = u16>,
    {
        self.min_off == off
            && self.matches(d)
            && patch_offs
                .into_iter()
                .all(|p| !self.touched_by(p as usize, PATCH_SPAN))
    }
}

/// The permission of SPEC §5 point 7: every `HOP_MIN_OUT` of the step has a
/// rule that admits it. False ⇒ `MinOutPatchNotAllowed`.
pub fn min_out_permitted<I>(rules: I, step: &Step<'_>) -> bool
where
    I: IntoIterator<Item = FloorRule> + Clone,
{
    step.patches()
        .filter(|p| p.source == PatchSource::HopMinOut)
        .all(|p| {
            rules
                .clone()
                .into_iter()
                .any(|r| r.admits_min_out(step.data, p.off, step.patch_offsets()))
        })
}

// ---------------------------------------------------------------------------
// VenueRow (SPEC §12.2)
// ---------------------------------------------------------------------------

/// A row of the config, as values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VenueRow {
    /// All zero = tombstone (or a slot never used).
    pub program_id: [u8; 32],
    /// The discriminant of the router's `VenueId`, pinned.
    pub venue_id: u16,
    pub max_slack_bps: u16,
    /// 0 = `IMPACT` forbidden on this venue.
    pub max_impact_bps: u16,
    pub caps: u8,
    pub n_rules: u8,
    pub rules: [FloorRule; MAX_FLOOR_RULES],
}

impl VenueRow {
    pub fn encode(&self) -> [u8; ROW_LEN] {
        let mut b = [0u8; ROW_LEN];
        b[..32].copy_from_slice(&self.program_id);
        b[32..34].copy_from_slice(&self.venue_id.to_le_bytes());
        b[34..36].copy_from_slice(&self.max_slack_bps.to_le_bytes());
        b[36..38].copy_from_slice(&self.max_impact_bps.to_le_bytes());
        b[ROW_CAPS] = self.caps;
        b[ROW_N_RULES] = self.n_rules;
        for (k, r) in self.rules.iter().enumerate() {
            let at = ROW_RULES + k * RULE_LEN;
            b[at..at + RULE_LEN].copy_from_slice(&r.encode());
        }
        b
    }

    /// Reads the fields; the reserved bytes are checked by [`check_row_form`].
    pub fn decode(b: &[u8; ROW_LEN]) -> VenueRow {
        let mut program_id = [0u8; 32];
        program_id.copy_from_slice(&b[..32]);
        let mut rules = [FloorRule::default(); MAX_FLOOR_RULES];
        for (k, r) in rules.iter_mut().enumerate() {
            if let Some(raw) = ref_at::<RULE_LEN>(b, ROW_RULES + k * RULE_LEN) {
                *r = FloorRule::decode(raw);
            }
        }
        VenueRow {
            program_id,
            venue_id: u16::from_le_bytes([b[32], b[33]]),
            max_slack_bps: u16::from_le_bytes([b[34], b[35]]),
            max_impact_bps: u16::from_le_bytes([b[36], b[37]]),
            caps: b[ROW_CAPS],
            n_rules: b[ROW_N_RULES],
            rules,
        }
    }

    pub fn is_tombstone(&self) -> bool {
        self.program_id == [0u8; 32]
    }

    /// The active rules (`n_rules`, at most 3).
    pub fn active_rules(&self) -> &[FloorRule] {
        let n = (self.n_rules as usize).min(MAX_FLOOR_RULES);
        self.rules.get(..n).unwrap_or(&[])
    }
}

/// The program id of a row for `SET_VENUE` in the config of deploy `own_id`
/// (SPEC §12.4): neither zero nor in the denylist of that deploy
/// ([`is_denylisted_for`]), otherwise `ProgramDenylisted`. Zero IS
/// System, which the SPEC puts in the denylist: the two bans are one, with
/// the error that the SPEC names.
pub fn check_program_id_for(program_id: &[u8; 32], own_id: &[u8; 32]) -> Result<(), SwapError> {
    if is_denylisted_for(program_id, own_id) {
        Err(SwapError::ProgramDenylisted)
    } else {
        Ok(())
    }
}

/// [`check_program_id_for`] on the reference deploy.
pub fn check_program_id(program_id: &[u8; 32]) -> Result<(), SwapError> {
    check_program_id_for(program_id, &PROGRAM_ID)
}

/// The "well-formed row" of `SET_VENUE` (SPEC §12.4), alone: reserved bits at
/// zero (`caps` bit0 and bit3-7, the two trailing bytes, byte 17 of every
/// rule), `n_rules ≤ 3`, rules beyond `n_rules` all zero, `disc_len` in
/// 1..=8, `zero_len ≤ 16`, `max_slack_bps ≤ 10000`, `max_impact_bps ≤ 10000`,
/// a venue number below [`BUILTIN_TAG_BASE`] (from there up the numbers are
/// the builtins' tags in the event, §11.2). All `BadAdminArgs`. It does not look at the program id
/// ([`check_program_id`]); the bytes of `disc` beyond `disc_len` are free: the
/// SPEC does not reserve them, and [`FloorRule::matches`] does not read them.
///
/// Why `max_impact_bps` has a cap: above 10,000 bps the factor
/// `10⁴ − cap` of `impact_ok` saturates at 0 and the predicate no longer
/// constrains anything. A cap that means "no constraint" must not be
/// writable in a row.
pub fn check_row_form(b: &[u8; ROW_LEN]) -> Result<VenueRow, SwapError> {
    let row = VenueRow::decode(b);
    if row.caps & CAP_RESERVED != 0 || b[ROW_RESERVED] != 0 || b[ROW_RESERVED + 1] != 0 {
        return Err(SwapError::BadAdminArgs);
    }
    if row.venue_id >= BUILTIN_TAG_BASE {
        return Err(SwapError::BadAdminArgs);
    }
    if row.max_slack_bps > MAX_SLACK_BPS_CAP || row.max_impact_bps > MAX_SLACK_BPS_CAP {
        return Err(SwapError::BadAdminArgs);
    }
    if row.n_rules as usize > MAX_FLOOR_RULES {
        return Err(SwapError::BadAdminArgs);
    }
    for k in 0..MAX_FLOOR_RULES {
        let at = ROW_RULES + k * RULE_LEN;
        let raw = b.get(at..at + RULE_LEN).ok_or(SwapError::BadAdminArgs)?;
        if k >= row.n_rules as usize {
            if raw.iter().any(|&x| x != 0) {
                return Err(SwapError::BadAdminArgs);
            }
            continue;
        }
        let r = row.rules[k];
        if r.disc_len == 0 || r.disc_len > MAX_DISC_LEN || r.zero_len > MAX_ZERO_LEN {
            return Err(SwapError::BadAdminArgs);
        }
        if raw[RULE_LEN - 1] != 0 {
            return Err(SwapError::BadAdminArgs);
        }
    }
    Ok(row)
}

/// Program id and form of a row for the config of deploy `own_id`, without
/// the config: for whoever proposes a row before signing it (the router, the
/// admin tools). It is NOT the order of `SET_VENUE`, which puts uniqueness
/// and slot between the two: the program uses [`ConfigView::check_set_venue`].
pub fn validate_row_for(b: &[u8; ROW_LEN], own_id: &[u8; 32]) -> Result<VenueRow, SwapError> {
    let mut id = [0u8; 32];
    id.copy_from_slice(&b[..32]);
    check_program_id_for(&id, own_id)?;
    check_row_form(b)
}

/// [`validate_row_for`] on the reference deploy.
pub fn validate_row(b: &[u8; ROW_LEN]) -> Result<VenueRow, SwapError> {
    validate_row_for(b, &PROGRAM_ID)
}

/// The programs that never become a venue (SPEC §12.4), besides the
/// program itself: System, Token, Token-2022, ATA, the four BPF loaders,
/// ComputeBudget, AddressLookupTable, plus Stake, Vote, Config and the two
/// precompiles. A CPI to one of these with the signature of the payer would
/// be a transfer or an authority, not a swap.
///
/// **The program itself is not in the table**: it is the id of the
/// deploy, which the program receives from the runtime and which a compiled
/// table cannot know ([`is_denylisted_for`] compares it separately). ANOTHER
/// deploy of `swap` is not in the denylist: for the config that lists it, it
/// is a venue like any other, and the boxes of the user measure what it does
/// (SPEC §2.1).
///
/// Stake, Vote and Config are a later addition: their accounts have an
/// owner that §6 skips, so they do not enter U, they have no box and the
/// epilogue does not look at them — and `Authorize`/`Withdraw` do not move a
/// lamport of the payer. It is the point where an admin mistake stops
/// halting the machine and starts losing funds.
///
/// It is a `static` and not a `const` on purpose: a `const` is materialized
/// at every use, and the SBF backend unrolled `DENYLIST.iter().any(..)` into
/// a tree of comparisons with 64-bit immediates — 71 `lddw` of 16 bytes each
/// plus the jumps. This way the table sits in memory once (512 B in
/// `.rodata`, 480 without the program itself) and the comparison
/// is a loop: `check_set_venue` goes from 4,744 to
/// 3,152 bytes and the `.so` from 81,104 to 80,040 (INTERMEDIATE
/// measurements: the final ELF is 76,288, after the sha256 gate and the
/// hand-written division; SBF v0 build, platform-tools v1.54. Compiled as
/// SBPFv3 the program is 72,440, then 73,176 with the native balance).
pub static DENYLIST: [[u8; 32]; 15] = [
    SYSTEM_PROGRAM,
    TOKEN_PROGRAM,
    TOKEN_2022_PROGRAM,
    ATA_PROGRAM,
    BPF_LOADER_DEPRECATED,
    BPF_LOADER,
    BPF_LOADER_UPGRADEABLE,
    LOADER_V4,
    COMPUTE_BUDGET_PROGRAM,
    ADDRESS_LOOKUP_TABLE_PROGRAM,
    STAKE_PROGRAM,
    VOTE_PROGRAM,
    CONFIG_PROGRAM,
    ED25519_PROGRAM,
    SECP256K1_PROGRAM,
];

/// The program id is in the denylist of deploy `own_id`
/// (`ProgramDenylisted` for `SET_VENUE`): it is `own_id` itself, or it is in
/// [`DENYLIST`].
///
/// The `black_box` is the half that matters: LLVM knows an immutable
/// `static` at compile time all the same, and without the barrier it rebuilds
/// the tree of immediates from here too (measured: 81,504 bytes, WORSE than
/// the `const`). With the barrier the table is READ, and the loop stays a loop.
///
/// The price is paid by `SET_VENUE` alone: one comparison per row instead of
/// a binary search. No route executes it.
pub fn is_denylisted_for(program_id: &[u8; 32], own_id: &[u8; 32]) -> bool {
    if program_id == own_id {
        return true;
    }
    let table: &[[u8; 32]] = core::hint::black_box(&DENYLIST);
    table.iter().any(|k| k == program_id)
}

/// [`is_denylisted_for`] on the reference deploy.
pub fn is_denylisted(program_id: &[u8; 32]) -> bool {
    is_denylisted_for(program_id, &PROGRAM_ID)
}

// ---------------------------------------------------------------------------
// The views
// ---------------------------------------------------------------------------

/// The read-only config. It is built only on exactly
/// `CONFIG_LEN` bytes, so every field is inside the slice.
#[derive(Debug, Clone, Copy)]
pub struct ConfigView<'a> {
    d: &'a [u8; CONFIG_LEN],
}

impl<'a> ConfigView<'a> {
    /// `None` if `data.len() != CONFIG_LEN` (`BadConfig` for the program).
    pub fn new(data: &'a [u8]) -> Option<Self> {
        Some(ConfigView {
            d: data.try_into().ok()?,
        })
    }
    fn key(&self, off: usize) -> &'a [u8; 32] {
        ref_at(self.d, off).unwrap_or(&[0; 32])
    }
    fn u16(&self, off: usize) -> u16 {
        u16_at(self.d, off).unwrap_or(0)
    }
    pub fn admin(&self) -> &'a [u8; 32] {
        self.key(OFF_ADMIN)
    }
    /// All zero = no proposal.
    pub fn pending_admin(&self) -> &'a [u8; 32] {
        self.key(OFF_PENDING_ADMIN)
    }
    pub fn fee_authority(&self) -> &'a [u8; 32] {
        self.key(OFF_FEE_AUTHORITY)
    }
    pub fn max_fee_bps(&self) -> u16 {
        self.u16(OFF_MAX_FEE_BPS)
    }
    pub fn max_slack_bps(&self) -> u16 {
        self.u16(OFF_MAX_SLACK_BPS)
    }
    pub fn flags(&self) -> u16 {
        self.u16(OFF_FLAGS)
    }
    pub fn paused(&self) -> bool {
        self.flags() & CFG_PAUSED != 0
    }
    pub fn fee_pinned(&self) -> bool {
        self.flags() & CFG_FEE_PINNED != 0
    }
    /// The deploy runs `IX_GUARD` on every `SWAP` unless this flag turns it
    /// off (SPEC §9).
    pub fn ix_guard_off(&self) -> bool {
        self.flags() & CFG_IX_GUARD_OFF != 0
    }
    pub fn n_slots(&self) -> u16 {
        self.u16(OFF_N_SLOTS)
    }
    pub fn t22_denied_ext(&self) -> u64 {
        u64_at(self.d, OFF_T22_DENIED_EXT).unwrap_or(0)
    }
    pub fn layout_version(&self) -> u16 {
        self.u16(OFF_LAYOUT_VERSION)
    }
    /// The bump of the `[b"config"]` PDA of the deploy (since layout 2).
    pub fn config_bump(&self) -> u8 {
        self.d[OFF_CONFIG_BUMP]
    }
    /// The row of the slot, live or not; `None` beyond the 105 slots. Whether
    /// the slot is `< n_slots` is up to the caller (`VenueSlotMismatch`).
    pub fn row(&self, slot: usize) -> Option<VenueRowView<'a>> {
        if slot >= N_SLOTS_MAX {
            return None;
        }
        let d: &'a [u8; ROW_LEN] = ref_at(self.d, OFF_ROWS + slot * ROW_LEN)?;
        Some(VenueRowView { d })
    }
    /// The live slot (`< n_slots`, not a tombstone) with that program id.
    pub fn slot_of(&self, program_id: &[u8; 32]) -> Option<usize> {
        let n = (self.n_slots() as usize).min(N_SLOTS_MAX);
        (0..n).find(|&s| match self.row(s) {
            Some(r) => !r.is_tombstone() && r.program_id() == program_id,
            None => false,
        })
    }
    pub fn bytes(&self) -> &'a [u8; CONFIG_LEN] {
        self.d
    }

    /// `SET_VENUE` against this config, of deploy `own_id`, after
    /// `Unauthorized`, in the order of SPEC §12.4: program id
    /// ([`check_program_id_for`], `ProgramDenylisted`);
    /// not already in ANOTHER live slot, nor its `venue_id` (`BadAdminArgs`);
    /// the slot: `== n_slots`
    /// is an addition (`n_slots < 105`, otherwise `VenueListFull`), `<
    /// n_slots` an update (live row, otherwise `VenueTombstoned`, and
    /// same program id, immutable, otherwise `BadAdminArgs`; the `venue_id`
    /// may change, to one no other live row holds), `> n_slots`
    /// `BadAdminArgs`; finally the form ([`check_row_form`], `BadAdminArgs`).
    /// A tombstone holds no id: a venue removed and written again in a new
    /// slot keeps its number.
    /// The caller writes the row and, for an addition, `n_slots + 1`.
    pub fn check_set_venue(
        &self,
        slot: u8,
        row: &[u8; ROW_LEN],
        own_id: &[u8; 32],
    ) -> Result<VenueRow, SwapError> {
        let mut id = [0u8; 32];
        id.copy_from_slice(&row[..32]);
        check_program_id_for(&id, own_id)?;
        let venue_id = u16::from_le_bytes([row[ROW_VENUE_ID], row[ROW_VENUE_ID + 1]]);
        let n = (self.n_slots() as usize).min(N_SLOTS_MAX);
        let slot = slot as usize;
        let taken = (0..n).any(|s| {
            s != slot
                && match self.row(s) {
                    Some(r) => {
                        !r.is_tombstone() && (r.program_id() == &id || r.venue_id() == venue_id)
                    }
                    None => false,
                }
        });
        if taken {
            return Err(SwapError::BadAdminArgs);
        }
        if slot == n {
            if n >= N_SLOTS_MAX {
                return Err(SwapError::VenueListFull);
            }
        } else if slot < n {
            let cur = self.row(slot).ok_or(SwapError::BadAdminArgs)?;
            if cur.is_tombstone() {
                return Err(SwapError::VenueTombstoned);
            }
            if cur.program_id() != &id {
                return Err(SwapError::BadAdminArgs);
            }
        } else {
            return Err(SwapError::BadAdminArgs);
        }
        check_row_form(row)
    }
}

/// A row of the config, in place.
#[derive(Debug, Clone, Copy)]
pub struct VenueRowView<'a> {
    d: &'a [u8; ROW_LEN],
}

impl<'a> VenueRowView<'a> {
    pub fn program_id(&self) -> &'a [u8; 32] {
        ref_at(self.d, ROW_PROGRAM_ID).unwrap_or(&[0; 32])
    }
    pub fn is_tombstone(&self) -> bool {
        self.program_id() == &[0u8; 32]
    }
    pub fn venue_id(&self) -> u16 {
        u16_at(self.d, ROW_VENUE_ID).unwrap_or(0)
    }
    pub fn max_slack_bps(&self) -> u16 {
        u16_at(self.d, ROW_MAX_SLACK_BPS).unwrap_or(0)
    }
    pub fn max_impact_bps(&self) -> u16 {
        u16_at(self.d, ROW_MAX_IMPACT_BPS).unwrap_or(0)
    }
    pub fn caps(&self) -> u8 {
        self.d[ROW_CAPS]
    }
    pub fn n_rules(&self) -> u8 {
        self.d[ROW_N_RULES]
    }
    /// Rule `k` (active or not); `None` beyond the 3.
    pub fn rule(&self, k: usize) -> Option<FloorRule> {
        if k >= MAX_FLOOR_RULES {
            return None;
        }
        ref_at::<RULE_LEN>(self.d, ROW_RULES + k * RULE_LEN).map(FloorRule::decode)
    }
    /// The active rules: the first `min(n_rules, 3)`.
    pub fn rules(&self) -> impl Iterator<Item = FloorRule> + Clone + 'a {
        let view = *self;
        let n = (self.n_rules() as usize).min(MAX_FLOOR_RULES);
        (0..n).filter_map(move |k| view.rule(k))
    }
    pub fn to_row(&self) -> VenueRow {
        VenueRow::decode(self.d)
    }
    pub fn bytes(&self) -> &'a [u8; ROW_LEN] {
        self.d
    }
}

/// The writable config, for the admin instructions.
#[derive(Debug)]
pub struct ConfigMut<'a> {
    d: &'a mut [u8; CONFIG_LEN],
}

impl<'a> ConfigMut<'a> {
    pub fn new(data: &'a mut [u8]) -> Option<Self> {
        Some(ConfigMut {
            d: data.try_into().ok()?,
        })
    }
    pub fn view(&self) -> ConfigView<'_> {
        ConfigView { d: self.d }
    }
    /// `INIT_CONFIG`: `admin = signer`, `layout_version` =
    /// [`CONFIG_LAYOUT_VERSION`], the canonical bump of the config PDA of the
    /// deploy at [`OFF_CONFIG_BUMP`], everything else zero; the parameters are
    /// written by [`set_params`](Self::set_params).
    pub fn init(&mut self, admin: &[u8; 32], config_bump: u8) {
        self.d.fill(0);
        put(self.d, OFF_ADMIN, admin);
        put(
            self.d,
            OFF_LAYOUT_VERSION,
            &CONFIG_LAYOUT_VERSION.to_le_bytes(),
        );
        self.d[OFF_CONFIG_BUMP] = config_bump;
    }
    pub fn set_admin(&mut self, admin: &[u8; 32]) {
        put(self.d, OFF_ADMIN, admin);
    }
    pub fn set_pending_admin(&mut self, pending: &[u8; 32]) {
        put(self.d, OFF_PENDING_ADMIN, pending);
    }
    pub fn set_params(&mut self, p: &crate::admin::Params) {
        put(self.d, OFF_FEE_AUTHORITY, &p.fee_authority);
        put(self.d, OFF_MAX_FEE_BPS, &p.max_fee_bps.to_le_bytes());
        put(self.d, OFF_MAX_SLACK_BPS, &p.max_slack_bps.to_le_bytes());
        put(self.d, OFF_FLAGS, &p.flags.to_le_bytes());
        put(self.d, OFF_T22_DENIED_EXT, &p.t22_denied_ext.to_le_bytes());
    }
    /// `SET_PARAMS`: the parameters, but the pause, which stays as it is.
    pub fn update_params(&mut self, p: &crate::admin::Params) {
        let paused = self.view().flags() & CFG_PAUSED;
        self.set_params(p);
        put(
            self.d,
            OFF_FLAGS,
            &((p.flags & !CFG_PAUSED) | paused).to_le_bytes(),
        );
    }
    /// `SET_PAUSE`: the pause flag, and no other bit of the config.
    pub fn set_paused(&mut self, paused: bool) {
        let flags = self.view().flags();
        let flags = if paused {
            flags | CFG_PAUSED
        } else {
            flags & !CFG_PAUSED
        };
        put(self.d, OFF_FLAGS, &flags.to_le_bytes());
    }
    pub fn set_n_slots(&mut self, n: u16) {
        put(self.d, OFF_N_SLOTS, &n.to_le_bytes());
    }
    /// Writes the row; `false` beyond the 105 slots.
    pub fn set_row(&mut self, slot: usize, row: &[u8; ROW_LEN]) -> bool {
        slot < N_SLOTS_MAX && put(self.d, OFF_ROWS + slot * ROW_LEN, row)
    }
    /// Zeroes the row (`TOMBSTONE_VENUE`); `false` beyond the 105 slots.
    pub fn tombstone(&mut self, slot: usize) -> bool {
        self.set_row(slot, &[0u8; ROW_LEN])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(disc: &[u8], min_off: u16) -> FloorRule {
        let mut d = [0u8; 8];
        d[..disc.len()].copy_from_slice(disc);
        FloorRule {
            disc_len: disc.len() as u8,
            disc: d,
            data_len: 0,
            mode_off: MODE_NONE,
            mode_val: 0,
            zero_off: 0,
            zero_len: 0,
            min_off,
        }
    }

    fn venue(n_rules: u8) -> VenueRow {
        let mut r = VenueRow {
            program_id: [7; 32],
            venue_id: 3,
            max_slack_bps: 50,
            max_impact_bps: 0,
            caps: CAP_EXACT_OUT_PINNED,
            n_rules,
            rules: [FloorRule::default(); 3],
        };
        for k in 0..n_rules as usize {
            r.rules[k] = rule(&[k as u8 + 1; 8], 16);
        }
        r
    }

    #[test]
    fn the_layout_is_the_spec() {
        assert_eq!(CONFIG_LEN, 10_208);
        // In a `const` block: the two terms are constants, so the
        // check happens at compile time and clippy does not read it as
        // an always-true assertion (assertions_on_constants).
        const { assert!(CONFIG_LEN <= MAX_ACCOUNT_GROWTH, "a single INIT_CONFIG") };
        // Layout 2: the config bump in the first of the 14 bytes that layout
        // 1 reserved, the length does not move.
        assert_eq!(CONFIG_LAYOUT_VERSION, 2);
        assert_eq!(
            (OFF_LAYOUT_VERSION, OFF_CONFIG_BUMP, OFF_RESERVED),
            (112, 114, 115)
        );
        assert_eq!(OFF_ROWS, 128);
        assert_eq!(ROW_LEN, 96);
        assert_eq!(ROW_RULES + 3 * RULE_LEN, 94);
        assert_eq!(CANONICAL_T22_DENIED, 0x4240);
        let r = venue(3);
        let b = r.encode();
        assert_eq!(&b[..32], &[7; 32]);
        assert_eq!(b[32..34], [3, 0]);
        assert_eq!(b[34..36], [50, 0]);
        assert_eq!(b[38], CAP_EXACT_OUT_PINNED);
        assert_eq!(b[39], 3);
        assert_eq!(b[40], 8, "disc_len of the first rule");
        assert_eq!(b[40 + 15..40 + 17], [16, 0], "min_off");
        assert_eq!(VenueRow::decode(&b), r);
        assert_eq!(validate_row(&b), Ok(r));
    }

    #[test]
    fn a_rule_matches_by_disc_len_mode_and_zero() {
        let mut r = rule(&[0xAA, 0xBB], 9);
        let mut d = [0u8; 24];
        d[0] = 0xAA;
        d[1] = 0xBB;
        assert!(r.matches(&d));
        assert!(!r.matches(&d[..1]), "a byte of the disc is missing");
        r.data_len = 24;
        assert!(r.matches(&d));
        assert!(!r.matches(&d[..23]));
        r.mode_off = 20;
        r.mode_val = 1;
        assert!(!r.matches(&d));
        d[20] = 1;
        assert!(r.matches(&d));
        r.zero_off = 10;
        r.zero_len = 8;
        assert!(r.matches(&d));
        d[17] = 5;
        assert!(!r.matches(&d));
        d[17] = 0;
        r.zero_off = 20;
        assert!(
            !r.matches(&d),
            "the zero zone covers the mode byte, which is 1"
        );
        r.zero_off = 23;
        r.zero_len = 2;
        assert!(!r.matches(&d), "the zone runs past the data");
        let bad = FloorRule {
            disc_len: 0,
            ..rule(&[1], 0)
        };
        assert!(!bad.matches(&d));
    }

    #[test]
    fn a_patch_on_what_the_rule_reads_revokes_the_permission() {
        let mut r = rule(&[1, 2, 3, 4, 5, 6, 7, 8], 16);
        r.mode_off = 40;
        r.mode_val = 1;
        r.zero_off = 30;
        r.zero_len = 4;
        let mut d = [0u8; 48];
        d[..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        d[40] = 1;
        assert!(r.admits_min_out(&d, 16, [8u16, 16]));
        assert!(!r.admits_min_out(&d, 24, [8u16, 24]), "different min_off");
        assert!(!r.admits_min_out(&d, 16, [16u16, 1]), "a patch on the disc");
        assert!(!r.admits_min_out(&d, 16, [16u16, 33]), "on the mode byte");
        assert!(!r.admits_min_out(&d, 16, [16u16, 23]), "on the zero zone");
        assert!(
            r.admits_min_out(&d, 16, [16u16, 22]),
            "22..30 does not touch 30..34"
        );
        assert_eq!(r.reads(), [(0, 8), (40, 41), (30, 34)]);
    }

    #[test]
    fn min_out_needs_a_rule_per_hop_min_out_patch() {
        use crate::encode::SwapBuilder;
        use crate::wire::{AcctMeta, Patch, SwapView};
        // An Orca-style blob: 8 B disc, mode at 40, min-out at 16, amount at 8.
        let mut data = std::vec![0u8; 48];
        data[..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        data[40] = 1;
        let mut b = SwapBuilder::new(1, 1);
        let m = |ix| AcctMeta::new(ix, true, false);
        b.venue_step(0, 2, 3, 9, &[m(2), m(3)], &data)
            .patch(Patch::running_in(8, 0))
            .patch(Patch::hop_min_out(16, 0));
        // No claim: what matters here is point 1, not the coverage.
        let w = b.encode_unchecked();
        let v = SwapView::parse(&w, 64).unwrap();
        let s = v.step(0).unwrap();
        let mut r = rule(&[1, 2, 3, 4, 5, 6, 7, 8], 16);
        r.mode_off = 40;
        r.mode_val = 1;
        assert!(min_out_permitted([r], &s));
        assert!(!min_out_permitted(
            [rule(&[1, 2, 3, 4, 5, 6, 7, 8], 24)],
            &s
        ));
        assert!(!min_out_permitted(core::iter::empty::<FloorRule>(), &s));
        // Another instruction of the same venue (different disc): denied.
        assert!(!min_out_permitted([rule(&[9; 8], 16)], &s));
        // No HOP_MIN_OUT: nothing to permit.
        let mut b = SwapBuilder::new(1, 1);
        b.venue_step(0, 2, 3, 9, &[m(2), m(3)], &data)
            .patch(Patch::running_in(8, 0));
        let w = b.encode_unchecked();
        let v = SwapView::parse(&w, 64).unwrap();
        assert!(min_out_permitted(
            core::iter::empty::<FloorRule>(),
            &v.step(0).unwrap()
        ));
        // From the config row, in place.
        let mut row = venue(1);
        row.rules[0] = r;
        let enc = row.encode();
        let view = VenueRowView { d: &enc };
        assert!(min_out_permitted(view.rules(), &s));
    }

    #[test]
    fn validate_row_names_every_rule() {
        let good = venue(2).encode();
        assert!(validate_row(&good).is_ok());
        let bad = |f: &dyn Fn(&mut [u8; ROW_LEN])| {
            let mut b = good;
            f(&mut b);
            validate_row(&b)
        };
        let e = Err(SwapError::BadAdminArgs);
        let denied = Err(SwapError::ProgramDenylisted);
        // Zero IS System: the SPEC denies it as denylist, not as form.
        assert_eq!(bad(&|b| b[..32].fill(0)), denied, "zero");
        for k in DENYLIST {
            assert_eq!(bad(&|b| b[..32].copy_from_slice(&k)), denied);
            assert_eq!(check_program_id(&k), Err(SwapError::ProgramDenylisted));
        }
        assert_eq!(check_program_id(&[7; 32]), Ok(()));
        // The form alone does not look at the program id.
        let mut zero = good;
        zero[..32].fill(0);
        assert!(check_row_form(&zero).is_ok());
        assert_eq!(bad(&|b| b[38] |= 1), e, "caps bit0");
        assert_eq!(bad(&|b| b[38] |= 1 << 3), e, "caps bit3");
        assert_eq!(bad(&|b| b[94] = 1), e, "reserved tail");
        assert_eq!(bad(&|b| b[95] = 1), e, "reserved tail");
        assert_eq!(
            bad(&|b| b[34..36].copy_from_slice(&10_001u16.to_le_bytes())),
            e
        );
        assert_eq!(bad(&|b| b[39] = 4), e, "n_rules");
        assert_eq!(bad(&|b| b[40 + 2 * 18 + 5] = 1), e, "rule beyond n_rules");
        assert_eq!(bad(&|b| b[40] = 0), e, "disc_len 0");
        assert_eq!(bad(&|b| b[40] = 9), e, "disc_len 9");
        assert_eq!(bad(&|b| b[40 + 14] = 17), e, "zero_len 17");
        assert_eq!(bad(&|b| b[40 + 17] = 1), e, "byte 17 of the rule");
        // disc_len 2: bytes 2..8 of the disc are not reserved (the SPEC does
        // not say so) and the rule does not read them.
        let two = bad(&|b| b[40] = 2).unwrap();
        assert_eq!(two.rules[0].disc_len, 2);
        let mut d = [0u8; 16];
        d[..2].copy_from_slice(&two.rules[0].disc[..2]);
        assert!(two.rules[0].matches(&d));
        let mut max = good;
        max[34..36].copy_from_slice(&10_000u16.to_le_bytes());
        assert!(validate_row(&max).is_ok());
    }

    #[test]
    fn set_venue_checks_in_the_spec_order() {
        let mut buf = std::vec![0u8; CONFIG_LEN];
        let mut c = ConfigMut::new(&mut buf).unwrap();
        c.init(&[1; 32], 254);
        // Slot 0 live with program id [7; 32], slot 1 a tombstone ([8; 32] was there).
        assert!(c.set_row(0, &venue(1).encode()));
        c.set_n_slots(2);
        let view = ConfigView::new(&buf).unwrap();
        // Each program its own venue number, unless a test says otherwise.
        let row = |id: u8, n_rules: u8| {
            let mut r = venue(n_rules);
            r.program_id = [id; 32];
            r.venue_id = id.into();
            r.encode()
        };
        let numbered = |id: u8, venue_id: u16| {
            let mut b = row(id, 1);
            b[ROW_VENUE_ID..ROW_VENUE_ID + 2].copy_from_slice(&venue_id.to_le_bytes());
            b
        };
        let malformed = |id: u8| {
            let mut b = row(id, 1);
            b[94] = 1;
            b
        };
        // The config of an arbitrary deploy: `[0x42; 32]`.
        const OWN: [u8; 32] = [0x42; 32];
        let set = |slot: u8, b: &[u8; ROW_LEN]| view.check_set_venue(slot, b, &OWN).map(|_| ());
        use SwapError::*;
        // Addition: slot == n_slots.
        assert_eq!(set(2, &row(9, 1)), Ok(()));
        assert_eq!(set(2, &malformed(9)), Err(BadAdminArgs));
        assert_eq!(set(3, &row(9, 1)), Err(BadAdminArgs), "slot > n_slots");
        // Update of slot 0: the same id yes, another one no.
        assert_eq!(set(0, &row(7, 2)), Ok(()));
        assert_eq!(set(0, &row(9, 1)), Err(BadAdminArgs), "immutable id");
        // Slot 1 is a tombstone.
        assert_eq!(set(1, &row(9, 1)), Err(VenueTombstoned));
        assert_eq!(
            set(1, &malformed(9)),
            Err(VenueTombstoned),
            "the slot before the form"
        );
        // An id already live in ANOTHER slot.
        assert_eq!(set(2, &row(7, 1)), Err(BadAdminArgs));
        // A venue number is unique among the live rows: slot 0 holds 3.
        assert_eq!(set(2, &numbered(9, 3)), Err(BadAdminArgs), "number taken");
        assert_eq!(set(2, &numbered(9, 4)), Ok(()));
        // But the admin may change it: the live row's own number, or a free one.
        assert_eq!(set(0, &numbered(7, 3)), Ok(()), "its own number");
        assert_eq!(set(0, &numbered(7, 11)), Ok(()), "a new number");
        // A tombstone holds no number: slot 1's is free to take.
        assert_eq!(set(2, &numbered(9, 0)), Ok(()));
        // The denylist before everything: before the slot and the form too.
        let mut sys = malformed(0);
        sys[..32].copy_from_slice(&SYSTEM_PROGRAM);
        assert_eq!(set(1, &sys), Err(ProgramDenylisted));
        let mut tok = row(0, 1);
        tok[..32].copy_from_slice(&TOKEN_PROGRAM);
        assert_eq!(set(3, &tok), Err(ProgramDenylisted));
        // The program itself is the id of the DEPLOY: the one of this config yes,
        // the reference deploy (another deploy, for this config) no.
        let mut me = row(0, 1);
        me[..32].copy_from_slice(&OWN);
        assert_eq!(set(2, &me), Err(ProgramDenylisted));
        let mut reference = row(0, 1);
        reference[..32].copy_from_slice(&PROGRAM_ID);
        assert_eq!(set(2, &reference), Ok(()));
        assert_eq!(
            view.check_set_venue(2, &reference, &PROGRAM_ID).map(|_| ()),
            Err(ProgramDenylisted),
            "in the reference config the program itself is PROGRAM_ID"
        );
        // Full list: 105 slots.
        let mut c = ConfigMut::new(&mut buf).unwrap();
        c.set_n_slots(N_SLOTS_MAX as u16);
        let full = ConfigView::new(&buf).unwrap();
        assert_eq!(
            full.check_set_venue(N_SLOTS_MAX as u8, &malformed(9), &OWN)
                .map(|_| ()),
            Err(VenueListFull),
            "the slot before the form"
        );
        let mut den = malformed(0);
        den[..32].copy_from_slice(&ATA_PROGRAM);
        assert_eq!(
            full.check_set_venue(N_SLOTS_MAX as u8, &den, &OWN)
                .map(|_| ()),
            Err(ProgramDenylisted),
            "the denylist before the full list"
        );
        assert_eq!(
            full.check_set_venue(N_SLOTS_MAX as u8, &row(7, 1), &OWN)
                .map(|_| ()),
            Err(BadAdminArgs),
            "uniqueness before the full list"
        );
    }

    #[test]
    fn the_denylist_is_the_spec() {
        for k in &DENYLIST {
            assert!(is_denylisted(k));
        }
        // Stake, Vote and Config have an owner that §6 skips: their accounts
        // never enter U, so an `Authorize` with the signature of the payer
        // would be seen neither by a box nor by the epilogue. Named one by
        // one, so that nobody removes them by oversight.
        for k in [
            STAKE_PROGRAM,
            VOTE_PROGRAM,
            CONFIG_PROGRAM,
            ED25519_PROGRAM,
            SECP256K1_PROGRAM,
        ] {
            assert!(is_denylisted(&k));
            assert_eq!(
                check_program_id(&k),
                Err(SwapError::ProgramDenylisted),
                "a row with this program id cannot be written"
            );
        }
        // Fifteen compiled-in programs, plus the program itself: the id of
        // the deploy, compared separately.
        assert_eq!(DENYLIST.len(), 15);
        assert!(!DENYLIST.contains(&PROGRAM_ID));
        assert!(
            is_denylisted(&PROGRAM_ID),
            "the reference deploy denies itself"
        );
        let other = [0x42u8; 32];
        assert!(
            is_denylisted_for(&other, &other),
            "every deploy denies itself"
        );
        assert!(
            !is_denylisted_for(&PROGRAM_ID, &other),
            "another deploy of swap is not in the denylist"
        );
        for k in &DENYLIST {
            assert!(is_denylisted_for(k, &other));
        }
        assert_eq!(
            check_program_id_for(&other, &other),
            Err(SwapError::ProgramDenylisted)
        );
        assert!(!is_denylisted(&[7; 32]));
        assert!(!is_denylisted(&WSOL_MINT));
        assert!(!is_denylisted(&SYSVAR_INSTRUCTIONS));
    }

    /// A `cap_bps` above 10,000 makes the factor of `impact_ok` saturate
    /// at 0: the predicate would always pass. The row cannot carry it.
    #[test]
    fn a_row_cannot_carry_an_impact_cap_above_ten_thousand() {
        let mut row = venue(1);
        row.max_impact_bps = MAX_SLACK_BPS_CAP;
        assert!(check_row_form(&row.encode()).is_ok(), "10,000 is the edge");
        for bad in [MAX_SLACK_BPS_CAP + 1, 20_000, u16::MAX] {
            row.max_impact_bps = bad;
            assert_eq!(
                check_row_form(&row.encode()),
                Err(SwapError::BadAdminArgs),
                "max_impact_bps {bad}"
            );
        }
    }

    /// From `0xFF00` up the numbers are the builtins' tags in the event
    /// (`event::builtin_tag`): a venue's leg numbered so would read as a
    /// builtin's. The row cannot carry one, in a new slot or an update.
    #[test]
    fn a_venue_number_cannot_be_a_builtin_tag() {
        let mut row = venue(1);
        row.venue_id = BUILTIN_TAG_BASE - 1;
        assert!(check_row_form(&row.encode()).is_ok(), "0xFEFF is the edge");
        for bad in [
            BUILTIN_TAG_BASE,
            crate::event::builtin_tag(crate::wire::BuiltinKind::UnwrapWsol),
            crate::event::builtin_tag(crate::wire::BuiltinKind::WrapSol),
            u16::MAX,
        ] {
            row.venue_id = bad;
            assert_eq!(
                check_row_form(&row.encode()),
                Err(SwapError::BadAdminArgs),
                "venue number {bad:#06x}"
            );
        }
        let mut buf = std::vec![0u8; CONFIG_LEN];
        let mut c = ConfigMut::new(&mut buf).unwrap();
        c.init(&[1; 32], 254);
        assert!(c.set_row(0, &venue(1).encode()));
        c.set_n_slots(1);
        let view = ConfigView::new(&buf).unwrap();
        row.venue_id = BUILTIN_TAG_BASE;
        for slot in [0, 1] {
            assert_eq!(
                view.check_set_venue(slot, &row.encode(), &PROGRAM_ID),
                Err(SwapError::BadAdminArgs),
                "slot {slot}"
            );
        }
    }

    /// A pause touches only the pause: `SET_PAUSE` flips one bit, and
    /// `SET_PARAMS` writes everything but that bit.
    #[test]
    fn the_pause_and_the_parameters_touch_only_their_own_bytes() {
        let mut buf = std::vec![0u8; CONFIG_LEN];
        let mut c = ConfigMut::new(&mut buf).unwrap();
        c.init(&[1; 32], 254);
        let p = crate::admin::Params {
            fee_authority: [5; 32],
            max_fee_bps: 30,
            max_slack_bps: 500,
            flags: CFG_FEE_PINNED | CFG_IX_GUARD_OFF,
            t22_denied_ext: CANONICAL_T22_DENIED,
        };
        c.set_params(&p);
        assert!(c.set_row(0, &venue(1).encode()));
        c.set_n_slots(1);
        let before = buf.clone();
        let mut c = ConfigMut::new(&mut buf).unwrap();
        c.set_paused(true);
        let paused = buf.clone();
        let changed: std::vec::Vec<usize> = (0..CONFIG_LEN)
            .filter(|&i| before[i] != paused[i])
            .collect();
        assert_eq!(changed, [OFF_FLAGS], "one byte");
        assert_eq!(paused[OFF_FLAGS] ^ before[OFF_FLAGS], CFG_PAUSED as u8);
        let v = ConfigView::new(&paused).unwrap();
        assert!(v.paused() && v.fee_pinned() && v.ix_guard_off());
        assert_eq!(v.t22_denied_ext(), CANONICAL_T22_DENIED);
        // Pausing twice is no change; resuming gives back the bytes.
        let mut c = ConfigMut::new(&mut buf).unwrap();
        c.set_paused(true);
        assert_eq!(buf, paused);
        let mut c = ConfigMut::new(&mut buf).unwrap();
        c.set_paused(false);
        assert_eq!(buf, before);
        // New parameters keep the pause they find, either way.
        let q = crate::admin::Params {
            flags: 0,
            max_fee_bps: 10,
            ..p
        };
        for paused in [true, false] {
            let mut c = ConfigMut::new(&mut buf).unwrap();
            c.set_paused(paused);
            c.update_params(&q);
            let v = ConfigView::new(&buf).unwrap();
            assert_eq!(v.paused(), paused);
            assert!(!v.fee_pinned() && !v.ix_guard_off());
            assert_eq!(v.max_fee_bps(), 10);
        }
    }

    #[test]
    fn config_view_and_mut_agree() {
        let mut buf = std::vec![0xEEu8; CONFIG_LEN];
        assert!(ConfigView::new(&buf[1..]).is_none());
        let mut c = ConfigMut::new(&mut buf).unwrap();
        c.init(&[1; 32], 251);
        c.set_params(&crate::admin::Params {
            fee_authority: [2; 32],
            max_fee_bps: 100,
            max_slack_bps: 300,
            flags: CFG_FEE_PINNED,
            t22_denied_ext: CANONICAL_T22_DENIED,
        });
        c.set_pending_admin(&[3; 32]);
        let row = venue(1).encode();
        assert!(c.set_row(0, &row));
        assert!(!c.set_row(N_SLOTS_MAX, &row));
        c.set_n_slots(1);
        let v = ConfigView::new(&buf).unwrap();
        assert_eq!(v.admin(), &[1; 32]);
        assert_eq!(v.pending_admin(), &[3; 32]);
        assert_eq!(v.fee_authority(), &[2; 32]);
        assert_eq!(v.max_fee_bps(), 100);
        assert_eq!(v.max_slack_bps(), 300);
        assert!(v.fee_pinned() && !v.paused());
        assert_eq!(v.t22_denied_ext(), CANONICAL_T22_DENIED);
        assert_eq!(v.layout_version(), 2);
        assert_eq!(v.config_bump(), 251);
        assert_eq!(v.n_slots(), 1);
        assert_eq!(buf[114], 251, "the bump at OFF_CONFIG_BUMP");
        assert!(buf[115..128].iter().all(|&b| b == 0), "reserved are zero");
        let r = v.row(0).unwrap();
        assert_eq!(r.to_row(), venue(1));
        assert_eq!(r.rules().count(), 1);
        assert_eq!(v.slot_of(&[7; 32]), Some(0));
        assert!(v.row(N_SLOTS_MAX).is_none());
        assert!(v.row(1).unwrap().is_tombstone());
        let mut c = ConfigMut::new(&mut buf).unwrap();
        assert!(c.tombstone(0));
        let v = ConfigView::new(&buf).unwrap();
        assert_eq!(v.slot_of(&[7; 32]), None);
    }
}
