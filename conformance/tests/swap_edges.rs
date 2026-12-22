//! **Eight edges of the `swap` program** and how it holds them. Each test
//! is one edge, run on the executable the source builds and the test-only
//! venue, on a scene of its own: it holds what the program does, or, for
//! the one left as a design, what the wallet is told of it.
//!
//! 1. A multisig of the Token program, whose bytes anyone chooses through
//!    the signers' addresses, laid out as a token account of the payer's,
//!    is not taken for one (SPEC §6, §19 rule 4).
//! 2. A venue holding the payer's signature moves a token account the
//!    payer is only the delegate of: the boxes cover the accounts the payer
//!    owns, and `describe` says so (SPEC §6).
//! 3. A row's venue number cannot be a builtin's tag in the event (SPEC
//!    §12.2, §19 rule 5).
//! 4. With the guard on by the config's default, `describe` says so, and
//!    the program runs it.
//! 5. Two venues of one `JIT` group, each run on its share, land the
//!    split the program priced (SPEC §4.6.1).
//! 6. A candidate of a group that takes past its share is refused by the
//!    source's box.
//! 7. A candidate that pays less than its share, with no minimum of its
//!    own, is refused by the group's rate, held on what the candidates
//!    took and paid together (SPEC §10).
//! 8. The program checks the accounts of a group's reads as SPEC §4.6.1
//!    says: a reserve term and kernel 3's two reads among the candidate's
//!    metas, and kernel 3's other reads and kernel 4's anywhere among the
//!    instruction's accounts.
//!
//! Beside them, each public module's row is held to the row the reference
//! deploy's config holds for its program, as recorded in the swap deploy's
//! case.

use std::collections::BTreeMap;

use dad_conformance::bench::Bench;
use dad_conformance::case::{Case, ClockAt, Program, Recorded};
use dad_conformance::proof::{cases_dir, programs_dir};
use dad_conformance::prove::unhex;
use dad_conformance::route::SWAP_CASE;
use dad_token::address::{INSTRUCTIONS_SYSVAR, SYSTEM_PROGRAM, TOKEN_PROGRAM};
use dad_token::pda;
use dad_tx::{ix, wire};
use dad_wire::admin::{encode_set_venue, Params};
use dad_wire::config::{ConfigMut, FloorRule, VenueRow, CANONICAL_T22_DENIED, CONFIG_LEN};
use dad_wire::consts;
use dad_wire::describe::describe;
use dad_wire::encode::SwapBuilder;
use dad_wire::event::{builtin_tag, EventView};
use dad_wire::wire::{
    AcctMeta, BuiltinKind, Claim, JitBins, JitSpec, JitTerm, Patch, Pred, SwapView,
};
use dad_wire::SwapError;
use litesvm::LiteSVM;
use solana_address::Address;
use solana_instruction::{AccountMeta, Instruction};
use solana_transaction::versioned::VersionedTransaction;

const STUB_SHA256: &str = "6722afb62ac86c1f236eeb0dc762e70aeab4c26422006dec7606dc04ad05491d";
const STUB_LEN: usize = 28_648;

const SWAP: Address = Address::new_from_array(consts::PROGRAM_ID);
const CONFIG: Address = Address::new_from_array(consts::CONFIG_PDA);
const STUB: Address = Address::new_from_array([0x57; 32]);
const STUB_VENUE_ID: u16 = 0x7E57;
const PAYER: Address = Address::new_from_array([0xda; 32]);
const ADMIN: Address = Address::new_from_array([0xad; 32]);
const FEE_AUTHORITY: Address = Address::new_from_array([0xfe; 32]);
const CAROL: Address = Address::new_from_array([0xca; 32]);
const MALLORY: Address = Address::new_from_array([0x66; 32]);
const MINT_A: Address = Address::new_from_array([0x10; 32]);
const MINT_B: Address = Address::new_from_array([0x11; 32]);
const ALT_A: Address = Address::new_from_array([0xa1; 32]);
const CAROL_A: Address = Address::new_from_array([0xc1; 32]);
const MALLORY_A: Address = Address::new_from_array([0x61; 32]);
const MALLORY_B: Address = Address::new_from_array([0x62; 32]);
const VAULT_IN: Address = Address::new_from_array([0x71; 32]);
const VAULT_OUT: Address = Address::new_from_array([0x72; 32]);
const MSIG: Address = Address::new_from_array([0x3e; 32]);
/// The stub loaded at a second id, with a row and a pool of its own: the
/// second candidate of a group.
const STUB2: Address = Address::new_from_array([0x58; 32]);
const VAULT_IN2: Address = Address::new_from_array([0x73; 32]);
const VAULT_OUT2: Address = Address::new_from_array([0x74; 32]);

const A_IN: u64 = 1_000_000;
const LIQ: u64 = 1_000_000_000_000;
/// Each pool of a group holds this much of either side: shallow enough
/// that the input is shared between the two.
const GROUP_LIQ: u64 = 10_000_000;
const DELEGATED: u64 = 7_000_000;
const SLOT: u64 = 448_000_000;
const NOW: i64 = 1_789_700_000;
const RENT_A_BYTE: u64 = 6_960;
const MULTISIG_LEN: usize = 355;

/// The instruction's accounts, by index.
const I_PAYER: u8 = 0;
const I_STUB: u8 = 2;
const I_POOL: u8 = 3;
const I_TOKEN: u8 = 4;
const I_SYSTEM: u8 = 5;
const I_MINT_A: u8 = 7;
const I_MINT_B: u8 = 8;
const I_ATA_A: u8 = 9;
const I_ATA_B: u8 = 10;
const I_VIN: u8 = 11;
const I_VOUT: u8 = 12;
const I_CAROL_A: u8 = 13;
const I_MALLORY_A: u8 = 14;
const I_MSIG: u8 = 15;
const I_ALT_A: u8 = 16;
/// A group's scene adds the second stub's accounts after the 18 above.
const I_STUB2: u8 = 18;
const I_POOL2: u8 = 19;
const I_VIN2: u8 = 20;
const I_VOUT2: u8 = 21;

