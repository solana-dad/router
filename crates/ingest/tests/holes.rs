//! **Holes and repairs, on a played provider**: a withheld slot is a hole
//! and a skipped one is not; a hole of 40 slots is closed by the keys its
//! blocks wrote; what no block named is kept, and verified once the repair
//! is done; a read below the hole's end does not close it; a block too
//! large for one answer is read by its transactions; a block the
//! node lost and the repair reads again instead; a dead slot's write and a
//! forked one are replaced by reads.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use common::{
    accounts_asked, background, blocks_asked, key, store, wait_until, write, Faults, Keep,
    StopOnDrop, OWNER,
};
use dad_ingest::model::Recorder;
use dad_ingest::{
    inbox, queue, run, Event, GapCause, Repair, Report, Role, SessionOpened, SlotSeen, SlotStatus,
    Stop, TxSeen, QUEUE_BYTES,
};
use dad_source::{
    Abilities, Blockhash, Feed, IxSeen, Lane, OwnerFilter, PoolNote, Read, Reader, Reading,
    ScanFilter, Want, WantCell,
};
use dad_source_jsonrpc::{JsonRpc, Settings};
use dad_source_replay::{Fault, Header, Record, Recording, Replay, ReplayReader, Script, Writer};
use dad_store::{Account, Address, Got, Store};

/// The slots of the made-up chain.
const FIRST: u64 = 100;
const LAST: u64 = 260;
/// A slot its leader skipped: 121's parent is 119.
const SKIPPED: u64 = 120;
/// A slot said dead after it wrote the account 7.
const DEAD: u64 = 130;
/// A slot off the fork: it wrote the account 8; 136's parent is 134.
const FORKED: u64 = 135;
/// The slots a fault withholds: forty, which write the accounts 1 to 5.
const WITHHELD: (u64, u64) = (141, 180);

fn transaction(slot: u64, keys: &[u8]) -> TxSeen {
    let mut all: Vec<Address> = keys.iter().map(|k| key(*k)).collect();
    all.push(OWNER);
    let n = keys.len() as u8;
    let mut signature = [0u8; 64];
    signature[..8].copy_from_slice(&slot.to_le_bytes());
    TxSeen {
        signature,
        slot,
        index: 0,
        ok: true,
        writable: (0..=keys.len()).map(|at| at < keys.len()).collect(),
        signers: None,
        keys: all,
        instructions: vec![IxSeen {
            program: n,
            accounts: (0..n).collect(),
            data: Vec::new(),
            outer: 0,
            inner: None,
            stack_height: None,
        }],
        balances: Vec::new(),
    }
}

fn slot(slot: u64, parent: u64, status: SlotStatus) -> Event {
    Event::Slot(SlotSeen {
        slot,
        parent: Some(parent),
        status,
    })
}

/// The canonical bytes of an account a fork wrote: what the node holds.
fn canonical(k: u8, slot: u64) -> Read {
    Read {
        key: key(k),
        slot,
        account: Some(Account {
            data: vec![k, 0xCA, slot as u8].into(),
            owner: OWNER,
            lamports: 1_000,
        }),
    }
}

