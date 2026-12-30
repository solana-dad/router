//! **Every fault of a feed and a node, through a router**: a router of
//! the kit's venues started on a made-up feed and node ([`node::Hand`],
//! [`node::Node`]), or on a played provider (`dad_source_replay`), with a
//! fault; what it holds and what it says after.
//!
//! These files are compiled into the crate's own tests (`lib.rs`), so that
//! a router can be started with the times of its tasks a hundred times
//! shorter ([`SHORT`]): a minute of silence plays in 0.6 s. The rules are
//! the same; each constant itself is held at its own value by the unit
//! tests of its task.
//!
//! | Fault | Made-up feed | Player |
//! |---|---|---|
//! | the stream closed 20 s | [`stream::a_stream_closed_20_s_is_repaired_and_never_silent`] | a cut |
//! | a feed that speaks of slots long gone (red `store_behind`, green once caught up) | [`stream::a_feed_that_speaks_late_is_red_until_it_catches_up`] | |
//! | one wrong slot from the node (red until its next answer, no red at the feed's pauses after) | [`stream::one_wrong_slot_from_the_node_is_gone_at_its_next_answer`] | |
//! | a feed cut while the chain goes on (red `store_behind` within a few slots) | [`stream::a_feed_cut_while_the_chain_goes_on_is_red_within_a_few_slots`] | |
//! | the socket silent 90 s (session ends at 15 s, red at 60 s) | [`stream::a_feed_silent_90_s_is_red_from_60_s_and_green_once_slots_come`], [`stream::only_a_slot_keeps_a_feed_from_silent`] | a pause in the recording |
//! | a gap notice | [`stream::a_hole_the_stream_announces_is_repaired_by_its_blocks`] | withheld, said |
//! | a quote while a cut is repaired (read the pools behind the gate, or refuse) | [`stream::a_quote_during_a_repair_reads_the_pools_behind_the_gate_or_is_refused`] | |
//! | a whole slot withheld, no notice | [`stream::a_slot_withheld_with_no_notice_is_a_hole_repaired`] | withheld |
//! | a slot dead after its writes | [`stream::a_slot_dead_after_its_writes_is_read_again`] | a recorded dead slot |
//! | a drop on a provider that replays | [`stream::a_drop_on_a_provider_that_replays_is_no_hole`] | a recorded replay |
//! | the queue stays full | [`stream::a_queue_full_for_2_s_cuts_with_a_hole_repaired`] | the same events, recorded |
//! | reads 5 s to first byte | [`reads::slow_reads_are_read_eight_at_a_time_and_the_repair_ends`] | slow calls |
//! | 429 for 105 s | [`reads::limited_for_105_s_is_never_stalled_and_never_asked_in_a_loop`] | limited calls |
//! | `reread_stalled` both ways | [`reads::a_repair_with_no_progress_for_300_s_is_stalled_until_the_node_answers`] | limited calls |
//! | a block failing six times | [`reads::reads_that_fail_six_times_are_asked_again`], [`reads::a_block_the_node_never_gives_is_asked_three_times_then_read_again`] | calls refused by a restart |
//! | a restart at 30 % of a repair | [`reads::a_provider_that_restarts_during_a_repair_loses_nothing`] | a restart |
//! | the subscription refused | [`inputs::a_subscription_refused_after_one_narrowing_is_red_and_once_is_not`] | none: a player is never refused |
//! | `Rent` absurd | [`inputs::a_rent_above_the_ceiling_is_red_until_a_right_one`] | recorded |
//! | the clock stops | [`inputs::a_clock_that_stops_is_read_from_the_node_and_red_when_the_node_lags_too`] | recorded |
//! | the clock read each while only when behind | [`inputs::the_clock_is_asked_of_the_node_only_while_the_feeds_copy_is_behind`] | |
//! | the watched inputs read at the start | [`inputs::the_watched_inputs_are_read_from_the_node_at_the_start`] | reads beside the recording |
//! | a node that answers an old clock | [`inputs::a_node_that_answers_an_old_clock_is_asked_again_each_turn`] | |
//! | the blockhash follows the feed's block meta | [`fresh::a_blockhash_follows_the_feeds_block_meta_and_the_node_is_not_asked`] | |
//! | a silent node, no block meta | [`fresh::a_silent_node_leaves_no_blockhash_once_51_slots_passed`] | |
//! | the feed and the node silent together | [`fresh::the_feed_and_the_node_silent_together_leave_no_blockhash_past_its_time`] | |
//! | a node ahead of the feed | [`fresh::a_hash_from_a_node_ahead_of_the_feed_is_aged_from_the_head_then`] | |
//! | the loops' periods; a loop that panics | [`fresh::each_loop_reads_on_its_own_period`], [`fresh::a_loop_that_panics_turns_readiness_red`] | |
//! | a full disk during a save; a cut, bad or foreign snapshot | [`snapshot::a_snapshot_cut_bad_foreign_or_unwritable_never_stops_a_start`] | the restart on a player |
//! | the stop saves first, every wait capped | [`snapshot::the_stop_saves_first_and_waits_for_it_15_s_at_most`] | |
//! | a save that does not end holds nothing else | [`snapshot::a_save_that_does_not_end_leaves_readiness_and_the_scrape_alone`] | |
//! | a save that left accounts out, or held too little | [`snapshot::a_save_that_left_accounts_out_or_held_too_little_is_said`] | |
//! | a snapshot that is no plain file | [`snapshot::a_snapshot_that_is_no_plain_file_does_not_hold_the_start`] | |
//! | `store_unread` both ways: loaded and not read again | [`snapshot::a_loaded_pool_is_gated_and_quotes_nothing_until_read_again`] | |
//! | `store_unread` both ways: holes in a row, none repaired before the next | [`stream::holes_in_a_row_that_refuse_every_quote_are_red_until_repaired`]; green: [`stream::one_hole_soon_repaired_leaves_the_router_ready`], [`stream::holes_in_a_row_each_repaired_leave_the_router_ready`], [`stream::holes_in_a_row_that_leave_a_pool_served_are_not_red`], [`stream::holes_in_a_row_that_leave_half_the_pools_served_are_not_red`] | |
//! | `store_unread` both ways: everything held read again, most pools behind the gate meanwhile | [`stream::a_long_reread_that_keeps_most_pools_behind_is_red_until_half_are_served`]; green: [`stream::a_reread_soon_done_leaves_the_router_ready`] | |
//!
//! Two faults of 10.5 are held elsewhere: **a structure unable to admit**
//! by the router's own tests (`cannot_admit:<part>` both ways in
//! `tests/start.rs`, `memory_cap_too_small` both ways in `src/tests.rs`);
//! **a frame over the message limit** by the feed that reads it (the
//! account is left out and listed by the gRPC feed); a router cannot
//! read it from the node yet, as no feed tells it which accounts it left
//! out.

