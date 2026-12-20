//! The format: what is written reads back the same, a recording is named
//! by its bytes, and a file cut or named otherwise is refused by its name.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use dad_source::{
    Abilities, AccountWrite, BalanceWrite, BlockSeen, Event, Gap, GapCause, IxSeen, Read,
    SessionOpened, SlotSeen, SlotStatus, TxSeen, Why, WriteOrder,
};
use dad_source_replay::{
    Defect, Ending, Exchange, Frame, Header, Record, Recording, SessionMark, Writer,
};
use dad_venue::{Account, Address};

fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

/// A folder of its own for each test, in the build's scratch.
fn dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("format")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a folder");
    dir
}

/// One record of every kind, and an event of every kind.
fn every_record() -> Vec<Record> {
    let events = vec![
        Event::Opened(SessionOpened {
            session: 1,
            replays_from: Some(90),
        }),
        Event::Account(AccountWrite {
            key: key(1),
            owner: key(2),
            lamports: 5,
            data: Arc::from(vec![1u8, 2, 3]),
            slot: 100,
            order: WriteOrder::new(1, 7).expect("an order"),
            cause: Some([9; 8]),
        }),
        Event::Transaction(TxSeen {
            signature: [3; 64],
            slot: 100,
            index: 4,
            ok: true,
            keys: vec![key(1), key(2)],
            writable: vec![true, false],
            signers: Some(1),
            instructions: vec![
                IxSeen {
                    program: 1,
                    accounts: vec![0],
                    data: vec![8, 8],
                    outer: 0,
                    inner: None,
                    stack_height: Some(1),
                },
                IxSeen {
                    program: 1,
                    accounts: vec![],
                    data: vec![],
                    outer: 0,
                    inner: Some(0),
                    stack_height: None,
                },
            ],
            balances: vec![BalanceWrite {
                account: key(1),
                mint: key(4),
                wallet: key(5),
                token_program: key(6),
                amount: 77,
                before: None,
                slot: 100,
                tx_index: 4,
            }],
        }),
        Event::Slot(SlotSeen {
            slot: 100,
            parent: Some(99),
            status: SlotStatus::Dead,
        }),
        Event::Block(BlockSeen {
            slot: 100,
            height: 80,
            blockhash: [7; 32],
            unix_timestamp: Some(-1),
        }),
        Event::Gap(Gap {
            last: 3,
            resume: 9,
            cause: GapCause::Overflow,
        }),
        Event::Closed(Why::Cut),
    ];
    let mut records: Vec<Record> = events
        .into_iter()
        .enumerate()
        .map(|(i, event)| Record::Event {
            at_us: i as u64,
            event,
        })
        .collect();
    records.extend([
        Record::Seed {
            at_us: 10,
            read: Read {
                key: key(8),
                slot: 101,
                account: Some(Account {
                    data: Arc::from(vec![0u8; 40]),
                    owner: key(2),
                    lamports: 1,
                }),
            },
        },
        Record::Seed {
            at_us: 11,
            read: Read {
                key: key(9),
                slot: 101,
                account: None,
            },
        },
        Record::Frame(Frame {
            at_us: 12,
            session: 1,
            bytes: vec![0x0a, 0x01, 0x61],
        }),
        Record::Session(SessionMark {
            at_us: 13,
            session: 1,
            ended: Some(Ending {
                code: 14,
                message: "gone".to_string(),
                recorder: false,
            }),
        }),
        Record::Session(SessionMark {
            at_us: 13,
            session: 2,
            ended: Some(Ending {
                code: 1,
                message: "the recorder stopped".to_string(),
                recorder: true,
            }),
        }),
        Record::Asked(Frame {
            at_us: 13,
            session: 2,
            bytes: vec![0x4a, 0x02, 0x08, 0x01],
        }),
        Record::Exchange(Exchange {
            at_us: 14,
            took_us: 900,
            call: "jsonrpc".to_string(),
            request: b"{}".to_vec(),
            status: 429,
            headers: vec![("retry-after".to_string(), "2".to_string())],
            response: b"limited".to_vec(),
        }),
    ]);
    records
}

fn write(dir: &Path, header: &Header, records: &[Record]) -> PathBuf {
    let mut w = Writer::create(dir, header).expect("a writer");
    for r in records {
        w.put(r).expect("written");
    }
    w.finish().expect("finished")
}

fn read_all(r: &Recording) -> Vec<Record> {
    r.records().collect()
}

