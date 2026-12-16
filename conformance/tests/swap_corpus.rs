//! **The `swap` program's frozen corpus.** `conformance/swap-corpus/*.bin`
//! are the bytes of as many `SWAP` instructions, and `corpus.json` says of
//! each what has to happen: the verdict (it lands, or it is refused with
//! that code, by `swap` or by the venue), whether a refusal comes before
//! any CPI, and the balance changes on a deterministic venue.
//!
//! The corpus is the wire's compatibility contract (SPEC §17). It catches
//! changes of meaning, not only of layout: a blob that landed yesterday
//! and is refused today with `Coverage(2)` is a change of contract even if
//! the parser did not change a byte. The bytes are frozen: they are
//! written again only when the contract changes on purpose, with the
//! executable that carries the change.
//!
//! **The scene is fixed.** Every blob runs on the same account table (the
//! `accounts` of `corpus.json`) and the same config (`config_sha256`):
//! the indices inside the bytes mean nothing otherwise. The scene is made
//! here, of accounts written to the byte; the programs are the recorded
//! token programs, the `swap` executable the source builds
//! (`program/build.sh`), and the test-only venue of `program/stub-venue`
//! from the same build, loaded at three addresses. The config has four
//! slots: 0 the venue, 1 a tombstone, 2 the venue at a second address with
//! `INTRA_CPI_CUSTODY`, 3 the venue at a third address with no floor rule
//! and no impact allowance.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use dad_conformance::case::{sha256, Case, ClockAt, Program, Recorded};
use dad_conformance::proof::{cases_dir, programs_dir};
use dad_conformance::prove::{hex, unhex};
use dad_conformance::route::SWAP_CASE;
use dad_token::address::{
    INSTRUCTIONS_SYSVAR, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT,
};
use dad_token::pda;
use dad_tx::{ix, wire};
use dad_wire::admin::Params;
use dad_wire::config::{
    ConfigMut, FloorRule, VenueRow, CANONICAL_T22_DENIED, CONFIG_LEN, OFF_FLAGS,
};
use dad_wire::consts;
use dad_wire::describe::describe;
use dad_wire::wire::StepKind;
use dad_wire::{SwapError, SwapView};
use litesvm::LiteSVM;
use serde_json::Value;
use solana_address::Address;
use solana_instruction::{AccountMeta, Instruction};
use solana_transaction::versioned::VersionedTransaction;

/// The test-only venue's executable, as `program/build.sh` builds it.
const STUB_SHA256: &str = "6722afb62ac86c1f236eeb0dc762e70aeab4c26422006dec7606dc04ad05491d";
const STUB_LEN: usize = 28_648;

const SWAP: Address = Address::new_from_array(consts::PROGRAM_ID);
const CONFIG: Address = Address::new_from_array(consts::CONFIG_PDA);
/// The venue at three addresses: three programs, three pools, three rows.
const STUB: [Address; 3] = [
    Address::new_from_array([0x57; 32]),
    Address::new_from_array([0x58; 32]),
    Address::new_from_array([0x59; 32]),
];
const STUB_VENUE_ID: u16 = 0x7E57;
const PAYER: Address = Address::new_from_array([0xda; 32]);
const PAYER_LAMPORTS: u64 = 1_000_000_000_000;
const ADMIN: Address = Address::new_from_array([0xad; 32]);
const FEE_AUTHORITY: Address = Address::new_from_array([0xfe; 32]);
/// A third party's wallet: the `RECIPIENT` claim's.
const BOB: Address = Address::new_from_array([0xb0; 32]);
/// A second account of mint A of the payer's, not an ATA: the target of
/// the venue's `TOUCH_UNDECLARED`.
const ALT_A: Address = Address::new_from_array([0xa1; 32]);
/// The input of almost every blob, and the liquidity of every vault.
const A_IN: u64 = 1_000_000;
const LIQ: u64 = 1_000_000_000_000;
/// The scene's clock: every blob's deadline is an hour after it.
const SLOT: u64 = 448_000_000;
const NOW: i64 = 1_789_700_000;
/// What keeps an account rent-exempt: (128 + its length) at this rate.
const RENT_A_BYTE: u64 = 6_960;
/// The venue's floor rules: the variants that honour the minimum at @9.
const MIN_OUT_VARIANTS: [u8; 3] = [0, 1, 14];
const OFF_MIN_OUT: u16 = 9;

