//! **The light profile**: of the coins a node holds, a router follows
//! the ones its settings choose. Their pools are found from the coins
//! with no request asking; the feed is asked for their accounts by
//! address and for nothing by owner; their quotes are served from memory
//! and move with the feed's writes; a pool of a coin not chosen is never
//! asked for, and a write of it is not the router's. The feed of these
//! tests is a provider's: it sends an account only where the
//! subscription it was last given takes it, and counts what it did not
//! send.

mod world;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dad_api::{Code, Warning};
use dad_router::{Extras, Module, Router, Settings};
use dad_search::market::{Looked, Market};
use dad_search::route::{Answer, Ask, NoAnswer, Scratch, VenueSet};
use dad_source::{
    Abilities, AccountWrite, BalanceWrite, Event, Feed, FeedError, Gap, GapCause, Heard, IxSeen,
    PoolNote, Pushed, Read, SessionOpened, Sink, SlotSeen, SlotStatus, Stop, Took, TxSeen, Want,
    WantCell, Why, WriteOrder,
};
use dad_source_yellowstone::request::fit;
use dad_store::Got;
use dad_testkit::accounts::{account, address, Chain, Mint, LAMPORTS};
use dad_testkit::curve::CurveSpec;
use dad_testkit::vaults::{VaultsSpec, KIT_VAULTS};
use dad_testkit::walk::{array_of, ArrayState, Bin, WalkSpec, PROGRAM};
use dad_testkit::KIT_WALK;
use dad_token::address::{CLOCK_SYSVAR, RENT_SYSVAR, TOKEN_PROGRAM};
use dad_venue::{
    Account, Accounts, Address, Candidate, Held, Info, Mode, Named, Pool, Query, Refusal, Role,
    Row, Venue, Walk,
};
use world::*;

/// The slot the feed's session begins at, before the node's reads: the
/// hole a session's start leaves ends below them.
const START: u64 = NODE_SLOT - 10;
/// The slot the feed writes at later, past the node's reads.
const TIP: u64 = NODE_SLOT + 1;

/// **A provider's stream**: what a test says is sent where the
/// subscription the provider last took names it, and the feed's word of
/// what it took, as a test has the provider take it.
struct Live {
    abilities: Abilities,
    want: Mutex<Option<Arc<WantCell>>>,
    say: Mutex<VecDeque<Event>>,
    sent: AtomicU64,
    not_sent: AtomicU64,
    /// How long after a want changed the feed sends its subscription (the
    /// first is sent at once), and how long after that the provider takes
    /// it and answers; `None`: a source that cannot tell, which takes it
    /// as it is sent.
    late: Mutex<Duration>,
    answers: Mutex<Option<Duration>>,
    /// The provider takes this many keys of a subscription, as the
    /// Yellowstone feed fits a want to a provider's limit (its ranking,
    /// then the order asked), and none of `refuses`.
    most: AtomicUsize,
    refuses: Mutex<Vec<Address>>,
    /// The provider takes subscriptions and never says so.
    mute: AtomicBool,
    /// While set, the provider says it applied a subscription and does
    /// not stream the keys that subscription added: a provider that
    /// opens them on its own upstream later. The first subscription's
    /// are streamed at once.
    deaf: AtomicBool,
}

impl Live {
    fn new(abilities: Abilities) -> Arc<Live> {
        Arc::new(Live {
            abilities,
            want: Mutex::new(None),
            say: Mutex::new(VecDeque::new()),
            sent: AtomicU64::new(0),
            not_sent: AtomicU64::new(0),
            late: Mutex::new(Duration::ZERO),
            answers: Mutex::new(Some(Duration::ZERO)),
            most: AtomicUsize::new(usize::MAX),
            refuses: Mutex::new(Vec::new()),
            mute: AtomicBool::new(false),
            deaf: AtomicBool::new(false),
        })
    }

    /// What the router asks for now.
    fn want(&self) -> Arc<Want> {
        match self.want.lock().unwrap().as_ref() {
            Some(cell) => cell.get().1,
            None => Arc::new(Want::default()),
        }
    }

    /// The number of the want as it is now.
    fn version(&self) -> u64 {
        self.want
            .lock()
            .unwrap()
            .as_ref()
            .map_or(0, |cell| cell.version())
    }

    /// What the feed last said it took.
    fn took(&self) -> Arc<Took> {
        match self.want.lock().unwrap().as_ref() {
            Some(cell) => cell.took(),
            None => Arc::default(),
        }
    }

    fn write(&self, key: Address, account: &Account, slot: u64) {
        self.write_by(key, account, slot, None);
    }

    /// [`Live::write`], named by the transaction `cause`.
    fn write_by(&self, key: Address, account: &Account, slot: u64, cause: Option<[u8; 8]>) {
        self.push(Event::Account(AccountWrite {
            key,
            owner: account.owner,
            lamports: account.lamports,
            data: account.data.clone(),
            slot,
            order: WriteOrder::UNKNOWN,
            cause,
        }));
    }

    fn slot(&self, slot: u64) {
        self.push(Event::Slot(SlotSeen {
            slot,
            parent: None,
            status: SlotStatus::Processed,
        }));
    }

    fn push(&self, event: Event) {
        self.say.lock().unwrap().push_back(event);
    }
}

struct Wire(Arc<Live>);

fn push(sink: &mut dyn Sink, mut event: Event, stop: &Stop) {
    loop {
        match sink.push(event) {
            Pushed::Taken => return,
            Pushed::Full(again) => {
                if stop.sleep(Duration::from_millis(1)) {
                    return;
                }
                event = again;
            }
        }
    }
}

impl Feed for Wire {
    fn abilities(&self) -> Abilities {
        self.0.abilities.clone()
    }

    fn run(
        self: Box<Self>,
        want: Arc<WantCell>,
        mut sink: Box<dyn Sink>,
        stop: Stop,
    ) -> Result<(), FeedError> {
        let live = &self.0;
        *live.want.lock().unwrap() = Some(want.clone());
        let opened = Event::Opened(SessionOpened {
            session: 1,
            replays_from: None,
        });
        push(&mut *sink, opened, &stop);
        // The want the feed last sent, when a newer one was first seen,
        // the subscription sent and not taken yet, and the one taken.
        let mut sent = 0;
        let mut changed: Option<Instant> = None;
        let mut pending: Option<(u64, Arc<Want>, Vec<Address>, Instant)> = None;
        let mut taken: (Arc<Want>, Vec<Address>) = Default::default();
        // A subscription answered whose new keys are not streamed yet.
        let mut opening: Option<(Arc<Want>, Vec<Address>)> = None;
        let mut first = None;
        while !stop.is_stopped() {
            if want.version() != sent && changed.is_none() {
                changed = Some(Instant::now());
            }
            let late = if sent == 0 {
                Duration::ZERO
            } else {
                *live.late.lock().unwrap()
            };
            if changed.is_some_and(|c| c.elapsed() >= late) {
                changed = None;
                let (version, asked) = want.get();
                sent = version;
                first.get_or_insert(version);
                let refuses = live.refuses.lock().unwrap().clone();
                let most = u32::try_from(live.most.load(Ordering::Relaxed)).unwrap_or(u32::MAX);
                let keys = fit(&asked, most, u32::MAX, &refuses).keys;
                let answers = *live.answers.lock().unwrap();
                let heard = match answers {
                    Some(_) => Heard::Sent,
                    None => Heard::Untold,
                };
                want.take(Took::new(version, keys.clone(), heard));
                if live.deaf.load(Ordering::Relaxed) && first == Some(version) {
                    taken = (asked.clone(), keys.clone());
                }
                pending = Some((version, asked, keys, Instant::now()));
            }
            let answers = *live.answers.lock().unwrap();
            if pending
                .as_ref()
                .is_some_and(|(_, _, _, at)| at.elapsed() >= answers.unwrap_or_default())
            {
                if let Some((version, asked, keys, _)) = pending.take() {
                    if live.deaf.load(Ordering::Relaxed) && first != Some(version) {
                        taken.1.retain(|key| keys.contains(key));
                        opening = Some((asked, keys));
                    } else {
                        taken = (asked, keys);
                        opening = None;
                    }
                    if answers.is_some() && !live.mute.load(Ordering::Relaxed) {
                        want.answered(version);
                    }
                }
            }
            if !live.deaf.load(Ordering::Relaxed) {
                if let Some(open) = opening.take() {
                    taken = open;
                }
            }
            let Some(event) = live.say.lock().unwrap().pop_front() else {
                stop.sleep(Duration::from_millis(2));
                continue;
            };
            let takes = match &event {
                Event::Account(w) => {
                    taken.1.contains(&w.key)
                        || taken.0.owners.iter().any(|f| f.takes(&w.owner, &w.data))
                }
                Event::Transaction(tx) => taken.0.takes_transaction(&tx.keys),
                _ => true,
            };
            if !takes {
                live.not_sent.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            if matches!(event, Event::Account(_)) {
                live.sent.fetch_add(1, Ordering::Relaxed);
            }
            push(&mut *sink, event, &stop);
        }
        push(&mut *sink, Event::Closed(Why::Stopped), &stop);
        Ok(())
    }
}

/// The canonical pool of `name`'s coin against SOL.
fn pool_of(name: &str, held: [u64; 2]) -> VaultsSpec {
    VaultsSpec::canonical(coin(name), held)
}

/// The accounts `spec` puts on a chain, by address.
fn accounts_of(spec: &VaultsSpec) -> Vec<(Address, Account)> {
    let mut chain = Chain::new();
    chain.put(SOL, Mint::spl(9).account());
    spec.put(&mut chain);
    chain.iter().map(|(k, a)| (*k, a.clone())).collect()
}

struct Lit {
    router: Router,
    node: Arc<Node>,
    live: Arc<Live>,
    pools: Vec<VaultsSpec>,
}

fn ask(input: Address, output: Address) -> Ask {
    Ask {
        input,
        output,
        amount: E9,
        mode: Mode::ExactIn,
        slippage_bps: 50,
        max_steps: 2,
        venues: VenueSet::ALL,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits: dad_search::guard::Limits::NONE,
        work: 1_024,
        until: None,
        sample_deep: false,
    }
}

impl Lit {
    /// The quote from memory: no read is made for it.
    fn quote(&self, input: Address, output: Address) -> Option<Answer> {
        self.router
            .quote(&ask(input, output), &mut Scratch::new())
            .ok()
    }