mod fresh;
mod holes;
mod inputs;
pub(crate) mod node;
mod reads;
mod snapshot;
mod stream;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dad_api::{Code, ReadyView};
use dad_source::{
    Abilities, AccountWrite, Event, Feed, IxSeen, Reader, SessionOpened, SlotSeen, SlotStatus,
    TxSeen, WriteOrder,
};
use dad_source_replay::{Header, Record, Recording, Writer as Recorder};
use dad_store::Got;
use dad_testkit::curve::{CurveSpec, CurveState, PROGRAM as CURVE_PROGRAM};
use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};
use dad_token::address::{CLOCK_SYSVAR, RENT_SYSVAR};
use dad_venue::{Account, Address};

use crate::settings::{Builds, OnUnverified};
use crate::start::{begin, Inside};
use crate::tasks::Times;
use crate::{Extras, Module, Router, Settings};

use node::Node;

/// **The tasks' times, a hundred times shorter**, but the deploy's.
pub const SHORT: Times = Times {
    silent: Duration::from_millis(600),
    // Ten times shorter only: a feed whose slots come a few milliseconds
    // apart on a loaded machine would read as quiet, a node's answer later
    // than `blind` as none.
    behind_ask: Duration::from_millis(100),
    blind: Duration::from_millis(320),
    late_ask: Duration::from_millis(100),
    clock_every: Duration::from_millis(10),
    // Not shortened, as the deploy's below: a blockhash and the chain's
    // fees are asked on their own periods.
    blockhash_every: Duration::from_secs(2),
    price_every: Duration::from_secs(20),
    blockhash_most_age: Duration::from_secs(20),
    stalled: Duration::from_secs(3),
    // Twenty times shorter, as the node's slot it is read beside
    // (`late_ask`).
    blocked: Duration::from_millis(750),
    backoff_first: Duration::from_micros(2_500),
    backoff_most: Duration::from_millis(40),
    save_wait: Duration::from_millis(150),
    // Not shortened: the deploy's reads would take the faults a test
    // counts by calls (the next failing, a provider down after so many)
    // before the repair they are meant for. The deploy's own test reads
    // it on a shorter period.
    deploy_every: Duration::from_secs(60),
    unseen: Duration::from_millis(600),
    census_after: Duration::from_millis(600),
};