/// The accounts whose balance the corpus reads, and whether it is lamports.
const WATCH: [(&str, bool); 11] = [
    ("payer", true),
    ("ata_a", false),
    ("ata_b", false),
    ("ata_c", false),
    ("ata_t", false),
    ("ata_wsol", false),
    ("alt_a", false),
    ("bob_b", false),
    ("fee_a", false),
    ("fee_b", false),
    ("fee_auth", true),
];

fn mint_key(i: u8) -> Address {
    Address::new_from_array([0x10 + i; 32])
}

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

fn tlv(d: &mut Vec<u8>, ty: u16, value: &[u8]) {
    d.extend_from_slice(&ty.to_le_bytes());
    d.extend_from_slice(&(value.len() as u16).to_le_bytes());
    d.extend_from_slice(value);
}

/// An initialised mint with no authority and no supply, frozen by the
/// venue's pool; on Token-2022 with the extensions `exts` (type, value).
fn mint(
    program: Address,
    decimals: u8,
    freeze: Option<&Address>,
    exts: &[(u16, Vec<u8>)],
) -> Recorded {
    let mut d = vec![0u8; 82];
    d[44] = decimals;
    d[45] = 1;
    if let Some(f) = freeze {
        d[46..50].copy_from_slice(&1u32.to_le_bytes());
        d[50..82].copy_from_slice(f.as_ref());
    }
    if !exts.is_empty() {
        d.resize(consts::ACCOUNT_TYPE_OFF, 0);
        d.push(consts::ACCOUNT_TYPE_MINT);
        for (ty, value) in exts {
            tlv(&mut d, *ty, value);
        }
    }
    owned(program, d)
}

/// An initialised token account, with the account extensions `exts`.
fn token_account(
    mint: &Address,
    owner: &Address,
    amount: u64,
    program: Address,
    exts: &[u16],
) -> Recorded {
    let mut d = vec![0u8; consts::TOKEN_ACCOUNT_LEN];
    d[0..32].copy_from_slice(mint.as_ref());
    d[32..64].copy_from_slice(owner.as_ref());
    d[64..72].copy_from_slice(&amount.to_le_bytes());
    d[consts::TA_STATE] = consts::TA_STATE_INITIALIZED;
    if !exts.is_empty() {
        d.push(consts::ACCOUNT_TYPE_ACCOUNT);
        for ty in exts {
            tlv(&mut d, *ty, &[]);
        }
    }
    owned(program, d)
}

/// An asset of the scene: lamports, or a mint of a token program.
#[derive(Clone, Copy)]
enum Asset {
    Native,
    Token(Address, Address),
}

impl Asset {
    fn mint(self) -> Address {
        match self {
            Asset::Native => SYSTEM_PROGRAM,
            Asset::Token(mint, _) => mint,
        }
    }

    /// The account `owner` holds it in: itself for lamports, its ATA.
    fn account_of(self, owner: &Address) -> Address {
        match self {
            Asset::Native => *owner,
            Asset::Token(mint, program) => pda::ata(owner, &program, &mint).expect("an ATA"),
        }
    }
}

/// The scene: the case the bench is made of, and the account table.
struct Scene {
    case: Case,
    names: Vec<(&'static str, Address)>,
    metas: Vec<AccountMeta>,
}

impl Scene {
    fn addr(&self, name: &str) -> Address {
        self.names
            .iter()
            .find(|(n, _)| *n == name)
            .unwrap_or_else(|| panic!("{name} is not an account of the scene"))
            .1
    }