    fn until(&self, until: impl Fn(&Lit) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !until(self) {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }
}

/// **A light router of the kit's venues that chooses `chosen`**, on a
/// node that holds a pool against SOL for each coin of `coins`, and a
/// feed of `abilities` that has, from before the router starts, the
/// sysvars, the own account of each pool not chosen, and a slot.
fn lit(coins: &[&str], chosen: &[&str], abilities: Abilities) -> Lit {
    lit_on(coins, chosen, abilities, |_, _| {})
}

/// [`lit`], on a provider `set` has take subscriptions its way, given
/// the pools of `coins`.
fn lit_on(
    coins: &[&str],
    chosen: &[&str],
    abilities: Abilities,
    set: impl FnOnce(&Live, &[VaultsSpec]),
) -> Lit {
    lit_set(coins, chosen, abilities, "", set)
}

/// [`lit_on`], with the lines `more` in its settings.
fn lit_set(
    coins: &[&str],
    chosen: &[&str],
    abilities: Abilities,
    more: &str,
    set: impl FnOnce(&Live, &[VaultsSpec]),
) -> Lit {
    let mut chain = Chain::new();
    chain.put(SOL, Mint::spl(9).account());
    let pools: Vec<VaultsSpec> = coins
        .iter()
        .map(|name| pool_of(name, [1_000 * E9, 1_000 * E9]))
        .collect();
    for spec in &pools {
        spec.put(&mut chain);
    }
    chain
        .put(CLOCK_SYSVAR, clock(NODE_SLOT))
        .put(RENT_SYSVAR, rent());
    let modules = kit();
    let node = Node::new(chain, &modules);
    let mints: Vec<String> = chosen.iter().map(|name| coin(name).to_string()).collect();
    let text = format!(
        "[profile]\nkind = light\nmints = {}\n{more}",
        mints.join(",")
    );
    let mut settings = Settings::read(&text, Vec::<(String, String)>::new()).expect("settings");
    settings.swap = world::settings().swap;
    // The kit's venues, unverified for good, quoted under `warn`.
    settings.verify = world::settings().verify;
    let live = Live::new(abilities);
    set(&live, &pools);
    live.write(CLOCK_SYSVAR, &clock(START), START);
    live.write(RENT_SYSVAR, &rent(), START);
    // What a provider subscribed by owner would send from its first
    // moment: the own account of each pool whose coin is not chosen.
    for (name, spec) in coins.iter().zip(&pools) {
        if !chosen.contains(name) {
            let own = accounts_of(spec)
                .into_iter()
                .find(|(key, _)| *key == spec.key);
            let (key, account) = own.expect("the pool's account");
            live.write(key, &account, START);
        }
    }
    live.slot(START);
    let router = Router::start(
        modules,
        settings,
        vec![Box::new(Wire(live.clone())) as Box<dyn Feed>],
        node.clone(),
        None,
        Extras::default(),
    )
    .expect("the light profile starts");
    Lit {
        router,
        node,
        live,
        pools,
    }
}

/// Whether the store holds an account at `key`.
fn held(lit: &Lit, key: &Address) -> bool {
    matches!(lit.router.store().get(key), Got::Present(..))
}

/// **Two coins chosen of three**: their pools are found with no request
/// asking and their quotes served from memory; the feed is asked for
/// nothing by owner and for no transaction, and by address for their
/// pools and what those read, and for no account of the third coin's
/// pool; a write of a chosen pool's vault moves its quote, and the
/// writes of the third pool, which an owner's subscription would bring,
/// from the feed's first moment and later, are not sent and not held.
#[test]
fn two_coins_chosen_only_their_pools_and_reads_are_asked_for() {
    let lit = lit(
        &["one", "two", "three"],
        &["one", "two"],
        Abilities::baseline(),
    );
    let (one, two, three) = (lit.pools[0], lit.pools[1], lit.pools[2]);
    let served = lit.until(|l| {
        l.router.ready().ready()
            && l.quote(SOL, coin("one")).is_some()
            && l.quote(coin("two"), SOL).is_some()
    });
    assert!(
        served,
        "not served: {:?} {:?}",
        lit.router.ready().reds,
        lit.router
            .quote(&ask(SOL, coin("one")), &mut Scratch::new())
            .err()
    );
    let first = lit.quote(SOL, coin("one")).expect("served");
    assert_eq!(first.routes[0].steps[0].pool, one.key);
    // A route between the two chosen coins, through their two pools.
    let across = lit.quote(coin("one"), coin("two")).expect("two steps");
    assert_eq!(across.routes[0].steps.len(), 2);

    // What the feed is asked for, once the pools' reads are followed.
    let theirs: Vec<Address> = [&one, &two]
        .iter()
        .flat_map(|spec| accounts_of(spec))
        .map(|(key, _)| key)
        .collect();
    let followed = lit.until(|l| {
        let want = l.live.want();
        theirs.iter().all(|key| want.keys.contains(key))
    });
    let want = lit.live.want();
    let missing: Vec<&Address> = theirs.iter().filter(|k| !want.keys.contains(k)).collect();
    assert!(followed, "not asked for: {missing:?} one {one:?}");
    assert!(want.owners.is_empty(), "asked by owner: {:?}", want.owners);
    assert!(want.programs.is_empty(), "a feed with no transactions");
    let not_theirs: Vec<Address> = accounts_of(&three)
        .into_iter()
        .map(|(key, _)| key)
        .filter(|key| !theirs.contains(key))
        .collect();
    assert_eq!(not_theirs.len(), 4, "the pool, its vaults, its coin's mint");
    for key in &not_theirs {
        assert!(!want.keys.contains(key), "{key} is asked for");
        assert!(!held(&lit, key), "{key} is held");
    }
    // Every key asked for that is on the node is the router's own (the
    // sysvars, the deploy, the venues' and the token programs' data) or a
    // chosen pool's.
    let made = dad_testkit::deploy::Deploy::reference();
    let mut own = vec![CLOCK_SYSVAR, RENT_SYSVAR, SOL, made.config, made.data];
    own.extend(
        kit()
            .iter()
            .filter_map(|m| dad_verify::image::program_data(&m.venue().info().program)),
    );
    own.extend(
        dad_verify::TOKEN_BUILDS
            .iter()
            .filter_map(|b| dad_verify::image::program_data(&b.program)),
    );
    let chain = lit.node.chain.lock().unwrap().clone();
    for key in &want.keys {
        let on_chain = matches!(Accounts::get(&chain, key), Held::Present(_));
        assert!(
            !on_chain || own.contains(key) || theirs.contains(key),
            "{key} is asked for and is no chosen pool's"
        );
    }
    let mut once = want.keys.clone();
    once.sort_unstable();
    once.dedup();
    assert_eq!(once.len(), want.keys.len(), "a key asked twice");

    // The feed writes the three pools: a trade on the first's vaults,
    // and the third pool's own account and a vault.
    let traded = pool_of("one", [2_000 * E9, 500 * E9]);
    let before = lit.live.sent.load(Ordering::Relaxed);
    for (key, account) in accounts_of(&traded) {
        if key == one.state.base_vault || key == one.state.quote_vault {
            lit.live.write(key, &account, TIP);
        }
    }
    for (key, account) in accounts_of(&three) {
        if key == three.key || key == three.state.base_vault {
            lit.live.write(key, &account, TIP);
        }
    }
    lit.live.write(CLOCK_SYSVAR, &clock(TIP), TIP);
    lit.live.slot(TIP);
    let moved = lit.until(|l| {
        l.quote(SOL, coin("one"))
            .is_some_and(|now| now.amount_out != first.amount_out)
    });
    assert!(moved, "the quote did not move with the vaults' write");
    assert_eq!(lit.live.sent.load(Ordering::Relaxed), before + 3);
    assert_eq!(
        lit.live.not_sent.load(Ordering::Relaxed),
        3,
        "the third pool's writes, the one at the start too, are no subscription's"
    );
    assert!(!held(&lit, &three.key), "a pool not chosen is held");
    assert!(lit.quote(SOL, coin("three")).is_none());
    // On a feed with no transactions the light profile runs, and says so.
    assert!(lit
        .router
        .ready()
        .warnings
        .iter()
        .any(|w| w.code == Warning::FeedWithoutTransactions));
    lit.router.stop();
}

/// **On a feed that streams transactions**, those that name a pool of a
/// chosen coin are asked for, and no venue's program; the warning of a
/// feed with none is not said.
#[test]
fn a_feed_with_transactions_is_asked_for_the_chosen_pools_alone() {
    let streams = Abilities {
        transactions: true,
        ..Abilities::baseline()
    };
    let lit = lit(&["one", "two", "three"], &["two", "one"], streams);
    let (one, two) = (lit.pools[0], lit.pools[1]);
    let mut pools = vec![one.key, two.key];
    pools.sort_unstable();
    let asked = lit.until(|l| l.live.want().programs == pools);
    assert!(asked, "asked for {:?}", lit.live.want().programs);
    assert!(lit.live.want().owners.is_empty());
    assert!(!lit
        .router
        .ready()
        .warnings
        .iter()
        .any(|w| w.code == Warning::FeedWithoutTransactions));
    lit.router.stop();
}

/// The quote of SOL for the first coin, from memory.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
fn memory(lit: &Lit) -> Result<Answer, NoAnswer> {
    lit.router
        .quote(&ask(SOL, coin("one")), &mut Scratch::new())
}

/// **The chain trades on the first coin's pool at `slot`**: the node
/// holds the vaults as traded and reads at `slot` from now on, and the
/// provider is given their writes, the clock's and the slot, which it
/// sends where its subscription names them.
fn trade(lit: &Lit, slot: u64) {
    lit.node.at.store(slot, Ordering::Relaxed);
    let one = lit.pools[0];
    for (key, account) in accounts_of(&pool_of("one", [2_000 * E9, 500 * E9])) {
        if key == one.state.base_vault || key == one.state.quote_vault {
            lit.node.put(key, account.clone());
            lit.live.write(key, &account, slot);
        }
    }
    lit.live.write(CLOCK_SYSVAR, &clock(slot), slot);
    lit.live.slot(slot);
}

/// The chain moves on to `slot` and writes nothing the router holds
/// but the clock.
fn pass(lit: &Lit, slot: u64) {
    lit.node.at.store(slot, Ordering::Relaxed);
    lit.live.write(CLOCK_SYSVAR, &clock(slot), slot);
    lit.live.slot(slot);
}

/// How many of the node's calls since `from` named `key`.
fn reads_of(lit: &Lit, key: &Address, from: usize) -> usize {
    lit.node.calls()[from..]
        .iter()
        .filter(|call| call.contains(key))
        .count()
}

/// Whether the provider answered for the want as it is now.
fn settled(lit: &Lit) -> bool {
    let took = lit.live.took();
    took.heard == Heard::Answered && took.version == lit.live.version()
}

/// Waits until the first coin's pool is followed: the provider answered
/// for everything asked, the reads that follow it were made (at the
/// slot of the node's first reads, which moves no state), then the head
/// moves twenty slots on and the pool is served from memory on its
/// state of twenty slots before, which a pool the feed does not follow
/// is not past eight. Twenty slots are past the sixteen after which a
/// followed key is read a second time: that read is waited for too, so
/// that a test counts no read of its own making after this.
fn followed(lit: &Lit) -> bool {
    for _ in 0..2 {
        if !lit.until(settled) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(700));
    }
    let from = lit.node.calls().len();
    pass(lit, NODE_SLOT + 20);
    let vault = lit.pools[0].state.base_vault;
    lit.until(|l| {
        memory(l).is_ok_and(|q| {
            q.context_slot == NODE_SLOT + 20 && q.routes[0].steps[0].state_slot == NODE_SLOT
        })
    }) && lit.until(|l| reads_of(l, &vault, from) == 1)
}

/// **A key is followed on the provider's word, then a read past it,
/// and by no time of the router's own.** The feed sends the
/// subscription that names a chosen pool's accounts 1.5 s after they
/// were asked for, and its provider takes it 2.5 s later still; a second
/// change of the want comes before the first was answered; the chain
/// trades meanwhile, which is streamed to nobody. Until the provider
/// answered, the pool's old state is never quoted from memory and the
/// node is not asked for its vault again; once it answered, the vault is
/// read at a slot past that moment, the quote is the chain's, and the
/// pool is served from memory however old its state.
#[test]
fn a_key_is_followed_once_the_provider_answered_and_a_read_past_it_landed() {
    let lit = lit_on(
        &["one", "two"],
        &["one"],
        Abilities::baseline(),
        |live, _| {
            *live.late.lock().unwrap() = Duration::from_millis(1_500);
            *live.answers.lock().unwrap() = Some(Duration::from_millis(2_500));
        },
    );
    let vault = lit.pools[0].state.base_vault;
    assert!(
        lit.until(|l| memory(l).is_ok()),
        "served on the read that brought it"
    );
    let first = memory(&lit).expect("served");
    let from = lit.node.calls().len();
    let sent = lit.until(|l| {
        let took = l.live.took();
        took.has(&vault) && took.heard == Heard::Sent
    });
    assert!(sent, "the feed never sent it: {:?}", lit.live.took());
    // A second change of the want before the first was answered.
    let other = block_on(lit.router.quote_cold(&ask(SOL, coin("two"))));
    assert!(other.is_ok(), "{other:?}");
    trade(&lit, NODE_SLOT + 20);
    assert!(
        lit.until(|l| memory(l) == Err(NoAnswer::Gated)),
        "{:?}",
        memory(&lit)
    );
    let answered = |l: &Lit| {
        let took = l.live.took();
        took.has(&vault) && took.heard == Heard::Answered
    };
    let began = Instant::now();
    while !answered(&lit) {
        assert!(began.elapsed() < Duration::from_secs(20), "never answered");
        assert_eq!(
            memory(&lit),
            Err(NoAnswer::Gated),
            "quoted from memory before the provider took the subscription"
        );
        assert_eq!(
            reads_of(&lit, &vault, from),
            0,
            "read again before the provider answered"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // The chain moves on: the read past the provider's answer brings
    // what the stream sent to nobody.
    pass(&lit, NODE_SLOT + 22);
    let repaired = lit.until(|l| memory(l).is_ok_and(|q| q.amount_out != first.amount_out));
    assert!(repaired, "never repaired: {:?}", memory(&lit));
    assert!(reads_of(&lit, &vault, from) >= 1);
    // Followed: served from memory twenty slots after its read.
    pass(&lit, NODE_SLOT + 45);
    let still = lit.until(|l| memory(l).is_ok_and(|q| q.context_slot == NODE_SLOT + 45));
    assert!(still, "{:?}", memory(&lit));
    let now = memory(&lit).expect("followed");
    assert_ne!(now.amount_out, first.amount_out);
    assert!(now.routes[0].steps[0].state_slot > NODE_SLOT + 20);
    lit.router.stop();
}

/// **A key the feed did not take is followed by nothing, and is not
/// quoted from memory as if it were.** The provider takes every key
/// asked but one vault of the chosen pool, and the feed says so. The
/// chain trades: the other vault's write comes, this one's does not.
/// The quote from memory is refused (`reread_gate`), never the old
/// state; a request that may read reads the pool's accounts and is
/// answered at the slot read; eight slots later memory refuses again.
/// Readiness warns `chosen_unfollowed` with the counts, and stays ready.
#[test]
fn a_key_the_feed_did_not_take_is_not_quoted_from_memory_once_old() {
    let lit = lit_on(&["one"], &["one"], Abilities::baseline(), |live, pools| {
        live.refuses.lock().unwrap().push(pools[0].state.base_vault);
    });
    let one = lit.pools[0];
    let vault = one.state.base_vault;
    assert!(lit.until(|l| memory(l).is_ok()), "served on its first read");
    let first = memory(&lit).expect("served");
    let taken = lit.until(|l| {
        let took = l.live.took();
        took.has(&one.key)
            && took.has(&one.state.quote_vault)
            && took.heard == Heard::Answered
            && l.live.want().keys.contains(&vault)
    });
    assert!(taken, "{:?}", lit.live.took());
    assert!(!lit.live.took().has(&vault));
    trade(&lit, NODE_SLOT + 20);
    assert!(
        lit.until(|l| memory(l) == Err(NoAnswer::Gated)),
        "{:?}",
        memory(&lit)
    );
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(memory(&lit), Err(NoAnswer::Gated), "never followed");
    // A request that may read: answered at the slot read.
    let from = lit.node.calls().len();
    let read = block_on(lit.router.quote_cold(&ask(SOL, coin("one")))).expect("read");
    assert_ne!(read.amount_out, first.amount_out);
    assert_eq!(read.routes[0].steps[0].state_slot, NODE_SLOT + 20);
    assert_eq!(reads_of(&lit, &vault, from), 1);
    // Served from memory on that read for eight slots, and no longer.
    pass(&lit, NODE_SLOT + 28);
    let fresh = lit.until(|l| memory(l).is_ok_and(|q| q.context_slot == NODE_SLOT + 28));
    assert!(fresh, "{:?}", memory(&lit));
    assert_eq!(memory(&lit).map(|q| q.amount_out), Ok(read.amount_out));
    pass(&lit, NODE_SLOT + 29);
    assert!(
        lit.until(|l| memory(l) == Err(NoAnswer::Gated)),
        "{:?}",
        memory(&lit)
    );
    let warned = |l: &Lit| {
        let ready = l.router.ready();
        ready
            .warnings
            .iter()
            .find(|w| w.code == Warning::ChosenUnfollowed)
            .map(|w| w.detail.clone())
    };
    assert!(lit.until(|l| warned(l).is_some()), "no warning");
    let said = warned(&lit).expect("warned");
    assert!(said.starts_with("1 of the "), "{said}");
    assert!(lit.router.ready().ready(), "{:?}", lit.router.ready().reds);
    lit.router.stop();
}

/// **A coin not chosen takes no place from a chosen one.** The provider
/// takes as many keys as the chosen coin and the router's own are, the
/// first in the order asked. Four coins that are not chosen are then
/// asked for: each is read and answered; their accounts are asked of the
/// feed after every account of the chosen coin, so the provider takes
/// all of the chosen coin's and none of theirs. The chosen pool stays
/// followed, with no read made again for it; a coin not chosen is not
/// quoted from memory once old, and a request reads it.
#[test]
fn a_coin_not_chosen_takes_no_place_from_a_chosen_one() {
    takes_no_place(Abilities::baseline());
}

/// The same on a feed that streams transactions, where the feed's fit
/// ranks the pools asked for transactions before the other keys: they
/// are the chosen coin's.
#[test]
fn a_coin_not_chosen_takes_no_place_where_the_fit_ranks_pools_first() {
    takes_no_place(Abilities {
        transactions: true,
        ..Abilities::baseline()
    });
}

fn takes_no_place(abilities: Abilities) {
    let coins = ["one", "two", "three", "four", "five"];
    let lit = lit(&coins, &["one"], abilities);
    let one = lit.pools[0];
    let own: Vec<Address> = accounts_of(&one).into_iter().map(|(k, _)| k).collect();
    assert!(lit.until(|l| memory(l).is_ok()), "served on its first read");
    assert!(followed(&lit), "{:?}", memory(&lit));
    let most = lit.live.took().keys.len();
    lit.live.most.store(most, Ordering::Relaxed);
    let from = lit.node.calls().len();
    for name in &coins[1..] {
        let answer = block_on(lit.router.quote_cold(&ask(SOL, coin(name))));
        assert!(answer.is_ok(), "{name}: {answer:?}");
    }
    let theirs: Vec<Address> = lit.pools[1..]
        .iter()
        .flat_map(|pool| [pool.key, pool.state.base_vault, pool.state.quote_vault])
        .collect();
    let asked = lit.until(|l| {
        let want = l.live.want();
        theirs.iter().all(|key| want.keys.contains(key)) && settled(l)
    });
    let (want, took) = (lit.live.want(), lit.live.took());
    assert!(asked, "asked {:?}, took {took:?}", want.keys);
    let at = |key: &Address| want.keys.iter().position(|k| k == key).expect("asked");
    let last_own = own.iter().map(at).max().expect("its keys");
    let first_theirs = theirs.iter().map(at).min().expect("their keys");
    assert!(last_own < first_theirs, "{last_own} {first_theirs}");
    assert_eq!(took.keys.len(), most);
    for key in &own {
        assert!(took.has(key), "{key} of the chosen coin lost its place");
    }
    for key in &theirs {
        assert!(!took.has(key), "{key} of a coin not chosen was taken");
    }
    // The chosen pool is followed as before, and was not read again.
    pass(&lit, NODE_SLOT + 45);
    let still = lit.until(|l| memory(l).is_ok_and(|q| q.context_slot == NODE_SLOT + 45));
    assert!(still, "{:?}", memory(&lit));
    assert_eq!(reads_of(&lit, &one.state.base_vault, from), 0);
    // A coin not chosen is not quoted from memory; a request reads it.
    let two = ask(SOL, coin("two"));
    assert_eq!(
        lit.router.quote(&two, &mut Scratch::new()),
        Err(NoAnswer::Gated)
    );
    let read = block_on(lit.router.quote_cold(&two)).expect("read");
    assert_eq!(read.routes[0].steps[0].state_slot, NODE_SLOT + 45);
    lit.router.stop();
}

/// **A reconnect is a hole, repaired by address.** The session ends,
/// the chain trades on a followed pool while none is open, and the next
/// session says the hole of its start: what the store holds below it is
/// read again, and the quote from memory is the chain's, with no write
/// of the trade ever streamed. The pool is followed after it as before.
#[test]
fn a_reconnect_is_a_hole_and_what_the_chain_wrote_in_it_is_read() {
    let lit = lit(&["one"], &["one"], Abilities::baseline());
    assert!(lit.until(|l| memory(l).is_ok()), "served on its first read");
    let first = memory(&lit).expect("served");
    assert!(followed(&lit), "{:?}", memory(&lit));
    lit.live.push(Event::Closed(Why::Broken));
    let one = lit.pools[0];
    for (key, account) in accounts_of(&pool_of("one", [2_000 * E9, 500 * E9])) {
        if key == one.state.base_vault || key == one.state.quote_vault {
            lit.node.put(key, account);
        }
    }
    let resume = NODE_SLOT + 31;
    // Past the hole's last slot, which the node could be running still.
    lit.node.at.store(resume + 1, Ordering::Relaxed);
    lit.live.push(Event::Opened(SessionOpened {
        session: 2,
        replays_from: None,
    }));
    lit.live.push(Event::Gap(Gap {
        last: NODE_SLOT + 20,
        resume,
        cause: GapCause::Detached,
    }));
    lit.live.write(CLOCK_SYSVAR, &clock(resume), resume);
    lit.live.slot(resume);
    let repaired = lit.until(|l| memory(l).is_ok_and(|q| q.amount_out != first.amount_out));
    assert!(repaired, "{:?} {:?}", memory(&lit), lit.router.ready().reds);
    pass(&lit, resume + 20);
    let still = lit.until(|l| memory(l).is_ok_and(|q| q.context_slot == resume + 20));
    assert!(still, "{:?}", memory(&lit));
    lit.router.stop();
}

/// **Where the feed streams transactions, a vault's write that never
/// came is brought by the transaction.** The chain trades on a chosen
/// pool; neither vault's account is streamed; the transaction that
/// names the pool is, which the light profile asked for, and its
/// balances move the quote.
#[test]
fn a_vault_write_that_never_came_is_brought_by_its_transaction() {
    let streams = Abilities {
        transactions: true,
        ..Abilities::baseline()
    };
    let lit = lit(&["one"], &["one"], streams);
    assert!(lit.until(|l| memory(l).is_ok()), "served on its first read");
    let first = memory(&lit).expect("served");
    assert!(followed(&lit), "{:?}", memory(&lit));
    let one = lit.pools[0];
    assert!(lit.until(|l| l.live.want().programs == [one.key]));
    let slot = NODE_SLOT + 30;
    let word = |data: &[u8], at: usize| {
        let mut bytes = [0; 32];
        bytes.copy_from_slice(&data[at..at + 32]);
        Address::new_from_array(bytes)
    };
    let balances: Vec<BalanceWrite> = accounts_of(&pool_of("one", [2_000 * E9, 500 * E9]))
        .into_iter()
        .filter(|(key, _)| *key == one.state.base_vault || *key == one.state.quote_vault)
        .map(|(key, account)| {
            let mut amount = [0; 8];
            amount.copy_from_slice(&account.data[64..72]);
            BalanceWrite {
                account: key,
                mint: word(&account.data, 0),
                wallet: word(&account.data, 32),
                token_program: account.owner,
                amount: u64::from_le_bytes(amount),
                before: Some(1_000 * E9),
                slot,
                tx_index: 0,
            }
        })
        .collect();
    assert_eq!(balances.len(), 2);
    lit.live.push(Event::Transaction(TxSeen {
        signature: [9; 64],
        slot,
        index: 0,
        ok: true,
        keys: vec![one.key, one.state.base_vault, one.state.quote_vault],
        writable: vec![true; 3],
        signers: None,
        instructions: Vec::new(),
        balances,
    }));
    pass(&lit, slot);
    let moved = lit.until(|l| memory(l).is_ok_and(|q| q.amount_out != first.amount_out));
    assert!(moved, "{:?}", memory(&lit));
    lit.router.stop();
}

/// **The chain trades on `pool`**, `amount` of its base for what the
/// kit's vaults pay: the pool after it, and the transaction as a feed
/// tells it, the `n`th of `slot`, with the vaults' balances around it.
fn swapped(pool: &VaultsSpec, amount: u64, n: u8, slot: u64) -> (VaultsSpec, TxSeen) {
    let [base, quote] = pool.reserves;
    let mut chain = Chain::new();
    chain.put(SOL, Mint::spl(9).account());
    pool.put(&mut chain);
    let opened = KIT_VAULTS.open(&pool.candidate(), &chain).expect("opens");
    let asked = Query {
        accounts: &chain,
        clock: &dad_testkit::CLOCK,
        input: pool.state.base,
        amount,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    };
    let out = opened.quote(&asked).expect("a price").amount;
    let mut after = *pool;
    after.reserves = [base + amount, quote - out];
    let side = |account, mint, before, amount| BalanceWrite {
        account,
        mint,
        wallet: pool.key,
        token_program: TOKEN_PROGRAM,
        amount,
        before: Some(before),
        slot,
        tx_index: u32::from(n),
    };
    let trader = address("a trader");
    let [paid, got] = ["trader pays", "trader gets"].map(address);
    let tx = TxSeen {
        signature: [n; 64],
        slot,
        index: u32::from(n),
        ok: true,
        keys: vec![
            trader,
            KIT_VAULTS.info().program,
            pool.key,
            pool.state.base_vault,
            pool.state.quote_vault,
            paid,
            got,
        ],
        writable: vec![true, false, true, true, true, true, true],
        signers: None,
        instructions: vec![IxSeen {
            program: 1,
            accounts: vec![0, 2, 3, 4],
            data: vec![0, 1, 0, 0, 0, 0, 0, 0, 0],
            outer: 0,
            inner: None,
            stack_height: Some(1),
        }],
        balances: vec![
            side(pool.state.base_vault, pool.state.base, base, base + amount),
            side(pool.state.quote_vault, pool.state.quote, quote, quote - out),
            BalanceWrite {
                wallet: trader,
                ..side(paid, pool.state.base, amount, 0)
            },
            BalanceWrite {
                wallet: trader,
                ..side(got, pool.state.quote, 0, out)
            },
        ],
    };
    (after, tx)
}

/// The chain moves on to `slot`, the child of the one before, and
/// confirms it.
fn lands(lit: &Lit, slot: u64) {
    pass(lit, slot);
    lit.live.push(Event::Slot(SlotSeen {
        slot,
        parent: Some(slot - 1),
        status: SlotStatus::Confirmed,
    }));
}

/// The self-check's fills of the kit's vaults counted as `outcome`.
fn fills(lit: &Lit, outcome: &str) -> i64 {
    let text = scrape(lit);
    let labels = [KIT_VAULTS.info().name, outcome].map(|label| format!("\"{label}\""));
    text.lines()
        .filter(|line| line.contains("selfcheck_fills_total{"))
        .filter(|line| labels.iter().all(|label| line.contains(label)))
        .filter_map(|line| line.rsplit(' ').next()?.parse::<i64>().ok())
        .sum()
}

/// **A trade on a pool the feed does not follow is not judged.** Two
/// chosen coins, the vaults of the second's pool not taken by the
/// provider: its transactions bring what they moved, and of three trades
/// on it the second is told by nobody. The state held at the third is the
/// one after the first, published by a transaction as any other, and the
/// third is no fault of the module: it is counted `unfollowed`, the venue
/// keeps its verdict and its place in routes. The same trades on the
/// pool the feed follows are judged, to the atom.
#[test]
fn a_trade_on_a_pool_the_feed_does_not_follow_is_not_judged() {
    let streams = Abilities {
        transactions: true,
        ..Abilities::baseline()
    };
    let lit = lit_set(
        &["one", "two"],
        &["one", "two"],
        streams,
        "[selfcheck]\nsample = 1",
        |live, pools| {
            let state = &pools[1].state;
            *live.refuses.lock().unwrap() = vec![state.base_vault, state.quote_vault];
        },
    );
    assert!(lit.until(|l| memory(l).is_ok()), "served on its first read");
    assert!(followed(&lit), "{:?}", memory(&lit));
    let repaired = |l: &Lit| !l.router.store().coverage().repairing();
    assert!(lit.until(repaired), "the hole of the start");
    let mut slot = NODE_SLOT + 20;
    let mut n = 0;
    for (at, told) in [(1, [true, false, true]), (0, [true; 3])] {
        let mut pool = lit.pools[at];
        assert!(lit.until(|l| held(l, &pool.key)));
        for told in told {
            n += 1;
            slot += 1;
            let (after, tx) = swapped(&pool, 50 * E9, n, slot);
            pool = after;
            if told {
                let cause = Some([n; 8]);
                for (key, account) in accounts_of(&pool) {
                    if key == pool.state.base_vault || key == pool.state.quote_vault {
                        lit.live.write_by(key, &account, slot, cause);
                    }
                }
                lit.live.push(Event::Transaction(tx));
            }
            lands(&lit, slot);
        }
    }
    for _ in 0..8 {
        slot += 1;
        lands(&lit, slot);
    }
    assert!(lit.until(|l| fills(l, "exact") == 2), "the pool followed");
    let read = ["breach", "within", "unfollowed"].map(|outcome| fills(&lit, outcome));
    assert_eq!(read, [0, 0, 1]);
    assert!(lit.quote(SOL, coin("one")).is_some(), "held out");
    lit.router.stop();
}

/// **A light profile names coins**: none, a hub, more than it follows,
/// or an allowlist of pools (the full profile's) stop the start, each
/// named; and so does a venue no module answers to.
#[test]
fn a_light_profile_that_names_no_coin_a_hub_or_pools_stops_the_start() {
    let refused = |text: &str| {
        let settings = Settings::read(text, Vec::<(String, String)>::new()).expect("settings");
        let node = Node::new(Chain::new(), &kit());
        match Router::start(kit(), settings, Vec::new(), node, None, Extras::default()) {
            Err(e) => e.to_string(),
            Ok(_) => panic!("{text} started"),
        }
    };
    let said = refused("[profile]\nkind = light");
    assert!(said.starts_with("profile.mints"), "{said}");
    let said = refused(&format!("[profile]\nkind = light\nmints = {SOL}"));
    assert!(
        said.starts_with("profile.mints") && said.contains("hub"),
        "{said}"
    );
    let said = refused(&format!(
        "[profile]\nkind = light\npools = {}\nmints = {}",
        coin("pool"),
        coin("one")
    ));
    assert!(said.starts_with("profile.pools"), "{said}");
    let many: Vec<String> = (0..65)
        .map(|n| coin(&format!("n{n}")).to_string())
        .collect();
    let said = refused(&format!(
        "[profile]\nkind = light\nmints = {}",
        many.join(",")
    ));
    assert!(said.starts_with("profile.mints: 65 coins"), "{said}");
    let said = refused("[profile]\nkind = light\nvenues = Nowhere");
    assert!(said.starts_with("profile.venues"), "{said}");
}

/// **The full profile refuses a feed with no transactions**: its vaults
/// are token accounts no venue owns, which reach it through the
/// transactions alone, so on a feed of record that did not say it streams them the
/// start stops, named, and says which profile runs there. The same feed
/// with transactions starts it.
#[test]
fn the_full_profile_refuses_a_feed_with_no_transactions() {
    let start = |abilities: Abilities| {
        let live = Live::new(abilities);
        live.write(CLOCK_SYSVAR, &clock(START), START);
        live.slot(START);
        let node = Node::new(Chain::new(), &kit());
        Router::start(
            kit(),
            settings(),
            vec![Box::new(Wire(live)) as Box<dyn Feed>],
            node,
            None,
            Extras::default(),
        )
    };
    let said = match start(Abilities::baseline()) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("a full profile started on a feed with no transactions"),
    };
    assert!(said.starts_with("profile.kind"), "{said}");
    assert!(said.contains("did not say it streams them"), "{said}");
    assert!(said.contains("feed.transactions = true"), "{said}");
    assert!(said.contains("profile.kind = light"), "{said}");
    let streams = Abilities {
        transactions: true,
        ..Abilities::baseline()
    };
    let router = start(streams).expect("a full profile starts on a feed with transactions");
    router.stop();
}

/// A directory that notes the pools it is given.
struct Notes(Vec<PoolNote>);

impl dad_cold::ColdSource for Notes {
    fn pools_of<'a>(&'a self, mint: &'a Address) -> dad_source::Reading<'a, Vec<PoolNote>> {
        let notes = self
            .0
            .iter()
            .filter(|n| n.mints.contains(mint))
            .cloned()
            .collect();
        Box::pin(async move { Ok(notes) })
    }
}

/// **A light router that chooses `chosen`** on a node of `chain`, with a
/// directory of `notes` and a provider `set` has take subscriptions its
/// way; the feed has the sysvars and a slot from before the start.
fn lit_noted(
    chain: Chain,
    chosen: &[Address],
    notes: Vec<PoolNote>,
    pools: Vec<VaultsSpec>,
    set: impl FnOnce(&Live),
) -> Lit {
    lit_noted_on(chain, chosen, notes, pools, set, |_| {})
}

/// [`lit_noted`], the node set by `on_node` before the router starts.
fn lit_noted_on(
    chain: Chain,
    chosen: &[Address],
    notes: Vec<PoolNote>,
    pools: Vec<VaultsSpec>,
    set: impl FnOnce(&Live),
    on_node: impl FnOnce(&Node),
) -> Lit {
    lit_noted_with(kit(), chain, chosen, notes, pools, set, on_node, "")
}

/// [`lit_noted_on`], of `modules`, with the `more` lines of settings
/// after the profile's.
#[expect(clippy::too_many_arguments, reason = "one router, from its parts")]
fn lit_noted_with(
    modules: Vec<Module>,
    mut chain: Chain,
    chosen: &[Address],
    notes: Vec<PoolNote>,
    pools: Vec<VaultsSpec>,
    set: impl FnOnce(&Live),
    on_node: impl FnOnce(&Node),
    more: &str,
) -> Lit {
    chain
        .put(SOL, Mint::spl(9).account())
        .put(CLOCK_SYSVAR, clock(NODE_SLOT))
        .put(RENT_SYSVAR, rent());
    let node = Node::new(chain, &modules);
    on_node(&node);
    let mints: Vec<String> = chosen.iter().map(Address::to_string).collect();
    let text = format!("[profile]\nkind = light\nmints = {}{more}", mints.join(","));
    let mut settings = Settings::read(&text, Vec::<(String, String)>::new()).expect("settings");
    settings.swap = world::settings().swap;
    // The kit's venues, unverified for good, quoted under `warn`.
    settings.verify = world::settings().verify;
    let live = Live::new(Abilities::baseline());
    set(&live);
    live.write(CLOCK_SYSVAR, &clock(START), START);
    live.write(RENT_SYSVAR, &rent(), START);
    live.slot(START);
    let mut extras = Extras::default();
    extras.cold = vec![Box::new(Notes(notes))];
    let router = Router::start(
        modules,
        settings,
        vec![Box::new(Wire(live.clone())) as Box<dyn Feed>],
        node.clone(),
        None,
        extras,
    )
    .expect("the light profile starts");
    Lit {
        router,
        node,
        live,
        pools,
    }
}

/// The kit's vaults, with a second address a curve can migrate into.
struct Successor;

impl Venue for Successor {
    fn info(&self) -> &'static Info {
        KIT_VAULTS.info()
    }

    fn derive(&self, mint: &Address) -> Vec<Candidate> {
        KIT_VAULTS.derive(mint)
    }

    fn successors(&self, mint: &Address) -> Vec<Candidate> {
        vec![Candidate::account(successor_key(mint))]
    }

    fn names(&self, role: Role, bytes: &[u8]) -> Option<Named> {
        KIT_VAULTS.names(role, bytes)
    }

    fn trading(&self, role: Role, bytes: &[u8]) -> Option<bool> {
        KIT_VAULTS.trading(role, bytes)
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        KIT_VAULTS.open(at, accounts)
    }

    fn row(&self) -> Row {
        KIT_VAULTS.row()
    }
}

fn successor_key(mint: &Address) -> Address {
    dad_token::pda::find(&[b"successor", mint.as_ref()], &KIT_VAULTS.info().program)
        .expect("a successor address")
        .0
}

/// **A chosen coin is looked up though a derived pool routes it.** The
/// coin's pool at its canonical address, thin, routes it from the start;
/// its deep pool, which only a source names, is found all the same, read
/// and quoted.
///
/// Red (a chosen coin looked up only where nothing routes it): the thin
/// pool alone, for good.
#[test]
fn a_chosen_coin_is_looked_up_though_a_derived_pool_routes_it() {
    let mint = coin("looked up");
    let mut chain = Chain::new();
    VaultsSpec::canonical(mint, [E9, E9]).put(&mut chain);
    let deep = VaultsSpec::new(address("the deep pool"), mint, SOL, [1_000 * E9; 2]);
    deep.put(&mut chain);
    let notes = vec![PoolNote::new(
        deep.key,
        KIT_VAULTS.info().id,
        [mint, SOL],
        vec![deep.state.base_vault, deep.state.quote_vault],
        START,
    )];
    let lit = lit_noted(chain, &[mint], notes, vec![], |_| {});
    assert!(
        lit.until(|l| l
            .quote(SOL, mint)
            .is_some_and(|answer| answer.routes[0].steps[0].pool == deep.key)),
        "{:?}",
        lit.quote(SOL, mint).map(|a| a.routes[0].steps[0].pool)
    );
}

/// The kit's vaults, with six fee tiers of a pair, each at an address of
/// its own ([`tier_key`]).
struct Tiered;

impl Venue for Tiered {
    fn info(&self) -> &'static Info {
        KIT_VAULTS.info()
    }

