//! **The small surfaces**: `/tx/v1`, which puts a caller's instructions in
//! an unsigned version 1 transaction and refuses rather than cut; `/venues`,
//! a row a module, written as the golden; `/ready`, 200 or 503 with every
//! red's code beside its sentence.

use std::path::PathBuf;

use serde_json::{json, Value};

use dad_api::codes::Code;
use dad_api::parse::Refused;
use dad_api::shapes::{
    Memory, Oracle, OracleViolation, TxV1Answer, TxV1Request, VenuesBody, Warming,
};
use dad_api::venues::{self, Facts};
use dad_api::{ready, txv1, English, ReadyView, Said, Warning};
use dad_tx::wire::{self, Config};
use dad_venue::{
    AccountMeta, Address, Image, Info, Instruction, Inverse, Kind, PinsOutput, ProgramBuild,
    SignerBound, VenueId, Words,
};

fn golden(path: &str) -> String {
    let at = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(path);
    std::fs::read_to_string(&at).unwrap_or_else(|e| panic!("{}: {e}", at.display()))
}

fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

// ----------------------------------------------------------------- /tx/v1

fn said(refused: &Refused) -> (u16, String) {
    let reply = refused.reply(&English, None);
    (reply.status, String::from_utf8(reply.to_vec()).unwrap())
}

/// A request as a client sends it: each instruction as an answer writes
/// it, both limits given.
fn request(payer: Address, instructions: &[Instruction]) -> Value {
    json!({
        "payer": payer.to_string(),
        "instructions": instructions.iter().map(dad_api::shapes::InstructionJson::of).collect::<Vec<_>>(),
        "blockhash": key(7).to_string(),
        "config": {"computeUnitLimit": 10_000, "loadedAccountsDataSizeLimit": 65_536},
    })
}

fn tx(body: &Value) -> Result<TxV1Answer, Refused> {
    let bytes = serde_json::to_vec(body).unwrap();
    txv1::answer(&txv1::read(&bytes)?)
}

/// **The golden request's answer**, written by a serializer apart from
/// this crate: its body, byte for byte (its keys in the order of their
/// names), the transaction among it.
const GOLDEN_TXV1: &str = r#"{"bytes":281,"instructions":3,"swapTransaction":"gQEAAg8AAACssxTvjzOOT5dEdwL6hOw+raeJ7nSZEaPuHvhev7teCAME7ok3UTJeHNE+6aY0E6DChcPpVvmtvb7ePbafEjhCq1thtCs2RmaukzHHKJF8tePEBK3g+V7qf//inz55jp/uNAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAqjYemZAjVaQpQBmm0mzGtqK+Yu0lo4tURyH4mFTGcwzoAwAAAAAAAFDDAAAAAAEAAgIMAAMABQADAAAAAAECAAAAAMqaOwAAAABoZWxsbwAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=","txVersion":"v1"}"#;

/// **The golden request is answered as the golden answer says**: the
/// same body, byte for byte, and so the same transaction.
#[test]
fn the_golden_request_is_answered_byte_for_byte() {
    let asked = txv1::read(golden("requests/txv1.json").as_bytes()).unwrap();
    let answer = txv1::answer(&asked).unwrap();
    assert_eq!(serde_json::to_string(&answer).unwrap(), GOLDEN_TXV1);
}