/// The stub's variants and its error for the minimum (program/stub-venue).
const HONEST: u8 = 0;
const GIVE_LESS: u8 = 1;
const CONSUME_MORE: u8 = 2;
const REENTER: u8 = 5;

const fn rent(len: usize) -> u64 {
    (128 + len as u64) * RENT_A_BYTE
}

fn owned(owner: Address, data: Vec<u8>) -> Recorded {
    Recorded {
        owner,
        lamports: rent(data.len()),
        data,
    }
}

fn mint(freeze: &Address) -> Recorded {
    let mut d = vec![0u8; 82];
    d[44] = 6;
    d[45] = 1;
    d[46..50].copy_from_slice(&1u32.to_le_bytes());
    d[50..82].copy_from_slice(freeze.as_ref());
    owned(TOKEN_PROGRAM, d)
}

fn token_account(mint: &Address, owner: &Address, amount: u64) -> Vec<u8> {
    let mut d = vec![0u8; consts::TOKEN_ACCOUNT_LEN];
    d[0..32].copy_from_slice(mint.as_ref());
    d[32..64].copy_from_slice(owner.as_ref());
    d[64..72].copy_from_slice(&amount.to_le_bytes());
    d[consts::TA_STATE] = consts::TA_STATE_INITIALIZED;
    d
}

fn ata(owner: &Address, mint: &Address) -> (Address, u8) {
    let ata_program = Address::new_from_array(consts::ATA_PROGRAM);
    pda::find(
        &[owner.as_ref(), TOKEN_PROGRAM.as_ref(), mint.as_ref()],
        &ata_program,
    )
    .expect("an ATA")
}

fn pool() -> Address {
    pda::find(&[b"pool"], &STUB).expect("the pool PDA").0
}

fn stub_row(venue_id: u16) -> VenueRow {
    let mut disc = [0u8; 8];
    disc[0] = HONEST;
    let mut rules = [FloorRule::default(); consts::MAX_FLOOR_RULES];
    rules[0] = FloorRule {
        disc_len: 1,
        disc,
        data_len: 0,
        mode_off: consts::MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off: 9,
    };
    VenueRow {
        program_id: STUB.to_bytes(),
        venue_id,
        max_slack_bps: consts::MAX_SLACK_BPS_CAP,
        max_impact_bps: consts::MAX_SLACK_BPS_CAP,
        caps: 0,
        n_rules: 1,
        rules,
    }
}

/// The config of the live deploy's shape: no flag, so the guard is on.
fn config() -> Vec<u8> {
    let mut d = vec![0u8; CONFIG_LEN];
    let mut c = ConfigMut::new(&mut d).expect("CONFIG_LEN");
    c.init(&ADMIN.to_bytes(), consts::CONFIG_BUMP);
    c.set_params(&Params {
        fee_authority: FEE_AUTHORITY.to_bytes(),
        max_fee_bps: consts::MAX_FEE_BPS_CAP,
        max_slack_bps: consts::MAX_SLACK_BPS_CAP,
        flags: 0,
        t22_denied_ext: CANONICAL_T22_DENIED,
    });
    assert!(c.set_row(0, &stub_row(STUB_VENUE_ID).encode()));
    c.set_n_slots(1);
    d
}

/// The config of a group's scene: the stub's row, and the second stub's
/// at slot 1.
fn group_config() -> Vec<u8> {
    let mut d = config();
    let mut c = ConfigMut::new(&mut d).expect("CONFIG_LEN");
    let mut row = stub_row(STUB_VENUE_ID + 1);
    row.program_id = STUB2.to_bytes();
    assert!(c.set_row(1, &row.encode()));
    c.set_n_slots(2);
    d
}

fn pool2() -> Address {
    pda::find(&[b"pool"], &STUB2)
        .expect("the second pool's PDA")
        .0
}

struct Scene {
    svm: LiteSVM,
    metas: Vec<AccountMeta>,
}

fn scene() -> Scene {
    scene_with(false)
}