/// **The made-up chain**: the accounts 1 to 20 written at its first slot;
/// the account 21 at every slot; in the withheld slots one of 1 to 5 as
/// well; a skipped slot, a dead one and a forked one. Each slot is
/// processed and confirmed, but the fork, which is only processed.
fn recording(name: &str) -> Recording {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("holes")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let abilities = Abilities {
        transactions: true,
        slot_parents: true,
        dead_slots: true,
        blocks: true,
        ..Abilities::baseline()
    };
    let mut records: Vec<Record> = Vec::new();
    let event = |records: &mut Vec<Record>, e: Event| {
        let at_us = records.len() as u64;
        records.push(Record::Event { at_us, event: e });
    };
    let seed = |records: &mut Vec<Record>, read: Read| {
        let at_us = records.len() as u64;
        records.push(Record::Seed { at_us, read });
    };
    event(
        &mut records,
        Event::Opened(SessionOpened {
            session: 1,
            replays_from: None,
        }),
    );
    let mut parent = FIRST - 1;
    for s in FIRST..=LAST {
        if s == SKIPPED {
            continue;
        }
        let keys: Vec<u8> = match s {
            FIRST => (1..=20).collect(),
            DEAD => vec![7],
            FORKED => vec![8],
            _ if (WITHHELD.0..=WITHHELD.1).contains(&s) => {
                vec![((s - WITHHELD.0) % 5 + 1) as u8, 21]
            }
            _ => vec![21],
        };
        for k in &keys {
            event(&mut records, Event::Account(write(*k, s, (s % 251) as u8)));
        }
        event(&mut records, Event::Transaction(transaction(s, &keys)));
        event(&mut records, slot(s, parent, SlotStatus::Processed));
        match s {
            DEAD => {
                // The node holds the account as the chain has it.
                seed(&mut records, canonical(7, DEAD + 1));
                event(
                    &mut records,
                    Event::Slot(SlotSeen {
                        slot: s,
                        parent: None,
                        status: SlotStatus::Dead,
                    }),
                );
            }
            FORKED => seed(&mut records, canonical(8, FORKED + 1)),
            _ => {
                event(&mut records, slot(s, parent, SlotStatus::Confirmed));
                parent = s;
            }
        }
    }
    let mut w = Writer::create(&dir, &Header { abilities }).unwrap();
    for r in &records {
        w.put(r).unwrap();
    }
    Recording::open(&w.finish().unwrap()).unwrap()
}

/// What a play left: the store, what the background asked, the report.
struct Played {
    store: Arc<Store>,
    asked: Arc<Mutex<Vec<common::Asking>>>,
    report: Report,
    /// The coverage, and whether the accounts 6 to 20 were unverified,
    /// seen once the hole was noted and before the background read.
    noted: (u64, u64, bool),
}

/// **Plays `script` through the loop**, the background held until the
/// withheld hole is noted, then reading with `faults`, until the repair
/// of the hole is done.
fn play(
    name: &str,
    script: Script,
    faults: Arc<Faults>,
    until: impl Fn(&Report) -> bool,
) -> Played {
    play_read_by(name, script, faults, |reader| reader, until)
}

/// [`play`], the jobs read by what `by` makes of the recording's reader.
fn play_read_by<R: Reader + 'static>(
    name: &str,
    script: Script,
    faults: Arc<Faults>,
    by: impl FnOnce(ReplayReader) -> R,
    until: impl Fn(&Report) -> bool,
) -> Played {
    let replay = Replay::new(recording(name)).script(script);
    let (feed, reader) = replay.start();
    let reader = by(reader);
    let store = store();
    let (queue, sink) = queue(QUEUE_BYTES);
    let queue = queue.abilities(feed.abilities());
    let sink = Arc::new(Mutex::new(sink));
    let (inbox, _poster) = inbox();
    let repairs = inbox.repairs();
    let stop = Stop::new();
    let asked = Arc::new(Mutex::new(Vec::new()));
    faults.held.store(true, Ordering::Release);
    let want = Arc::new(WantCell::new(Want {
        owners: vec![OwnerFilter {
            owner: OWNER,
            prefix: Vec::new(),
            len: None,
            at: None,
        }],
        keys: Vec::new(),
        programs: vec![OWNER],
    }));
    let reading = background(
        repairs.clone(),
        reader,
        stop.clone(),
        faults.clone(),
        asked.clone(),
    );
    let feeding = {
        let (stop, sink) = (stop.clone(), sink.clone());
        std::thread::spawn(move || Box::new(feed).run(want, Box::new(Keep(sink)), stop))
    };
    let noted = std::thread::scope(|s| {
        let _guard = StopOnDrop(stop.clone());
        let looping = {
            let (store, stop) = (store.clone(), stop.clone());
            s.spawn(move || {
                let follower = Recorder::new().claims(OWNER, Role::Pool);
                run(queue, inbox, store.writer().unwrap(), follower, stop)
            })
        };
        assert!(
            wait_until(20, || store.coverage().covered_since > WITHHELD.1),
            "the withheld hole is noted"
        );
        let c = store.coverage();
        let noted = (
            c.covered_since,
            c.reread_done_to,
            (9..=20).all(|k| match store.get(&key(k)) {
                Got::Present(_, slot, _) => store.unverified(slot),
                _ => false,
            }),
        );
        faults.held.store(false, Ordering::Release);
        let done = wait_until(30, || until(&repairs.report()));
        stop.stop();
        looping.join().unwrap();
        assert!(done, "the repair ends: {:?}", repairs.report());
        noted
    });
    let _ = feeding.join();
    let _ = reading.join();
    Played {
        report: repairs.report(),
        store,
        asked,
        noted,
    }
}