    fn keys(&self) -> Vec<[u8; 32]> {
        self.metas.iter().map(|m| m.pubkey.to_bytes()).collect()
    }
}

/// A venue row of the test-only venue at `program`.
fn stub_row(program: &Address) -> VenueRow {
    let mut rules = [FloorRule::default(); consts::MAX_FLOOR_RULES];
    for (rule, variant) in rules.iter_mut().zip(MIN_OUT_VARIANTS) {
        let mut disc = [0u8; 8];
        disc[0] = variant;
        *rule = FloorRule {
            disc_len: 1,
            disc,
            data_len: 0,
            mode_off: consts::MODE_NONE,
            mode_val: 0,
            zero_off: 0,
            zero_len: 0,
            min_off: OFF_MIN_OUT,
        };
    }
    VenueRow {
        program_id: program.to_bytes(),
        venue_id: STUB_VENUE_ID,
        max_slack_bps: consts::MAX_SLACK_BPS_CAP,
        max_impact_bps: consts::MAX_SLACK_BPS_CAP,
        caps: 0,
        n_rules: MIN_OUT_VARIANTS.len() as u8,
        rules,
    }
}

/// The scene's config: four slots, one for each refusal that depends on
/// the venue's row.
fn config() -> Vec<u8> {
    let mut custody = stub_row(&STUB[1]);
    custody.caps = consts::CAP_INTRA_CPI_CUSTODY;
    let mut strict = stub_row(&STUB[2]);
    strict.max_impact_bps = 0;
    strict.n_rules = 0;
    strict.rules = [FloorRule::default(); consts::MAX_FLOOR_RULES];
    let rows = [stub_row(&STUB[0]), VenueRow::default(), custody, strict];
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
    for (slot, row) in rows.iter().enumerate() {
        assert!(c.set_row(slot, &row.encode()), "slot {slot}");
    }
    c.set_n_slots(rows.len() as u16);
    d
}

/// A pool's vault: its address is a hash, it belongs to the venue's pool.
fn vault(a: Asset, b: Asset, tag: u8, side: u8) -> Address {
    let mut bytes = Vec::new();
    for part in [
        b"stub-vault".as_slice(),
        STUB[0].as_ref(),
        a.mint().as_ref(),
        b.mint().as_ref(),
        &[tag, side],
    ] {
        bytes.extend_from_slice(part);
    }
    Address::new_from_array(sha256(&bytes))
}

fn scene() -> Scene {
    let swap_case = Case::load(&cases_dir().join(SWAP_CASE)).expect("the swap deploy's case");
    let token_case = Case::load(&cases_dir().join("raydium-cpmm-sol-usdc"))
        .expect("a case with the token programs");
    let mut programs: BTreeMap<Address, Program> = BTreeMap::new();
    programs.insert(SWAP, swap_case.programs[&SWAP]);
    for program in [TOKEN_PROGRAM, TOKEN_2022_PROGRAM] {
        programs.insert(program, token_case.programs[&program]);
    }
    let stub = Program {
        loader: swap_case.programs[&SWAP].loader,
        deployed_slot: 0,
        image: (45 + STUB_LEN) as u32,
        len: STUB_LEN,
        sha256: unhex(STUB_SHA256).expect("a hash"),
    };
    for id in STUB {
        programs.insert(id, stub);
    }

    let pool = pda::find(&[b"pool"], &STUB[0]).expect("the pool PDA").0;
    let mut accounts: BTreeMap<Address, Recorded> = BTreeMap::new();
    accounts.insert(CONFIG, owned(SWAP, config()));
    accounts.insert(
        PAYER,
        Recorded {
            owner: SYSTEM_PROGRAM,
            lamports: PAYER_LAMPORTS,
            data: Vec::new(),
        },
    );
    // Four mints of the venue's pool, two of them on Token-2022: one with
    // an extension the canonical config allows (MetadataPointer, type 18)
    // and one with an extension it denies (NonTransferable, type 9).
    for i in 0..3 {
        accounts.insert(mint_key(i), mint(TOKEN_PROGRAM, 6, Some(&pool), &[]));
    }
    let mut pointer = vec![0u8; 64];
    pointer[32..].copy_from_slice(mint_key(3).as_ref());
    accounts.insert(
        mint_key(3),
        mint(TOKEN_2022_PROGRAM, 6, Some(&pool), &[(18, pointer)]),
    );
    accounts.insert(
        mint_key(4),
        mint(TOKEN_2022_PROGRAM, 6, Some(&pool), &[(9, Vec::new())]),
    );
    accounts.insert(WRAPPED_SOL_MINT, mint(TOKEN_PROGRAM, 9, None, &[]));
    let a = Asset::Token(mint_key(0), TOKEN_PROGRAM);
    let b = Asset::Token(mint_key(1), TOKEN_PROGRAM);
    let c = Asset::Token(mint_key(2), TOKEN_PROGRAM);
    let t = Asset::Token(mint_key(3), TOKEN_2022_PROGRAM);
    let d = Asset::Token(mint_key(4), TOKEN_2022_PROGRAM);
    let w = Asset::Token(WRAPPED_SOL_MINT, TOKEN_PROGRAM);
    // A token account of the scene: wrapped SOL holds its rent as the
    // reserve; an ATA on Token-2022 is born with ImmutableOwner (type 7),
    // and an account of a NonTransferable mint with NonTransferableAccount
    // (type 13).
    let holding = |asset: Asset, owner: &Address, amount: u64, ata: bool| -> Recorded {
        let Asset::Token(mint, program) = asset else {
            return Recorded {
                owner: STUB[0],
                lamports: rent(0) + amount,
                data: Vec::new(),
            };
        };
        if mint == WRAPPED_SOL_MINT {
            let mut account = token_account(&mint, owner, amount, program, &[]);
            let reserve = rent(consts::TOKEN_ACCOUNT_LEN);
            account.data[109..113].copy_from_slice(&1u32.to_le_bytes());
            account.data[113..121].copy_from_slice(&reserve.to_le_bytes());
            account.lamports = reserve + amount;
            return account;
        }
        let mut exts = Vec::new();
        if program == TOKEN_2022_PROGRAM && ata {
            exts.push(7);
        }
        if mint == mint_key(4) {
            exts.push(13);
            if !ata {
                exts.push(7);
            }
        }
        token_account(&mint, owner, amount, program, &exts)
    };
    let pools = [
        (a, b),
        (b, c),
        (a, t),
        (Asset::Native, b),
        (a, Asset::Native),
        (a, w),
        (w, b),
    ];
    let mut vaults = Vec::new();
    for (tag, (input, output)) in pools.iter().enumerate() {
        let tag = tag as u8;
        let (vin, vout) = (
            vault(*input, *output, tag, 0),
            vault(*input, *output, tag, 1),
        );
        accounts.insert(vin, holding(*input, &pool, LIQ, false));
        accounts.insert(vout, holding(*output, &pool, LIQ, false));
        vaults.push((vin, vout));
    }
    for (asset, amount) in [(a, 10 * A_IN), (b, 0), (c, 0), (t, 0), (d, 0), (w, 0)] {
        accounts.insert(
            asset.account_of(&PAYER),
            holding(asset, &PAYER, amount, true),
        );
    }
    accounts.insert(
        ALT_A,
        token_account(&mint_key(0), &PAYER, A_IN, TOKEN_PROGRAM, &[]),
    );
    accounts.insert(b.account_of(&BOB), holding(b, &BOB, 0, true));
    accounts.insert(
        a.account_of(&FEE_AUTHORITY),
        holding(a, &FEE_AUTHORITY, 0, true),
    );
    accounts.insert(
        b.account_of(&FEE_AUTHORITY),
        holding(b, &FEE_AUTHORITY, 0, true),
    );
    accounts.insert(
        FEE_AUTHORITY,
        Recorded {
            owner: SYSTEM_PROGRAM,
            lamports: 1_000_000_000,
            data: Vec::new(),
        },
    );

    let mut table: Vec<(&'static str, Address, bool)> = vec![
        ("payer", PAYER, true),
        ("config", CONFIG, false),
        ("stub", STUB[0], false),
        ("stub_custody", STUB[1], false),
        ("stub_strict", STUB[2], false),
        ("pool_auth", pool, false),
        ("token", TOKEN_PROGRAM, false),
        ("token22", TOKEN_2022_PROGRAM, false),
        ("system", SYSTEM_PROGRAM, false),
        ("sysvar_ix", INSTRUCTIONS_SYSVAR, false),
        ("mint_a", mint_key(0), false),
        ("mint_b", mint_key(1), false),
        ("mint_c", mint_key(2), false),
        ("mint_t", mint_key(3), false),
        ("mint_d", mint_key(4), false),
        ("mint_wsol", WRAPPED_SOL_MINT, false),
        ("ata_a", a.account_of(&PAYER), true),
        ("ata_b", b.account_of(&PAYER), true),
        ("ata_c", c.account_of(&PAYER), true),
        ("ata_t", t.account_of(&PAYER), true),
        ("ata_d", d.account_of(&PAYER), true),
        ("ata_wsol", w.account_of(&PAYER), true),
        ("alt_a", ALT_A, true),
        ("bob_b", b.account_of(&BOB), true),
        ("fee_a", a.account_of(&FEE_AUTHORITY), true),
        ("fee_b", b.account_of(&FEE_AUTHORITY), true),
        ("fee_auth", FEE_AUTHORITY, true),
    ];
    const VAULTS: [(&str, &str); 7] = [
        ("vin0", "vout0"),
        ("vin1", "vout1"),
        ("vin2", "vout2"),
        ("vin3", "vout3"),
        ("vin4", "vout4"),
        ("vin5", "vout5"),
        ("vin6", "vout6"),
    ];
    for ((vin, vout), (nin, nout)) in vaults.iter().zip(VAULTS) {
        table.push((nin, *vin, true));
        table.push((nout, *vout, true));
    }
    // The instruction's accounts: the payer signs, then each address once,
    // writable if any of its names is.
    let mut metas: Vec<AccountMeta> = Vec::new();
    for (_, key, writable) in &table {
        match metas.iter_mut().find(|m| m.pubkey == *key) {
            Some(m) => m.is_writable |= *writable,
            None => metas.push(AccountMeta {
                pubkey: *key,
                is_signer: *key == PAYER,
                is_writable: *writable,
            }),
        }
    }
    assert!(
        metas.len() <= consts::MAX_ACCOUNTS,
        "{} accounts",
        metas.len()
    );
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
    Scene {
        case,
        names: table.into_iter().map(|(n, k, _)| (n, k)).collect(),
        metas,
    }
}

fn corpus_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("swap-corpus")
}