/// The time a test waits for what must come at last, however slowly the
/// machine runs it: only what never comes takes so long.
pub const AT_LAST: Duration = Duration::from_secs(60);

/// The first slot of the made-up chain.
pub const FIRST: u64 = 1_000;

/// The pools of the made-up chain.
pub const POOLS: u8 = 8;

/// What every made-up provider can do: transactions, parents and dead
/// slots, blocks, holes said in the stream.
pub fn abilities() -> Abilities {
    Abilities {
        transactions: true,
        slot_parents: true,
        dead_slots: true,
        blocks: true,
        gap_notice: true,
        ..Abilities::baseline()
    }
}

fn kit() -> Vec<Module> {
    vec![
        Module::new(&KIT_CURVE),
        Module::new(&KIT_VAULTS),
        Module::new(&KIT_WALK),
    ]
}

/// The coin of the pool `n`.
pub fn coin(n: u8) -> Address {
    let mut a = [0x60; 32];
    a[0] = n;
    Address::new_from_array(a)
}

/// The address of the pool `n`: a launch curve of the kit, held by the
/// store as any venue's account.
pub fn pool(n: u8) -> Address {
    CurveSpec::new(coin(n)).key()
}

/// The pools' addresses.
pub fn pools() -> Vec<Address> {
    (0..POOLS).map(pool).collect()
}

/// The pool `n`'s account as of `value`, which its bytes carry.
pub fn curve(n: u8, value: u64) -> Account {
    CurveSpec {
        coin: coin(n),
        state: CurveState {
            real_quote: value,
            ..CurveState::LAUNCH
        },
    }
    .account()
}

fn sysvar(data: Vec<u8>) -> Account {
    Account {
        data: data.into(),
        owner: Address::from_str_const("Sysvar1111111111111111111111111111111111111"),
        lamports: 1_169_280,
    }
}

/// The `Clock` sysvar of `slot`.
pub fn clock(slot: u64) -> Account {
    let mut data = vec![0u8; 40];
    data[..8].copy_from_slice(&slot.to_le_bytes());
    data[16..24].copy_from_slice(&(slot / 432_000).to_le_bytes());
    data[32..40].copy_from_slice(&1_700_000_000i64.to_le_bytes());
    sysvar(data)
}

/// The `Rent` sysvar at `per_byte` lamports a byte-year.
pub fn rent(per_byte: u64) -> Account {
    let mut data = per_byte.to_le_bytes().to_vec();
    data.extend_from_slice(&2.0f64.to_le_bytes());
    data.push(50);
    sysvar(data)
}

/// `account` written at `key` at `slot`.
pub fn write(key: Address, account: &Account, slot: u64) -> Event {
    Event::Account(AccountWrite {
        key,
        owner: account.owner,
        lamports: account.lamports,
        data: account.data.clone(),
        slot,
        order: WriteOrder::UNKNOWN,
        cause: None,
    })
}

/// A session opened, `n`-th, replaying from `from`.
pub fn opened(session: u16, replays_from: Option<u64>) -> Event {
    Event::Opened(SessionOpened {
        session,
        replays_from,
    })
}

