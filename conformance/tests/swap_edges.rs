//! **Four edges of the `swap` program** and how it holds them. Each test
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
use dad_wire::wire::{AcctMeta, BuiltinKind, Claim};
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

const A_IN: u64 = 1_000_000;
const LIQ: u64 = 1_000_000_000_000;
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

/// The stub's variants and its error for the minimum (program/stub-venue).
const HONEST: u8 = 0;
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

struct Scene {
    svm: LiteSVM,
    metas: Vec<AccountMeta>,
}

fn scene() -> Scene {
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
    let pool = pool();
    let (ata_a, _) = ata(&PAYER, &MINT_A);
    let (ata_b, _) = ata(&PAYER, &MINT_B);
    let wallet = |lamports| Recorded {
        owner: SYSTEM_PROGRAM,
        lamports,
        data: Vec::new(),
    };
    let mut accounts: BTreeMap<Address, Recorded> = BTreeMap::new();
    accounts.insert(CONFIG, owned(SWAP, config()));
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
        owned(TOKEN_PROGRAM, token_account(&MINT_A, &pool, LIQ)),
    );
    accounts.insert(
        VAULT_OUT,
        owned(TOKEN_PROGRAM, token_account(&MINT_B, &pool, LIQ)),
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

    let table: [(Address, bool); 18] = [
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