fn bytes(store: &Store, k: u8) -> Option<(Vec<u8>, u64)> {
    match store.get(&key(k)) {
        Got::Present(a, slot, _) => Some((a.data.to_vec(), slot)),
        _ => None,
    }
}

fn withheld() -> Script {
    Script::new().with(Fault::Withhold {
        first: WITHHELD.0,
        last: WITHHELD.1,
        notice: false,
    })
}

/// **Holes, their repair, and a dead slot and a fork.**
///
/// - Forty slots withheld, with no word of the stream, are a hole,
///   found by the parent of the slot after them; the skipped slot is
///   none (red: the parent not read);
/// - The hole is closed by its blocks' keys only: the 41 blocks of
///   its slots are read, and the accounts 1 to 5 that they wrote and the
///   feed did not write again, nothing else (red: every key read again);
/// - The accounts no block named are kept with their bytes,
///   unverified while the repair runs and verified once it is done (red:
///   a hole's accounts unverified until read again, as the end of a
///   repair by blocks never comes);
/// - The dead slot's write and the forked one are replaced by reads
///   of a later slot (red: the status ignored).
#[test]
fn a_withheld_hole_is_closed_by_its_blocks_keys_and_nothing_is_lost() {
    let p = play("blocks", withheld(), Arc::default(), |r| {
        r.repaired_by_blocks >= 1 && r.backlog == 0
    });
    let r = &p.report;
    // 12.
    assert_eq!(r.gaps_of(GapCause::ParentMissing), 1, "{r:?}");
    assert_eq!(r.gaps_of(GapCause::Started), 1, "{r:?}");
    assert_eq!(r.gaps.iter().sum::<u64>(), 2, "the skipped slot is no hole");
    let truth = Replay::new(recording("truth")).script(withheld()).truth();
    assert_eq!(truth.len(), 1);
    assert_eq!(p.noted.0, truth[0].resume);
    // 16.
    assert_eq!(
        blocks_asked(&p.asked),
        (WITHHELD.0..=WITHHELD.1 + 1).collect::<Vec<_>>()
    );
    // The account 21, written again past the hole, needs no read.
    let mut wrote: Vec<Address> = (1..=5).map(key).collect();
    wrote.sort();
    assert_eq!(accounts_asked(&p.asked, Repair::Hole), wrote);
    assert_eq!((r.repaired_by_blocks, r.blocks_given_up), (1, 0));
    // 74.
    assert!(p.noted.2, "unverified while the repair runs");
    assert!(p.noted.1 < p.noted.0);
    let c = p.store.coverage();
    assert_eq!(
        (c.covered_since, c.reread_done_to),
        (WITHHELD.1 + 1, WITHHELD.1 + 1)
    );
    for k in (6..=20u8).filter(|k| ![7, 8].contains(k)) {
        assert_eq!(
            bytes(&p.store, k),
            Some((vec![k, FIRST as u8, FIRST as u8], FIRST))
        );
        assert!(!p.store.unverified(FIRST));
    }
    for k in 1..=5u8 {
        let (data, slot) = bytes(&p.store, k).unwrap();
        assert!(slot > WITHHELD.1, "read past the hole: {slot}");
        let last = (WITHHELD.0..=WITHHELD.1)
            .filter(|s| (s - WITHHELD.0) % 5 + 1 == u64::from(k))
            .max()
            .unwrap();
        assert_eq!(
            data,
            vec![k, last as u8, last as u8],
            "its last write in the hole"
        );
    }
    // 13.
    // The forked slot is left as soon as the slot after it is processed
    // on another fork, not at the confirmation.
    assert_eq!((r.dead_slots, r.forks, r.forks_at_tip), (1, 0, 1), "{r:?}");
    assert_eq!(
        bytes(&p.store, 7).unwrap().0,
        vec![7, 0xCA, (DEAD + 1) as u8]
    );
    assert_eq!(
        bytes(&p.store, 8).unwrap().0,
        vec![8, 0xCA, (FORKED + 1) as u8]
    );
    assert!(p.store.dead_slots().is_empty());
    let dead: BTreeMap<_, _> = accounts_asked(&p.asked, Repair::Dead)
        .into_iter()
        .map(|k| (k, ()))
        .collect();
    assert_eq!(dead.into_keys().collect::<Vec<_>>(), [key(7), key(8)]);
}