    fn tiers(&self, a: &Address, b: &Address) -> Vec<Candidate> {
        (0..6)
            .map(|tier| Candidate::account(tier_key(a, b, tier)))
            .collect()
    }

    fn names(&self, role: Role, bytes: &[u8]) -> Option<Named> {
        KIT_VAULTS.names(role, bytes)
    }

    fn trading(&self, role: Role, bytes: &[u8]) -> Option<bool> {
        KIT_VAULTS.trading(role, bytes)
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        KIT_VAULTS.open(at, accounts)
    }

    fn row(&self) -> Row {
        KIT_VAULTS.row()
    }
}

fn tier_key(coin: &Address, hub: &Address, tier: u8) -> Address {
    let seeds: [&[u8]; 4] = [b"tier", coin.as_ref(), hub.as_ref(), &[tier]];
    let (key, _) = dad_token::pda::find(&seeds, &KIT_VAULTS.info().program).expect("a tier");
    key
}

/// **A chosen coin's pools at a venue's fee tiers are found with nobody
/// naming them**: no source and no trade. Of five on chain with SOL, at
/// six tiers, the three that hold more than dust are read and followed,
/// the empty one and the one of a five-hundredth of the deepest are not,
/// and the deepest serves.
#[test]
fn a_chosen_coins_pools_at_the_fee_tiers_are_found_though_nothing_names_them() {
    let mint = coin("tiered");
    let mut chain = Chain::new();
    let holds = [10 * E9, 0, 500 * E9, E9, 30 * E9];
    let pools: Vec<VaultsSpec> = (0..)
        .zip(holds)
        .map(|(tier, held)| VaultsSpec::new(tier_key(&mint, &SOL, tier), mint, SOL, [held; 2]))
        .collect();
    for spec in &pools {
        spec.put(&mut chain);
    }
    let modules = vec![Module::new(&Tiered)];
    let lit = lit_noted_with(modules, chain, &[mint], vec![], vec![], |_| {}, |_| {}, "");
    let serves = |l: &Lit| {
        l.quote(SOL, mint)
            .is_some_and(|answer| answer.routes[0].steps[0].pool == pools[2].key)
    };
    assert!(lit.until(serves), "the deepest pool does not serve");
    let found: Vec<bool> = pools.iter().map(|spec| held(&lit, &spec.key)).collect();
    assert_eq!(found, [true, false, true, false, true]);
    lit.router.stop();
}

/// **The pools between two core hubs at a venue's fee tiers are found with
/// nobody naming them**: the coin is sold for USDC through the deepest of
/// SOL's with USDC, and the others are not read.
#[test]
fn the_hubs_pools_at_the_fee_tiers_are_found_though_nothing_names_them() {
    let mint = coin("tiered");
    let usdc = Settings::default().route.hubs[1];
    let mut chain = Chain::new();
    let near = VaultsSpec::new(tier_key(&mint, &SOL, 0), mint, SOL, [1_000 * E9; 2]);
    near.put(&mut chain);
    let holds = [10 * E9, 1_000 * E9, E9];
    let hubs: Vec<VaultsSpec> = (0..)
        .zip(holds)
        .map(|(tier, held)| VaultsSpec::new(tier_key(&SOL, &usdc, tier), SOL, usdc, [held; 2]))
        .collect();
    for spec in &hubs {
        spec.put(&mut chain);
    }
    let modules = vec![Module::new(&Tiered)];
    let lit = lit_noted_with(modules, chain, &[mint], vec![], vec![], |_| {}, |_| {}, "");
    let sells = |l: &Lit| {
        l.quote(mint, usdc)
            .is_some_and(|answer| answer.routes[0].steps[1].pool == hubs[1].key)
    };
    assert!(lit.until(sells), "the hubs' deepest pool does not serve");
    let found: Vec<bool> = hubs.iter().map(|spec| held(&lit, &spec.key)).collect();
    assert_eq!(found, [false, true, false]);
    lit.router.stop();
}

#[test]
fn a_light_coin_follows_a_successor_after_its_derived_curve_stops() {
    follows_a_late_successor(true);
}

#[test]
fn a_light_coin_follows_a_successor_after_its_noted_curve_stops() {
    follows_a_late_successor(false);
}