#[test]
fn what_is_written_reads_back_the_same_under_its_hash() {
    let dir = dir("round-trip");
    let header = Header {
        abilities: Abilities {
            write_order: true,
            blocks: true,
            from_slot: Some(150),
            max_keys: 5,
            retry_codes: vec![-32005, 7],
            ..Abilities::baseline()
        },
    };
    let records = every_record();
    let path = write(&dir, &header, &records);
    let recording = Recording::open(&path).expect("it opens");
    assert_eq!(recording.header(), &header);
    assert_eq!(read_all(&recording), records);
    let stats = recording.stats();
    assert_eq!(
        (stats.records, stats.events, stats.seeds, stats.frames),
        (14, 7, 2, 1)
    );
    assert_eq!((stats.sessions, stats.exchanges, stats.asked), (2, 1, 1));
    assert_eq!((stats.first_slot, stats.seed_low), (Some(100), Some(101)));
    // The name is the hash of the file's 1 MiB blocks' hashes, here one.
    let bytes = fs::read(&path).expect("its bytes");
    let block = dad_wire::pda::sha256v(&[&bytes]);
    assert_eq!(recording.name(), dad_wire::pda::sha256v(&[&block]));
    assert_eq!(
        path.file_name().and_then(|n| n.to_str()),
        Some(
            format!(
                "{}.dadrec",
                dad_source_replay::format::hex(&recording.name())
            )
            .as_str()
        )
    );
    // Written again, the same file: the same name.
    let again = write(&dir, &header, &records);
    assert_eq!(again, path);
}

#[test]
fn a_name_spans_blocks_and_the_content_has_no_time() {
    let dir = dir("blocks");
    let big: Vec<Record> = (0..3u64)
        .map(|i| {
            Record::Frame(Frame {
                at_us: i,
                session: 1,
                bytes: vec![i as u8; 700_000],
            })
        })
        .collect();
    let path = write(&dir, &Header::default(), &big);
    let recording = Recording::open(&path).expect("it opens");
    let bytes = fs::read(&path).expect("its bytes");
    assert!(bytes.len() > 2 << 20, "three blocks");
    let hashes: Vec<u8> = bytes
        .chunks(1 << 20)
        .flat_map(|b| dad_wire::pda::sha256v(&[b]))
        .collect();
    assert_eq!(recording.name(), dad_wire::pda::sha256v(&[&hashes]));
    // Other times: another file, the same content.
    let later: Vec<Record> = big
        .iter()
        .map(|r| match r {
            Record::Frame(f) => Record::Frame(Frame {
                at_us: f.at_us + 1_000,
                ..f.clone()
            }),
            other => other.clone(),
        })
        .collect();
    let other = Recording::open(&write(&dir, &Header::default(), &later)).expect("it opens");
    assert_ne!(other.name(), recording.name());
    assert_eq!(other.content(), recording.content());
    // Another byte of a frame: another content.
    let mut changed = big;
    if let Record::Frame(f) = &mut changed[1] {
        f.bytes[5] ^= 1;
    }
    let changed = Recording::open(&write(&dir, &Header::default(), &changed)).expect("opens");
    assert_ne!(changed.content(), recording.content());
}

#[test]
fn a_cut_file_is_refused_by_its_name() {
    let dir = dir("cut");
    let path = write(&dir, &Header::default(), &every_record());
    let whole = fs::read(&path).expect("its bytes");
    // Every length short of the whole, each cut in place under the
    // recording's own name: at a record's end before the end record, in a
    // record's length, in its body, in the magic.
    for len in 0..whole.len() {
        fs::write(&path, &whole[..len]).expect("cut");
        let refused = Recording::open(&path).expect_err("a cut file is refused");
        assert_eq!(refused.file, path, "named by its file");
        assert!(
            refused.to_string().contains(&path.display().to_string()),
            "{refused}"
        );
        match refused.defect {
            Defect::Cut { at } => assert_eq!(at, len as u64, "cut where it stops"),
            Defect::NotARecording => assert!(len < 8, "only a file shorter than its magic"),
            other => panic!("at {len}: {other:?}"),
        }
    }
    fs::write(&path, &whole).expect("whole again");
    Recording::open(&path).expect("whole, it opens");
}

#[test]
fn a_file_named_otherwise_or_changed_is_refused() {
    let dir = dir("named");
    let path = write(&dir, &Header::default(), &every_record());
    let other = dir.join("corpus.dadrec");
    fs::copy(&path, &other).expect("copied");
    let refused = Recording::open(&other).expect_err("not its name");
    assert!(
        matches!(&refused.defect, Defect::NotItsName { named, .. } if named == "corpus.dadrec"),
        "{refused}"
    );
    // A byte changed inside a frame's bytes reads, and is not its name.
    let mut bytes = fs::read(&path).expect("its bytes");
    let at = bytes
        .windows(3)
        .position(|w| w == [0x0a, 0x01, 0x61])
        .expect("the frame's bytes");
    bytes[at + 2] = 0x62;
    fs::write(&path, &bytes).expect("changed");
    let refused = Recording::open(&path).expect_err("not its name");
    assert!(
        matches!(refused.defect, Defect::NotItsName { .. }),
        "{refused}"
    );
    // A byte after the end.
    bytes[at + 2] = 0x61;
    bytes.push(0);
    fs::write(&path, &bytes).expect("longer");
    let refused = Recording::open(&path).expect_err("bytes after the end");
    assert!(
        matches!(refused.defect, Defect::Bad { what, .. } if what.contains("after the end")),
        "{refused}"
    );
}