/// **A read below the hole's end does not close it**: a node behind
/// answers the repair's reads at the hole's last slot, one below its end;
/// each is asked again, the repair is not done, until the node answers
/// past the hole (red: a read below the end taken as a repair; a read one
/// slot below it).
#[test]
fn a_read_below_the_holes_end_does_not_close_it() {
    let faults = Arc::new(Faults::default());
    // One slot behind the hole's end: the boundary.
    faults.behind.store(WITHHELD.1, Ordering::Release);
    let behind = faults.clone();
    let p = play("behind", withheld(), faults, move |r| {
        if r.reads_below >= 12 && r.repaired_by_blocks == 0 {
            behind.behind.store(0, Ordering::Release);
        }
        r.repaired_by_blocks >= 1 && r.backlog == 0
    });
    assert!(p.report.reads_below >= 12, "{:?}", p.report);
    assert!(p.report.reads >= 6);
    for k in 1..=5u8 {
        assert!(bytes(&p.store, k).unwrap().1 > WITHHELD.1);
    }
}

/// The slot whose block is past the endpoint's size cap.
const LARGE: u64 = WITHHELD.0 + 20;

/// **An endpoint that caps the size of an answer**: the block of
/// [`LARGE`] with its transactions' accounts is refused, its signatures
/// are given, and each transaction alone. One of them wrote the accounts
/// 1 and 10; the other failed, the account 9 in it.
fn size_capped_endpoint() -> SocketAddr {
    fn answer(body: &str) -> String {
        let written = |k: u8| format!("{{\"pubkey\":\"{}\",\"writable\":true}}", key(k));
        let transaction = |err: &str, keys: &[u8]| {
            let keys: Vec<String> = keys.iter().map(|k| written(*k)).collect();
            format!(
                "\"result\":{{\"slot\":{LARGE},\"meta\":{{\"err\":{err}}},\"transaction\":{{\"message\":{{\"accountKeys\":[{}]}}}}}}",
                keys.join(",")
            )
        };
        if body.contains("getTransaction") && body.contains("\"wrote\"") {
            transaction("null", &[1, 10])
        } else if body.contains("getTransaction") {
            transaction("{\"InstructionError\":[0,{\"Custom\":1}]}", &[9])
        } else if body.contains("\"signatures\"") {
            "\"result\":{\"signatures\":[\"wrote\",\"failed\"]}".to_string()
        } else {
            "\"error\":{\"code\":-32054,\"message\":\"response exceeds this endpoint's size cap\"}"
                .to_string()
        }
    }
    fn serve(mut stream: TcpStream) -> std::io::Result<()> {
        let mut got = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let text = String::from_utf8_lossy(&got).to_string();
            // The body is one object, and the last thing of a request.
            let Some((_, body)) = text
                .split_once("\r\n\r\n")
                .filter(|(_, b)| b.ends_with('}'))
            else {
                let n = stream.read(&mut buf)?;
                if n == 0 {
                    return Ok(());
                }
                got.extend_from_slice(&buf[..n]);
                continue;
            };
            let id: String = body
                .split("\"id\":")
                .nth(1)
                .unwrap_or("0")
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            let out = format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},{}}}", answer(body));
            write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{out}",
                out.len()
            )?;
            got.clear();
        }
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || serve(stream));
        }
    });
    at
}