fn follows_a_late_successor(derived: bool) {
    let mint = coin("migrating");
    let other = coin("still trading");
    let mut chain = Chain::new();
    CurveSpec::new(other).put(&mut chain);
    let mut curve = CurveSpec::new(mint);
    let reserves = [1_000 * E9; 2];
    let noted = VaultsSpec::new(address("the noted curve"), mint, SOL, reserves);
    let mut notes = Vec::new();
    let (stopping, stop) = if derived {
        let key = curve.put(&mut chain);
        curve.state.complete = true;
        (key, curve.account())
    } else {
        noted.put(&mut chain);
        notes.push(PoolNote::new(
            noted.key,
            KIT_VAULTS.info().id,
            [mint, SOL],
            vec![noted.state.base_vault, noted.state.quote_vault],
            START,
        ));
        (noted.key, noted.stopped(true).account())
    };
    let pool = VaultsSpec::new(successor_key(&mint), mint, SOL, reserves);
    let absent = VaultsSpec::canonical(mint, reserves).key;
    let other_absent = VaultsSpec::canonical(other, reserves).key;
    let modules = vec![
        Module::new(&dad_testkit::KIT_CURVE),
        Module::new(&Successor),
    ];
    let lit = lit_noted_with(
        modules,
        chain,
        &[mint, other],
        notes,
        vec![],
        |_| {},
        |_| {},
        "",
    );
    assert!(lit.until(|l| {
        l.router.index().looked(&mint) == Looked::Complete
            && l.router.index().looked(&other) == Looked::Complete
            && l.quote(SOL, mint).is_some()
            && l.quote(SOL, other).is_some()
            && settled(l)
            && l.live.took().has(&stopping)
    }));
    assert!(matches!(
        lit.router.store().get(&other_absent),
        Got::Absent(_)
    ));
    assert!(!lit.live.want().keys.contains(&pool.key));

    // The successor is still absent at the stop. No directory lists it
    // and no request asks for it.
    pass(&lit, TIP);
    lit.node.put(stopping, stop.clone());
    lit.live.write(stopping, &stop, TIP);
    assert!(lit.until(|l| matches!(l.router.store().get(&pool.key), Got::Absent(_))));
    assert!(
        lit.until(|l| settled(l) && l.live.took().has(&pool.key) && l.live.took().has(&absent)),
        "an absent successor must be in the subscription"
    );

    // Its creation reaches the router only through that subscription.
    // The node can read the vaults, but not the pool account.
    for (key, account) in accounts_of(&pool) {
        if key != pool.key {
            lit.node.put(key, account);
        }
    }
    lit.live.write(pool.key, &pool.account(), TIP + 1);
    assert!(
        lit.until(|l| l
            .quote(SOL, mint)
            .is_some_and(|answer| { answer.routes[0].steps[0].pool == pool.key })),
        "the successor must be quoted from memory"
    );
    // The new market stays watched, but the ordinary coin neither used a
    // key for its absent first tier nor caused a second-tier node read.
    assert!(lit.until(|l| {
        let want = l.live.want();
        want.keys.contains(&pool.key) && !want.keys.contains(&absent)
    }));
    assert!(!lit.live.want().keys.contains(&other_absent));
    assert!(!lit.live.want().keys.contains(&successor_key(&other)));
    assert_eq!(reads_of(&lit, &successor_key(&other), 0), 0);
    assert!(lit.quote(SOL, other).is_some());
}

/// The provider answered for the want as it is, twice over, with the
/// reads that follow each answer given time to land.
fn rested(lit: &Lit) -> bool {
    for _ in 0..2 {
        if !lit.until(settled) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(700));
    }
    true
}

/// What each bin of the walking pool holds of each coin.
const PER_BIN: u64 = 400_000_000;

/// The walking pool at `key` of `coin` against SOL, 64 bins each
/// holding [`PER_BIN`] of both, its price at the bin `active`.
fn walking(key: Address, coin: Address, active: u32) -> WalkSpec {
    let mut spec = WalkSpec::new(key, coin, SOL);
    for index in 0..64 {
        spec = spec.bin(
            index,
            Bin {
                base: PER_BIN,
                quote: PER_BIN,
            },
        );
    }
    spec.active(active)
}

/// The note of a walking pool at `key` of `coin`.
fn walk_note(key: Address, coin: Address) -> PoolNote {
    PoolNote {
        pool: key,
        venue: KIT_WALK.info().id,
        mints: [coin, SOL],
        reads: Vec::new(),
        cut: false,
        seen_slot: NODE_SLOT,
    }
}

/// A light router that chooses the coin of one walking pool, its price
/// at the bin 16.
fn lit_walk(set: impl FnOnce(&Live, Address)) -> (Lit, Address, Address, WalkSpec) {
    let coin = coin("walk");
    let key = address("light walk pool");
    let spec = walking(key, coin, 16);
    let mut chain = Chain::new();
    spec.put(&mut chain);
    let lit = lit_noted(
        chain,
        &[coin],
        vec![walk_note(key, coin)],
        Vec::new(),
        |live| set(live, key),
    );
    (lit, coin, key, spec)
}

/// The accounts the light profile read not on chain below their bound
/// (`profile_keys_stale_total`).
fn stale_counted(lit: &Lit) -> u64 {
    scrape(lit)
        .lines()
        .find_map(|l| l.strip_prefix("dad_router_profile_keys_stale_total "))
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or(0)
}

/// The array `index` of the walking pool at `key`.
fn array(key: &Address, index: u32) -> Address {
    array_of(key, index).expect("derived")
}

/// The sale of the walking pool's coin for SOL, from memory.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
fn sale(lit: &Lit, coin: Address) -> Result<Answer, NoAnswer> {
    lit.router.quote(&ask(coin, SOL), &mut Scratch::new())
}