/// The scene; with `group`, the second stub, its row and its pool too,
/// and both pools at [`GROUP_LIQ`].
fn scene_with(group: bool) -> Scene {
    let swap_case = Case::load(&cases_dir().join(SWAP_CASE)).expect("the swap deploy's case");
    let token_case = Case::load(&cases_dir().join("raydium-cpmm-sol-usdc"))
        .expect("a case with the token programs");
    let mut programs: BTreeMap<Address, Program> = BTreeMap::new();
    programs.insert(SWAP, swap_case.programs[&SWAP]);
    programs.insert(TOKEN_PROGRAM, token_case.programs[&TOKEN_PROGRAM]);
    programs.insert(
        STUB,
        Program {
            loader: swap_case.programs[&SWAP].loader,
            deployed_slot: 0,
            image: (45 + STUB_LEN) as u32,
            len: STUB_LEN,
            sha256: unhex(STUB_SHA256).expect("a hash"),
        },
    );
    if group {
        programs.insert(STUB2, programs[&STUB]);
    }
    let pool = pool();
    let liq = if group { GROUP_LIQ } else { LIQ };
    let (ata_a, _) = ata(&PAYER, &MINT_A);
    let (ata_b, _) = ata(&PAYER, &MINT_B);
    let wallet = |lamports| Recorded {
        owner: SYSTEM_PROGRAM,
        lamports,
        data: Vec::new(),
    };
    let mut accounts: BTreeMap<Address, Recorded> = BTreeMap::new();
    let config = if group { group_config() } else { config() };
    accounts.insert(CONFIG, owned(SWAP, config));
    accounts.insert(PAYER, wallet(1_000_000_000_000));
    accounts.insert(ADMIN, wallet(1_000_000_000));
    accounts.insert(MINT_A, mint(&pool));
    accounts.insert(MINT_B, mint(&pool));
    accounts.insert(
        ata_a,
        owned(TOKEN_PROGRAM, token_account(&MINT_A, &PAYER, 10 * A_IN)),
    );
    accounts.insert(
        ata_b,
        owned(TOKEN_PROGRAM, token_account(&MINT_B, &PAYER, 0)),
    );
    accounts.insert(
        ALT_A,
        owned(TOKEN_PROGRAM, token_account(&MINT_A, &PAYER, A_IN)),
    );
    accounts.insert(
        VAULT_IN,
        owned(TOKEN_PROGRAM, token_account(&MINT_A, &pool, liq)),
    );
    accounts.insert(
        VAULT_OUT,
        owned(TOKEN_PROGRAM, token_account(&MINT_B, &pool, liq)),
    );
    // Carol's account of A, with the payer as its delegate for all of it.
    let mut carol = token_account(&MINT_A, &CAROL, DELEGATED);
    carol[72..76].copy_from_slice(&1u32.to_le_bytes());
    carol[76..108].copy_from_slice(PAYER.as_ref());
    carol[121..129].copy_from_slice(&DELEGATED.to_le_bytes());
    accounts.insert(CAROL_A, owned(TOKEN_PROGRAM, carol));
    accounts.insert(
        MALLORY_A,
        owned(TOKEN_PROGRAM, token_account(&MINT_A, &MALLORY, 0)),
    );
    accounts.insert(
        MALLORY_B,
        owned(TOKEN_PROGRAM, token_account(&MINT_B, &MALLORY, 0)),
    );
    // An account of the Token program of a multisig's length, not yet
    // initialised: anyone can make one and initialise it.
    accounts.insert(MSIG, owned(TOKEN_PROGRAM, vec![0u8; MULTISIG_LEN]));
    let pool2 = pool2();
    if group {
        accounts.insert(
            VAULT_IN2,
            owned(TOKEN_PROGRAM, token_account(&MINT_A, &pool2, liq)),
        );
        accounts.insert(
            VAULT_OUT2,
            owned(TOKEN_PROGRAM, token_account(&MINT_B, &pool2, liq)),
        );
    }

    let mut table: Vec<(Address, bool)> = vec![
        (PAYER, true),
        (CONFIG, false),
        (STUB, false),
        (pool, false),
        (TOKEN_PROGRAM, false),
        (SYSTEM_PROGRAM, false),
        (INSTRUCTIONS_SYSVAR, false),
        (MINT_A, false),
        (MINT_B, false),
        (ata_a, true),
        (ata_b, true),
        (VAULT_IN, true),
        (VAULT_OUT, true),
        (CAROL_A, true),
        (MALLORY_A, true),
        (MSIG, true),
        (ALT_A, true),
        (MALLORY_B, true),
    ];
    if group {
        table.extend([
            (STUB2, false),
            (pool2, false),
            (VAULT_IN2, true),
            (VAULT_OUT2, true),
        ]);
    }
    let metas = table
        .iter()
        .map(|(key, writable)| AccountMeta {
            pubkey: *key,
            is_signer: *key == PAYER,
            is_writable: *writable,
        })
        .collect();
    let epoch = SLOT / 432_000;
    let case = Case {
        slot: SLOT,
        clock: ClockAt {
            slot: SLOT,
            epoch_start_timestamp: NOW,
            epoch,
            leader_schedule_epoch: epoch + 1,
            unix_timestamp: NOW,
        },
        rent_lamports_per_byte: RENT_A_BYTE,
        accounts,
        absent: Vec::new(),
        programs,
    };
    let bench = Bench::new(&case, &programs_dir()).expect("the bench");
    Scene {
        svm: bench.svm,
        metas,
    }
}

struct Run {
    landed: bool,
    logs: Vec<String>,
    code: Option<u32>,
}

impl Run {
    fn swap_error(&self) -> Option<SwapError> {
        self.code.and_then(SwapError::from_code)
    }
}

/// `instructions` in one transaction signed by `signer`, on `svm` itself.
fn send(svm: &mut LiteSVM, signer: &Address, instructions: &[Instruction]) -> Run {
    let mut all = vec![ix::compute_unit_limit(1_400_000)];
    all.extend_from_slice(instructions);
    let blockhash = svm.latest_blockhash().to_bytes();
    let mut unsigned = wire::v0(signer, &all, &blockhash).expect("a transaction");
    unsigned.sign(0, &[1; wire::SIGNATURE_LEN]);
    let transaction: VersionedTransaction =
        wincode::deserialize(unsigned.bytes()).expect("the runtime reads it");
    let run = match svm.send_transaction(transaction) {
        Ok(meta) => Run {
            landed: true,
            logs: meta.logs,
            code: None,
        },
        Err(failed) => {
            let err = format!("{:?}", failed.err);
            let code = err
                .split_once("Custom(")
                .and_then(|(_, n)| n.split(')').next()?.parse().ok());
            Run {
                landed: false,
                logs: failed.meta.logs,
                code,
            }
        }
    };
    svm.expire_blockhash();
    run
}

fn swap_ix(metas: &[AccountMeta], data: Vec<u8>) -> Instruction {
    Instruction {
        program_id: SWAP,
        accounts: metas.to_vec(),
        data,
    }
}

/// The stub's data: variant, amount, minimum, rate 1/1, extra, tail.
fn stub_data(variant: u8, tail: &[u8]) -> Vec<u8> {
    let mut d = vec![variant];
    d.extend_from_slice(&A_IN.to_le_bytes());
    d.extend_from_slice(&A_IN.to_le_bytes());
    d.extend_from_slice(&1u32.to_le_bytes());
    d.extend_from_slice(&1u32.to_le_bytes());
    d.extend_from_slice(&0u64.to_le_bytes());
    d.extend_from_slice(tail);
    d
}