/// The slot lane's word of `slot`.
pub fn slot(slot: u64, parent: Option<u64>, status: SlotStatus) -> Event {
    Event::Slot(SlotSeen {
        slot,
        parent,
        status,
    })
}

/// A successful transaction of the curves' program at `slot`, writing
/// `keys`.
pub fn transaction(slot: u64, keys: &[Address]) -> Event {
    let mut all = keys.to_vec();
    all.push(CURVE_PROGRAM);
    let n = keys.len() as u8;
    let mut signature = [0u8; 64];
    signature[..8].copy_from_slice(&slot.to_le_bytes());
    Event::Transaction(TxSeen {
        signature,
        slot,
        index: 0,
        ok: true,
        writable: (0..all.len()).map(|at| at < keys.len()).collect(),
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
    })
}

/// **One slot of the made-up chain**: the pools `writes` written, each
/// with the slot as its value, by one transaction; the clock; the slot
/// processed after `parent`, and confirmed.
pub fn slot_of(s: u64, parent: u64, writes: &[u8]) -> Vec<Event> {
    let mut out: Vec<Event> = writes
        .iter()
        .map(|n| write(pool(*n), &curve(*n, s), s))
        .collect();
    out.push(write(CLOCK_SYSVAR, &clock(s), s));
    if !writes.is_empty() {
        let keys: Vec<Address> = writes.iter().map(|n| pool(*n)).collect();
        out.push(transaction(s, &keys));
    }
    out.push(slot(s, Some(parent), SlotStatus::Processed));
    out.push(slot(s, Some(parent), SlotStatus::Confirmed));
    out
}

/// **The start of the made-up chain**: a session opened, then the slot
/// [`FIRST`] writing every pool and the rent.
pub fn genesis() -> Vec<Event> {
    let mut out = vec![opened(1, None), write(RENT_SYSVAR, &rent(3_480), FIRST)];
    out.extend(slot_of(FIRST, FIRST - 1, &(0..POOLS).collect::<Vec<_>>()));
    out
}

/// The slots `from..=to` of the made-up chain, each after the one
/// before, each writing the pools `writes` gives it.
pub fn slots(from: u64, to: u64, writes: impl Fn(u64) -> Vec<u8>) -> Vec<Event> {
    (from..=to)
        .flat_map(|s| slot_of(s, s - 1, &writes(s)))
        .collect()
}

/// **A router of the kit** on `feed` and `reader`, its times [`SHORT`],
/// with `settings`.
pub fn start(feed: Box<dyn Feed>, reader: Arc<dyn Reader>, settings: Settings) -> Router {
    begin(
        kit(),
        settings,
        vec![feed],
        reader,
        None,
        Extras::default(),
        Inside {
            times: SHORT,
            ..Inside::default()
        },
    )
    .expect("the router starts")
}

/// Settings with no folder and the snapshot only at the stop, and the
/// kit's build of the `swap` program accepted.
pub fn settings() -> Settings {
    let mut s = Settings::default();
    s.snapshot.every_s = 0;
    s.swap.accept_builds = Builds::These(vec![dad_testkit::deploy::build()]);
    // The kit's modules name no build of their programs: unverified
    // for good, they are quoted as an operator's `warn` has them.
    s.verify.on_unverified = OnUnverified::Warn;
    s
}

/// **What every made-up node and recording holds beside the test's
/// chain**: the kit's reference deploy of the `swap` program, and none of
/// the kit's venues' programs nor the token programs (each data account
/// not on chain), which a router reads at its start.
pub fn deployed() -> Vec<dad_source::Read> {
    let mut reads = dad_testkit::deploy::Deploy::reference().reads(1);
    let programs = kit()
        .iter()
        .map(|venue| venue.venue().info().program)
        .chain(dad_verify::TOKEN_BUILDS.iter().map(|b| b.program))
        .collect::<Vec<_>>();
    for program in programs {
        if let Some(key) = dad_verify::image::program_data(&program) {
            reads.push(dad_source::Read {
                key,
                slot: 1,
                account: None,
            });
        }
    }
    reads
}