/// **What comes in is what is serialized**: the golden request, every
/// account's two switches in each of their four pairs, through the JSON
/// and directly, give the same bytes; the answer is written in today's
/// order.
#[test]
fn the_instructions_are_serialized_as_they_were_sent() {
    let asked: TxV1Request = serde_json::from_str(&golden("requests/txv1.json")).unwrap();
    let answer = txv1::answer(&asked).unwrap();
    let bytes = txv1::standard_base64(&answer.swap_transaction).unwrap();
    assert_eq!(bytes[0], 0x81, "a version 1 message");
    assert_eq!(answer.tx_version, "v1");
    assert_eq!(answer.bytes, bytes.len() as u64);
    assert_eq!(answer.instructions, 3);
    let payer: Address = asked.payer.parse().unwrap();
    let direct = wire::v1(
        &payer,
        &[
            Instruction {
                program_id: Address::default(),
                accounts: vec![
                    AccountMeta::new(payer, true),
                    AccountMeta::new(
                        asked.instructions[0].accounts[1].pubkey.parse().unwrap(),
                        false,
                    ),
                ],
                data: vec![2, 0, 0, 0, 0, 0xca, 0x9a, 0x3b, 0, 0, 0, 0],
            },
            Instruction {
                program_id: asked.instructions[1].program_id.parse().unwrap(),
                accounts: vec![],
                data: b"hello".to_vec(),
            },
            Instruction {
                program_id: asked.instructions[1].program_id.parse().unwrap(),
                accounts: vec![],
                data: vec![],
            },
        ],
        &asked.blockhash.parse::<Address>().unwrap().to_bytes(),
        &Config {
            priority_fee: Some(1_000),
            compute_unit_limit: Some(50_000),
            loaded_accounts_data_size_limit: Some(65_536),
            heap_size: None,
        },
    )
    .unwrap();
    assert_eq!(bytes, direct.bytes());
    let written = serde_json::to_string(&answer).unwrap();
    assert_eq!(
        written,
        format!(
            r#"{{"bytes":{},"instructions":3,"swapTransaction":"{}","txVersion":"v1"}}"#,
            bytes.len(),
            answer.swap_transaction
        )
    );

    // The four pairs of an account's switches, each as it was sent.
    let program = key(3);
    let payer = key(1);
    let ix = Instruction {
        program_id: program,
        accounts: vec![
            AccountMeta::new(payer, true),
            AccountMeta::new(key(2), false),
            AccountMeta::new_readonly(key(4), true),
            AccountMeta::new_readonly(key(5), false),
        ],
        data: vec![9, 8, 7],
    };
    let answer = tx(&request(payer, std::slice::from_ref(&ix))).unwrap();
    let direct = wire::v1(
        &payer,
        &[ix],
        &key(7).to_bytes(),
        &Config {
            compute_unit_limit: Some(10_000),
            loaded_accounts_data_size_limit: Some(65_536),
            ..Config::default()
        },
    )
    .unwrap();
    assert_eq!(answer.swap_transaction, direct.base64());
    // The payer need not be in any instruction: it signs first anyway.
    let alone = Instruction {
        program_id: program,
        accounts: vec![AccountMeta::new(key(4), false)],
        data: vec![1],
    };
    let answer = tx(&request(payer, &[alone])).unwrap();
    let bytes = txv1::standard_base64(&answer.swap_transaction).unwrap();
    assert_eq!(bytes[1], 1, "one signer");
}

/// **A limit refuses, it never cuts** (and never serves another version
/// because it fits there): 64 instructions are served, the 65th is a 413
/// written as the golden; 64 keys are served, more are a 413; a message
/// of exactly 4,096 bytes is served, one byte more is a 413. No refusal
/// carries a transaction.
#[test]
fn a_v1_transaction_is_never_truncated() {
    let payer = key(1);
    let tiny = |n: u8| Instruction {
        program_id: key(3),
        accounts: vec![],
        data: vec![n],
    };
    let ixs: Vec<_> = (0..64u8).map(tiny).collect();
    assert_eq!(tx(&request(payer, &ixs)).unwrap().instructions, 64);
    let ixs: Vec<_> = (0..65u8).map(tiny).collect();
    let refused = tx(&request(payer, &ixs)).unwrap_err();
    assert_eq!(
        said(&refused),
        (413, golden("answers/error-txv1-wire-limit.json"))
    );

    // Payer, program, then distinct accounts: 64 keys, then 65.
    let naming = |accounts: u8| {
        vec![Instruction {
            program_id: key(3),
            accounts: (0..accounts)
                .map(|n| {
                    AccountMeta::new_readonly(
                        Address::new_from_array([n; 32].map(|b| b ^ 0x80)),
                        false,
                    )
                })
                .collect(),
            data: vec![],
        }]
    };
    assert!(tx(&request(payer, &naming(62))).is_ok());
    assert_eq!(
        said(&tx(&request(payer, &naming(63))).unwrap_err()),
        (
            413,
            r#"{"error":"wire_limit","reason":"1 instructions naming 65 distinct keys: a v1 message carries at most 64 instructions and 64 keys — split them; nothing was truncated"}"#.into()
        )
    );

    // One instruction of `n` bytes of data: the message's length grows by
    // one a byte. The largest that fits is served at 4,096 bytes.
    let sized = |n: usize| {
        vec![Instruction {
            program_id: key(3),
            accounts: vec![],
            data: vec![0x5a; n],
        }]
    };
    let small = tx(&request(payer, &sized(1))).unwrap().bytes as usize;
    let fits = 1 + wire::MAX_BYTES_V1 - small;
    assert_eq!(tx(&request(payer, &sized(fits))).unwrap().bytes, 4_096);
    let refused = tx(&request(payer, &sized(fits + 1))).unwrap_err();
    assert_eq!(
        said(&refused),
        (
            413,
            r#"{"error":"wire_limit","reason":"1 instructions do not fit the 4096-byte v1 wire — split them; nothing was truncated"}"#.into()
        )
    );
}