fn corpus() -> Value {
    let path = corpus_dir().join("corpus.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).expect("corpus.json")
}

fn blobs(doc: &Value) -> &[Value] {
    doc["blobs"].as_array().expect("blobs")
}

fn bytes_of(blob: &Value) -> Vec<u8> {
    let file = blob["file"].as_str().expect("file");
    std::fs::read(corpus_dir().join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
}

/// A blob's run: whether it landed, its logs, the custom code of the
/// failure and the balance changes of the watched accounts.
struct Run {
    landed: bool,
    logs: Vec<String>,
    code: Option<u32>,
    deltas: BTreeMap<String, i128>,
}

impl Run {
    /// The program of the first `failed:` line: the innermost one that
    /// failed, and the code it failed with.
    fn failed(&self) -> Option<(Address, Option<u32>)> {
        self.logs.iter().find_map(|line| {
            let rest = line.strip_prefix("Program ")?;
            let (id, rest) = rest.split_once(' ')?;
            let why = rest.strip_prefix("failed: ")?;
            let code = why
                .strip_prefix("custom program error: 0x")
                .and_then(|hex| u32::from_str_radix(hex.trim(), 16).ok());
            Some((id.parse().ok()?, code.or(self.code)))
        })
    }

    /// Whether `swap` invoked any program before the end.
    fn called_out(&self) -> bool {
        self.logs
            .iter()
            .any(|line| line.starts_with("Program ") && line.ends_with(" invoke [2]"))
    }
}

fn token_amount(svm: &LiteSVM, key: &Address) -> i128 {
    svm.get_account(key)
        .filter(|a| a.data.len() >= 72)
        .map_or(0, |a| {
            i128::from(u64::from_le_bytes(
                a.data[64..72].try_into().expect("8 bytes"),
            ))
        })
}

fn lamports(svm: &LiteSVM, key: &Address) -> i128 {
    svm.get_account(key).map_or(0, |a| i128::from(a.lamports))
}

/// `data` sent to `swap` on a copy of the scene, as a v0 transaction the
/// payer signs, with the most compute a transaction may ask for.
fn run(svm: &LiteSVM, scene: &Scene, data: Vec<u8>) -> Run {
    run_with(svm, scene, data, scene.metas.clone(), &[])
}

/// [`run`], with the `swap` instruction's accounts `metas` and the
/// instructions `after` it.
fn run_with(
    svm: &LiteSVM,
    scene: &Scene,
    data: Vec<u8>,
    metas: Vec<AccountMeta>,
    after: &[Instruction],
) -> Run {
    let mut svm = svm.clone();
    let mut instructions = vec![
        ix::compute_unit_limit(1_400_000),
        Instruction {
            program_id: SWAP,
            accounts: metas,
            data,
        },
    ];
    instructions.extend_from_slice(after);
    let blockhash = svm.latest_blockhash().to_bytes();
    let mut unsigned = wire::v0(&PAYER, &instructions, &blockhash).expect("a transaction");
    unsigned.sign(0, &[1; wire::SIGNATURE_LEN]);
    let transaction: VersionedTransaction =
        wincode::deserialize(unsigned.bytes()).expect("the runtime reads it");
    let watched: Vec<(String, Address, bool)> = WATCH
        .iter()
        .map(|(name, lamports)| (name.to_string(), scene.addr(name), *lamports))
        .collect();
    let read = |svm: &LiteSVM| -> Vec<i128> {
        watched
            .iter()
            .map(|(_, key, is_lamports)| {
                if *is_lamports {
                    lamports(svm, key)
                } else {
                    token_amount(svm, key)
                }
            })
            .collect()
    };
    let before = read(&svm);
    let (landed, logs, fee, code) = match svm.send_transaction(transaction) {
        Ok(meta) => (true, meta.logs, meta.fee, None),
        Err(failed) => {
            // `InstructionError(_, Custom(n))`, read from its debug form.
            let err = format!("{:?}", failed.err);
            let code = err
                .split_once("Custom(")
                .and_then(|(_, n)| n.split(')').next()?.parse().ok());
            (false, failed.meta.logs, failed.meta.fee, code)
        }
    };
    let after = read(&svm);
    let deltas = watched
        .iter()
        .zip(before.iter().zip(&after))
        .filter_map(|((name, key, _), (was, is))| {
            // The transaction's fee is not the swap's business.
            let fee = if *key == PAYER && (landed || is != was) {
                i128::from(fee)
            } else {
                0
            };
            let delta = is - was + fee;
            (delta != 0).then(|| (name.clone(), delta))
        })
        .collect();
    Run {
        landed,
        logs,
        code,
        deltas,
    }
}

fn expected_deltas(blob: &Value) -> BTreeMap<String, i128> {
    blob["deltas"]
        .as_object()
        .expect("deltas")
        .iter()
        .map(|(k, v)| (k.clone(), i128::from(v.as_i64().expect("a delta"))))
        .collect()
}

/// **The corpus is the bytes on disk**, each its hash and length, on the
/// scene's account table and config.
#[test]
fn every_blob_is_the_bytes_frozen_on_its_hash_and_the_scene_is_the_one_it_was_written_on() {
    let scene = scene();
    let doc = corpus();
    let accounts: Vec<String> = scene.metas.iter().map(|m| m.pubkey.to_string()).collect();
    let frozen: Vec<String> = doc["accounts"]
        .as_array()
        .expect("accounts")
        .iter()
        .map(|a| a.as_str().expect("an address").to_string())
        .collect();
    assert_eq!(
        accounts, frozen,
        "the scene's account table moved: the blobs' indices mean nothing"
    );
    assert_eq!(
        hex(&sha256(&config())),
        doc["config_sha256"].as_str().expect("config_sha256"),
        "the scene's config moved: the verdicts that depend on its rows mean nothing"
    );
    let blobs = blobs(&doc);
    assert!(blobs.len() >= 100, "{} blobs", blobs.len());
    let mut names = BTreeSet::new();
    for blob in blobs {
        let name = blob["name"].as_str().expect("name");
        assert!(names.insert(name), "{name}: twice");
        let bytes = bytes_of(blob);
        assert_eq!(
            bytes.len() as u64,
            blob["len"].as_u64().expect("len"),
            "{name}"
        );
        assert_eq!(
            hex(&sha256(&bytes)),
            blob["sha256"].as_str().expect("sha256"),
            "{name}"
        );
    }
}

/// **Every blob, replayed on the scene through the program**: the
/// verdict, the exact code and who gave it, no CPI where the prelude
/// refuses, and the balance changes.
#[test]
#[ignore = "calls the test-only venue, which program/build.sh builds: it is not on chain"]
fn every_blob_replays_to_its_verdict_and_its_balance_changes() {
    let scene = scene();
    let bench =
        dad_conformance::bench::Bench::new(&scene.case, &programs_dir()).expect("the bench");
    let doc = corpus();
    let mut wrong = Vec::new();
    for blob in blobs(&doc) {
        let name = blob["name"].as_str().expect("name");
        let ran = run(&bench.svm, &scene, bytes_of(blob));
        let failed = ran.failed();
        let verdict = match blob["verdict"].as_str().expect("verdict") {
            "accept" if ran.landed => Ok(()),
            "accept" => Err(format!("refused: {failed:?}")),
            "venue" => {
                let code = blob["venue_code"].as_u64().expect("venue_code") as u32;
                match failed {
                    Some((program, Some(got))) if program == STUB[0] && got == code => Ok(()),
                    other => Err(format!("wanted the venue's {code:#x}, got {other:?}")),
                }
            }
            "reject" => {
                let number = blob["error_number"].as_u64().expect("error_number") as u32;
                let want = SwapError::from_number(number).expect("an error of SPEC §13");
                let refused = match failed {
                    Some((program, Some(code))) if program == SWAP => SwapError::from_code(code),
                    _ => None,
                };
                let before_any_cpi = blob["no_cpi"].as_bool().expect("no_cpi");
                if refused != Some(want) {
                    Err(format!("wanted {want}, got {failed:?}"))
                } else if before_any_cpi == ran.called_out() {
                    Err(format!(
                        "refused {} any CPI",
                        if before_any_cpi { "after" } else { "before" }
                    ))
                } else {
                    Ok(())
                }
            }
            other => Err(format!("a verdict of {other}")),
        };
        let verdict = verdict.and_then(|()| {
            let want = expected_deltas(blob);
            if ran.deltas == want {
                Ok(())
            } else {
                Err(format!("balances {:?}, wanted {want:?}", ran.deltas))
            }
        });
        if let Err(why) = verdict {
            wrong.push(format!("{name}: {why}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} blobs:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// The scene's bench, its config's flags set to `flags`.
fn with_flags(svm: &LiteSVM, flags: u16) -> LiteSVM {
    let mut svm = svm.clone();
    let mut config = svm.get_account(&CONFIG).expect("the config");
    config.data[OFF_FLAGS..OFF_FLAGS + 2].copy_from_slice(&flags.to_le_bytes());
    svm.set_account(CONFIG, config).expect("the config, again");
    svm
}

/// **The instruction guard is on unless the config turns it off**, on
/// every blob that lands: with the scene's config (no flag) a later
/// instruction that writes the payer refuses the swap with
/// `SiblingTouchesUserAccount`, and without the Instructions sysvar among
/// its accounts the swap is refused `Coverage(6)`, whether the blob asks
/// for the guard or not. With `IX_GUARD_OFF` both land, but where the blob
/// asks for the guard itself: there the later write is still refused.
#[test]
#[ignore = "calls the test-only venue, which program/build.sh builds: it is not on chain"]
fn the_guard_is_on_unless_the_config_turns_it_off() {
    let scene = scene();
    let bench =
        dad_conformance::bench::Bench::new(&scene.case, &programs_dir()).expect("the bench");
    let on = bench.svm.clone();
    let off = with_flags(&bench.svm, consts::CFG_IX_GUARD_OFF);
    let later = [ix::transfer(&PAYER, &FEE_AUTHORITY, 1)];
    let sysvar = scene.addr("sysvar_ix");
    let blind: Vec<AccountMeta> = scene
        .metas
        .iter()
        .map(|meta| {
            let mut meta = meta.clone();
            if meta.pubkey == sysvar {
                // A key no account holds, where the sysvar was: no index moves.
                meta.pubkey = Address::new_from_array([0x77; 32]);
            }
            meta
        })
        .collect();
    let refused_by_swap = |ran: &Run| match ran.failed() {
        Some((program, Some(code))) if program == SWAP => SwapError::from_code(code),
        _ => None,
    };
    let (mut plain, mut asking) = (0, 0);
    for blob in blobs(&corpus()) {
        if blob["verdict"] != "accept" {
            continue;
        }
        let name = blob["name"].as_str().expect("name");
        let bytes = bytes_of(blob);
        let asks = SwapView::parse(&bytes, scene.metas.len())
            .expect("a blob that lands parses")
            .ix_guard();
        if asks {
            asking += 1;
        } else {
            plain += 1;
        }
        let ran = run_with(&on, &scene, bytes.clone(), scene.metas.clone(), &later);
        assert_eq!(
            refused_by_swap(&ran),
            Some(SwapError::SiblingTouchesUserAccount),
            "{name}: a later write with the guard on"
        );
        let ran = run_with(&on, &scene, bytes.clone(), blind.clone(), &[]);
        assert_eq!(
            refused_by_swap(&ran),
            Some(SwapError::Coverage(6)),
            "{name}: no sysvar with the guard on"
        );
        let ran = run_with(&off, &scene, bytes.clone(), scene.metas.clone(), &later);
        if asks {
            assert_eq!(
                refused_by_swap(&ran),
                Some(SwapError::SiblingTouchesUserAccount),
                "{name}: the blob asks for the guard"
            );
        } else {
            assert!(ran.landed, "{name}: the guard off, {:?}", ran.failed());
            assert!(
                run_with(&off, &scene, bytes, blind.clone(), &[]).landed,
                "{name}: the guard off needs no sysvar"
            );
        }
    }
    assert!(
        plain > 0 && asking > 0,
        "{plain} blobs plain, {asking} asking"
    );
}

/// **`describe` is total**: it does not panic on any blob, even those the
/// parser refuses, and always says something.
#[test]
fn describe_says_something_of_every_blob() {
    let scene = scene();
    let keys = scene.keys();
    for blob in blobs(&corpus()) {
        let name = blob["name"].as_str().expect("name");
        assert!(!describe(&bytes_of(blob), &keys).is_empty(), "{name}");
    }
}

/// **The corpus covers every shape of the wire the specification allows**:
/// the four header flags, the four claim flags, the three patch sources
/// and XOR, the three predicates, the two builtins, and refusals enough.
#[test]
fn the_corpus_covers_every_wire_shape() {
    let scene = scene();
    let (mut flags, mut cflags, mut sources, mut ops, mut builtins) = (0u8, 0u8, 0u8, 0u8, 0u8);
    let mut xor = false;
    let (mut accepted, mut errors) = (0usize, BTreeSet::new());
    for blob in blobs(&corpus()) {
        if blob["verdict"] == "accept" {
            accepted += 1;
        } else {
            errors.insert(blob["error"].as_str().unwrap_or_default().to_string());
        }
        let bytes = bytes_of(blob);
        let Ok(view) = SwapView::parse(&bytes, scene.metas.len()) else {
            continue;
        };
        flags |= view.flags();
        for claim in view.claims() {
            cflags |= claim.cflags;
        }
        for step in view.steps() {
            if let StepKind::Builtin(kind) = step.kind {
                builtins |= 1 << kind.as_u8();
            }
            for patch in step.patches() {
                sources |= 1 << patch.source.as_u8();
                xor |= patch.xor_mask.is_some();
            }
            for pred in step.preds() {
                ops |= 1 << pred.op();
            }
        }
    }
    let header =
        consts::F_FEE_ON_INPUT | consts::F_FEE_PRESENT | consts::F_IX_GUARD | consts::F_EMIT_CU;
    assert_eq!(flags, header, "the header's four flags");
    let claim = consts::CF_FRESH | consts::CF_ATA_GATE | consts::CF_BOUNDARY | consts::CF_RECIPIENT;
    assert_eq!(cflags & !consts::CF_HI_MASK, claim, "the four claim flags");
    assert_eq!(sources, 0b111, "RUNNING_IN, HOP_MIN_OUT, CONST");
    assert!(xor, "a patch in XOR");
    assert_eq!(ops, 0b111, "PRICE_LIMIT, IMPACT, DATA_CHANGED");
    assert_eq!(builtins, 0b11, "UNWRAP_WSOL and WRAP_SOL");
    assert!(accepted >= 20, "{accepted} blobs land");
    assert!(errors.len() >= 25, "{} distinct refusals", errors.len());
}