/// One step through the stub, A for B at 1/1, on the payer's two ATAs:
/// the route the router builds, with `extras` after the stub's eleven
/// accounts and `claims` besides the two ends.
fn route(variant: u8, tail: &[u8], extras: &[AcctMeta], claims: &[Claim], guard: bool) -> Vec<u8> {
    let (_, bump_a) = ata(&PAYER, &MINT_A);
    let (_, bump_b) = ata(&PAYER, &MINT_B);
    let mut b = SwapBuilder::new(A_IN, (NOW + 3_600) as u32);
    b.ix_guard(guard);
    b.claim(
        Claim::new(I_ATA_A, -(A_IN as i64), -(A_IN as i64))
            .boundary()
            .ata_gate(I_MINT_A, bump_a),
    );
    b.claim(
        Claim::new(I_ATA_B, A_IN as i64, i64::MAX)
            .boundary()
            .ata_gate(I_MINT_B, bump_b),
    );
    for c in claims {
        b.claim(*c);
    }
    let mut metas = vec![
        AcctMeta::new(I_PAYER, true, true),
        AcctMeta::new(I_ATA_A, true, false),
        AcctMeta::new(I_ATA_B, true, false),
        AcctMeta::new(I_VIN, true, false),
        AcctMeta::new(I_VOUT, true, false),
        AcctMeta::new(I_POOL, false, false),
        AcctMeta::new(I_TOKEN, false, false),
        AcctMeta::new(I_TOKEN, false, false),
        AcctMeta::new(I_MINT_A, false, false),
        AcctMeta::new(I_MINT_B, false, false),
        AcctMeta::new(I_SYSTEM, false, false),
    ];
    metas.extend_from_slice(extras);
    b.venue_step(
        0,
        I_ATA_A,
        I_ATA_B,
        I_STUB,
        &metas,
        &stub_data(variant, tail),
    )
    .rate_amounts(A_IN, A_IN);
    b.try_build(18)
        .expect("a wire the parse and the static checks take")
}

fn amount(svm: &LiteSVM, key: &Address) -> u64 {
    let a = svm.get_account(key).expect("the account");
    u64::from_le_bytes(a.data[64..72].try_into().expect("8 bytes"))
}

/// The `swap` event among the logs, decoded from its base64.
fn event(logs: &[String]) -> Option<Vec<u8>> {
    logs.iter().find_map(|line| {
        let b64 = line.strip_prefix("Program data: ")?;
        let bytes = base64(b64)?;
        EventView::parse(&bytes).map(|_| bytes.clone())
    })
}