/// **Each request that is wrong is refused as the router has always
/// refused it**, in its order: the field named, an absent or zero limit
/// refused because the runtime reads it as zero, an URL-safe data refused
/// rather than read as other bytes, a message the reader refuses.
#[test]
fn a_wrong_request_is_refused_with_todays_words() {
    let payer = key(1);
    let transfer = Instruction {
        program_id: Address::default(),
        accounts: vec![
            AccountMeta::new(payer, true),
            AccountMeta::new(key(2), false),
        ],
        data: vec![2, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0],
    };
    let good = request(payer, std::slice::from_ref(&transfer));
    assert!(tx(&good).is_ok());
    let with = |pointer: &str, value: Value| {
        let mut body = good.clone();
        *body.pointer_mut(pointer).unwrap() = value;
        tx(&body).map(|_| ()).map_err(|refused| said(&refused))
    };
    let bad = |error: &str, reason: &str| {
        Err((400, format!(r#"{{"error":"{error}","reason":"{reason}"}}"#)))
    };
    assert_eq!(
        with("/payer", json!("nope")),
        bad("bad_address", "payer: not a base58 address: nope")
    );
    assert_eq!(
        with("/instructions", json!([])),
        bad(
            "no_instructions",
            "instructions is empty: there is nothing to serialize"
        )
    );
    assert_eq!(
        with("/instructions/0/accounts/1/pubkey", json!("x\u{e9}")),
        bad(
            "bad_address",
            "instructions[0].accounts[1].pubkey: not a base58 address: x\\\\u{e9}"
        )
    );
    assert_eq!(
        with("/instructions/0/programId", json!("0")),
        bad(
            "bad_address",
            "instructions[0].programId: not a base58 address: 0"
        )
    );
    // URL-safe; a length no padding makes; padding missing; a bit set past
    // the last byte.
    for data in [
        "-_-_",
        "AgAAAAEAAAAAAAAA-",
        "AgAAAAEAAAAAAA",
        "AgAAAAEAAAAAAAB=",
    ] {
        assert_eq!(
            with("/instructions/0/data", json!(data)),
            bad("bad_data", "instructions[0].data: not standard base64"),
            "{data}"
        );
    }
    assert_eq!(
        with("/blockhash", json!("")),
        bad("bad_address", "blockhash: not a base58 address: ")
    );
    let missing = bad("missing_budget", dad_api::English::own(Code::MissingBudget));
    for config in [
        json!({}),
        json!({"computeUnitLimit": 10_000}),
        json!({"loadedAccountsDataSizeLimit": 65_536}),
        json!({"computeUnitLimit": 0, "loadedAccountsDataSizeLimit": 65_536}),
        json!({"computeUnitLimit": 10_000, "loadedAccountsDataSizeLimit": 0}),
    ] {
        assert_eq!(with("/config", config.clone()), missing, "{config}");
    }
    let mut no_config = good.clone();
    no_config.as_object_mut().unwrap().remove("config");
    assert_eq!(tx(&no_config).map(|_| ()).map_err(|r| said(&r)), missing);
    // A missing limit is said before a limit of the message is: 65
    // instructions with no budget are refused for the budget.
    let many: Vec<_> = (0..65u8)
        .map(|n| Instruction {
            program_id: key(3),
            accounts: vec![],
            data: vec![n],
        })
        .collect();
    let mut unbudgeted = request(payer, &many);
    unbudgeted.as_object_mut().unwrap().remove("config");
    assert_eq!(tx(&unbudgeted).map(|_| ()).map_err(|r| said(&r)), missing);
    assert!(with(
        "/config",
        json!({"computeUnitLimit": "10000", "loadedAccountsDataSizeLimit": 65_536, "priorityFeeLamports": 5_000, "heapSize": 65_536})
    )
    .is_ok());
    // The payer called as the program: the reader refuses the message.
    let system = Address::default();
    let to_itself = Instruction {
        program_id: system,
        accounts: vec![
            AccountMeta::new(system, true),
            AccountMeta::new(key(2), false),
        ],
        data: vec![2, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0],
    };
    assert_eq!(
        tx(&request(system, &[to_itself]))
            .map(|_| ())
            .map_err(|r| said(&r)),
        bad(
            "invalid_message",
            "could not serialize: compiled message fails v1 validation"
        )
    );
    assert_eq!(
        with(
            "/config",
            json!({"computeUnitLimit": 10_000, "loadedAccountsDataSizeLimit": 65_536, "heapSize": 1_000})
        ),
        bad(
            "invalid_message",
            "could not serialize: compiled message fails v1 validation"
        )
    );
    // A body that does not read is the reader's 400.
    let refused = txv1::read(br#"{"payer":"x"}"#).unwrap_err();
    assert_eq!(refused.code, Code::BadRequest);
    assert_eq!(
        refused.detail,
        "missing field `instructions` at line 1 column 13"
    );
}

// ---------------------------------------------------------------- /venues

static VAULTS: Info = Info {
    id: VenueId(901),
    name: "KitVaults",
    label: "Kit Vaults",
    aliases: &["kit-vaults"],
    program: Address::from_str_const("AE9u2wMx6hhxMJptArdm21MT1JBH9zhgKZUkBNafrq3T"),
    image: Image::Upgradeable(100_000),
    also_loads: &[],
    kind: Kind::Vaults,
    inverse: Inverse::Closed,
    pins_output: PinsOutput {
        buy: true,
        sell: true,
    },
    signer_bound_output: SignerBound::NEITHER,
    watch: &[],
    proved: &[],
    words: Words::OF_ITS_KIND,
};

static CURVE: Info = Info {
    id: VenueId(902),
    name: "KitCurve",
    label: "Kit Curve",
    aliases: &["kit-curve", "Kit Launch"],
    program: Address::from_str_const("EkXvj5QeZ55BoRnys8V6mVcTSiZZcdJpQPEANmj1V78L"),
    image: Image::Upgradeable(100_000),
    also_loads: &[],
    kind: Kind::Curve,
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: true,
        sell: false,
    },
    signer_bound_output: SignerBound::NEITHER,
    watch: &[],
    proved: &[],
    words: Words::OF_ITS_KIND,
};

fn oracle(verdict: &str, fills: u64, breach: Option<&str>) -> Oracle {
    Oracle {
        verdict: verdict.into(),
        bars_since: "2026-01-01".into(),
        model_bar_bps: 25,
        over_bar_bps: 10,
        drift_bar_bps: 50,
        model_floor_units: 2,
        fills,
        model_n: fills / 2,
        model_abs_max_bps: 3,
        model_over_max_bps: 1,
        drift_abs_max_bps: 7,
        wire_breaches: 0,
        violations: breach
            .map(|_| {
                vec![OracleViolation {
                    signature: "5j7s1QjmRKFuDbCWMRVRNibSvTPpBLWdAGdhVYGgwmsAgXwPYpYQxPHZJ5UkzjEUXgDmoTWgVYJgoa1W6KUZM5Fw".into(),
                    pool: "EkXvj5QeZ55BoRnys8V6mVcTSiZZcdJpQPEANmj1V78L".into(),
                    slot: 312_004_981,
                    axis: "model".into(),
                    quoted: "1000000".into(),
                    real: "995900".into(),
                    bps: 41,
                }]
            })
            .unwrap_or_default(),
        breach: breach.map(str::to_string),
    }
}

fn facts() -> [Facts; 2] {
    [
        Facts {
            wire_safe: true,
            buildable: true,
            servable: true,
            declined: None,
            max_age_slots: 150,
            indexed_pools: 1_204,
            oracle: oracle("green", 812, None),
            verified: None,
            build: None,
            routable: None,
            pools: None,
        },
        Facts {
            wire_safe: false,
            buildable: false,
            servable: true,
            declined: Some("no builder yet".into()),
            max_age_slots: 300,
            indexed_pools: 0,
            oracle: oracle("red", 40, Some("model 41 bps over a 25 bps bar")),
            verified: None,
            build: None,
            routable: None,
            pools: None,
        },
    ]
}

/// **`/venues` is written as the golden**: a row a module from what its
/// module says and what the router knows, its keys in today's order.
#[test]
fn venues_are_written_as_the_golden() {
    let facts = facts();
    let body = venues::body([(&VAULTS, &facts[0]), (&CURVE, &facts[1])], &English);
    let written = String::from_utf8(venues::to_vec(&body)).unwrap();
    assert_eq!(written, golden("answers/venues.json"));
    // The keys clients read are there by these names.
    let read: Value = serde_json::from_str(&written).unwrap();
    for row in read["venues"].as_array().unwrap() {
        for field in ["dex", "buildable", "servable"] {
            assert!(row.get(field).is_some(), "{field}");
        }
        assert!(row["oracle"]["verdict"].is_string());
    }
}

/// **What is new closes each row, after `oracle`**, left out where it has
/// nothing to say: the row of today is a prefix of the row grown.
#[test]
fn a_venues_new_fields_follow_the_old() {
    static PROVED: [ProgramBuild; 1] = [ProgramBuild::new(
        Address::from_str_const("AE9u2wMx6hhxMJptArdm21MT1JBH9zhgKZUkBNafrq3T"),
        "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
        300_000_000,
    )];
    let proved = Info {
        proved: &PROVED,
        ..VAULTS
    };
    let mut facts = facts();
    let old = serde_json::to_string(&venues::row(&VAULTS, &facts[0], &English)).unwrap();
    facts[0].verified = Some(true);
    facts[0].build = Some("route".into());
    facts[0].routable = Some("green".into());
    facts[0].pools = Some(1_180);
    let grown = serde_json::to_string(&venues::row(&proved, &facts[0], &English)).unwrap();
    assert_eq!(
        grown,
        format!(
            r#"{},"verified":true,"build":"route","provedBuilds":["00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"],"routable":"green","pools":1180}}"#,
            &old[..old.len() - 1]
        )
    );
    let read: VenuesBody = serde_json::from_str(&format!(r#"{{"venues":[{grown}]}}"#)).unwrap();
    assert_eq!(read.venues[0].pools, Some(1_180));
    // A walking venue, a program that pins only its sale, and the words
    // a venue states over its kind's.
    let walk = Info {
        kind: Kind::Walk,
        pins_output: PinsOutput {
            buy: false,
            sell: true,
        },
        ..VAULTS
    };
    let row = venues::row(&walk, &facts[1], &English);
    assert_eq!(
        (
            row.pricing.as_str(),
            row.depth.as_str(),
            row.exact_out.as_str(),
            row.onchain_exact_out.as_str(),
            row.split.as_str()
        ),
        ("walk", "walk", "closed_form", "sell_only", "walk")
    );
    let stated = Info {
        words: Words {
            depth: Some("tick_walk"),
            split: Some("shared_vault"),
            exact_out: Some("numeric"),
            aliases: None,
        },
        ..walk
    };
    let row = venues::row(&stated, &facts[1], &English);
    assert_eq!(
        (
            row.depth.as_str(),
            row.exact_out.as_str(),
            row.split.as_str()
        ),
        ("tick_walk", "numeric", "shared_vault")
    );
}

// ----------------------------------------------------------------- /ready

fn red(code: Code, name: Option<&str>, detail: &str) -> Said<Code> {
    Said {
        code,
        name: name.map(str::to_string),
        detail: detail.into(),
    }
}

fn warning(code: Warning, name: Option<&str>, detail: &str) -> Said<Warning> {
    Said {
        code,
        name: name.map(str::to_string),
        detail: detail.into(),
    }
}

fn ready_said(view: &ReadyView) -> (u16, String) {
    let (status, bytes) = ready::answer(view, &English);
    (status, String::from_utf8(bytes).unwrap())
}

/// **`/ready` is 200 when nothing is red and 503 when anything is**, every
/// red's sentence in `reasons` and its code at the same place in `codes`,
/// every warning's in `warnings` and `warning_codes`; a green router with
/// nothing to say answers the golden, byte for byte.
#[test]
fn ready_says_its_codes_200_and_503() {
    assert_eq!(
        ready_said(&ReadyView::default()),
        (200, golden("answers/ready-green.json"))
    );

    let green = ReadyView {
        warnings: vec![
            warning(Warning::Unclaimed, Some("KitWalk"), ""),
            warning(Warning::JoinStalled, None, "12 builds"),
        ],
        red_pass: vec!["Kit Walk: model 41 bps over a 25 bps bar".into()],
        memory: Some(Memory {
            limit_bytes: Some(8 << 30),
            budget_bytes: 7 << 30,
            state_bound_bytes: None,
            state_bytes: 1 << 30,
            resident_bytes: None,
            cut_bytes: 0,
        }),
        ..ReadyView::default()
    };
    assert_eq!(
        ready_said(&green),
        (
            200,
            concat!(
                r#"{"ready":true,"reasons":[],"red_pass":["Kit Walk: model 41 bps over a 25 bps bar"],"#,
                r#""warnings":["accounts no module claims","join stalled: builds authored and none joined: 12 builds"],"#,
                r#""warning_codes":["unclaimed:KitWalk","join_stalled"],"#,
                r#""memory":{"limit_bytes":8589934592,"budget_bytes":7516192768,"state_bytes":1073741824,"cut_bytes":0}}"#
            )
            .into()
        )
    );

    let reds = ReadyView {
        reds: vec![
            red(Code::StoreCold, None, ""),
            red(Code::CannotAdmit, Some("store"), ""),
            red(Code::FeedSilent, None, "for 61 s"),
        ],
        warming: Some(Warming {
            reread_done_to: 412_000_000,
            covered_since: 412_000_450,
        }),
        probation: vec!["Kit Curve".into()],
        ..ReadyView::default()
    };
    assert_eq!(
        ready_said(&reds),
        (
            503,
            concat!(
                r#"{"ready":false,"reasons":["store cold: no account frame from the stream yet","#,
                r#""a part of the memory refused to admit","feed silent: no slot: for 61 s"],"#,
                r#""warming":{"reread_done_to":412000000,"covered_since":412000450},"probation":["Kit Curve"],"#,
                r#""codes":["store_cold","cannot_admit:store","feed_silent"]}"#
            )
            .into()
        )
    );
    // Today's keys come first and keep their order: the body read back is
    // the same, and its old keys are a prefix of it.
    let (_, written) = ready_said(&reds);
    let read: dad_api::shapes::ReadyBody = serde_json::from_str(&written).unwrap();
    assert_eq!(read, ready::body(&reds, &English));
    // A red is red whatever is warned beside it.
    let both = ReadyView {
        warnings: green.warnings.clone(),
        ..reds
    };
    assert_eq!(ready::answer(&both, &English).0, 503);
}