/// **A state is judged on the accounts it reads when it is quoted.** A
/// chosen coin's walking pool is followed. Its price walks up five
/// arrays: the arrays behind it leave its state's list and the
/// subscription, and the store keeps them. The chain empties two of
/// them, which is streamed to nobody. The price walks back: the pool's
/// new state reads those two arrays as the store kept them, a hundred
/// slots old. No quote from memory is ever served on them: from the
/// first quote of that state the pool is behind the gate, until the
/// arrays are asked for again, the provider answered and a read past it
/// landed; then memory answers what a request that reads answers.
///
/// With no request at any point: the arrays each state reads are
/// brought by the profile, at the start and when the price walks.
#[test]
fn a_walking_pool_is_judged_on_the_arrays_the_state_quoted_reads() {
    let (lit, coin, key, first) = lit_walk(|_, _| {});
    let arr = |index: u32| array(&key, index);
    let at = |slot: u64| pass(&lit, slot);
    // Found, whole and followed, with no request: served twenty slots
    // after its read.
    let whole = lit.until(|l| (0..5).all(|i| held(l, &arr(i))) && sale(l, coin).is_ok());
    assert!(whole, "never whole: {:?}", sale(&lit, coin));
    let low = sale(&lit, coin).expect("served").amount_out;
    assert!(rested(&lit));
    at(NODE_SLOT + 20);
    let served = lit.until(|l| sale(l, coin).is_ok_and(|q| q.context_slot == NODE_SLOT + 20));
    assert!(served, "not followed: {:?}", sale(&lit, coin));

    // The price walks up to the array 5: the arrays 0 and 1 leave the
    // list and the subscription; the arrays it reads now are brought.
    let up = walking(key, coin, 44);
    lit.node.put(key, up.account());
    lit.live.write(key, &up.account(), NODE_SLOT + 30);
    at(NODE_SLOT + 30);
    let walked = lit.until(|l| {
        let want = l.live.want();
        (5..8).all(|i| held(l, &arr(i)))
            && !want.keys.contains(&arr(0))
            && !want.keys.contains(&arr(1))
            && want.keys.contains(&arr(7))
    });
    assert!(walked, "the arrays of the new price were not brought");
    assert!(
        held(&lit, &arr(0)) && held(&lit, &arr(1)),
        "the store kept them"
    );
    assert!(rested(&lit));
    at(NODE_SLOT + 60);
    let served = lit.until(|l| sale(l, coin).is_ok_and(|q| q.context_slot == NODE_SLOT + 60));
    assert!(
        served,
        "not followed at the new price: {:?}",
        sale(&lit, coin)
    );

    // The chain empties the arrays 0 and 1 of their SOL: the provider's
    // subscription names neither.
    let not_sent = lit.live.not_sent.load(Ordering::Relaxed);
    for index in [0, 1] {
        let state = ArrayState {
            pool: key,
            index,
            bins: [Bin {
                base: PER_BIN,
                quote: 0,
            }; 8],
        };
        let emptied = account(PROGRAM, state.bytes(), LAMPORTS);
        lit.node.put(arr(index), emptied.clone());
        lit.live.write(arr(index), &emptied, NODE_SLOT + 80);
    }
    at(NODE_SLOT + 80);
    assert!(lit.until(|l| l.live.not_sent.load(Ordering::Relaxed) >= not_sent + 2));

    // The price walks back to the bin 16: a sale now walks the arrays 1
    // and 0, which the router holds as they were at its first read.
    lit.node.put(key, first.account());
    lit.live.write(key, &first.account(), NODE_SLOT + 100);
    at(NODE_SLOT + 100);
    let began = Instant::now();
    let mut gated = 0;
    while began.elapsed() < Duration::from_secs(6) {
        match sale(&lit, coin) {
            Ok(q) if q.context_slot == NODE_SLOT + 100 => panic!(
                "quoted {} on arrays the feed does not follow, of the slot {}, {:?} after",
                q.amount_out,
                q.routes[0].steps[0].state_slot,
                began.elapsed()
            ),
            Err(NoAnswer::Gated) => gated += 1,
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(gated > 0, "the walk back was never quoted");
    // The chain moves on: the arrays asked for again are read past the
    // provider's answer, and memory says what a read says.
    at(NODE_SLOT + 110);
    let again = lit.until(|l| sale(l, coin) != Err(NoAnswer::Gated));
    assert!(again, "never followed again");
    let memory = sale(&lit, coin).map(|q| q.amount_out);
    let read = block_on(lit.router.quote_cold(&ask(coin, SOL))).map(|q| q.amount_out);
    assert_eq!(memory, read);
    assert!(
        memory != Ok(low),
        "the arrays emptied are not what it quotes"
    );
    lit.router.stop();
}

/// **What a chosen coin's pool reads is brought, followed or not.** The
/// provider takes none of the walking pool's arrays. With no request,
/// the five arrays its state reads are read from the node and held, and
/// the sale is quoted from memory on that read; once the read is older
/// than eight slots the pool, which the feed does not follow, is not
/// quoted from memory.
#[test]
fn what_a_chosen_pool_reads_is_brought_with_no_request_asking() {
    let (lit, coin, key, _) = lit_walk(|live, key| {
        *live.refuses.lock().unwrap() = (0..8).map(|i| array(&key, i)).collect();
    });
    let whole = lit.until(|l| (0..5).all(|i| held(l, &array(&key, i))) && sale(l, coin).is_ok());
    assert!(whole, "never whole: {:?}", sale(&lit, coin));
    assert!(rested(&lit));
    assert!(
        !lit.live.took().has(&array(&key, 2)),
        "the provider took it"
    );
    pass(&lit, NODE_SLOT + 20);
    assert!(
        lit.until(|l| sale(l, coin) == Err(NoAnswer::Gated)),
        "{:?}",
        sale(&lit, coin)
    );
    lit.router.stop();
}

/// **What a chosen pool reads, read from a node behind it, is no
/// absence.** The node fails while the walking pool's account and its
/// mints are read in at a slot past the node's, as a feed's writes are;
/// the node then
/// answers from below that slot, without the pool's third array, made
/// since. The profile reads what the pool reads: that array, `null`
/// below the slot the pool named it at, is not landed, never held
/// absent, while the arrays read with it are held; nor once a request
/// reads the pool again, gone behind the feed's head, and the array with
/// it. Once the node has caught up and holds it, the profile brings it.
///
/// Red (every `null` of a chosen pool's reads landed): the array held
/// absent. Red (a request's read again landing every `null`): the same,
/// once the request has read the pool again behind the feed's head.
#[test]
fn what_a_chosen_pool_reads_from_a_node_behind_it_is_no_absence() {
    let coin = coin("walk");
    let key = address("light walk pool");
    let spec = walking(key, coin, 16);
    let mut chain = Chain::new();
    spec.put(&mut chain);
    let late = array(&key, 2);
    let Held::Present(made) = Accounts::get(&chain, &late) else {
        panic!("the array")
    };
    let in_at_tip: Vec<Read> = [key, coin]
        .iter()
        .map(|k| match Accounts::get(&chain, k) {
            Held::Present(account) => (*k, account),
            _ => panic!("{k} on the chain"),
        })
        .chain([(SOL, Mint::spl(9).account())])
        .map(|(key, account)| Read {
            key,
            slot: TIP,
            account: Some(account),
        })
        .collect();
    chain.gone(late);
    let lit = lit_noted_on(
        chain,
        &[coin],
        vec![walk_note(key, coin)],
        Vec::new(),
        |live| *live.refuses.lock().unwrap() = (0..8).map(|i| array(&key, i)).collect(),
        |node| node.fail.store(true, Ordering::Relaxed),
    );
    // The pool and its mints, read in past the node's slot.
    lit.router.post_reads(in_at_tip);
    assert!(
        lit.until(|l| held(l, &key) && held(l, &coin) && held(l, &SOL)),
        "the pool read in"
    );
    let asked = |l: &Lit| l.node.calls().iter().filter(|c| c.contains(&late)).count();
    assert!(
        lit.until(|l| asked(l) >= 1),
        "the array asked for: {:?}",
        lit.node.calls()
    );
    let from = asked(&lit);
    lit.node.fail.store(false, Ordering::Relaxed);
    assert!(
        lit.until(|l| asked(l) > from && held(l, &array(&key, 1))),
        "read from the node behind: {:?}",
        lit.node.calls()
    );
    // Never held absent while the profile reads what the pool reads
    // again, each five seconds: two of its reads at least.
    let watched = Instant::now();
    while watched.elapsed() < Duration::from_secs(11) {
        let got = lit.router.store().get(&late);
        assert!(!matches!(got, Got::Absent(_)), "no absence: {got:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
    // The feed's head moves on, the node does not: a request reads the
    // pool again, behind the head, and the array with it, from the node
    // behind. Its `null` there is no absence either.
    let head = TIP + 20;
    lit.live.write(CLOCK_SYSVAR, &clock(head), head);
    lit.live.slot(head);
    assert!(lit.until(|l| l.router.store().head() >= head), "the head");
    let before = asked(&lit);
    let _ = block_on(lit.router.quote_cold(&ask(SOL, coin)));
    assert!(
        asked(&lit) > before,
        "the request read it: {:?}",
        lit.node.calls()
    );
    let got = lit.router.store().get(&late);
    assert!(
        !matches!(got, Got::Absent(_)),
        "no absence from a request's read: {got:?}"
    );
    lit.node.put(late, made);
    lit.node.at.store(TIP + 1, Ordering::Relaxed);
    assert!(
        lit.until(|l| held(l, &late)),
        "brought once the node caught up: {:?}",
        lit.router.store().get(&late)
    );
    lit.router.stop();
}

/// **What a chosen pool reads, read from a node behind the end of a
/// hole, is no absence**: as the test before, the walking pool is read
/// in past the node's slot, at the tip, its third array not on chain.
/// The feed then has a hole, from the tip to ten slots past it, in which
/// the array is made, unseen. The profile reads what the pool reads from
/// a node five slots past the tip: past the slot the pool named the
/// array at, behind the hole's end. Its `null` there is no absence:
/// counted (`profile_keys_stale_total`), not landed. Once the node has
/// passed the hole's end and holds it, the profile brings it.
///
/// Red (a `null` judged against the slot the pool named it at alone):
/// the array held absent five slots past the tip.
#[test]
fn what_a_chosen_pool_reads_from_a_node_behind_a_hole_is_no_absence() {
    let coin = coin("walk");
    let key = address("light walk pool");
    let spec = walking(key, coin, 16);
    let mut chain = Chain::new();
    spec.put(&mut chain);
    let late = array(&key, 2);
    let Held::Present(made) = Accounts::get(&chain, &late) else {
        panic!("the array")
    };
    let in_at_tip: Vec<Read> = [key, coin]
        .iter()
        .map(|k| match Accounts::get(&chain, k) {
            Held::Present(account) => (*k, account),
            _ => panic!("{k} on the chain"),
        })
        .chain([(SOL, Mint::spl(9).account())])
        .map(|(key, account)| Read {
            key,
            slot: TIP,
            account: Some(account),
        })
        .collect();
    chain.gone(late);
    let lit = lit_noted_on(
        chain,
        &[coin],
        vec![walk_note(key, coin)],
        Vec::new(),
        |live| *live.refuses.lock().unwrap() = (0..8).map(|i| array(&key, i)).collect(),
        |node| node.fail.store(true, Ordering::Relaxed),
    );
    lit.router.post_reads(in_at_tip);
    assert!(
        lit.until(|l| held(l, &key) && held(l, &coin) && held(l, &SOL)),
        "the pool read in"
    );
    let asked = |l: &Lit| l.node.calls().iter().filter(|c| c.contains(&late)).count();
    assert!(
        lit.until(|l| asked(l) >= 1),
        "the array asked for: {:?}",
        lit.node.calls()
    );
    // The hole, past the slot the pool named the array at.
    let end = TIP + 10;
    lit.live.push(Event::Gap(Gap {
        last: TIP,
        resume: end,
        cause: GapCause::Detached,
    }));
    assert!(
        lit.until(|l| l.router.store().coverage().covered_since == end),
        "the hole: {:?}",
        lit.router.store().coverage()
    );
    let from = asked(&lit);
    let counted = stale_counted(&lit);
    lit.node.at.store(TIP + 5, Ordering::Relaxed);
    lit.node.fail.store(false, Ordering::Relaxed);
    assert!(
        lit.until(|l| asked(l) > from && held(l, &array(&key, 1))),
        "read from the node behind the hole: {:?}",
        lit.node.calls()
    );
    let watched = Instant::now();
    while watched.elapsed() < Duration::from_secs(11) {
        let got = lit.router.store().get(&late);
        assert!(!matches!(got, Got::Absent(_)), "no absence: {got:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(stale_counted(&lit) > counted, "counted, not landed");
    lit.node.put(late, made);
    lit.node.at.store(end + 1, Ordering::Relaxed);
    assert!(
        lit.until(|l| held(l, &late)),
        "brought once the node passed the hole: {:?}",
        lit.router.store().get(&late)
    );
    lit.router.stop();
}

/// **A pool on the second leg is judged as one on the first.** Two
/// coins are chosen; the provider takes every key but a vault of the
/// second coin's pool. Twenty slots after the reads, the first coin is
/// served from memory, and the route from the first coin to the second,
/// whose second leg is through the pool the feed does not follow, is
/// not.
#[test]
fn a_pool_the_feed_does_not_follow_on_a_second_leg_is_not_quoted() {
    let lit = lit_on(
        &["one", "two"],
        &["one", "two"],
        Abilities::baseline(),
        |live, pools| *live.refuses.lock().unwrap() = vec![pools[1].state.base_vault],
    );
    let across = ask(coin("one"), coin("two"));
    let found = lit.until(|l| {
        l.router
            .quote(&across, &mut Scratch::new())
            .is_ok_and(|q| q.routes[0].steps.len() == 2)
    });
    assert!(found, "two steps while its reads are fresh");
    assert!(followed(&lit), "{:?}", memory(&lit));
    assert_eq!(
        lit.router.quote(&across, &mut Scratch::new()),
        Err(NoAnswer::Gated)
    );
    assert!(lit.quote(SOL, coin("one")).is_some());
    lit.router.stop();
}

/// **No pool of a pair is left out of a request that may read, and none
/// is quoted on an old state.** A chosen coin has two pools against
/// SOL, both found through the directory: a shallow one, followed, and
/// a deeper one a vault of which the provider does not take. Twenty slots after the reads:
///
/// - a quote from memory is served through the pool followed, the other
///   left out of its search;
/// - a request that may read reads the deeper pool though the route
///   found did not go through it, and is answered through it at the
///   slot read;
/// - where the node fails that read the request is refused
///   (`reread_unanswered`), and where the read is not sent, the calls a
///   second spent, `reread_busy`: not answered on the search that left
///   the pool out;
/// - where the node reads fifteen slots behind the feed, the pool is
///   still behind after the request's reads, and the request is refused
///   the same.
#[test]
fn every_pool_of_the_pair_is_read_before_a_request_that_may_read_is_answered() {
    let one = coin("one");
    let shallow = pool("shallow", one, SOL, [1_000 * E9, 1_000 * E9], 30);
    let deep = pool("deep", one, SOL, [100_000 * E9, 100_000 * E9], 30);
    let mut chain = Chain::new();
    shallow.put(&mut chain);
    deep.put(&mut chain);
    let note = |spec: &VaultsSpec| PoolNote {
        pool: spec.key,
        venue: KIT_VAULTS.info().id,
        mints: [one, SOL],
        reads: Vec::new(),
        cut: false,
        seen_slot: NODE_SLOT,
    };
    let notes = vec![note(&shallow), note(&deep)];
    let lit = lit_noted(chain, &[one], notes, vec![shallow, deep], |live| {
        *live.refuses.lock().unwrap() = vec![deep.state.base_vault];
    });
    let through = |answer: &Result<Answer, NoAnswer>| {
        let answer = answer.as_ref().ok();
        answer.map(|q| q.routes[0].steps[0].pool)
    };
    let best = lit.until(|l| through(&memory(l)) == Some(deep.key));
    assert!(
        best,
        "the deeper pool while its read is fresh: {:?}",
        memory(&lit)
    );
    assert!(rested(&lit));
    pass(&lit, NODE_SLOT + 20);
    let left = lit.until(|l| {
        memory(l).is_ok_and(|q| q.context_slot == NODE_SLOT + 20)
            && through(&memory(l)) == Some(shallow.key)
    });
    assert!(left, "memory serves the pool followed: {:?}", memory(&lit));

    let read = block_on(lit.router.quote_cold(&ask(SOL, one)));
    assert_eq!(through(&read), Some(deep.key), "{read:?}");
    assert_eq!(
        read.expect("read").routes[0].steps[0].state_slot,
        NODE_SLOT + 20
    );

    // The read is old again; the node fails.
    pass(&lit, NODE_SLOT + 40);
    assert!(lit.until(|l| through(&memory(l)) == Some(shallow.key)));
    lit.node.fail.store(true, Ordering::Relaxed);
    let failed = block_on(lit.router.quote_cold(&ask(SOL, one)));
    assert_eq!(failed, Err(NoAnswer::RereadUnanswered));
    lit.node.fail.store(false, Ordering::Relaxed);
    // The node's calls a second are spent.
    lit.node.busy.store(true, Ordering::Relaxed);
    let busy = block_on(lit.router.quote_cold(&ask(SOL, one)));
    assert_eq!(busy, Err(NoAnswer::RereadBusy));
    lit.node.busy.store(false, Ordering::Relaxed);

    // The node reads fifteen slots behind the feed's head.
    lit.node.at.store(NODE_SLOT + 25, Ordering::Relaxed);
    let behind = block_on(lit.router.quote_cold(&ask(SOL, one)));
    assert_eq!(behind, Err(NoAnswer::Gated));
    assert_eq!(through(&memory(&lit)), Some(shallow.key));

    lit.node.at.store(NODE_SLOT + 40, Ordering::Relaxed);
    let read = block_on(lit.router.quote_cold(&ask(SOL, one)));
    assert_eq!(through(&read), Some(deep.key), "{read:?}");
    lit.router.stop();
}

/// A chosen coin's one pool, a vault of which the provider does not take,
/// twenty slots after its read: behind the gate.
fn one_behind() -> (Lit, VaultsSpec) {
    let one = coin("one");
    let spec = pool("behind", one, SOL, [1_000 * E9, 1_000 * E9], 30);
    let mut chain = Chain::new();
    spec.put(&mut chain);
    let note = PoolNote {
        pool: spec.key,
        venue: KIT_VAULTS.info().id,
        mints: [one, SOL],
        reads: Vec::new(),
        cut: false,
        seen_slot: NODE_SLOT,
    };
    let lit = lit_noted(chain, &[one], vec![note], vec![spec], |live| {
        *live.refuses.lock().unwrap() = vec![spec.state.base_vault];
    });
    assert!(lit.until(|l| memory(l).is_ok()), "{:?}", memory(&lit));
    assert!(rested(&lit));
    pass(&lit, NODE_SLOT + 20);
    assert!(lit.until(|l| memory(l) == Err(NoAnswer::Gated)));
    (lit, spec)
}

/// **A read later than its request serves the next one.** The node
/// answers 300 ms after a request stops waiting: the request is refused
/// (`reread_unanswered`), the read lands all the same, and the next
/// request is answered on it with no read of its own (red: the late read
/// dropped with its request, and every request refused on a node as slow).
#[test]
fn a_read_later_than_its_request_is_the_next_ones_answer() {
    let (lit, spec) = one_behind();
    let one = coin("one");
    let vault = spec.state.base_vault;
    *lit.node.lag_after.lock().unwrap() = (vault, 800);
    let from = lit.node.calls().len();
    let late = block_on(lit.router.quote_cold(&ask(SOL, one)));
    assert_eq!(late, Err(NoAnswer::RereadUnanswered));
    assert!(lit.until(|l| memory(l).is_ok()), "{:?}", memory(&lit));
    let next = block_on(lit.router.quote_cold(&ask(SOL, one))).expect("answered");
    assert_eq!(next.routes[0].steps[0].state_slot, NODE_SLOT + 20);
    assert_eq!(reads_of(&lit, &vault, from), 1);
    lit.router.stop();
}

/// **Requests that want one read at once share it**: of three that find
/// the pool behind the gate together, each is answered, and the node is
/// asked once (red: a call for each, and the calls a second spent by the
/// first few).
#[test]
fn requests_that_come_together_share_one_read() {
    let (lit, spec) = one_behind();
    let one = coin("one");
    let vault = spec.state.base_vault;
    *lit.node.lag_after.lock().unwrap() = (vault, 200);
    let from = lit.node.calls().len();
    std::thread::scope(|s| {
        let asked: Vec<_> = (0..3)
            .map(|_| {
                s.spawn(|| {
                    let quote = block_on(lit.router.quote_cold(&ask(SOL, one)));
                    quote.map(|q| q.routes[0].steps[0].state_slot).ok()
                })
            })
            .collect();
        for slot in asked {
            assert_eq!(slot.join().expect("asked"), Some(NODE_SLOT + 20));
        }
    });
    assert_eq!(reads_of(&lit, &vault, from), 1);
    lit.router.stop();
}

/// **A pool whose price moved into arrays a request did not read is read
/// once more, those arrays alone.** A walking pool whose arrays the
/// provider does not take walks up five arrays, and the router holds both
/// the arrays it left and those it reached. Both are old when a request
/// comes, and on the chain the price has walked back, streamed to nobody:
/// the request reads the pool with the arrays of the state it holds, then
/// the arrays of the state it read, and is answered (red: refused
/// `reread_gate`, the pool being read already).
#[test]
fn a_price_that_moved_into_other_arrays_is_read_on_for_the_request() {
    let (lit, coin, key, first) = lit_walk(|live, key| {
        *live.refuses.lock().unwrap() = (0..8).map(|i| array(&key, i)).collect();
    });
    let arr = |index: u32| array(&key, index);
    let holds = |l: &Lit, all: std::ops::Range<u32>| all.into_iter().all(|i| held(l, &arr(i)));
    assert!(lit.until(|l| holds(l, 0..5) && sale(l, coin).is_ok()));
    assert!(rested(&lit));
    let up = walking(key, coin, 56).account();
    lit.node.put(key, up.clone());
    lit.live.write(key, &up, NODE_SLOT + 20);
    pass(&lit, NODE_SLOT + 20);
    assert!(lit.until(|l| holds(l, 0..8)), "the arrays it reached");
    assert!(rested(&lit));
    // Every array is old, and the chain is back at the first price.
    pass(&lit, NODE_SLOT + 60);
    assert!(lit.until(|l| sale(l, coin) == Err(NoAnswer::Gated)));
    lit.node.put(key, first.account());
    let from = lit.node.calls().len();
    let quote = block_on(lit.router.quote_cold(&ask(coin, SOL))).expect("answered");
    assert_eq!(quote.routes[0].steps[0].state_slot, NODE_SLOT + 60);
    assert_eq!(reads_of(&lit, &key, from), 1, "the pool read again");
    assert_eq!(
        reads_of(&lit, &arr(1), from),
        1,
        "the array it came back to"
    );
    lit.router.stop();
}

/// **A light router is ready once the chosen coins' pools are read**, and
/// not before: while the node fails every read readiness is red
/// `chosen_unread`; once it answers, the pools are read with no request
/// asking, the red ends, and the coin is quoted (red: ready with the pools
/// unread, and the first quotes refused).
#[test]
fn a_light_router_is_not_ready_before_the_chosen_pools_are_read() {
    let one = coin("one");
    let spec = pool("first", one, SOL, [1_000 * E9, 1_000 * E9], 30);
    let mut chain = Chain::new();
    spec.put(&mut chain);
    let note = PoolNote {
        pool: spec.key,
        venue: KIT_VAULTS.info().id,
        mints: [one, SOL],
        reads: Vec::new(),
        cut: false,
        seen_slot: NODE_SLOT,
    };
    let fails = |node: &Node| node.fail.store(true, Ordering::Relaxed);
    let lit = lit_noted_on(chain, &[one], vec![note], vec![spec], |_| {}, fails);
    let unread = |l: &Lit| {
        let ready = l.router.ready();
        ready.reds.iter().any(|red| red.code == Code::ChosenUnread)
    };
    std::thread::sleep(Duration::from_millis(1_500));
    assert!(unread(&lit), "{:?}", lit.router.ready());
    assert!(memory(&lit).is_err());
    lit.node.fail.store(false, Ordering::Relaxed);
    assert!(lit.until(|l| !unread(l)), "{:?}", lit.router.ready());
    assert!(memory(&lit).is_ok(), "{:?}", memory(&lit));
    lit.router.stop();
}

/// **A provider that never says it applied the subscription**: the feed
/// subscribed the chosen pool's keys, the provider streams them, and
/// nothing says the subscription was applied. No key is
/// followed: twenty slots after its read the pool is not quoted from
/// memory. Readiness warns `subscription_unanswered` with the counts
/// ten seconds after, and stays ready.
#[test]
fn a_provider_that_never_answers_follows_nothing_and_is_warned_of() {
    let lit = lit_on(&["one"], &["one"], Abilities::baseline(), |live, _| {
        live.mute.store(true, Ordering::Relaxed);
    });
    assert!(lit.until(|l| memory(l).is_ok()), "served on its first read");
    let vault = lit.pools[0].state.base_vault;
    assert!(lit.until(|l| l.live.took().has(&vault)));
    pass(&lit, NODE_SLOT + 20);
    assert!(lit.until(|l| memory(l) == Err(NoAnswer::Gated)));
    let warned = |l: &Lit| {
        let ready = l.router.ready();
        ready
            .warnings
            .iter()
            .find(|w| w.code == Warning::SubscriptionUnanswered)
            .map(|w| w.detail.clone())
    };
    assert_eq!(warned(&lit), None, "not before ten seconds");
    assert!(lit.until(|l| warned(l).is_some()), "never warned");
    let said = warned(&lit).expect("warned");
    let taken = lit.live.took().keys.len();
    assert!(
        said.starts_with(&format!("{taken} of the {taken} keys"))
            && said.contains("0 are followed"),
        "{said}"
    );
    // The chain moves on: a warning, and the router ready.
    pass(&lit, NODE_SLOT + 21);
    let ready = lit.until(|l| l.router.ready().ready());
    assert!(ready, "{:?}", lit.router.ready().reds);
    assert!(warned(&lit).is_some());
    assert_eq!(memory(&lit), Err(NoAnswer::Gated));
    lit.router.stop();
}

/// The quote of `ask` from memory.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
fn from_memory(lit: &Lit, ask: &Ask) -> Result<Answer, NoAnswer> {
    lit.router.quote(ask, &mut Scratch::new())
}

/// **A key the feed stops subscribing is followed no more from the
/// feed's word on**, whatever the profile is waiting for. A coin not
/// chosen is followed and served from memory twenty slots after its
/// read; the provider's limit is then what the subscription holds, and a
/// coin asked for later takes its place in the feed's fit, on the same
/// session: the feed says so, then sends. The chain trades on the first
/// coin's pool twenty slots on, streamed to nobody. From the feed's word
/// no quote from memory is given on the old state, and a request that
/// may read is answered at the chain's price.
///
/// `slow` is how long the node takes to answer a read of the background
/// lane, in milliseconds, and `late` how long after a change the feed
/// sends its subscription. On a slow node the coin asked for later is
/// asked of the feed while a read is held: what is asked of the feed
/// and the feed's word do not wait for the node.
fn the_feeds_word_ends_a_key(slow: u64, late: u64) {
    let coins = ["one", "two", "three", "four"];
    let lit = lit(&coins, &["one"], Abilities::baseline());
    assert!(lit.until(|l| memory(l).is_ok()), "one served");
    let two = ask(SOL, coin("two"));
    assert!(block_on(lit.router.quote_cold(&two)).is_ok());
    let pool = lit.pools[1];
    let mine = [pool.key, pool.state.base_vault, pool.state.quote_vault];
    let taken = lit.until(|l| mine.iter().all(|key| l.live.took().has(key)));
    assert!(taken, "the second coin's pool is not subscribed");
    assert!(followed(&lit), "{:?}", memory(&lit));
    let served = lit.until(|l| {
        from_memory(l, &two).is_ok_and(|q| {
            q.context_slot == NODE_SLOT + 20 && q.routes[0].steps[0].state_slot <= NODE_SLOT
        })
    });
    assert!(served, "not followed: {:?}", from_memory(&lit, &two));
    let old = from_memory(&lit, &two).expect("followed");
    // A third coin, asked and taken. The node reads at the slot of its
    // first reads, behind the feed's head: the confirming reads of the
    // third coin's keys are made again every second, and held where the
    // node is slow.
    let three = ask(SOL, coin("three"));
    assert!(block_on(lit.router.quote_cold(&three)).is_ok());
    let third = lit.pools[2].state.base_vault;
    assert!(lit.until(|l| l.live.took().has(&third) && settled(l)));
    let most = lit.live.took().keys.len();
    lit.live.most.store(most, Ordering::Relaxed);
    *lit.live.late.lock().unwrap() = Duration::from_millis(late);
    lit.node.slow.store(slow, Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(1_600));
    // The third coin is the one used last: the second is the least fresh.
    let _ = lit.router.quote(&three, &mut Scratch::new());
    if slow > 0 {
        let held = lit.until(|l| l.node.holds.load(Ordering::Relaxed) > 0);
        assert!(held, "no read of the node is held");
    }
    // A fourth coin, fresher than the second, which loses its place.
    let four = ask(SOL, coin("four"));
    assert!(block_on(lit.router.quote_cold(&four)).is_ok());
    let asked = Instant::now();
    let fourth = lit.pools[3].key;
    assert!(lit.until(|l| l.live.want().keys.contains(&fourth)));
    if slow > 0 {
        let after = asked.elapsed();
        assert!(
            after < Duration::from_millis(slow / 2),
            "the fourth coin was asked of the feed {after:?} after it came, behind a read of \
             the node that takes {slow} ms"
        );
    }
    // The word is said once its number is: between the two the feed has not
    // sent the subscription yet, and the keys it drops are still streamed.
    let said = cell(&lit);
    let gone = lit.until(|_| {
        let took = said.took();
        said.said() >= took.said && mine.iter().any(|key| !took.has(key))
    });
    let word = Instant::now();
    assert!(
        gone,
        "the second coin kept its place: {:?}",
        lit.live.took()
    );
    // The chain trades on the second coin's pool, twenty slots on.
    let not_sent = lit.live.not_sent.load(Ordering::Relaxed);
    for (key, account) in accounts_of(&pool_of("two", [2_000 * E9, 500 * E9])) {
        if key == pool.state.base_vault || key == pool.state.quote_vault {
            lit.node.put(key, account.clone());
            lit.live.write(key, &account, NODE_SLOT + 40);
        }
    }
    lit.live
        .write(CLOCK_SYSVAR, &clock(NODE_SLOT + 40), NODE_SLOT + 40);
    lit.live.slot(NODE_SLOT + 40);
    let (mut gated, mut moved) = (0u32, false);
    while word.elapsed() < Duration::from_millis(1_500 + slow) {
        match from_memory(&lit, &two) {
            Ok(q) => assert!(
                q.amount_out != old.amount_out,
                "{:?} after the feed's word, at head {}, a quote from memory on the state of \
                 slot {} that nobody streams",
                word.elapsed(),
                q.context_slot,
                q.routes[0].steps[0].state_slot
            ),
            Err(NoAnswer::Gated) => gated += 1,
            Err(other) => panic!("{other:?}"),
        }
        moved |= lit.router.store().head() == NODE_SLOT + 40;
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(moved && gated > 0, "head moved: {moved}; gated {gated}");
    let unsent = lit.live.not_sent.load(Ordering::Relaxed) - not_sent;
    assert_eq!(unsent, 2, "the trade's two writes are streamed to nobody");
    lit.node.slow.store(0, Ordering::Relaxed);
    lit.node.at.store(NODE_SLOT + 40, Ordering::Relaxed);
    let read = block_on(lit.router.quote_cold(&two)).expect("a request that reads");
    assert!(read.amount_out > old.amount_out, "{}", read.amount_out);
    lit.router.stop();
}

#[test]
fn a_key_the_feed_lets_go_is_not_quoted_from_memory_after_its_word() {
    the_feeds_word_ends_a_key(0, 0);
}

#[test]
fn a_key_the_feed_lets_go_is_not_quoted_while_the_node_is_slow() {
    the_feeds_word_ends_a_key(6_000, 1_500);
}

/// The cell the feed says its word into: a test says a word there as
/// the feed does, at the moment it chooses.
fn cell(lit: &Lit) -> Arc<WantCell> {
    let held = lit.live.want.lock().unwrap();
    held.clone().expect("the feed runs")
}

/// **The second coin's pool, not chosen, followed**: asked for by a
/// request, subscribed, read past the provider's word and read a second
/// time, then served from memory twenty-three slots after its read,
/// which a pool the feed does not follow is not past eight. Its quote,
/// the pool and its three accounts.
fn second_followed(lit: &Lit) -> (Answer, VaultsSpec, [Address; 3]) {
    assert!(lit.until(|l| memory(l).is_ok()), "one served");
    let two = ask(SOL, coin("two"));
    assert!(block_on(lit.router.quote_cold(&two)).is_ok());
    let pool = lit.pools[1];
    let mine = [pool.key, pool.state.base_vault, pool.state.quote_vault];
    let taken = lit.until(|l| mine.iter().all(|key| l.live.took().has(key)));
    assert!(taken, "the second coin's pool is not subscribed");
    assert!(followed(lit), "{:?}", memory(lit));
    // Past the slot of the second reads and their settle: none is owed
    // after this.
    pass(lit, NODE_SLOT + 23);
    std::thread::sleep(Duration::from_millis(1_800));
    let served = lit.until(|l| {
        from_memory(l, &two).is_ok_and(|q| {
            q.context_slot == NODE_SLOT + 23 && q.routes[0].steps[0].state_slot <= NODE_SLOT + 20
        })
    });
    assert!(served, "not followed: {:?}", from_memory(lit, &two));
    let old = from_memory(lit, &two).expect("followed");
    (old, pool, mine)
}

/// The chain trades on the second coin's pool: the node holds the
/// vaults as traded, and no write of them is given to the provider.
fn trade_unstreamed(lit: &Lit, pool: &VaultsSpec) {
    for (key, account) in accounts_of(&pool_of("two", [2_000 * E9, 500 * E9])) {
        if key == pool.state.base_vault || key == pool.state.quote_vault {
            lit.node.put(key, account);
        }
    }
}

/// Quotes of the second coin from memory, one a millisecond for `long`:
/// how many were on the state `old` was quoted on, and how many were
/// refused behind the gate.
fn quoted_for(lit: &Lit, old: &Answer, long: Duration) -> (u32, u32) {
    let two = ask(SOL, coin("two"));
    let (mut stale, mut gated) = (0u32, 0u32);
    let from = Instant::now();
    while from.elapsed() < long {
        match from_memory(lit, &two) {
            Ok(q) if q.amount_out == old.amount_out => stale += 1,
            Ok(_) => {}
            Err(NoAnswer::Gated) => gated += 1,
            Err(other) => panic!("{other:?}"),
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    (stale, gated)
}

/// **A key that leaves the feed's word and returns is read again
/// before it is followed, however close the two words are.** A pool is
/// followed and every read of it made. The feed says a subscription
/// without the pool's accounts and at once one that names them again,
/// which its provider answers: two words closer together than the
/// profile looks at the feed's word, so that it never sees the first.
/// The chain trades on the pool in between, streamed to nobody. From
/// the first word on no quote from memory is given on the old state;
/// the pool's vault is read from the node again with no request asking;
/// a request that may read is answered at the chain's price, and so is
/// memory twenty-two slots on, where nothing wrote the pool since.
#[test]
fn a_key_that_leaves_the_feeds_word_and_returns_is_read_again() {
    let lit = lit(&["one", "two"], &["one"], Abilities::baseline());
    let (old, pool, mine) = second_followed(&lit);
    let two = ask(SOL, coin("two"));
    let cell = cell(&lit);
    let took = cell.took();
    let without: Vec<Address> = took
        .keys
        .iter()
        .copied()
        .filter(|key| !mine.contains(key))
        .collect();
    let from = lit.node.calls().len();
    cell.take(Took::new(took.version, without, Heard::Sent));
    trade_unstreamed(&lit, &pool);
    cell.take(Took::new(took.version, took.keys.clone(), Heard::Sent));
    cell.answered(took.version);
    let (stale, _) = quoted_for(&lit, &old, Duration::from_millis(3_000));
    assert_eq!(
        stale, 0,
        "quotes from memory on a state nobody streamed the writes of"
    );
    let vault = pool.state.base_vault;
    assert!(
        reads_of(&lit, &vault, from) > 0,
        "followed again with no read"
    );
    // A request that may read, before the chain moves on.
    let read = block_on(lit.router.quote_cold(&two)).expect("a request that reads");
    assert!(read.amount_out > old.amount_out, "{}", read.amount_out);
    // The chain moves on twenty-two slots and writes nothing of the pool.
    pass(&lit, NODE_SLOT + 45);
    let late = lit.until(|l| {
        from_memory(l, &two)
            .is_ok_and(|q| q.amount_out == read.amount_out && q.context_slot == NODE_SLOT + 45)
    });
    assert!(late, "{:?}", from_memory(&lit, &two));
    lit.router.stop();
}

/// **One word of the feed is enough, before its provider is heard.**
/// The feed says a subscription that drops a followed pool's accounts,
/// and nothing is heard of the provider after it: the feed's word moved
/// once. The chain trades on the pool, streamed to nobody. From that
/// word on no quote from memory is given on the old state, and a request
/// that may read is answered at the chain's price.
#[test]
fn a_key_the_feed_lets_go_is_not_quoted_before_the_provider_is_heard() {
    let lit = lit(&["one", "two"], &["one"], Abilities::baseline());
    let (old, pool, mine) = second_followed(&lit);
    let two = ask(SOL, coin("two"));
    assert_eq!(
        from_memory(&lit, &two).map(|q| q.amount_out),
        Ok(old.amount_out),
        "followed before the word"
    );
    let cell = cell(&lit);
    let (took, said) = (cell.took(), cell.said());
    let without: Vec<Address> = took
        .keys
        .iter()
        .copied()
        .filter(|key| !mine.contains(key))
        .collect();
    trade_unstreamed(&lit, &pool);
    cell.take(Took::new(took.version, without, Heard::Sent));
    assert_eq!(cell.said(), said + 1, "one word, and no answer");
    let (stale, gated) = quoted_for(&lit, &old, Duration::from_millis(2_000));
    assert_eq!(stale, 0, "quoted on the old state after the feed's word");
    assert!(gated > 0);
    let read = block_on(lit.router.quote_cold(&two)).expect("a request that reads");
    assert!(read.amount_out > old.amount_out, "{}", read.amount_out);
    lit.router.stop();
}

/// The router's metrics, as a scrape reads them.
fn scrape(lit: &Lit) -> String {
    let mut text = dad_metrics::Text::new("dad_router_");
    lit.router.report(&mut text);
    text.finish().expect("a scrape's text")
}

/// The feed's head moves to `slot`; the node reads where it did.
fn head(lit: &Lit, slot: u64) {
    lit.live.write(CLOCK_SYSVAR, &clock(slot), slot);
    lit.live.slot(slot);
}

/// **A write the provider lost when the subscription changed is found
/// by the second read, sixteen slots after the first.** The provider
/// says it applied the subscription that names a chosen pool's accounts
/// and streams none of them yet, as one that opens a key on its own
/// upstream when asked may. The keys are read past its word and
/// followed; the chain then trades on the pool, streamed to nobody, and
/// the provider opens the keys after it. Nothing reads the pool again
/// before the head is sixteen slots past the first read; the read made
/// then is compared with the store once the head is two slots past it,
/// lands, and the quote from memory is the chain's; the two vaults are
/// counted (`profile_keys_repaired_total`).
#[test]
fn a_write_lost_when_the_subscription_changed_is_found_by_the_second_read() {
    let lit = lit_on(&["one"], &["one"], Abilities::baseline(), |live, _| {
        live.deaf.store(true, Ordering::Relaxed);
        *live.answers.lock().unwrap() = Some(Duration::from_millis(1_500));
    });
    let vault = lit.pools[0].state.base_vault;
    assert!(lit.until(|l| memory(l).is_ok()), "served on its first read");
    // The first confirming read is of the slot the node is at from here
    // until the pool is followed, one past its first reads: the second
    // is owed sixteen slots after it.
    lit.node.at.store(NODE_SLOT + 1, Ordering::Relaxed);
    let answered = lit.until(|l| l.live.took().has(&vault) && settled(l));
    assert!(answered, "{:?}", lit.live.took());
    std::thread::sleep(Duration::from_millis(600));
    head(&lit, NODE_SLOT + 12);
    let followed = lit.until(|l| memory(l).is_ok_and(|q| q.context_slot == NODE_SLOT + 12));
    assert!(followed, "not followed: {:?}", memory(&lit));
    let first = memory(&lit).expect("followed");
    assert!(scrape(&lit).contains("\ndad_router_profile_keys_repaired_total 0\n"));
    // The chain trades; the provider streams the pool's keys to nobody.
    let not_sent = lit.live.not_sent.load(Ordering::Relaxed);
    trade(&lit, NODE_SLOT + 13);
    assert!(lit.until(|l| l.router.store().head() == NODE_SLOT + 13));
    assert_eq!(lit.live.not_sent.load(Ordering::Relaxed), not_sent + 2);
    lit.live.deaf.store(false, Ordering::Relaxed);
    let from = lit.node.calls().len();
    let old = |l: &Lit, slot: u64| {
        memory(l).is_ok_and(|q| q.amount_out == first.amount_out && q.context_slot == slot)
    };
    // Fifteen slots after the first read: not read again.
    pass(&lit, NODE_SLOT + 16);
    assert!(lit.until(|l| old(l, NODE_SLOT + 16)), "{:?}", memory(&lit));
    std::thread::sleep(Duration::from_millis(700));
    let read: Vec<_> = lit.node.calls()[from..].to_vec();
    assert_eq!(
        reads_of(&lit, &vault, from),
        0,
        "read before sixteen slots: {read:?}"
    );
    // Sixteen: read, and not compared before the head is two slots on.
    pass(&lit, NODE_SLOT + 17);
    assert!(lit.until(|l| reads_of(l, &vault, from) == 1), "not read");
    head(&lit, NODE_SLOT + 18);
    std::thread::sleep(Duration::from_millis(700));
    assert!(old(&lit, NODE_SLOT + 18), "{:?}", memory(&lit));
    head(&lit, NODE_SLOT + 19);
    let found = lit.until(|l| memory(l).is_ok_and(|q| q.amount_out != first.amount_out));
    assert!(found, "the lost write was never found: {:?}", memory(&lit));
    assert!(lit.until(|l| { scrape(l).contains("\ndad_router_profile_keys_repaired_total 2\n") }));
    // Made once: the chain moves on and the pool is not read again.
    pass(&lit, NODE_SLOT + 60);
    assert!(lit.until(|l| memory(l).is_ok_and(|q| q.context_slot == NODE_SLOT + 60)));
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(reads_of(&lit, &vault, from), 1, "read a third time");
    lit.router.stop();
}

/// The pools of one coin against SOL, each in the directory's notes.
fn many_pools(coin: Address, count: u64) -> (Chain, Vec<PoolNote>, Vec<VaultsSpec>) {
    let depth = |n: u64| (1_000 + 100 * n) * E9;
    let pools: Vec<VaultsSpec> = (0..count)
        .map(|n| pool(&format!("many {n}"), coin, SOL, [depth(n), depth(n)], 30))
        .collect();
    let mut chain = Chain::new();
    let mut notes = Vec::new();
    for spec in &pools {
        spec.put(&mut chain);
        notes.push(PoolNote {
            pool: spec.key,
            venue: KIT_VAULTS.info().id,
            mints: [coin, SOL],
            reads: Vec::new(),
            cut: false,
            seen_slot: NODE_SLOT,
        });
    }
    (chain, notes, pools)
}

/// **The second reads of many keys do not wait for the compare of the
/// batch before.** A chosen coin of seventy pools has some two hundred
/// accounts followed at once. Sixteen slots after their first reads the
/// node is read for them a hundred at a time, and while the feed's head
/// stays where no batch can be compared, every batch is read; once the
/// head is two slots on each is compared, nothing is repaired, and none
/// is read a third time.
#[test]
fn second_reads_are_made_while_the_batch_before_waits_for_its_compare() {
    let one = coin("one");
    let (chain, notes, pools) = many_pools(one, 70);
    let lit = lit_noted(chain, &[one], notes, pools.clone(), |_| {});
    let held = |l: &Lit| pools.iter().filter(|spec| held(l, &spec.key)).count();
    assert!(lit.until(|l| held(l) == pools.len()), "{} held", held(&lit));
    for _ in 0..2 {
        assert!(lit.until(settled));
        std::thread::sleep(Duration::from_millis(700));
    }
    let keys: Vec<Address> = (pools.iter())
        .flat_map(|spec| [spec.key, spec.state.base_vault, spec.state.quote_vault])
        .collect();
    let from = lit.node.calls().len();
    let read = |l: &Lit| {
        let calls = l.node.calls();
        let read = |key: &&Address| calls[from..].iter().any(|call| call.contains(key));
        keys.iter().filter(read).count()
    };
    // Sixteen slots on: owed, and not to be compared before two more.
    pass(&lit, NODE_SLOT + 16);
    assert!(
        lit.until(|l| read(l) == keys.len()),
        "{} of {} read again while the first batch waits",
        read(&lit),
        keys.len()
    );
    assert_eq!(lit.router.store().head(), NODE_SLOT + 16);
    head(&lit, NODE_SLOT + 18);
    assert!(lit.until(|l| l.router.store().head() == NODE_SLOT + 18));
    std::thread::sleep(Duration::from_millis(700));
    pass(&lit, NODE_SLOT + 40);
    std::thread::sleep(Duration::from_millis(700));
    let calls = lit.node.calls();
    let thrice =
        (keys.iter()).find(|key| calls[from..].iter().filter(|c| c.contains(key)).count() > 1);
    assert_eq!(thrice, None, "read a third time");
    assert!(scrape(&lit).contains("\ndad_router_profile_keys_repaired_total 0\n"));
    lit.router.stop();
}

/// **A leg whose ranks hold only pools behind the gate is quoted from
/// memory on a followed pool ranked below them.** A chosen coin has
/// thirty pools against SOL, more than a pair is ranked past, and
/// another chosen coin one; the provider takes none of the fourteen
/// deepest's vaults, which fill every ranked place of the first leg of
/// a route from the one to the other through SOL. Twenty slots after the
/// reads those are behind the gate, and the quote from memory goes
/// through the deepest pool the feed follows, not `reread_gate`.
#[test]
fn a_followed_pool_below_ranks_of_pools_behind_the_gate_is_quoted_from_memory() {
    let (one, two) = (coin("one"), coin("two"));
    let (mut chain, mut notes, pools) = many_pools(one, 30);
    let other = pool("other", two, SOL, [1_000 * E9, 1_000 * E9], 30);
    other.put(&mut chain);
    notes.push(PoolNote {
        pool: other.key,
        venue: KIT_VAULTS.info().id,
        mints: [two, SOL],
        reads: Vec::new(),
        cut: false,
        seen_slot: NODE_SLOT,
    });
    let refused: Vec<Address> = pools[16..]
        .iter()
        .map(|spec| spec.state.base_vault)
        .collect();
    let lit = lit_noted(chain, &[one, two], notes, pools.clone(), |live| {
        *live.refuses.lock().unwrap() = refused;
    });
    let held = |l: &Lit| pools.iter().filter(|spec| held(l, &spec.key)).count();
    assert!(lit.until(|l| held(l) == pools.len()), "{} held", held(&lit));
    let asked = ask(one, two);
    let through = |l: &Lit| {
        from_memory(l, &asked)
            .ok()
            .map(|q| q.routes[0].steps[0].pool)
    };
    assert!(
        lit.until(|l| through(l) == Some(pools[29].key)),
        "{:?}",
        from_memory(&lit, &asked)
    );
    assert!(rested(&lit));
    // The pair is ranked, and its ranks hold only pools the feed does
    // not follow.
    let ranked = |l: &Lit| {
        let index = l.router.index();
        let (Some(a), Some(b)) = (index.mint(&one), index.mint(&SOL)) else {
            return Vec::new();
        };
        let mut keys = Vec::new();
        // The two bands an ask of one coin is ranked on.
        for band in [4, 5] {
            let mut rows = [dad_search::market::PoolId::default(); dad_search::market::TOP];
            let n = index.top(a, b, a, band, &mut rows);
            keys.extend(
                rows[..n]
                    .iter()
                    .filter_map(|at| index.pool(*at).map(|pin| pin.key())),
            );
        }
        keys
    };
    let deep: Vec<Address> = pools[16..].iter().map(|spec| spec.key).collect();
    let behind = |l: &Lit| {
        let ranks = ranked(l);
        !ranks.is_empty() && ranks.iter().all(|key| deep.contains(key))
    };
    assert!(lit.until(behind), "{:?}", ranked(&lit));
    pass(&lit, NODE_SLOT + 20);
    let followed = |l: &Lit| {
        from_memory(l, &asked).is_ok_and(|q| q.context_slot == NODE_SLOT + 20)
            && through(l) == Some(pools[15].key)
    };
    assert!(lit.until(followed), "{:?}", from_memory(&lit, &asked));
    lit.router.stop();
}

/// **A build request of `json`**, read on `lit`'s venues and tickets.
fn build_ask(lit: &Lit, json: serde_json::Value) -> dad_api::build::BuildAsk {
    let req: dad_api::shapes::BuildRequest = serde_json::from_value(json).expect("a build");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let tickets = lit.router.tickets(now);
    let context = dad_api::build::Context {
        venues: lit.router.wire_venues(),
        tickets: &tickets,
        tip_account: address("calls tip account"),
        work: 1_024,
        limits: dad_search::guard::Limits::DEFAULT,
    };
    dad_api::build::read(&req, &context).expect("reads")
}

/// **A pinned plan on a pool the feed does not follow is built on the
/// pool read again, never on a state the gate would not serve.** The
/// provider does not take the chosen pool's base vault. A pair is built
/// on the pool's first read; twenty slots on, the routes it answered,
/// sent back as a pinned plan, are built after the node is read for the
/// vault. On a node that reads fifteen slots behind the feed the read
/// leaves the pool behind, and the pinned plan is refused
/// (`reread_gate`).
#[test]
fn a_pinned_plan_on_a_pool_behind_the_gate_is_read_before_it_is_built() {
    let lit = lit_on(&["one"], &["one"], Abilities::baseline(), |live, pools| {
        *live.refuses.lock().unwrap() = vec![pools[0].state.base_vault];
    });
    let (one, vault) = (coin("one"), lit.pools[0].state.base_vault);
    assert!(lit.until(|l| memory(l).is_ok()), "{:?}", memory(&lit));
    assert!(rested(&lit));
    let wallet = |mint: &Address| {
        dad_token::pda::ata(&WALLET, &dad_token::address::TOKEN_PROGRAM, mint).unwrap()
    };
    let ask = build_ask(
        &lit,
        serde_json::json!({
            "userPublicKey": WALLET.to_string(),
            "inputMint": SOL.to_string(),
            "outputMint": one.to_string(),
            "amount": "1000000000",
            "asLegacyTransaction": false,
            "userAccounts": {
                wallet(&SOL).to_string(): "exists",
                wallet(&one).to_string(): "absent",
            },
        }),
    );
    let paired = block_on(lit.router.build(&ask)).expect("the pair is built");
    let mut pinned = ask;
    pinned.plan = dad_api::Plan::Pinned(paired.routes.clone());
    pinned.pair_fee = None;
    pinned.requested = None;
    pass(&lit, NODE_SLOT + 20);
    assert!(lit.until(|l| memory(l) == Err(NoAnswer::Gated)));
    let from = lit.node.calls().len();
    let built = block_on(lit.router.build(&pinned)).expect("the pinned plan is built");
    assert_eq!(built.routes, paired.routes);
    assert!(
        reads_of(&lit, &vault, from) > 0,
        "built on a state behind the gate"
    );
    // A node fifteen slots behind the feed: still behind once read.
    pass(&lit, NODE_SLOT + 49);
    assert!(lit.until(|l| memory(l) == Err(NoAnswer::Gated)));
    lit.node.at.store(NODE_SLOT + 34, Ordering::Relaxed);
    let refused = block_on(lit.router.build(&pinned)).err().map(|r| r.code);
    assert_eq!(refused, Some(Code::RereadGate));
    lit.router.stop();
}

/// **A pool whose coin's mint the feed does not follow is not followed**:
/// what a mint says of its transfers is part of the pool's price. The
/// provider takes every account the chosen pool reads and not the
/// coin's mint; twenty slots after the reads the pool is not quoted
/// from memory, and a request that may read is answered.
#[test]
fn a_pool_whose_mint_the_feed_does_not_follow_is_not_followed() {
    let lit = lit_on(&["one"], &["one"], Abilities::baseline(), |live, _| {
        *live.refuses.lock().unwrap() = vec![coin("one")];
    });
    assert!(lit.until(|l| memory(l).is_ok()), "served on its first read");
    assert!(rested(&lit));
    let one = lit.pools[0];
    let took = lit.live.took();
    for key in [one.key, one.state.base_vault, one.state.quote_vault, SOL] {
        assert!(took.has(&key), "{key} is not subscribed");
    }
    assert!(!took.has(&coin("one")), "the mint is subscribed");
    pass(&lit, NODE_SLOT + 20);
    let gated = lit.until(|l| memory(l) == Err(NoAnswer::Gated));
    assert!(gated, "quoted from memory: {:?}", memory(&lit));
    let read = block_on(lit.router.quote_cold(&ask(SOL, coin("one"))));
    assert!(read.is_ok_and(|q| q.context_slot == NODE_SLOT + 20));
    lit.router.stop();
}

/// **Seventy pools of a chosen coin against SOL behind the gate**, for
/// a light router of `settings` more: none followed (the provider takes
/// no pool's first vault), each deeper than the one before; twenty
/// slots after the reads, the chain makes the shallowest (the pool
/// given back) the deepest by far, streamed to nobody.
fn seventy_behind(settings: &str) -> (Lit, Vec<VaultsSpec>, VaultsSpec) {
    const POOLS: u64 = 70;
    let one = coin("one");
    let depth = |n: u64| (1_000 + 100 * n) * E9;
    let pools: Vec<VaultsSpec> = (0..POOLS)
        .map(|n| pool(&format!("many {n}"), one, SOL, [depth(n), depth(n)], 30))
        .collect();
    let mut chain = Chain::new();
    let mut notes = Vec::new();
    for spec in &pools {
        spec.put(&mut chain);
        notes.push(PoolNote {
            pool: spec.key,
            venue: KIT_VAULTS.info().id,
            mints: [one, SOL],
            reads: Vec::new(),
            cut: false,
            seen_slot: NODE_SLOT,
        });
    }
    let refused: Vec<Address> = pools.iter().map(|spec| spec.state.base_vault).collect();
    let set = |live: &Live| *live.refuses.lock().unwrap() = refused;
    let lit = lit_noted_with(
        kit(),
        chain,
        &[one],
        notes,
        pools.clone(),
        set,
        |_| {},
        settings,
    );
    let held = |l: &Lit| pools.iter().filter(|spec| held(l, &spec.key)).count();
    assert!(lit.until(|l| held(l) == pools.len()), "{} held", held(&lit));
    assert!(lit.until(|l| memory(l).is_ok()), "{:?}", memory(&lit));
    assert!(rested(&lit));
    // Twenty slots on: every pool is behind the gate, and the chain
    // makes the shallowest the deepest.
    pass(&lit, NODE_SLOT + 20);
    assert!(lit.until(|l| memory(l) == Err(NoAnswer::Gated)));
    let first = pool("many 0", one, SOL, [depth(900), depth(900)], 30);
    for (key, account) in accounts_of(&first) {
        if key == first.state.base_vault || key == first.state.quote_vault {
            lit.node.put(key, account);
        }
    }
    (lit, pools, first)
}

/// **How many pools a request reads is a setting**
/// (`profile.reread_limit`): of the same seventy pools behind the gate,
/// a router that reads forty a request is refused `reread_limit` with
/// thirty still behind, after two reads of thirty-two and eight; one
/// that reads ninety-six reads all seventy in three reads and answers
/// the first request through the pool the chain made the deepest.
#[test]
fn the_pools_a_request_reads_are_as_many_as_the_setting_says() {
    let one = coin("one");
    let through = |answer: &Result<Answer, NoAnswer>| {
        let answer = answer.as_ref().ok();
        answer.map(|q| q.routes[0].steps[0].pool)
    };
    for (limit, rereads) in [(40, 2), (96, 3)] {
        let (lit, pools, first) = seventy_behind(&format!("\nreread_limit = {limit}"));
        let vaults = |from: usize| {
            let read = |spec: &&VaultsSpec| reads_of(&lit, &spec.state.base_vault, from) > 0;
            pools.iter().filter(read).count()
        };
        let from = lit.node.calls().len();
        let answer = block_on(lit.router.quote_cold(&ask(SOL, one)));
        if limit < pools.len() {
            let behind = u32::try_from(pools.len() - limit).unwrap();
            let read = u32::try_from(limit).unwrap();
            assert_eq!(answer, Err(NoAnswer::GatedPast { behind, read }));
        } else {
            assert_eq!(through(&answer), Some(first.key), "{answer:?}");
        }
        assert_eq!(vaults(from), limit.min(pools.len()), "limit {limit}");
        let text = scrape(&lit);
        let made = format!("\ndad_router_profile_quotes_reread_total {rereads}\n");
        assert!(text.contains(&made), "limit {limit}: {text}");
        lit.router.stop();
    }
}

/// **A pair with more pools behind the gate than a request reads is
/// refused by name, never answered on the pools it did read, and
/// answered once all were read within eight slots.** A chosen coin has
/// seventy pools against SOL, none followed (the provider takes no
/// pool's first vault), each deeper than the one before; a pair of so
/// many is searched by its ranks, the eight deepest. Twenty slots after
/// the reads, the chain makes the shallowest the deepest by far,
/// streamed to nobody.
///
/// - The first request reads sixty-four pools, two reads of thirty-two,
///   and is refused `reread_limit` with the six still behind: it is not
///   answered through the ranked pools it read, which are fresh.
/// - The next reads the six and is answered through the pool the chain
///   made the deepest, which no rank named.
/// - Nine slots on, what was read is old again: a request is refused
///   the same, and the one after it answered.
#[test]
fn a_pair_of_more_pools_than_a_request_reads_is_refused_by_name() {
    let one = coin("one");
    let (lit, pools, first) = seventy_behind("");
    let through = |answer: &Result<Answer, NoAnswer>| {
        let answer = answer.as_ref().ok();
        answer.map(|q| q.routes[0].steps[0].pool)
    };
    let limit = Err(NoAnswer::GatedPast {
        behind: 6,
        read: 64,
    });
    let from = lit.node.calls().len();
    let refused = block_on(lit.router.quote_cold(&ask(SOL, one)));
    assert_eq!(refused, limit);
    let vaults = |from: usize| {
        let read = |spec: &&VaultsSpec| reads_of(&lit, &spec.state.base_vault, from) > 0;
        pools.iter().filter(read).count()
    };
    assert_eq!(vaults(from), 64, "pools read by the first request");
    let next = lit.node.calls().len();
    let answered = block_on(lit.router.quote_cold(&ask(SOL, one)));
    assert_eq!(through(&answered), Some(first.key), "{answered:?}");
    assert_eq!(vaults(next), 6, "pools read by the second request");
    // Nine slots on, every read is old again.
    pass(&lit, NODE_SLOT + 29);
    assert!(lit.until(|l| memory(l) == Err(NoAnswer::Gated)));
    assert_eq!(block_on(lit.router.quote_cold(&ask(SOL, one))), limit);
    let again = block_on(lit.router.quote_cold(&ask(SOL, one)));
    assert_eq!(through(&again), Some(first.key), "{again:?}");
    // A node that reads fifteen slots behind the feed is not a pair
    // with too many pools: what was read is still behind, and the
    // request is refused as one whose read is late.
    pass(&lit, NODE_SLOT + 49);
    assert!(lit.until(|l| memory(l) == Err(NoAnswer::Gated)));
    lit.node.at.store(NODE_SLOT + 34, Ordering::Relaxed);
    let late = block_on(lit.router.quote_cold(&ask(SOL, one)));
    assert_eq!(late, Err(NoAnswer::Gated));
    let text = scrape(&lit);
    assert!(
        text.contains("\ndad_router_profile_quotes_reread_limit_total 2\n"),
        "{text}"
    );
    lit.router.stop();
}

/// **The pools a search reached are in the first read of a request.**
/// The second coin and a coin with no pool against SOL are chosen; every
/// vault is one the provider does not take. The first coin, asked for
/// and not chosen, has forty pools against the coin with no pool against
/// SOL, which no route from SOL reaches, and one against the second
/// coin, which has one against SOL: the route from SOL goes through the
/// second coin. In the fixed order the first coin's list is read in, its
/// pool with the second coin comes after the forty; the second coin's
/// pool with SOL is in no list of the pair or its coins, and only the
/// search reaches it. Each chosen coin's pools are found from its own
/// notes, and neither coin's notes name the other. Twenty slots after
/// the reads every pool is behind the gate.
///
/// - Where the node reads fifteen slots behind the feed, a request makes
///   one read, of thirty-two pools, the pool with SOL among them. What
///   it read is still behind, and it is refused (`reread_gate`).
/// - Where the node reads at the feed's head, a request reads every pool
///   behind and is answered through the second coin.
#[test]
fn the_pools_a_search_reached_are_in_the_first_read_of_a_request() {
    const ASIDE: usize = 40;
    let (one, mid, dead) = (coin("one"), coin("mid"), coin("dead end"));
    let even = [1_000 * E9, 1_000 * E9];
    let aside: Vec<VaultsSpec> = (0..ASIDE)
        .map(|n| pool(&format!("aside {n}"), one, dead, even, 30))
        .collect();
    let leg = pool("through one", mid, one, even, 30);
    let entry = pool("through sol", mid, SOL, even, 30);
    let last = aside.iter().map(|spec| spec.key.to_string()).max();
    assert!(last < Some(leg.key.to_string()), "the leg's place");
    let mut chain = Chain::new();
    let mut notes = Vec::new();
    let mut pools = aside;
    pools.extend([leg, entry]);
    for spec in &pools {
        spec.put(&mut chain);
        notes.push(PoolNote {
            pool: spec.key,
            venue: KIT_VAULTS.info().id,
            mints: [spec.state.base, spec.state.quote],
            reads: Vec::new(),
            cut: false,
            seen_slot: NODE_SLOT,
        });
    }
    let refused: Vec<Address> = pools.iter().map(|spec| spec.state.base_vault).collect();
    let lit = lit_noted(chain, &[mid, dead], notes, pools.clone(), |live| {
        *live.refuses.lock().unwrap() = refused;
    });
    let held = |l: &Lit| pools.iter().filter(|spec| held(l, &spec.key)).count();
    assert!(lit.until(|l| held(l) == pools.len()), "{} held", held(&lit));
    assert!(lit.until(|l| memory(l).is_ok()), "{:?}", memory(&lit));
    assert!(rested(&lit));
    pass(&lit, NODE_SLOT + 20);
    assert!(lit.until(|l| memory(l) == Err(NoAnswer::Gated)));
    let read_since = |from: usize| {
        let read = |spec: &&VaultsSpec| reads_of(&lit, &spec.state.base_vault, from) > 0;
        pools.iter().filter(read).count()
    };

    // The node fifteen slots behind: one read, then refused.
    lit.node.at.store(NODE_SLOT + 5, Ordering::Relaxed);
    let from = lit.node.calls().len();
    let late = block_on(lit.router.quote_cold(&ask(SOL, one)));
    assert_eq!(late, Err(NoAnswer::Gated));
    let first = reads_of(&lit, &entry.state.base_vault, from);
    assert_eq!(first, 1, "the pool the search reached");
    assert_eq!(read_since(from), 32, "the pools of the first read");

    // The node at the head: every pool read, and an answer.
    lit.node.at.store(NODE_SLOT + 20, Ordering::Relaxed);
    let from = lit.node.calls().len();
    let read = block_on(lit.router.quote_cold(&ask(SOL, one))).expect("answered");
    let through: Vec<Address> = read.routes[0].steps.iter().map(|s| s.pool).collect();
    assert_eq!(through, [entry.key, leg.key]);
    assert_eq!(read.routes[0].steps[0].state_slot, NODE_SLOT + 20);
    assert_eq!(read_since(from), pools.len(), "every pool read");
    lit.router.stop();
}

/// **A request that may read brings up to date the pools of its coins
/// the search did not reach.** A chosen coin has a pool against SOL,
/// followed, and one against a coin with no other pool, which the
/// provider does not take a vault of: no route from SOL goes through
/// the second, so a search of the pair never reads it. Twenty slots
/// after the reads a quote from memory is served through the first and
/// leaves nothing out; a request that may read reads the second pool's
/// accounts before it answers, from the coin's own list.
#[test]
fn a_pool_of_the_coin_the_search_does_not_reach_is_read_for_a_request() {
    let (one, other) = (coin("one"), coin("other"));
    let near = pool("near", one, SOL, [1_000 * E9, 1_000 * E9], 30);
    let far = pool("far", one, other, [1_000 * E9, 1_000 * E9], 30);
    let mut chain = Chain::new();
    near.put(&mut chain);
    far.put(&mut chain);
    chain.put(other, Mint::spl(9).account());
    let note = |spec: &VaultsSpec, mints: [Address; 2]| PoolNote {
        pool: spec.key,
        venue: KIT_VAULTS.info().id,
        mints,
        reads: Vec::new(),
        cut: false,
        seen_slot: NODE_SLOT,
    };
    let notes = vec![note(&near, [one, SOL]), note(&far, [one, other])];
    let lit = lit_noted(chain, &[one], notes, vec![near, far], |live| {
        *live.refuses.lock().unwrap() = vec![far.state.base_vault];
    });
    assert!(lit.until(|l| memory(l).is_ok() && held(l, &far.key)));
    assert!(rested(&lit));
    pass(&lit, NODE_SLOT + 20);
    let served = lit.until(|l| memory(l).is_ok_and(|q| q.context_slot == NODE_SLOT + 20));
    assert!(served, "{:?}", memory(&lit));
    let text = scrape(&lit);
    assert!(
        text.contains("\ndad_router_profile_pools_left_out_total 0\n"),
        "the search reached the far pool"
    );
    let from = lit.node.calls().len();
    let read = block_on(lit.router.quote_cold(&ask(SOL, one))).expect("answered");
    assert_eq!(read.routes[0].steps[0].pool, near.key);
    assert_eq!(reads_of(&lit, &far.state.base_vault, from), 1);
    // Fresh for eight slots: the next request reads nothing.
    let from = lit.node.calls().len();
    assert!(block_on(lit.router.quote_cold(&ask(SOL, one))).is_ok());
    assert_eq!(reads_of(&lit, &far.state.base_vault, from), 0);
    lit.router.stop();
}

/// **The pools between the core hubs are looked for at the start and
/// read on demand, never followed.** A chosen coin has a pool against
/// SOL; SOL has one against USDC, which the build's source notes and no
/// chosen coin's pool is. The router reads it with no request asking,
/// and asks the feed for none of its accounts:
///
/// - while its read is fresh, a quote from memory of the coin for USDC
///   goes through SOL and that pool;
/// - twenty slots on it is behind the gate, and a quote from memory has
///   no route left (`reread_gate`);
/// - a request that may read reads it and is answered through it, at
///   the slot read.
#[test]
fn the_pools_between_the_core_hubs_are_found_at_the_start_and_read_on_demand() {
    let one = coin("one");
    let usdc = Settings::default().route.hubs[1];
    let near = pool("near", one, SOL, [1_000 * E9, 1_000 * E9], 30);
    let hubs = pool("sol usdc", SOL, usdc, [1_000 * E9, 150_000 * 1_000_000], 5);
    let mut chain = Chain::new();
    near.put(&mut chain);
    hubs.put(&mut chain);
    let note = |spec: &VaultsSpec| PoolNote {
        pool: spec.key,
        venue: KIT_VAULTS.info().id,
        mints: [spec.state.base, spec.state.quote],
        reads: Vec::new(),
        cut: false,
        seen_slot: NODE_SLOT,
    };
    let notes = vec![note(&near), note(&hubs)];
    let lit = lit_noted(chain, &[one], notes, vec![near, hubs], |_| {});
    let read = |l: &Lit| held(l, &hubs.key) && held(l, &hubs.state.quote_vault);
    assert!(lit.until(read), "the pool between the hubs is not read");
    let sale = ask(one, usdc);
    let through = |answer: &Result<Answer, NoAnswer>| {
        let answer = answer.as_ref().ok();
        answer.map(|q| q.routes[0].steps.iter().map(|s| s.pool).collect::<Vec<_>>())
    };
    let fresh = lit.until(|l| through(&from_memory(l, &sale)) == Some(vec![near.key, hubs.key]));
    assert!(fresh, "{:?}", from_memory(&lit, &sale));
    assert!(rested(&lit));
    let want = lit.live.want();
    for key in [hubs.key, hubs.state.base_vault, hubs.state.quote_vault] {
        assert!(!want.keys.contains(&key), "{key} is asked of the feed");
    }
    assert!(want.keys.contains(&near.state.base_vault));

    pass(&lit, NODE_SLOT + 20);
    let gated = lit.until(|l| from_memory(l, &sale) == Err(NoAnswer::Gated));
    assert!(gated, "{:?}", from_memory(&lit, &sale));
    let from = lit.node.calls().len();
    let answered = block_on(lit.router.quote_cold(&sale));
    assert_eq!(
        through(&answered),
        Some(vec![near.key, hubs.key]),
        "{answered:?}"
    );
    let steps = answered.expect("answered").routes[0].steps;
    assert_eq!(steps[1].state_slot, NODE_SLOT + 20);
    assert!(reads_of(&lit, &hubs.state.quote_vault, from) > 0);
    lit.router.stop();
}

/// **Of two core hubs a request reads the eight deepest pools**, however
/// many the chain has: a chosen coin has a pool with SOL, and SOL has
/// seventy with USDC, more than a request reads (64). All behind the
/// gate, a sale of the coin for USDC is answered through the deepest of
/// the seventy, which is the last the source names, and no other than
/// the eight deepest is read for it.
#[test]
fn a_request_reads_the_deepest_pools_between_two_hubs_and_not_the_dust() {
    let one = coin("one");
    let usdc = Settings::default().route.hubs[1];
    let near = pool("near", one, SOL, [1_000 * E9, 1_000 * E9], 30);
    let hubs: Vec<VaultsSpec> = (1..=70)
        .map(|n| {
            let holds = [n * 100 * E9, n * 15_000 * 1_000_000];
            pool(&format!("hubs {n}"), SOL, usdc, holds, 5)
        })
        .collect();
    let mut chain = Chain::new();
    let mut pools = vec![near];
    pools.extend(&hubs);
    let mut notes = Vec::new();
    for spec in &pools {
        spec.put(&mut chain);
        notes.push(PoolNote {
            pool: spec.key,
            venue: KIT_VAULTS.info().id,
            mints: [spec.state.base, spec.state.quote],
            reads: Vec::new(),
            cut: false,
            seen_slot: NODE_SLOT,
        });
    }
    let lit = lit_noted(chain, &[one], notes, pools, |_| {});
    let all = |l: &Lit| hubs.iter().all(|spec| held(l, &spec.state.quote_vault));
    assert!(lit.until(all), "the pools between the hubs are not read");
    assert!(rested(&lit));
    pass(&lit, NODE_SLOT + 20);
    let sale = ask(one, usdc);
    assert!(lit.until(|l| from_memory(l, &sale) == Err(NoAnswer::Gated)));

    let from = lit.node.calls().len();
    let answer = block_on(lit.router.quote_cold(&sale)).expect("answered");
    let deepest = hubs.last().expect("seventy");
    assert_eq!(answer.routes[0].steps[1].pool, deepest.key);
    let read: Vec<usize> = (0..hubs.len())
        .filter(|n| reads_of(&lit, &hubs[*n].state.quote_vault, from) > 0)
        .collect();
    assert_eq!(read, (62..70).collect::<Vec<_>>());
    lit.router.stop();
}

/// The pools quotes from memory left out so far, as the scrape counts
/// them.
fn left_out(lit: &Lit) -> u64 {
    let text = scrape(lit);
    let line = text
        .lines()
        .find_map(|line| line.strip_prefix("dad_router_profile_pools_left_out_total "));
    line.and_then(|count| count.parse().ok())
        .expect("the count")
}

/// **A request reads the stale pools of the legs a route of its ask can
/// end on, and no pool of another coin.** Two coins are chosen. The
/// first has one pool, with SOL, followed; the second has two with SOL,
/// and the provider does not take a vault of one of them: twenty slots
/// after the reads that pool is behind the gate.
///
/// - **SOL for the first coin, at three steps.** Three steps through the
///   second coin would go on through another hub to the first coin,
///   which has a pool with no other hub: no route of the ask crosses the
///   second coin's pools, and its search does not read them. The quote
///   from memory is served through the first coin's pool and counts no
///   pool left out. A request that may read is answered the same while
///   the node fails every read, and when the node answers it names the
///   second coin's vault in no call.
/// - **SOL for the second coin.** The pool behind the gate is on the
///   pair's own leg. The quote from memory is served through the pool
///   followed and counts one pool left out; a request that may read is
///   refused (`reread_unanswered`) while the node fails, and reads the vault
///   once when it answers.
#[test]
fn a_request_reads_the_stale_pools_of_the_legs_its_routes_can_end_on() {
    let (one, two) = (coin("one"), coin("two"));
    let near = pool("near", one, SOL, [1_000 * E9, 1_000 * E9], 30);
    let stale = pool("far a", two, SOL, [5_000 * E9, 5_000 * E9], 30);
    let kept = pool("far b", two, SOL, [4_000 * E9, 4_000 * E9], 30);
    let mut chain = Chain::new();
    near.put(&mut chain);
    stale.put(&mut chain);
    kept.put(&mut chain);
    let note = |spec: &VaultsSpec, mints: [Address; 2]| PoolNote {
        pool: spec.key,
        venue: KIT_VAULTS.info().id,
        mints,
        reads: Vec::new(),
        cut: false,
        seen_slot: NODE_SLOT,
    };
    let notes = vec![
        note(&near, [one, SOL]),
        note(&stale, [two, SOL]),
        note(&kept, [two, SOL]),
    ];
    let lit = lit_noted(chain, &[one, two], notes, vec![near, stale, kept], |live| {
        *live.refuses.lock().unwrap() = vec![stale.state.base_vault];
    });
    assert!(lit.until(|l| memory(l).is_ok() && held(l, &stale.key) && held(l, &kept.key)));
    assert!(rested(&lit));
    pass(&lit, NODE_SLOT + 20);
    let served = lit.until(|l| memory(l).is_ok_and(|q| q.context_slot == NODE_SLOT + 20));
    assert!(served, "{:?}", memory(&lit));
    let vault = stale.state.base_vault;

    // SOL for the first coin, three steps.
    let three = Ask {
        max_steps: 3,
        ..ask(SOL, one)
    };
    let before = left_out(&lit);
    let memory = lit
        .router
        .quote(&three, &mut Scratch::new())
        .expect("from memory");
    assert_eq!(memory.routes[0].steps[0].pool, near.key);
    assert_eq!(left_out(&lit), before, "a pool of the other coin counted");
    lit.node.fail.store(true, Ordering::Relaxed);
    let failing = block_on(lit.router.quote_cold(&three)).expect("the node failing");
    assert_eq!(failing.routes[0].steps[0].pool, near.key);
    assert_eq!(failing.amount_out, memory.amount_out);
    lit.node.fail.store(false, Ordering::Relaxed);
    let from = lit.node.calls().len();
    let read = block_on(lit.router.quote_cold(&three)).expect("the node answering");
    assert_eq!(read.amount_out, memory.amount_out);
    assert_eq!(
        reads_of(&lit, &vault, from),
        0,
        "the other coin's vault read"
    );

    // SOL for the second coin: the stale pool is on the pair's leg.
    let other = Ask {
        max_steps: 3,
        ..ask(SOL, two)
    };
    let before = left_out(&lit);
    let memory = lit
        .router
        .quote(&other, &mut Scratch::new())
        .expect("from memory");
    assert_eq!(memory.routes[0].steps[0].pool, kept.key);
    assert_eq!(left_out(&lit), before + 1);
    lit.node.fail.store(true, Ordering::Relaxed);
    assert_eq!(
        block_on(lit.router.quote_cold(&other)),
        Err(NoAnswer::RereadUnanswered)
    );
    lit.node.fail.store(false, Ordering::Relaxed);
    let from = lit.node.calls().len();
    let read = block_on(lit.router.quote_cold(&other)).expect("the node answering");
    assert_eq!(read.routes[0].steps[0].pool, stale.key);
    assert_eq!(reads_of(&lit, &vault, from), 1);
    lit.router.stop();
}

/// **What a request reads again of a coin not chosen, from a node behind
/// its pool, is no absence**: the light profile chooses another coin. A
/// walking pool of a coin not chosen, noted, is read in past the node's
/// slot with its mints; the node lacks the pool's third array, made
/// since. The feed's head moves on; a request for the coin reads the
/// pool again, behind the head, and the array with it: `null` below the
/// slot of the pool's account, no absence.
///
/// Red (a request's read again judged against the slots the profile
/// worked out alone, which a coin first asked for is not in yet): the
/// array held absent at the node's slot.
#[test]
fn what_a_request_reads_again_of_a_coin_not_chosen_from_a_node_behind_is_no_absence() {
    let chosen = coin("walk chosen");
    let coin = coin("walk other");
    let key = address("light other walk pool");
    let spec = walking(key, coin, 16);
    let mut chain = Chain::new();
    spec.put(&mut chain);
    let late = array(&key, 2);
    let in_at_tip: Vec<Read> = [key, coin]
        .iter()
        .map(|k| match Accounts::get(&chain, k) {
            Held::Present(account) => (*k, account),
            _ => panic!("{k} on the chain"),
        })
        .chain([(SOL, Mint::spl(9).account())])
        .map(|(key, account)| Read {
            key,
            slot: TIP,
            account: Some(account),
        })
        .collect();
    chain.gone(late);
    let lit = lit_noted_on(
        chain,
        &[chosen],
        vec![walk_note(key, coin)],
        Vec::new(),
        |_| {},
        |_| {},
    );
    lit.router.post_reads(in_at_tip);
    assert!(
        lit.until(|l| held(l, &key) && held(l, &coin) && held(l, &SOL)),
        "the pool read in"
    );
    let head = TIP + 20;
    lit.live.write(CLOCK_SYSVAR, &clock(head), head);
    lit.live.slot(head);
    assert!(lit.until(|l| l.router.store().head() >= head), "the head");
    let asked = |l: &Lit| l.node.calls().iter().filter(|c| c.contains(&late)).count();
    let before = asked(&lit);
    let answer = block_on(lit.router.quote_cold(&ask(SOL, coin)));
    let got = lit.router.store().get(&late);
    eprintln!(
        "answer {:?}, array {got:?}, calls {:?}",
        answer.as_ref().map(|a| a.routes.len()),
        lit.node.calls()
    );
    assert!(
        asked(&lit) > before,
        "the array read: {:?}",
        lit.node.calls()
    );
    assert!(
        !matches!(got, Got::Absent(_)),
        "no absence from a request's read again: {got:?}"
    );
    lit.router.stop();
}

/// **What a request reads again of a coin not chosen, from a node behind
/// the end of a hole, is no absence**: as the test before, the light
/// profile chooses another coin, and a walking pool of a coin not chosen
/// is read in at the tip with its mints, its third array not on chain.
/// The feed then has a hole, from the tip to ten slots past it; the
/// feed's head moves on. A request reads the pool again, and the array
/// with it, from a node five slots past the tip: past the slot the store
/// held the pool at, which no list names it against, behind the hole's
/// end. Its `null` is no absence: counted, not landed.
///
/// Red (what no list names judged against the pool's slot alone, not
/// raised to the hole's end): the array held absent five slots past the
/// tip.
#[test]
fn what_a_request_reads_again_of_a_coin_not_chosen_from_a_node_behind_a_hole_is_no_absence() {
    let chosen = coin("walk chosen");
    let coin = coin("walk other");
    let key = address("light other walk pool");
    let spec = walking(key, coin, 16);
    let mut chain = Chain::new();
    spec.put(&mut chain);
    let late = array(&key, 2);
    let in_at_tip: Vec<Read> = [key, coin]
        .iter()
        .map(|k| match Accounts::get(&chain, k) {
            Held::Present(account) => (*k, account),
            _ => panic!("{k} on the chain"),
        })
        .chain([(SOL, Mint::spl(9).account())])
        .map(|(key, account)| Read {
            key,
            slot: TIP,
            account: Some(account),
        })
        .collect();
    chain.gone(late);
    let lit = lit_noted_on(
        chain,
        &[chosen],
        vec![walk_note(key, coin)],
        Vec::new(),
        |_| {},
        |_| {},
    );
    lit.router.post_reads(in_at_tip);
    assert!(
        lit.until(|l| held(l, &key) && held(l, &coin) && held(l, &SOL)),
        "the pool read in"
    );
    let end = TIP + 10;
    lit.live.push(Event::Gap(Gap {
        last: TIP,
        resume: end,
        cause: GapCause::Detached,
    }));
    let head = TIP + 20;
    lit.live.write(CLOCK_SYSVAR, &clock(head), head);
    lit.live.slot(head);
    assert!(
        lit.until(
            |l| l.router.store().head() >= head && l.router.store().coverage().covered_since == end
        ),
        "the hole and the head: {:?}",
        lit.router.store().coverage()
    );
    lit.node.at.store(TIP + 5, Ordering::Relaxed);
    let asked = |l: &Lit| l.node.calls().iter().filter(|c| c.contains(&late)).count();
    let before = asked(&lit);
    let counted = stale_counted(&lit);
    let answer = block_on(lit.router.quote_cold(&ask(SOL, coin)));
    let got = lit.router.store().get(&late);
    eprintln!(
        "answer {:?}, array {got:?}, calls {:?}",
        answer.as_ref().map(|a| a.routes.len()),
        lit.node.calls()
    );
    assert!(
        asked(&lit) > before,
        "the array read: {:?}",
        lit.node.calls()
    );
    assert!(
        !matches!(got, Got::Absent(_)),
        "no absence from a request's read again: {got:?}"
    );
    assert!(stale_counted(&lit) > counted, "counted, not landed");
    lit.router.stop();
}

/// **What a request reads again of a coin not chosen, of two pools, is
/// no absence**: as the test before, the light profile chooses another
/// coin, and a walking pool of a coin not chosen is read in past the
/// node's slot, its third array made since; a second walking pool of
/// the same coin, older, was read in at the session's start, below the
/// node's slot. A request for the coin reads both again, behind the
/// feed's head: the array only the newer pool names is `null` below the
/// slot of the pool that names it, no absence, though it is past the
/// older pool's slot.
///
/// Red (an account no list names judged against the least slot of the
/// pools read again): the array held absent at the node's slot.
#[test]
fn what_a_request_reads_again_of_a_coin_not_chosen_of_two_pools_is_no_absence() {
    let chosen = coin("walk chosen");
    let coin = coin("walk other");
    let key = address("light other walk pool");
    let old = address("light other older walk pool");
    let spec = walking(key, coin, 16);
    let older = walking(old, coin, 16);
    let mut chain = Chain::new();
    spec.put(&mut chain);
    older.put(&mut chain);
    let late = array(&key, 2);
    let read_at = |chain: &Chain, keys: &[Address], slot: u64| -> Vec<Read> {
        keys.iter()
            .map(|k| match Accounts::get(chain, k) {
                Held::Present(account) => Read {
                    key: *k,
                    slot,
                    account: Some(account),
                },
                _ => panic!("{k} on the chain"),
            })
            .collect()
    };
    let mut reads = read_at(&chain, &[old], START);
    reads.extend(read_at(&chain, &[key, coin], TIP));
    reads.push(Read {
        key: SOL,
        slot: TIP,
        account: Some(Mint::spl(9).account()),
    });
    chain.gone(late);
    let lit = lit_noted_on(
        chain,
        &[chosen],
        vec![walk_note(key, coin), walk_note(old, coin)],
        Vec::new(),
        |_| {},
        |_| {},
    );
    lit.router.post_reads(reads);
    assert!(
        lit.until(|l| held(l, &key) && held(l, &old) && held(l, &coin) && held(l, &SOL)),
        "the pools read in"
    );
    let head = TIP + 20;
    lit.live.write(CLOCK_SYSVAR, &clock(head), head);
    lit.live.slot(head);
    assert!(lit.until(|l| l.router.store().head() >= head), "the head");
    let asked = |l: &Lit| l.node.calls().iter().filter(|c| c.contains(&late)).count();
    let before = asked(&lit);
    let answer = block_on(lit.router.quote_cold(&ask(SOL, coin)));
    let got = lit.router.store().get(&late);
    eprintln!(
        "answer {:?}, array {got:?}, old {:?}, calls {:?}",
        answer.as_ref().map(|a| a.routes.len()),
        lit.router.store().get(&old),
        lit.node.calls()
    );
    assert!(
        asked(&lit) > before,
        "the array read: {:?}",
        lit.node.calls()
    );
    assert!(
        !matches!(got, Got::Absent(_)),
        "no absence from a request's read again: {got:?}"
    );
    lit.router.stop();
}