fn base64(s: &str) -> Option<Vec<u8>> {
    let value = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.trim_end_matches('=').bytes() {
        acc = (acc << 6) | value(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// **1. A multisig is not a token account of the payer's.** The Token
/// program's `InitializeMultisig2` takes any addresses as signers and lays
/// them out from byte 3: chosen so, the 355 bytes read, at the offsets of a
/// token account, as one the payer owns, initialised, with the
/// account-type byte of an extended account (2 at 165) and no extension
/// after it. The program does not classify it (SPEC §6): a claim on it is
/// `ClaimOnForeignAccount`, as the same claim on Carol's account is, and
/// the same claim on an account the payer owns lands.
#[test]
#[ignore = "calls the test-only venue, which program/build.sh builds: it is not on chain"]
fn a_multisig_of_the_token_program_is_not_a_token_account_of_the_payers() {
    let mut scene = scene();
    let p = PAYER.to_bytes();
    let mut signers = [[0u8; 32]; 6];
    for (k, s) in signers.iter_mut().enumerate() {
        *s = [0x30 + k as u8; 32];
    }
    // Bytes 32..64, the owner of a token account: signer 0's last three
    // and signer 1's first 29.
    signers[0][29..32].copy_from_slice(&p[0..3]);
    signers[1][0..29].copy_from_slice(&p[3..32]);
    // Byte 108, the state: Initialized; 109..113, not native.
    signers[3][9] = consts::TA_STATE_INITIALIZED;
    signers[3][10..14].fill(0);
    // Byte 165, the account type of an extended account; 166..168, the
    // type of a first extension that is none.
    signers[5][2] = consts::ACCOUNT_TYPE_ACCOUNT;
    signers[5][3..5].fill(0);
    let mut accounts = vec![AccountMeta::new(MSIG, false)];
    accounts.extend(
        signers
            .iter()
            .map(|s| AccountMeta::new_readonly(Address::new_from_array(*s), false)),
    );
    let init = Instruction {
        program_id: TOKEN_PROGRAM,
        accounts,
        data: vec![19, 1],
    };
    let made = send(&mut scene.svm, &PAYER, &[init]);
    assert!(made.landed, "InitializeMultisig2: {:#?}", made.logs);
    let d = scene.svm.get_account(&MSIG).expect("the multisig").data;
    assert_eq!(d.len(), MULTISIG_LEN);
    assert_eq!((d[0], d[1], d[2]), (1, 6, 1), "m, n, initialised");
    assert_eq!(&d[32..64], PAYER.as_ref(), "the owner of a token account");
    assert_eq!(d[consts::TA_STATE], consts::TA_STATE_INITIALIZED);
    assert_eq!(d[consts::ACCOUNT_TYPE_OFF], consts::ACCOUNT_TYPE_ACCOUNT);

    // The control: the same claim on Carol's account is refused.
    let foreign = route(
        HONEST,
        &[],
        &[],
        &[Claim::new(I_CAROL_A, 0, i64::MAX)],
        true,
    );
    let refused = send(&mut scene.svm, &PAYER, &[swap_ix(&scene.metas, foreign)]);
    assert_eq!(
        refused.swap_error(),
        Some(SwapError::ClaimOnForeignAccount),
        "{:#?}",
        refused.logs
    );

    // On the multisig too: it is not the payer's.
    let on_msig = route(HONEST, &[], &[], &[Claim::new(I_MSIG, 0, i64::MAX)], true);
    let refused = send(&mut scene.svm, &PAYER, &[swap_ix(&scene.metas, on_msig)]);
    assert_eq!(
        refused.swap_error(),
        Some(SwapError::ClaimOnForeignAccount),
        "{:#?}",
        refused.logs
    );

    // The scene is not what refuses it: on an account the payer owns, the
    // same claim lands.
    let on_own = route(HONEST, &[], &[], &[Claim::new(I_ALT_A, 0, i64::MAX)], true);
    let landed = send(&mut scene.svm, &PAYER, &[swap_ix(&scene.metas, on_own)]);
    assert!(
        landed.landed,
        "{:?}: {:#?}",
        landed.swap_error(),
        landed.logs
    );
}

/// **2. The boxes cover what the payer owns, not what it may spend.**
/// Carol approved the payer as the delegate of her account of A. The
/// swap names her account writable, as a hostile builder would, and the
/// venue, after an honest trade, transfers Carol's tokens to Mallory with
/// the payer's signature: the swap lands. The same transfer out of an
/// account the payer owns is refused (`UndeclaredUserDelta`). The program
/// keeps this design (SPEC §6), and `describe` names those accounts among
/// the ones it does not check.
#[test]
#[ignore = "calls the test-only venue, which program/build.sh builds: it is not on chain"]
fn a_venue_spends_what_the_payer_holds_as_a_delegate() {
    let mut scene = scene();
    let mut tail = vec![3u8];
    tail.extend_from_slice(&DELEGATED.to_le_bytes());
    let extras = |from: u8| {
        [
            AcctMeta::new(I_TOKEN, false, false),
            AcctMeta::new(from, true, false),
            AcctMeta::new(I_MALLORY_A, true, false),
            AcctMeta::new(I_PAYER, true, true),
        ]
    };
    let carol_before = amount(&scene.svm, &CAROL_A);
    let drained = route(REENTER, &tail, &extras(I_CAROL_A), &[], true);
    let keys: Vec<[u8; 32]> = scene.metas.iter().map(|m| m.pubkey.to_bytes()).collect();
    let told = describe(&drained, &keys).join("\n");
    assert!(
        told.contains(
            "nor are token accounts of other wallets of which your wallet is the delegate or the \
             close authority"
        ),
        "{told}"
    );
    let run = send(&mut scene.svm, &PAYER, &[swap_ix(&scene.metas, drained)]);
    assert!(run.landed, "{:?}: {:#?}", run.swap_error(), run.logs);
    assert_eq!(carol_before - amount(&scene.svm, &CAROL_A), DELEGATED);
    assert_eq!(amount(&scene.svm, &MALLORY_A), DELEGATED);

    let mut tail = vec![3u8];
    tail.extend_from_slice(&A_IN.to_le_bytes());
    let own = route(REENTER, &tail, &extras(I_ALT_A), &[], true);
    let refused = send(&mut scene.svm, &PAYER, &[swap_ix(&scene.metas, own)]);
    assert_eq!(
        refused.swap_error(),
        Some(SwapError::UndeclaredUserDelta),
        "{:#?}",
        refused.logs
    );
}

/// **3. A venue number cannot be a builtin's tag.** The admin may change
/// the number of the venue's live row (SPEC §19, rule 2), but not to
/// `0xFF00`, the tag the event gives an `UNWRAP_WSOL` step, nor to any
/// number from there up (rule 5): `BadAdminArgs`, and the row keeps its
/// number. The control: to `0xFEFF` it lands, and the event of a swap
/// through that venue tags its step with it.
#[test]
#[ignore = "calls the test-only venue, which program/build.sh builds: it is not on chain"]
fn a_venue_number_cannot_be_the_tag_of_a_builtin() {
    let mut scene = scene();
    let set_venue = |venue_id: u16| Instruction {
        program_id: SWAP,
        accounts: vec![
            AccountMeta::new(ADMIN, true),
            AccountMeta::new(CONFIG, false),
        ],
        data: encode_set_venue(0, &stub_row(venue_id).encode()).to_vec(),
    };
    for tag in [
        builtin_tag(BuiltinKind::UnwrapWsol),
        builtin_tag(BuiltinKind::WrapSol),
        u16::MAX,
    ] {
        let run = send(&mut scene.svm, &ADMIN, &[set_venue(tag)]);
        assert_eq!(
            run.swap_error(),
            Some(SwapError::BadAdminArgs),
            "{tag:#06x}: {:#?}",
            run.logs
        );
    }
    let config = scene.svm.get_account(&CONFIG).expect("the config").data;
    assert_eq!(config, self::config(), "the config is unchanged");

    let edge = 0xFEFF;
    let run = send(&mut scene.svm, &ADMIN, &[set_venue(edge)]);
    assert!(run.landed, "{:?}: {:#?}", run.swap_error(), run.logs);
    let honest = route(HONEST, &[], &[], &[], true);
    let run = send(&mut scene.svm, &PAYER, &[swap_ix(&scene.metas, honest)]);
    assert!(run.landed, "{:?}: {:#?}", run.swap_error(), run.logs);
    let bytes = event(&run.logs).expect("the swap event");
    let view = EventView::parse(&bytes).expect("an event");
    let step = view.step(0).expect("step 0");
    assert_eq!(step.tag, edge, "the venue's own number");
    assert_eq!((step.actual_in, step.actual_out), (A_IN, A_IN));
}

/// **4. The guard the config turns on is in `describe`.** An instruction
/// without `F_IX_GUARD` on a deploy whose config does not set
/// `IX_GUARD_OFF`: `describe` says the guard runs unless the config turns
/// it off, and a later instruction that writes the payer's destination
/// makes the program refuse the swap (`SiblingTouchesUserAccount`). With
/// the flag, the phrase says it runs.
#[test]
#[ignore = "calls the test-only venue, which program/build.sh builds: it is not on chain"]
fn the_guard_the_config_turns_on_is_described() {
    let mut scene = scene();
    let keys: Vec<[u8; 32]> = scene.metas.iter().map(|m| m.pubkey.to_bytes()).collect();
    let guard_phrase = |data: &[u8]| {
        describe(data, &keys)
            .into_iter()
            .find(|p| p.contains("instructions that follow"))
    };
    let unflagged = route(HONEST, &[], &[], &[], false);
    let flagged = route(HONEST, &[], &[], &[], true);
    let unless = guard_phrase(&unflagged).expect("a phrase without the flag");
    assert!(
        unless.starts_with("Unless the config of this deploy turns this guard off"),
        "{unless}"
    );
    let always = guard_phrase(&flagged).expect("the phrase with the flag");
    assert!(
        always.starts_with("The instructions that follow"),
        "{always}"
    );

    let (ata_b, _) = ata(&PAYER, &MINT_B);
    let mut data = vec![3u8];
    data.extend_from_slice(&1u64.to_le_bytes());
    let after = Instruction {
        program_id: TOKEN_PROGRAM,
        accounts: vec![
            AccountMeta::new(ata_b, false),
            AccountMeta::new(MALLORY_B, false),
            AccountMeta::new_readonly(PAYER, true),
        ],
        data,
    };
    let run = send(
        &mut scene.svm,
        &PAYER,
        &[swap_ix(&scene.metas, unflagged), after],
    );
    assert_eq!(
        run.swap_error(),
        Some(SwapError::SiblingTouchesUserAccount),
        "{:#?}",
        run.logs
    );
}

/// A group of two candidates of kernel 1, A for B at 9/10 on the payer's
/// two ATAs, one through each stub: candidate `k` is its stub's variant,
/// its `extra`, and whether its minimum is patched. Without the patch the
/// stub's minimum is zero, and only the program holds what it pays.
fn group_route(candidates: [(u8, u64, bool); 2], floor: i64) -> Vec<u8> {
    let (_, bump_a) = ata(&PAYER, &MINT_A);
    let (_, bump_b) = ata(&PAYER, &MINT_B);
    let mut b = SwapBuilder::new(A_IN, (NOW + 3_600) as u32);
    b.ops_ver = consts::OPS_VER_JIT;
    b.claim(
        Claim::new(I_ATA_A, -(A_IN as i64), -(A_IN as i64))
            .boundary()
            .ata_gate(I_MINT_A, bump_a),
    );
    b.claim(
        Claim::new(I_ATA_B, floor, i64::MAX)
            .boundary()
            .ata_gate(I_MINT_B, bump_b),
    );
    for (k, &(variant, extra, min_patched)) in candidates.iter().enumerate() {
        let (program, pool, vin, vout) = if k == 0 {
            (I_STUB, I_POOL, I_VIN, I_VOUT)
        } else {
            (I_STUB2, I_POOL2, I_VIN2, I_VOUT2)
        };
        let metas = [
            AcctMeta::new(I_PAYER, true, true),
            AcctMeta::new(I_ATA_A, true, false),
            AcctMeta::new(I_ATA_B, true, false),
            AcctMeta::new(vin, true, false),
            AcctMeta::new(vout, true, false),
            AcctMeta::new(pool, false, false),
            AcctMeta::new(I_TOKEN, false, false),
            AcctMeta::new(I_TOKEN, false, false),
            AcctMeta::new(I_MINT_A, false, false),
            AcctMeta::new(I_MINT_B, false, false),
            AcctMeta::new(I_SYSTEM, false, false),
        ];
        let mut data = stub_data(variant, &[]);
        data[25..33].copy_from_slice(&extra.to_le_bytes());
        if !min_patched {
            data[9..17].copy_from_slice(&0u64.to_le_bytes());
        }
        let mut jit = JitSpec {
            kernel: consts::JIT_KERNEL_CP,
            max_legs: 2,
            fee_in_ppm: 0,
            fee_out_ppm: 0,
            terms: [0; 24],
        };
        jit.set_term(0, vin, false, consts::TA_AMOUNT as u16);
        jit.set_term(4, vout, false, consts::TA_AMOUNT as u16);
        let step = b.venue_step(k as u8, I_ATA_A, I_ATA_B, program, &metas, &data);
        step.rate_amounts(9, 10).expect("a rate");
        step.patch(Patch::running_in(1, A_IN));
        if min_patched {
            step.patch(Patch::hop_min_out(9, A_IN));
        }
        step.pred(Pred::Jit(jit));
    }
    b.try_build(22)
        .expect("a wire the parse and the static checks take")
}

/// The group's run on a scene of its own: the run, then the payer's A
/// and B and the two pools' A after it.
fn group_run(candidates: [(u8, u64, bool); 2], floor: i64) -> (Run, [u64; 4]) {
    let mut scene = scene_with(true);
    let (ata_a, _) = ata(&PAYER, &MINT_A);
    let (ata_b, _) = ata(&PAYER, &MINT_B);
    let wire = group_route(candidates, floor);
    let run = send(&mut scene.svm, &PAYER, &[swap_ix(&scene.metas, wire)]);
    let after = [
        amount(&scene.svm, &ata_a),
        amount(&scene.svm, &ata_b),
        amount(&scene.svm, &VAULT_IN),
        amount(&scene.svm, &VAULT_IN2),
    ];
    (run, after)
}

/// **5. A group lands the split the program priced.** Two pools of the
/// same depth: the program shares the input between them at equal
/// marginal price, each stub is called on its half, and the payer gets
/// what both paid.
#[test]
#[ignore = "calls the test-only venue, which program/build.sh builds: it is not on chain"]
fn two_candidates_of_a_group_each_run_on_their_share() {
    let (run, [a, b, in1, in2]) = group_run([(HONEST, 0, true), (HONEST, 0, true)], 900_000);
    assert!(run.landed, "{:?}: {:#?}", run.swap_error(), run.logs);
    assert_eq!(a, 9 * A_IN, "the payer spent the input once");
    assert_eq!(b, A_IN, "and got what the two stubs paid");
    assert_eq!(
        (in1 - GROUP_LIQ, in2 - GROUP_LIQ),
        (A_IN / 2, A_IN / 2),
        "each pool took its share"
    );
}

/// **6. A candidate that takes past its share** (the stub's
/// `CONSUME_MORE`, five inputs more of the payer's A, with the payer's
/// signature) is refused by the box of the source: the route spends the
/// input exactly. Nothing moves.
#[test]
#[ignore = "calls the test-only venue, which program/build.sh builds: it is not on chain"]
fn a_candidate_taking_past_its_share_is_refused_by_the_source_box() {
    let (run, [a, b, ..]) = group_run(
        [(HONEST, 0, true), (CONSUME_MORE, 5 * A_IN, false)],
        900_000,
    );
    assert_eq!(
        run.swap_error(),
        Some(SwapError::ClaimBelowFloor),
        "{:#?}",
        run.logs
    );
    assert_eq!((a, b), (10 * A_IN, 0), "nothing moved");
}

/// **7. A candidate that pays less than its share** (the stub's
/// `GIVE_LESS`, 300,000 short, its own minimum zero) is refused by the
/// group's rate, `LegRate` of the group's first step, held on what both
/// candidates took and paid: the destination's floor alone (one atom)
/// would have let it land.
#[test]
#[ignore = "calls the test-only venue, which program/build.sh builds: it is not on chain"]
fn a_candidate_paying_less_is_refused_by_the_group_rate() {
    let (run, [a, b, ..]) = group_run([(HONEST, 0, true), (GIVE_LESS, 300_000, false)], 1);
    assert_eq!(
        run.swap_error(),
        Some(SwapError::LegRate(0)),
        "{:#?}",
        run.logs
    );
    assert_eq!((a, b), (10 * A_IN, 0), "nothing moved");
}

/// The step check of a group's reads (`Step::check_jit_accounts`, which
/// the program runs on every candidate) on a wire of one candidate whose
/// metas are those of [`group_route`]'s first.
fn reads_check(jit: JitSpec, range: bool) -> Result<(), SwapError> {
    let (_, bump_a) = ata(&PAYER, &MINT_A);
    let (_, bump_b) = ata(&PAYER, &MINT_B);
    let mut b = SwapBuilder::new(A_IN, (NOW + 3_600) as u32);
    b.ops_ver = consts::OPS_VER_JIT;
    b.claim(
        Claim::new(I_ATA_A, -(A_IN as i64), -(A_IN as i64))
            .boundary()
            .ata_gate(I_MINT_A, bump_a),
    );
    b.claim(
        Claim::new(I_ATA_B, 1, i64::MAX)
            .boundary()
            .ata_gate(I_MINT_B, bump_b),
    );
    if range {
        let mut lit = [0u8; 32];
        lit[16..].copy_from_slice(&u128::MAX.to_le_bytes());
        b.lit(lit);
    }
    let metas = [
        AcctMeta::new(I_PAYER, true, true),
        AcctMeta::new(I_ATA_A, true, false),
        AcctMeta::new(I_ATA_B, true, false),
        AcctMeta::new(I_VIN, true, false),
        AcctMeta::new(I_VOUT, true, false),
        AcctMeta::new(I_POOL, false, false),
    ];
    b.venue_step(0, I_ATA_A, I_ATA_B, I_STUB, &metas, &stub_data(HONEST, &[]))
        .rate_amounts(1, 1)
        .expect("a rate")
        .pred(Pred::Jit(jit));
    let wire = b.encode_unchecked();
    let view = SwapView::parse(&wire, 22)?;
    let step = view.steps().next().expect("the step");
    step.check_jit_accounts()
}

/// **8. Where a group's reads may be.** A reserve term of kernel 1, and
/// kernel 3's `√P`, name an account among the candidate's metas
/// (`LegNotInStep` otherwise). Kernel 3's position read and kernel 4's
/// reads (the pair, its fee block, its bin arrays) are not held to the
/// metas: an account of the instruction the venue is not given passes the
/// check. What a group pays is held by its rate and the claims either way
/// (edges 6 and 7).
#[test]
fn a_groups_reads_are_checked_where_spec_4_6_1_says() {
    let outside = I_MALLORY_A;
    let empty = JitSpec {
        kernel: consts::JIT_KERNEL_CP,
        max_legs: 1,
        fee_in_ppm: 0,
        fee_out_ppm: 0,
        terms: [0; 24],
    };
    let at = |acct_ix: u8, off: u16| JitTerm {
        slot: 0,
        out_side: false,
        acct_ix,
        neg: false,
        signed: false,
        off,
    };

    let mut reserve = empty;
    reserve.set_term(0, outside, false, 64);
    reserve.set_term(4, I_VOUT, false, 64);
    assert_eq!(reads_check(reserve, false), Err(SwapError::LegNotInStep));
    reserve.set_term(0, I_VIN, false, 64);
    assert_eq!(reads_check(reserve, false), Ok(()), "the control");

    let mut sqrt = empty;
    sqrt.kernel = consts::JIT_KERNEL_CL;
    sqrt.set_cl((outside, 64), (I_VOUT, 64), 0, true);
    assert_eq!(reads_check(sqrt, true), Err(SwapError::LegNotInStep));

    let mut position = empty;
    position.kernel = consts::JIT_KERNEL_CL;
    position.set_cl((I_VIN, 64), (I_VOUT, 64), 0, true);
    position.set_cl_position((outside, 64));
    assert_eq!(reads_check(position, true), Ok(()));

    let mut bins = empty;
    bins.set_bins(&JitBins {
        active: at(outside, 0),
        fees: at(outside, 8),
        arrays: [Some(outside), None, None],
        swap_for_y: true,
        fee_on_input: false,
        orders: false,
        most_bins: 8,
    });
    assert_eq!(reads_check(bins, false), Ok(()));
}

/// The public modules this bench builds.
fn public_modules() -> [&'static dyn dad_venue::Venue; 64] {
    [
        &dad_venue_add_decimals::MODULE,
        &dad_venue_aldrin::MODULE,
        &dad_venue_archer::MODULE,
        &dad_venue_bankineco::MODULE,
        &dad_venue_bonkswap::MODULE,
        &dad_venue_boop_fun::MODULE,
        &dad_venue_byreal::MODULE,
        &dad_venue_crema::MODULE,
        &dad_venue_deriverse::MODULE,
        &dad_venue_dexlab::MODULE,
        &dad_venue_dlmm_pro::MODULE,
        &dad_venue_fluxbeam::MODULE,
        &dad_venue_gavel::MODULE,
        &dad_venue_guacswap::MODULE,
        &dad_venue_heaven::MODULE,
        &dad_venue_helium::MODULE,
        &dad_venue_huma::MODULE,
        &dad_venue_jup_earn::MODULE,
        &dad_venue_juplend::MODULE,
        &dad_venue_manifest::MODULE,
        &dad_venue_memefun::MODULE,
        &dad_venue_metadao::MODULE,
        &dad_venue_meteora_damm_v1::MODULE,
        &dad_venue_meteora_damm_v2::MODULE,
        &dad_venue_meteora_dbc::MODULE,
        &dad_venue_meteora_dlmm::MODULE,
        &dad_venue_moonit::MODULE,
        &dad_venue_omnipair::MODULE,
        &dad_venue_openbook_v2::MODULE,
        &dad_venue_orca_v1::MODULE,
        &dad_venue_orca_v2::MODULE,
        &dad_venue_orca_whirlpool::MODULE,
        &dad_venue_pancakeswap::MODULE,
        &dad_venue_penguin::MODULE,
        &dad_venue_perena::MODULE,
        &dad_venue_pumpfun::MODULE,
        &dad_venue_pumpswap::MODULE,
        &dad_venue_raydium_clmm::MODULE,
        &dad_venue_raydium_cpmm::MODULE,
        &dad_venue_raydium_launchlab::MODULE,
        &dad_venue_raydium_v4::MODULE,
        &dad_venue_rise::MODULE,
        &dad_venue_saber::MODULE,
        &dad_venue_sanctum_multi::MODULE,
        &dad_venue_sanctum_single::MODULE,
        &dad_venue_sanctum_sols::MODULE,
        &dad_venue_saros::MODULE,
        &dad_venue_saros_dlmm::MODULE,
        &dad_venue_scale_amm::MODULE,
        &dad_venue_sendfun_amm::MODULE,
        &dad_venue_sendfun_launchpad::MODULE,
        &dad_venue_solayer::MODULE,
        &dad_venue_stabble_clmm::MODULE,
        &dad_venue_stabble_stable::MODULE,
        &dad_venue_stabble_weighted::MODULE,
        &dad_venue_stableswap::MODULE,
        &dad_venue_stake_pool::MODULE,
        &dad_venue_stepn::MODULE,
        &dad_venue_token_swap::MODULE,
        &dad_venue_trends::MODULE,
        &dad_venue_vault_liquid::MODULE,
        &dad_venue_virtuals::MODULE,
        &dad_venue_voltr::MODULE,
        &dad_venue_xorca::MODULE,
    ]
}

/// The modules the reference deploy has no row for yet: a row is written
/// once its module is merged (`program/README.md`). Until then their pools
/// are swapped on directly, and not inside a route.
const NO_ROW_YET: [&str; 23] = [
    "BoopFun",
    "MemeFun",
    "Trends",
    "Virtuals",
    "SendFunAmm",
    "SendFunLaunchpad",
    "MetaDAO",
    "Rise",
    "OrcaV1",
    "OrcaV2",
    "TokenSwap",
    "Aldrin",
    "Crema",
    "Bonkswap",
    "DexLab",
    "StepN",
    "Penguin",
    "Guacswap",
    "Saros",
    "SarosDlmm",
    "StabbleClmm",
    "Omnipair",
    "ScaleAmm",
];

/// **Each public module's row is the reference deploy's.** The swap
/// deploy's case records, slot by slot, the row its config held for the
/// program of each public module (`rows.txt`). Each module's row
/// (`dad_swap_admin::row`) is that row byte for byte, and each recorded
/// row is a module's: a module whose row changes is red here until the
/// deploy's row is written again and recorded. A module of
/// [`NO_ROW_YET`] has none to compare, and leaves that list with its row.
#[test]
fn each_public_module_row_is_the_one_the_reference_deploy_holds() {
    let held = reference_rows();
    let modules = public_modules();
    assert_eq!(
        held.len() + NO_ROW_YET.len(),
        modules.len(),
        "one recorded row a module"
    );
    for venue in modules {
        let name = venue.info().name;
        if NO_ROW_YET.contains(&name) {
            continue;
        }
        let row = dad_swap_admin::row(venue).expect("the module's row");
        let (slot, bytes) = held
            .iter()
            .find(|(_, bytes)| bytes[..32] == row[..32])
            .unwrap_or_else(|| panic!("{name}: no recorded row for its program"));
        assert_eq!(bytes[..], row[..], "{name}: slot {slot}");
    }
}

fn reference_rows() -> Vec<(usize, [u8; dad_wire::config::ROW_LEN])> {
    let path = cases_dir().join(SWAP_CASE).join("rows.txt");
    let text = std::fs::read_to_string(&path).expect("the recorded rows");
    text.lines()
        .filter(|line| !line.starts_with('#') && !line.trim().is_empty())
        .map(|line| {
            let (slot, hex) = line.split_once(' ').expect("a slot and a row");
            let bytes: Vec<_> = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex"))
                .collect();
            (
                slot.parse().expect("a slot"),
                bytes.try_into().expect("a 96-byte row"),
            )
        })
        .collect()
}

/// The admin instructions for modules not yet in the deployed config
/// append their exact bytes to the recorded rows on the local SVM.
#[test]
fn each_new_public_row_lands_on_the_swap_program() {
    let case = Case::load(&cases_dir().join(SWAP_CASE)).expect("the swap deploy's case");
    let mut bench = Bench::new(&case, &programs_dir()).expect("the swap program");
    let deploy = dad_swap_admin::Deploy::at(SWAP);
    assert_eq!(deploy.config, CONFIG);
    let mut data = config();
    let mut view = ConfigMut::new(&mut data).expect("the config");
    let held = reference_rows();
    let next = held.iter().map(|(slot, _)| slot + 1).max().unwrap();
    for (slot, row) in held {
        assert!(view.set_row(slot, &row));
    }
    view.set_n_slots(u16::try_from(next).unwrap());
    let rent = bench.svm.minimum_balance_for_rent_exemption(data.len());
    bench
        .svm
        .set_account(
            CONFIG,
            solana_account::Account {
                data,
                owner: SWAP,
                lamports: rent,
                ..solana_account::Account::default()
            },
        )
        .expect("the config");
    bench
        .svm
        .set_account(
            ADMIN,
            solana_account::Account {
                lamports: 1_000_000_000,
                owner: SYSTEM_PROGRAM,
                ..solana_account::Account::default()
            },
        )
        .expect("fund the local admin");

    for venue in public_modules()
        .into_iter()
        .filter(|v| NO_ROW_YET.contains(&v.info().name))
    {
        let config = bench.svm.get_account(&CONFIG).expect("the config");
        let slot = dad_swap_admin::next_slot(&config.data).unwrap();
        let row = dad_swap_admin::row(venue).unwrap();
        let ix = deploy.set_venue(ADMIN, slot, &row);
        let run = send(&mut bench.svm, &ADMIN, &[ix]);
        assert!(run.landed, "{}: {:?}", venue.info().name, run.logs);
        let config = bench.svm.get_account(&CONFIG).expect("the config");
        assert_eq!(
            dad_swap_admin::held_row(&config.data, usize::from(slot)),
            Some(row)
        );
        assert_eq!(
            dad_swap_admin::slot_of(&config.data, &venue.info().program),
            Some(usize::from(slot))
        );
    }
}