/// The recording's reader, the block of [`LARGE`] asked of an endpoint.
struct LargeBlock {
    recorded: ReplayReader,
    endpoint: JsonRpc,
    runtime: tokio::runtime::Runtime,
}

impl Reader for LargeBlock {
    fn abilities(&self) -> Abilities {
        self.recorded.abilities()
    }

    fn accounts<'a>(&'a self, keys: &'a [Address], lane: Lane) -> Reading<'a, Vec<Read>> {
        self.recorded.accounts(keys, lane)
    }

    fn block_writes<'a>(&'a self, slot: u64) -> Reading<'a, Option<Vec<Address>>> {
        if slot != LARGE {
            return self.recorded.block_writes(slot);
        }
        let read = self.runtime.block_on(self.endpoint.block_writes(slot));
        Box::pin(async { read })
    }

    fn scan<'a>(&'a self, f: &'a ScanFilter) -> Reading<'a, Vec<Address>> {
        self.recorded.scan(f)
    }

    fn pools_of<'a>(&'a self, mint: &'a Address) -> Reading<'a, Option<Vec<PoolNote>>> {
        self.recorded.pools_of(mint)
    }

    fn blockhash<'a>(&'a self) -> Reading<'a, Blockhash> {
        self.recorded.blockhash()
    }

    fn priority_fees<'a>(&'a self, accounts: &'a [Address]) -> Reading<'a, Vec<u64>> {
        self.recorded.priority_fees(accounts)
    }
}

/// **A block too large for one answer does not have everything read
/// again**: the endpoint refuses one block of a short hole for the size of
/// its answer; what it wrote is read by its transactions, the hole is
/// closed by its blocks, and nothing else is read: not the accounts no
/// block wrote, nor the one a failed transaction names (red: the refusal
/// asked for three times, then all that is held read again).
#[test]
fn a_block_too_large_for_one_answer_does_not_have_everything_read_again() {
    let p = play_read_by(
        "large-block",
        withheld(),
        Arc::default(),
        |recorded| {
            let mut s = Settings::new(format!("http://{}", size_capped_endpoint()));
            s.abilities = Some(Abilities {
                blocks: true,
                ..Abilities::baseline()
            });
            LargeBlock {
                recorded,
                endpoint: JsonRpc::new(s).unwrap(),
                runtime: tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap(),
            }
        },
        // The start's own hole is read again in any case.
        |r| r.repaired_by_blocks + r.blocks_given_up >= 1 && r.backlog == 0,
    );
    let r = &p.report;
    assert_eq!(
        (r.repaired_by_blocks, r.blocks_given_up, r.failed),
        (1, 0, 0),
        "{r:?}"
    );
    let mut wrote: Vec<Address> = (1..=5).chain([10]).map(key).collect();
    wrote.sort();
    assert_eq!(accounts_asked(&p.asked, Repair::Hole), wrote);
    assert!(!p.store.unverified(FIRST));
}

/// **Rereads that survive lost blocks**: the node never gives one block
/// of the hole; asked three times, the repair reads again what is held
/// below the hole's end instead, and is done (red: the block asked for
/// ever, the repair never done).
#[test]
fn a_block_the_node_lost_and_the_repair_reads_again_instead() {
    let faults = Arc::new(Faults::default());
    faults.lost_block.store(WITHHELD.0 + 20, Ordering::Release);
    let p = play("lost-block", withheld(), faults, |r| {
        r.repaired_by_reread >= 2 && r.backlog == 0
    });
    let r = &p.report;
    assert_eq!(r.blocks_given_up, 1, "{r:?}");
    assert_eq!(r.repaired_by_blocks, 0);
    assert!(r.failed >= 3);
    // Every account held below the hole's end was read again (7 and 8
    // were, as the chain left the slots they were written at).
    let asked = accounts_asked(&p.asked, Repair::Hole);
    for k in (1..=20u8).filter(|k| ![7, 8].contains(k)) {
        assert!(asked.contains(&key(k)), "{k}");
    }
    assert!(!p.store.unverified(FIRST));
}