#[test]
fn a_record_that_does_not_read_is_named_with_its_byte() {
    let dir = dir("bad");
    let records = [Record::Event {
        at_us: 0,
        event: Event::Closed(Why::Ended),
    }];
    let path = write(&dir, &Header::default(), &records);
    let mut bytes = fs::read(&path).expect("its bytes");
    // The event's `why`, the last byte of its record: 6 is no such word.
    let at = bytes.len() - 5 - 8 - 1;
    assert_eq!(bytes[at], 2, "the record of `Ended`");
    bytes[at] = 6;
    fs::write(&path, &bytes).expect("changed");
    let refused = Recording::open(&path).expect_err("does not read");
    assert!(
        matches!(refused.defect, Defect::Bad { at: a, what } if a == at as u64 && what.contains("why")),
        "{refused}"
    );
    // A writer dropped before it finished leaves nothing.
    let w = Writer::create(&dir, &Header::default()).expect("a writer");
    drop(w);
    let left: Vec<_> = fs::read_dir(&dir)
        .expect("listed")
        .map(|e| e.expect("an entry").file_name())
        .collect();
    assert_eq!(left.len(), 1, "{left:?}");
}

/// The name a file's bytes give it: `<hash>.dadrec`.
fn named(bytes: &[u8]) -> String {
    let hashes: Vec<u8> = bytes
        .chunks(1 << 20)
        .flat_map(|b| dad_wire::pda::sha256v(&[b]))
        .collect();
    format!(
        "{}.dadrec",
        dad_source_replay::format::hex(&dad_wire::pda::sha256v(&[&hashes]))
    )
}

/// Writes `bytes` under the name its bytes give it, so that only what
/// reads them can refuse it.
fn renamed(dir: &Path, bytes: &[u8]) -> PathBuf {
    let path = dir.join(named(bytes));
    fs::write(&path, bytes).expect("written");
    path
}

#[test]
fn a_count_the_bytes_left_cannot_hold_is_refused_where_it_stands() {
    let dir = dir("counts");
    let tx = Event::Transaction(TxSeen {
        signature: [1; 64],
        slot: 5,
        index: 0,
        ok: true,
        keys: vec![key(1), key(2)],
        writable: vec![true, true],
        signers: None,
        instructions: vec![],
        balances: vec![],
    });
    let path = write(
        &dir,
        &Header::default(),
        &[Record::Event {
            at_us: 0,
            event: tx,
        }],
    );
    let mut bytes = fs::read(&path).expect("its bytes");
    fs::remove_file(&path).expect("removed");
    // The count of keys: after the record's head, its time, the event's
    // kind, the signature, the slot, the index and `ok`.
    let header = 8 + 5 + 2 + 1 + 12 + 4;
    let count = header + 5 + 8 + 1 + 64 + 8 + 4 + 1;
    assert_eq!(&bytes[count..count + 4], &2u32.to_le_bytes());
    // Three keys, where the bytes left hold two and a few more.
    bytes[count..count + 4].copy_from_slice(&3u32.to_le_bytes());
    let refused = Recording::open(&renamed(&dir, &bytes)).expect_err("does not read");
    assert_eq!(
        refused.defect,
        Defect::Bad {
            at: count as u64,
            what: "a transaction"
        },
        "{refused}"
    );
    // The header's count of retry codes at the most a `u32` holds, with
    // no bytes for them: refused at the count, nothing reserved for it.
    let path = write(&dir, &Header::default(), &[]);
    let mut bytes = fs::read(&path).expect("its bytes");
    fs::remove_file(&path).expect("removed");
    let codes = 8 + 5 + 2 + 1 + 12;
    assert_eq!(&bytes[codes..codes + 4], &0u32.to_le_bytes());
    bytes[codes..codes + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    let refused = Recording::open(&renamed(&dir, &bytes)).expect_err("does not read");
    assert_eq!(
        refused.defect,
        Defect::Bad {
            at: codes as u64,
            what: "the abilities"
        },
        "{refused}"
    );
}

#[test]
fn an_end_that_miscounts_the_records_is_refused() {
    let dir = dir("end-count");
    let path = write(&dir, &Header::default(), &every_record());
    let mut bytes = fs::read(&path).expect("its bytes");
    fs::remove_file(&path).expect("removed");
    let at = bytes.len() - 8;
    assert_eq!(&bytes[at..], &15u64.to_le_bytes(), "the header and 14");
    bytes[at..].copy_from_slice(&14u64.to_le_bytes());
    let refused = Recording::open(&renamed(&dir, &bytes)).expect_err("miscounted");
    assert!(
        matches!(refused.defect, Defect::Bad { what, .. } if what.contains("end record")),
        "{refused}"
    );
}