/// Whether `until` holds of the router within `secs` seconds.
pub fn within(secs: u64, mut until: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        if until() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The codes of the reds, in order.
pub fn reds(view: &ReadyView) -> Vec<Code> {
    view.reds.iter().map(|r| r.code).collect()
}

/// Whether the router says `code` now.
pub fn says(router: &Router, code: Code) -> bool {
    reds(&router.ready()).contains(&code)
}

/// **What the chain holds**: each event applied, as a node holds it.
pub fn truth(events: &[Event]) -> Arc<Node> {
    let node = Node::new(abilities());
    for e in events {
        node.apply(e);
    }
    node
}

/// **Why the store is not the chain yet**, of the accounts `keys`: one
/// not held as the chain holds it, held at a slot not verified, or a
/// repair under way; `None` once it is.
pub fn differs_of(router: &Router, chain: &Node, keys: &[Address]) -> Option<String> {
    let store = router.store();
    let c = store.coverage();
    if c.repairing() {
        return Some(format!("a repair runs: {c:?}"));
    }
    for (n, key) in keys.iter().enumerate() {
        let want = chain.get(key).and_then(|(_, a)| a).map(|a| a.data);
        match store.get(key) {
            Got::Present(a, slot, _) => {
                if Some(&a.data) != want.as_ref() {
                    return Some(format!("pool {n} holds other bytes, at {slot}"));
                }
                if store.unverified(slot) {
                    return Some(format!("pool {n} is unverified, at {slot}"));
                }
            }
            other => return Some(format!("pool {n}: {other:?}")),
        }
    }
    None
}

/// **The store is the chain**, of the pools, within `secs`, else why
/// not.
pub fn settles(router: &Router, chain: &Node, secs: u64) {
    settles_of(router, chain, &pools(), secs);
}

/// [`settles`], of the accounts `keys`.
pub fn settles_of(router: &Router, chain: &Node, keys: &[Address], secs: u64) {
    let settled = within(secs, || differs_of(router, chain, keys).is_none());
    assert!(
        settled,
        "{:?}; repairs {:?}",
        differs_of(router, chain, keys),
        router.ctx.repairs.report()
    );
}

/// The value the store holds of pool `n`, and its slot.
pub fn held(router: &Router, n: u8) -> Option<(u64, u64)> {
    match router.store().get(&pool(n)) {
        Got::Present(a, slot, _) => Some((CurveState::decode(&a.data)?.real_quote, slot)),
        _ => None,
    }
}

/// **A folder of its own for a test**, beside the test's binary, empty.
pub fn folder(name: &str) -> PathBuf {
    let dir = std::env::current_exe()
        .expect("the test's binary")
        .parent()
        .expect("its folder")
        .join("dad-router-faults")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a folder");
    dir
}

/// **A recording of `events`**, `step_us` apart, with `abilities`, in
/// the folder `name`; with each `seeds` read beside the feed before the
/// event of its place.
pub fn recording(
    name: &str,
    abilities: Abilities,
    events: &[Event],
    step_us: u64,
    seeds: &BTreeMap<usize, dad_source::Read>,
) -> Recording {
    let dir = folder(name);
    let mut w = Recorder::create(&dir, &Header { abilities }).expect("a recording");
    for read in deployed() {
        w.put(&Record::Seed { at_us: 0, read }).expect("put");
    }
    for (i, e) in events.iter().enumerate() {
        let at_us = i as u64 * step_us;
        if let Some(read) = seeds.get(&i) {
            w.put(&Record::Seed {
                at_us,
                read: read.clone(),
            })
            .expect("put");
        }
        w.put(&Record::Event {
            at_us,
            event: e.clone(),
        })
        .expect("put");
    }
    Recording::open(&w.finish().expect("written")).expect("it opens")
}

/// The counter `name{labels}` of the router's scrape.
pub fn counter(router: &Router, line: &str) -> u64 {
    let mut text = dad_metrics::Text::new("dad_router_");
    router.report(&mut text);
    let text = text.finish().expect("a scrape");
    text.lines()
        .find_map(|l| l.strip_prefix(line)?.strip_prefix(' ')?.parse().ok())
        .unwrap_or_else(|| panic!("no {line} in\n{text}"))
}
