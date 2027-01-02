//! **The self-check**, held on a router of the kit's made-up venues: the
//! trades of transactions pushed into the writer's queue as a feed that
//! streams transactions pushes them, slots moving the head past them, and
//! a node that answers from a made-up chain.
//!
//! - the trades of a made-up venue on a pool the router cannot
//!   open turn `unroutable:<venue>` on within the sample, whoever built
//!   them;
//! - a pool the chain trades that the router never saw is read, opened
//!   and noted after one trade of the sample, and listed; trades of a pool
//!   the router let go are counted apart and turn no alarm on;
//! - a pool its venue's swaps do not write is found from any trade on it;
//! - a feed of record with no transaction says the check is off.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use dad_api::{ReadyView, Warning};
use dad_cold::PoolNote;
use dad_metrics::Report;
use dad_search::market::{Looked, Market, Status};
use dad_search::route::Ask;
use dad_selfcheck::routable::FETCH_SLOTS;
use dad_source::{Abilities, Blockhash, Lane, Read, ReadError, Reader, Reading, ScanFilter};
use dad_source::{
    AccountWrite, BalanceWrite, Event, IxSeen, SlotSeen, SlotStatus, TxSeen, WriteOrder,
};
use dad_store::Got;
use dad_testkit::accounts::{address, Chain, Mint};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::KIT_VAULTS;
use dad_token::address::{CLOCK_SYSVAR, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{Accounts, Address, Held, Venue};

use super::lock;
use crate::start::{begin, Inside};
use crate::tasks::cold::tests::{
    ask, block_on, clock, keys_of, kit, own, pools, push, wait, Builds, NODE_SLOT, USD,
};
use crate::{Extras, Router, Settings};

/// A node of a made-up chain at [`NODE_SLOT`], or where a test puts it
/// ([`Node::at`]), counting its calls.
pub(crate) struct Node {
    chain: Mutex<(u64, Chain)>,
    calls: Mutex<Vec<Vec<Address>>>,
    failing: AtomicBool,
}

impl Node {
    /// A node of `chain`, no call made yet.
    pub(crate) fn of(chain: Chain) -> Node {
        Node {
            chain: Mutex::new((NODE_SLOT, chain)),
            calls: Mutex::new(Vec::new()),
            failing: AtomicBool::new(false),
        }
    }

    /// The node answers what `chain` holds, at `slot`, from here on.
    pub(crate) fn at(&self, slot: u64, chain: Chain) {
        *self.chain.lock().unwrap() = (slot, chain);
    }

    /// How many calls asked for `key`.
    pub(crate) fn asked_of(&self, key: &Address) -> usize {
        let calls = self.calls.lock().unwrap();
        calls.iter().filter(|keys| keys.contains(key)).count()
    }

    /// Whether it answers no read from here on.
    pub(crate) fn fail(&self, failing: bool) {
        self.failing.store(failing, Ordering::Relaxed);
    }
}

fn not_offered<'a, T: Send + 'a>() -> Reading<'a, T> {
    Box::pin(async { Err(ReadError::NotOffered) })
}

impl Reader for Node {
    fn abilities(&self) -> Abilities {
        Abilities::baseline()
    }

    fn accounts<'a>(&'a self, keys: &'a [Address], _lane: Lane) -> Reading<'a, Vec<Read>> {
        self.calls.lock().unwrap().push(keys.to_vec());
        if self.failing.load(Ordering::Relaxed) {
            return Box::pin(async { Err(ReadError::Transient("down".to_string())) });
        }
        let at = self.chain.lock().unwrap();
        let reads = keys
            .iter()
            .map(|key| Read {
                key: *key,
                slot: at.0,
                account: match Accounts::get(&at.1, key) {
                    Held::Present(a) => Some(a),
                    _ => None,
                },
            })
            .collect();
        Box::pin(async move { Ok(reads) })
    }

    fn block_writes<'a>(&'a self, _slot: u64) -> Reading<'a, Option<Vec<Address>>> {
        not_offered()
    }

    fn scan<'a>(&'a self, _f: &'a ScanFilter) -> Reading<'a, Vec<Address>> {
        not_offered()
    }

    fn pools_of<'a>(&'a self, _mint: &'a Address) -> Reading<'a, Option<Vec<PoolNote>>> {
        not_offered()
    }

    fn blockhash<'a>(&'a self) -> Reading<'a, Blockhash> {
        not_offered()
    }

    fn priority_fees<'a>(&'a self, _accounts: &'a [Address]) -> Reading<'a, Vec<u64>> {
        not_offered()
    }
}

/// The hubs' pool: of the kit's vaults, wrapped SOL against a dollar.
fn hub() -> VaultsSpec {
    VaultsSpec::new(
        address("cold hub pool"),
        WRAPPED_SOL_MINT,
        USD,
        [1 << 40, 1 << 40],
    )
}

/// A pool of `coin` against wrapped SOL, no venue derives.
fn pool(name: &str, coin: Address) -> VaultsSpec {
    VaultsSpec::new(address(name), coin, WRAPPED_SOL_MINT, [1 << 32, 1 << 32])
}

/// A router of the kit, one transaction in `sample` in the sample, on a
/// node of `chain`; the clock and the hubs' pool written at slot 10.
fn router(chain: Chain, sample: u32) -> (Router, Arc<Node>) {
    router_of(kit(), chain, sample)
}

/// [`router`] of `modules`.
fn router_of(
    modules: Vec<crate::module::Module>,
    chain: Chain,
    sample: u32,
) -> (Router, Arc<Node>) {
    let mut settings = Settings::default();
    settings.selfcheck.sample = sample;
    // The kit's modules name no build of their programs: unverified
    // for good, they are quoted as an operator's `warn` has them.
    settings.verify.on_unverified = crate::settings::OnUnverified::Warn;
    let node = Arc::new(Node::of(chain.clone()));
    let router = begin(
        modules,
        settings,
        Vec::new(),
        node.clone(),
        None,
        Extras::default(),
        Inside::default(),
    )
    .expect("starts");
    push(&router, &chain, &[CLOCK_SYSVAR], 10);
    push(&router, &chain, &keys_of(&hub()), 10);
    slots(&router, 10, 11);
    assert!(wait(&router, |r| matches!(
        r.store().get(&USD),
        Got::Present(..)
    )));
    (router, node)
}

/// A chain of the clock, the hubs' pool and `pools`.
fn chain(pools: &[VaultsSpec]) -> Chain {
    let mut chain = Chain::new();
    chain
        .put(WRAPPED_SOL_MINT, Mint::spl(9).account())
        .put(USD, Mint::spl(6).account())
        .put(CLOCK_SYSVAR, clock(10));
    hub().put(&mut chain);
    for p in pools {
        p.put(&mut chain);
    }
    chain
}

/// Slots `from..=to` pushed, each processed.
fn slots(router: &Router, from: u64, to: u64) {
    let mut queue = router.ctx.queue.lock().unwrap();
    for slot in from..=to {
        let _ = dad_source::Sink::push(
            &mut *queue,
            Event::Slot(SlotSeen {
                slot,
                parent: Some(slot - 1),
                status: SlotStatus::Processed,
            }),
        );
    }
}

/// **A swap on `pool`** at `slot`: one instruction of the kit's vaults'
/// program naming a payer and `accounts`, under which the token program
/// moved tokens, one of its swaps; the balances of `mints`. Its signature is `n`'s, in the
/// sample of any size where `sampled`.
fn swap(n: u32, slot: u64, accounts: &[Address], mints: &[Address], sampled: bool) -> TxSeen {
    // The kit's vaults: an exact input, its amount and its limit.
    instruction(
        n,
        slot,
        accounts,
        mints,
        sampled,
        &[0, 1, 0, 0, 0, 0, 0, 0, 0],
    )
}

/// **A fee claimed** at `slot`: an instruction of the kit's vaults'
/// program that is none of its swaps, naming `accounts`, under which the
/// token program moved tokens.
fn claim(n: u32, slot: u64, accounts: &[Address], mints: &[Address]) -> TxSeen {
    instruction(n, slot, accounts, mints, true, &[7, 1])
}

/// One instruction of the kit's vaults' program with `data`, as [`swap`].
fn instruction(
    n: u32,
    slot: u64,
    accounts: &[Address],
    mints: &[Address],
    sampled: bool,
    data: &[u8],
) -> TxSeen {
    let mut signature = [0u8; 64];
    signature[0] = u8::from(!sampled);
    signature[8..12].copy_from_slice(&n.to_le_bytes());
    let payer = address("payer");
    let mut keys = vec![payer, KIT_VAULTS.info().program, TOKEN_PROGRAM];
    keys.extend_from_slice(accounts);
    let at = |k: &Address| keys.iter().position(|x| x == k).unwrap() as u8;
    let ix_accounts: Vec<u8> = accounts.iter().map(at).collect();
    let instructions = vec![
        IxSeen {
            program: 1,
            accounts: ix_accounts,
            data: data.to_vec(),
            outer: 0,
            inner: None,
            stack_height: Some(1),
        },
        IxSeen {
            program: 2,
            accounts: vec![0],
            data: vec![3, 1, 0, 0, 0, 0, 0, 0, 0],
            outer: 0,
            inner: Some(0),
            stack_height: Some(2),
        },
    ];
    let balances = mints
        .iter()
        .map(|m| BalanceWrite {
            account: address("payer's account"),
            mint: *m,
            wallet: payer,
            token_program: TOKEN_PROGRAM,
            amount: 1,
            before: Some(2),
            slot,
            tx_index: 0,
        })
        .collect();
    TxSeen {
        signature,
        slot,
        index: 0,
        ok: true,
        writable: vec![true; keys.len()],
        signers: None,
        keys,
        instructions,
        balances,
    }
}

fn send(router: &Router, tx: TxSeen) {
    let mut queue = router.ctx.queue.lock().unwrap();
    let _ = dad_source::Sink::push(&mut *queue, Event::Transaction(tx));
}

/// The counters of the router's report named `name`, by their labels.
#[derive(Default)]
struct Counters(String, BTreeMap<Vec<(String, String)>, u64>);

impl Report for Counters {
    fn counter(&mut self, name: &str, _help: &str, labels: &[(&str, &str)], value: u64) {
        if name == self.0 {
            let labels = labels
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            self.1.insert(labels, value);
        }
    }

    fn gauge(&mut self, name: &str, help: &str, labels: &[(&str, &str)], value: i64) {
        self.counter(name, help, labels, u64::try_from(value).unwrap_or(0));
    }

    fn histogram(&mut self, _: &str, _: &str, _: &[(&str, &str)], _: &dad_metrics::Histogram) {}
}

/// The series `name` of the kit's vaults with `label` at `value`.
fn series(router: &Router, name: &str, label: (&str, &str)) -> u64 {
    let mut c = Counters(name.to_string(), BTreeMap::new());
    router.report(&mut c);
    let key = vec![
        ("venue".to_string(), KIT_VAULTS.info().name.to_string()),
        (label.0.to_string(), label.1.to_string()),
    ];
    c.1.get(&key).copied().unwrap_or(0)
}

/// The trades of the kit's vaults counted with `outcome`.
fn counted(router: &Router, outcome: &str) -> u64 {
    series(router, "selfcheck_trades_total", ("outcome", outcome))
}

/// Whether the alarm `unroutable` of the kit's vaults is on, as the
/// report says it now.
fn alarmed(router: &Router) -> bool {
    series(router, "selfcheck_alarm", ("alarm", "unroutable")) == 1
}

fn warned(view: &ReadyView, code: Warning) -> Vec<String> {
    view.warnings
        .iter()
        .filter(|w| w.code == code)
        .map(|w| format!("{:?}: {}", w.name, w.detail))
        .collect()
}

/// **The self-check sees the chain's trades, not only the
/// router's own builds.** Twelve trades of the sample on the hubs' pool,
/// which the router publishes, and twelve on a pool of the kit's vaults
/// whose module refuses its bytes (its fee is the whole of a swap), none
/// built by this router: the first are routable, the others
/// `refused:degenerate`, and with more than ten of the last thousand
/// unroutable, readiness warns `unroutable:KitVaults` and says why.
///
/// Red (only the router's own builds read): nothing is counted, and no
/// warning.
#[test]
fn trades_on_a_pool_the_router_cannot_open_turn_unroutable_on() {
    let coin = address("refused coin");
    let refused = pool("refused pool", coin).fee(10_000);
    let chain = chain(&[refused]);
    let (router, _node) = router(chain.clone(), 16);
    push(&router, &chain, &keys_of(&refused), 12);
    let hub = hub();
    for n in 0..12u32 {
        let slot = 20 + u64::from(n);
        send(
            &router,
            swap(
                n,
                slot,
                &[hub.key, hub.state.base_vault],
                &[WRAPPED_SOL_MINT, USD],
                true,
            ),
        );
        send(
            &router,
            swap(
                100 + n,
                slot,
                &[refused.key],
                &[coin, WRAPPED_SOL_MINT],
                true,
            ),
        );
    }
    slots(&router, 12, 40);
    let name = KIT_VAULTS.info().name;
    assert!(
        wait(&router, |r| counted(r, "refused:degenerate") == 12
            && counted(r, "routable") == 12),
        "routable {}, refused {}",
        counted(&router, "routable"),
        counted(&router, "refused:degenerate")
    );
    assert!(alarmed(&router));
    let twelve = [format!(
        "Some({name:?}): of its last 1000 trades in the sample: 12 refused:degenerate"
    )];
    // The verdict is kept a while: one of the eleventh trade, which turns
    // the warning on, may stand once the twelfth is counted.
    wait(&router, |r| {
        warned(&r.ready(), Warning::Unroutable) == twelve
    });
    assert_eq!(warned(&router.ready(), Warning::Unroutable), twelve);
    router.stop();
}

/// **A pool the chain trades that the router never saw is noted after one
/// trade of the sample; the trades of a pool it let go are counted
/// apart.** A pool of a coin no request named, on the node and not held:
/// one trade of the sample on it is read in one call, opened and priced,
/// and the pool is noted in the directory and listed by the index. A trade
/// out of the sample on another pool not held is not looked at. Fifteen
/// trades of the sample on a pool the directory notes and the store does
/// not hold are `forgotten`, and turn no alarm on.
///
/// Red (only the router's own builds read): nothing noted. Red (the
/// forgotten kept with the others): `unroutable:KitVaults`.
#[test]
fn an_unknown_traded_pool_is_noted_after_one_sample_and_forgotten_counted_apart() {
    let coin = address("traded coin");
    let unknown = pool("traded pool", coin);
    let unsampled = pool("unsampled pool", address("unsampled coin"));
    let gone_coin = address("gone coin");
    let gone = pool("gone pool", gone_coin);
    let (router, node) = router(chain(&[unknown, unsampled]), 16);
    router
        .directory()
        .note(&PoolNote::new(
            gone.key,
            KIT_VAULTS.info().id,
            [gone_coin, WRAPPED_SOL_MINT],
            [gone.state.base_vault, gone.state.quote_vault],
            5,
        ))
        .unwrap();
    let user = address("a trader");
    send(
        &router,
        swap(
            1,
            20,
            &[user, unknown.key, unknown.state.base_vault],
            &[coin, WRAPPED_SOL_MINT],
            true,
        ),
    );
    send(
        &router,
        swap(2, 20, &[unsampled.key], &[address("unsampled coin")], false),
    );
    for n in 0..15u32 {
        send(
            &router,
            swap(
                10 + n,
                21,
                &[gone.key],
                &[gone_coin, WRAPPED_SOL_MINT],
                true,
            ),
        );
    }
    slots(&router, 12, 30);
    assert!(
        wait(&router, |r| counted(r, "forgotten") == 15),
        "forgotten {}",
        counted(&router, "forgotten")
    );
    assert_eq!(counted(&router, "routable"), 1);
    let mut notes = Vec::new();
    router
        .directory()
        .pools_of(&coin, None, &mut notes)
        .unwrap();
    assert_eq!(
        notes.iter().map(|n| n.pool).collect::<Vec<_>>(),
        [unknown.key]
    );
    assert_eq!(notes[0].mints, [coin, WRAPPED_SOL_MINT]);
    assert!(wait(&router, |r| r
        .index()
        .mint(&coin)
        .is_some_and(|m| r.index().degree(m) > 0)));
    // The router's own reads (the clock, the rent, the deploy, the
    // programs) left out.
    let own = own();
    let mut calls = node.calls.lock().unwrap().clone();
    calls.retain(|c| !c.iter().all(|k| own.contains(k)));
    assert_eq!(
        calls[0],
        [user, unknown.key, unknown.state.base_vault],
        "the trade's accounts not held, in one call: {calls:?}"
    );
    assert!(
        !calls.iter().flatten().any(|k| *k == unsampled.key),
        "a trade out of the sample reads nothing"
    );
    assert!(!alarmed(&router), "the forgotten apart");
    let view = router.ready();
    assert!(
        wait(&router, |r| !Arc::ptr_eq(&r.ready(), &view)),
        "a verdict kept since"
    );
    assert!(warned(&router.ready(), Warning::Unroutable).is_empty());
    router.stop();
}

/// The kit's vaults, whose swaps here read the pool and do not write it:
/// the pool, then its two mints, first among a swap's accounts.
struct Unwritten;

impl Venue for Unwritten {
    fn info(&self) -> &'static dad_venue::Info {
        KIT_VAULTS.info()
    }
    fn names(&self, role: dad_venue::Role, data: &[u8]) -> Option<dad_venue::Named> {
        KIT_VAULTS.names(role, data)
    }
    fn trading(&self, role: dad_venue::Role, data: &[u8]) -> Option<bool> {
        KIT_VAULTS.trading(role, data)
    }
    fn swaps(&self) -> &'static [&'static [u8]] {
        KIT_VAULTS.swaps()
    }
    fn unwritten(&self) -> Option<[usize; 3]> {
        Some([0, 1, 2])
    }
    fn open(
        &self,
        at: &dad_venue::Candidate,
        accounts: &dyn Accounts,
    ) -> Result<Arc<dyn dad_venue::Pool>, dad_venue::Refusal> {
        KIT_VAULTS.open(at, accounts)
    }
    fn row(&self) -> dad_venue::Row {
        KIT_VAULTS.row()
    }
}

/// **A pool its swaps do not write is found from any trade on it**, out of
/// the sample, by a coin already asked for: a request for the coin first,
/// answered no route, or on a thin pool the router holds; then one trade
/// out of the sample on the coin's pool, which is noted with nothing read;
/// then the same request, which reads the pool and is priced on it.
///
/// Red (only the sample noted): never noted. Red (noted, the coin looked
/// at in full still): every later request is answered as the first.
#[test]
fn a_pool_its_swaps_do_not_write_is_found_from_a_trade_out_of_the_sample() {
    static UNWRITTEN: Unwritten = Unwritten;
    let (lone, beside) = (address("lone coin"), address("coin with a thin pool"));
    let thin = VaultsSpec::new(
        address("thin pool"),
        beside,
        WRAPPED_SOL_MINT,
        [1 << 30, 1 << 30],
    );
    let traded = [pool("read only a", lone), pool("read only b", beside)];
    let on_chain = chain(&[thin, traded[0], traded[1]]);
    let modules = vec![crate::module::Module::new(&UNWRITTEN)];
    let (router, node) = router_of(modules, on_chain.clone(), 16);
    let _ = router.ctx.tasks.cold.builds.set(Box::new(Builds));
    push(&router, &on_chain, &keys_of(&thin), 11);
    let ask = |coin: Address| {
        let ask = Ask {
            output: coin,
            ..ask()
        };
        let answer = block_on(router.quote_cold(&ask)).ok()?;
        Some((answer.looked, pools(&answer)))
    };
    let read = |key: Address| (node.calls.lock().unwrap().iter().flatten()).any(|k| *k == key);
    assert!(wait(&router, |r| r.index().mint(&beside).is_some()));
    assert!(ask(lone).is_none());
    assert!(wait(&router, |_| ask(beside)
        == Some((Looked::Complete, vec![thin.key]))));
    // A lookup the asks left behind, done before the trades: one still
    // out would read the directory after the note.
    let cold = &router.ctx.tasks.cold;
    let out = |coin: &Address| cold.in_flight(coin);
    assert!(
        wait(&router, |_| !out(&lone) && !out(&beside)),
        "no lookup left"
    );

    for (n, p) in (1..).zip(&traded) {
        let mints = [p.state.base, WRAPPED_SOL_MINT];
        let accounts = [p.key, mints[0], mints[1], p.state.base_vault];
        send(&router, swap(n, 20, &accounts, &mints, false));
    }
    slots(&router, 12, 30);
    let noted = |coin: Address| {
        let mut notes = Vec::new();
        (router.directory().pools_of(&coin, None, &mut notes)).unwrap();
        notes
    };
    for p in &traded {
        let coin = p.state.base;
        // The thin pool is noted already, and each trade is looked at on
        // its own: the note waited for is the traded pool's, not any.
        let note = || noted(coin).into_iter().find(|n| n.pool == p.key);
        assert!(wait(&router, |_| note().is_some()), "never noted");
        assert_eq!(note().unwrap().mints, [coin, WRAPPED_SOL_MINT]);
        assert!(!read(p.key), "noted with no read");
    }
    for p in &traded {
        let coin = p.state.base;
        assert!(
            wait(&router, |_| ask(coin).is_some_and(|(_, at)| at == [p.key])),
            "priced on the pool traded"
        );
    }
    router.stop();
}

/// **A trade on a pool its swap names read-only is judged** as any other,
/// on that pool; one named so beside the pool the swap writes is not
/// traded (red: none but a pool written was looked at).
#[test]
fn a_pool_a_swap_names_read_only_is_the_one_traded() {
    let [a, b] = [
        pool("written a", address("a")),
        pool("written b", address("b")),
    ];
    let on_chain = chain(&[a, b]);
    let (router, _node) = router(on_chain.clone(), 1);
    for p in [&a, &b] {
        push(&router, &on_chain, &keys_of(p), 11);
        assert!(wait(&router, |r| matches!(
            r.store().get(&p.key),
            Got::Present(..)
        )));
    }
    let ctx = &router.ctx;
    let looked = |writes: [bool; 2]| {
        // Named again and again, as a call may.
        let named = [a.key, b.key, b.key, a.key, b.key];
        let mut tx = swap(1, 20, &named, &[a.state.base], true);
        tx.keys.truncate(5);
        for at in &mut tx.instructions[0].accounts {
            *at = 3 + u8::from(tx.keys[usize::from(*at)] == b.key);
        }
        for (p, writes) in [a.key, b.key].iter().zip(writes) {
            let at = tx.keys.iter().position(|k| k == p).unwrap();
            tx.writable[at] = writes;
        }
        let program = KIT_VAULTS.info().program;
        let venues = ctx.registry.venues();
        let place = |p: &Address| {
            let of = venues.iter().position(|v| v.info().program == program);
            of.filter(|_| *p == program)
        };
        let pools = super::fills::kept_pools(&tx, &ctx.registry, place, &ctx.index, &ctx.store);
        pools.into_iter().map(|(_, k)| k).collect::<Vec<_>>()
    };
    assert_eq!(looked([true, false]), [a.key]);
    assert_eq!(looked([false, true]), [b.key]);
    assert_eq!(looked([false, false]), [a.key, b.key]);
    router.stop();
}

/// **A feed of record that streams no transaction says the check is
/// off**: the router has no feed here.
#[test]
fn with_no_transaction_streamed_the_check_says_it_is_off() {
    let (router, _node) = router(chain(&[]), 16);
    let said = warned(&router.ready(), Warning::SelfcheckOff);
    assert_eq!(said.len(), 1, "{said:?}");
    router.stop();
}

/// **Fee claims are not trades; a pool the chain trades that no module
/// opens raises the alarm.** Twenty claims of the sample, each moving
/// tokens out of an account no venue says is a pool, and twelve swaps of
/// the sample naming only accounts of the venue's program that are no pool
/// of it: the claims are counted nowhere, the swaps are `unknown_pool`,
/// and with twelve of the last thousand unroutable readiness warns
/// `unroutable:KitVaults`.
///
/// Red (any instruction of a venue a trade): the claims are counted
/// `unknown_pool` too.
#[test]
fn fee_claims_are_not_trades_and_an_unknown_pool_still_raises_the_alarm() {
    let stranger = address("an account of the venue's program");
    let mut on_chain = chain(&[]);
    on_chain.put(
        stranger,
        dad_testkit::accounts::account(KIT_VAULTS.info().program, vec![1, 2, 3], 1),
    );
    let (router, _node) = router(on_chain, 16);
    let claimed = address("a fee vault");
    for n in 0..20u32 {
        send(&router, claim(n, 20, &[claimed], &[WRAPPED_SOL_MINT]));
    }
    for n in 0..12u32 {
        send(
            &router,
            swap(100 + n, 21, &[stranger], &[address("some coin")], true),
        );
    }
    slots(&router, 12, 30);
    assert!(
        wait(&router, |r| counted(r, "unknown_pool") >= 12),
        "unknown {}",
        counted(&router, "unknown_pool")
    );
    assert!(wait(&router, alarmed));
    let view = router.ready();
    assert!(wait(&router, |r| !Arc::ptr_eq(&r.ready(), &view)));
    assert_eq!(counted(&router, "unknown_pool"), 12, "the claims counted");
    assert_eq!(warned(&router.ready(), Warning::Unroutable).len(), 1);
    router.stop();
}

/// **A venue whose pools a transaction writes and none of whose trades
/// the check sees is blind**, once 1,024 slots pass and 64 more of the
/// head after the write, which its trade may come in; not while the feed
/// streams no transaction, which `selfcheck_off` says once for every
/// venue; never for a write of no transaction (a read: the store's at the
/// start, a repair's), which moved nothing on chain (a venue quiet for
/// hours was blind after each restart's reads).
///
/// Red (the writer never tells the check a pool was written): never
/// blind. Red (a read told as a write): blind with no transaction.
#[test]
fn a_venue_whose_pools_move_with_no_trade_seen_is_blind() {
    let on_chain = chain(&[]);
    let (router, _node) = router(on_chain.clone(), 16);
    assert!(wait(&router, |r| lock(&r.ctx.tasks.selfcheck.venues)
        .began()
        .is_some()));
    // Read, past 1,024 slots: no transaction wrote it.
    push(&router, &on_chain, &keys_of(&hub()), 10 + 1_100);
    slots(&router, 12, 1_120);
    router
        .ctx
        .tasks
        .selfcheck
        .streams
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let view = router.ready();
    assert!(wait(&router, |r| !Arc::ptr_eq(&r.ready(), &view)));
    assert_eq!(
        series(&router, "selfcheck_alarm", ("alarm", "blind")),
        0,
        "a read is no write of the chain's"
    );
    router
        .ctx
        .tasks
        .selfcheck
        .streams
        .store(false, std::sync::atomic::Ordering::Relaxed);
    // Written by a transaction.
    {
        let mut queue = router.ctx.queue.lock().unwrap();
        let Held::Present(a) = Accounts::get(&on_chain, &hub().key) else {
            panic!("the pool is on the chain");
        };
        let write = AccountWrite {
            key: hub().key,
            owner: a.owner,
            lamports: a.lamports,
            data: a.data,
            slot: 10 + 1_110,
            order: WriteOrder::UNKNOWN,
            cause: Some([7; 8]),
        };
        let _ = dad_source::Sink::push(&mut *queue, Event::Account(write));
    }
    slots(&router, 1_121, 1_130);
    let blind = |r: &Router| series(r, "selfcheck_alarm", ("alarm", "blind")) == 1;
    let view = router.ready();
    assert!(wait(&router, |r| !Arc::ptr_eq(&r.ready(), &view)));
    assert!(!blind(&router), "not while no transaction is streamed");
    assert!(warned(&router.ready(), Warning::SelfcheckBlind).is_empty());
    router
        .ctx
        .tasks
        .selfcheck
        .streams
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let view = router.ready();
    assert!(wait(&router, |r| !Arc::ptr_eq(&r.ready(), &view)));
    assert!(!blind(&router), "its trade may come yet");
    slots(
        &router,
        1_131,
        10 + 1_110 + dad_selfcheck::alarm::BLIND_GRACE,
    );
    assert!(wait(&router, blind));
    assert!(wait(&router, |r| !warned(
        &r.ready(),
        Warning::SelfcheckBlind
    )
    .is_empty()));
    router.stop();
}

/// **A venue most of whose fills kept are not judged is blind on the
/// gauge too**, as readiness says it: the same alarm `blind`, not while
/// the feed streams no transaction.
///
/// Red (the gauge is the slots' rule alone): 0 while readiness warns.
#[test]
fn a_venue_whose_fills_are_mostly_not_judged_is_blind_on_the_gauge() {
    let (router, _node) = router(chain(&[]), 16);
    let check = &router.ctx.tasks.selfcheck;
    let place = check
        .registry
        .venues()
        .iter()
        .position(|v| v.info().name == KIT_VAULTS.info().name)
        .unwrap();
    {
        let mut venues = lock(&check.venues);
        for _ in 0..dad_selfcheck::alarm::FILL_LEAST {
            venues.filled(place, false);
        }
        assert!(venues.abstaining(place).is_some());
        assert!(!venues.blind(place, u64::MAX), "not by the slots' rule");
    }
    let blind = |r: &Router| series(r, "selfcheck_alarm", ("alarm", "blind")) == 1;
    assert!(!blind(&router), "not while no transaction is streamed");
    check
        .streams
        .store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(blind(&router));
    assert!(wait(&router, |r| !warned(
        &r.ready(),
        Warning::SelfcheckBlind
    )
    .is_empty()));
    router.stop();
}

/// **A published pool an account of which is not held is `fetching`**
/// for a trade within [`FETCH_SLOTS`] of the first that met it missing,
/// and unroutable past them (`not_held`, or `refused:absent` once the
/// index's read of it came back empty), for a trade out of the sample
/// too, in the series of every published trade.
///
/// Red (a published pool missing an account counted routable; a trade
/// past the slots still fetching).
#[test]
fn a_published_pool_missing_an_account_is_fetching_then_not_held() {
    let coin = address("coin of a pool missing a vault");
    let missing = pool("pool missing a vault", coin);
    // Its account alone: neither the feed nor the node holds its vaults.
    let mut on_chain = chain(&[]);
    on_chain.put(missing.key, missing.account());
    on_chain.put(coin, Mint::spl(6).account());
    let (router, _node) = router(on_chain.clone(), 16);
    // Off until the first trade is counted: on a busy machine it reads the
    // vaults before the trade is looked at, which then met none missing.
    reads_behind(&router, false);
    push(&router, &on_chain, &[missing.key, coin], 12);
    assert!(wait(&router, |r| r
        .index()
        .mint(&coin)
        .is_some_and(|m| r.index().degree(m) > 0)));
    send(
        &router,
        swap(1, 20, &[missing.key], &[coin, WRAPPED_SOL_MINT], false),
    );
    slots(&router, 12, 30);
    let outcome = |r: &Router, o: &str| series(r, "selfcheck_published_total", ("outcome", o));
    assert!(
        wait(&router, |r| outcome(r, "fetching") == 1),
        "routable {}, not_held {}",
        outcome(&router, "routable"),
        outcome(&router, "not_held")
    );
    reads_behind(&router, true);
    let past = 20 + FETCH_SLOTS;
    slots(&router, 31, past + 10);
    send(
        &router,
        swap(2, past, &[missing.key], &[coin, WRAPPED_SOL_MINT], false),
    );
    slots(&router, past + 11, past + 30);
    assert!(
        wait(&router, |r| outcome(r, "not_held")
            + outcome(r, "refused:absent")
            == 1),
        "routable {}, fetching {}",
        outcome(&router, "routable"),
        outcome(&router, "fetching")
    );
    assert_eq!(outcome(&router, "routable"), 0);
    router.stop();
}

/// The reader behind the requests, `on` or off.
fn reads_behind(router: &Router, on: bool) {
    let off = &router.ctx.tasks.cold.behind_off;
    off.store(!on, std::sync::atomic::Ordering::Relaxed);
}

/// What the index says of the pool at `key`.
fn status(router: &Router, key: &Address) -> Option<Status> {
    let census = router.ctx.index.census();
    census.pool(key).map(|p| p.status.clone())
}

/// `key` read from a node that does not hold it, at `slot`.
fn not_on_chain(key: Address, slot: u64) -> Read {
    Read {
        key,
        slot,
        account: None,
    }
}

/// **A pool whose vaults are not on chain is refused `absent`, not
/// routable**: the index says it trades (what an absence means is its
/// module's to say), and every quote of it is refused.
///
/// Red (its status taken for its answer): `routable` 1.
#[test]
fn a_published_pool_whose_vaults_are_not_on_chain_is_not_routable() {
    let coin = address("coin of a pool with no vaults");
    let bare = pool("pool with no vaults", coin);
    let mut on_chain = chain(&[]);
    on_chain.put(bare.key, bare.account());
    on_chain.put(coin, Mint::spl(6).account());
    let (router, _node) = router(on_chain.clone(), 16);
    reads_behind(&router, false);
    push(&router, &on_chain, &[bare.key, coin], 12);
    // A read of an account no pool names is not put.
    assert!(wait(&router, |r| matches!(
        status(r, &bare.key),
        Some(Status::Missing(_))
    )));
    let vaults = keys_of(&bare)
        .into_iter()
        .filter(|k| matches!(on_chain.get(k), Held::Absent | Held::NotHeld));
    router.post_reads(vaults.map(|k| not_on_chain(k, 13)).collect());
    assert!(
        wait(&router, |r| status(r, &bare.key) == Some(Status::Trades)),
        "{:?}",
        status(&router, &bare.key)
    );
    // From the slot of the pool's write: one the feed skips is a hole, and
    // a pool behind the reread gate counts routable.
    slots(&router, 12, 20);
    send(
        &router,
        swap(1, 20, &[bare.key], &[coin, WRAPPED_SOL_MINT], false),
    );
    slots(&router, 21, 30);
    let outcome = |r: &Router, o: &str| series(r, "selfcheck_published_total", ("outcome", o));
    assert!(
        wait(&router, |r| outcome(r, "refused:absent") == 1),
        "routable {}, {:?}",
        outcome(&router, "routable"),
        status(&router, &bare.key)
    );
    assert_eq!(outcome(&router, "routable"), 0);
    router.stop();
}

/// **A pool that misses one account after another is `fetching` once**:
/// its first vault comes back, the other is not held still at
/// [`FETCH_SLOTS`] past the first trade that met it missing one.
///
/// Red (the slots counted by the account): `fetching` 2.
#[test]
fn a_published_pool_missing_one_account_after_another_is_not_held() {
    let coin = address("coin of a pool missing two vaults");
    let missing = pool("pool missing two vaults", coin);
    let mut on_chain = chain(&[]);
    missing.put(&mut on_chain);
    on_chain.put(coin, Mint::spl(6).account());
    let (router, _node) = router(on_chain.clone(), 16);
    reads_behind(&router, false);
    push(&router, &on_chain, &[missing.key, coin], 12);
    let lacks = |r: &Router| match status(r, &missing.key) {
        Some(Status::Missing(key)) => Some(key),
        _ => None,
    };
    assert!(wait(&router, |r| lacks(r).is_some()));
    let first = lacks(&router).expect("a vault not held");
    let trade = |n, slot| swap(n, slot, &[missing.key], &[coin, WRAPPED_SOL_MINT], false);
    send(&router, trade(1, 20));
    slots(&router, 12, 30);
    let outcome = |r: &Router, o: &str| series(r, "selfcheck_published_total", ("outcome", o));
    assert!(wait(&router, |r| outcome(r, "fetching") == 1));
    push(&router, &on_chain, &[first], 31);
    assert!(
        wait(&router, |r| lacks(r).is_some_and(|k| k != first)),
        "{:?}",
        status(&router, &missing.key)
    );
    let past = 20 + FETCH_SLOTS;
    slots(&router, 31, past + 10);
    send(&router, trade(2, past));
    slots(&router, past + 11, past + 30);
    assert!(
        wait(&router, |r| outcome(r, "not_held") == 1),
        "fetching {}",
        outcome(&router, "fetching")
    );
    router.stop();
}

/// **A queue that drops more than one trade in a hundred says so**: trades
/// far past the head wait for it, the queue fills, and readiness warns
/// `selfcheck_dropping`.
///
/// Red (never warned).
#[test]
fn a_queue_that_drops_warns_selfcheck_dropping() {
    let (router, _node) = router(chain(&[]), 16);
    let accounts: Vec<Address> = (0..60u32)
        .map(|n| address(&format!("an account {n}")))
        .collect();
    for n in 0..1_500u32 {
        send(
            &router,
            swap(n, 1_000_000, &accounts, &[WRAPPED_SOL_MINT], false),
        );
    }
    assert!(wait(&router, |r| {
        let mut c = Counters("selfcheck_dropped_total".to_string(), BTreeMap::new());
        r.report(&mut c);
        c.1.values().sum::<u64>() > 50
    }));
    assert!(wait(&router, |r| !warned(
        &r.ready(),
        Warning::SelfcheckDropping
    )
    .is_empty()));
    router.stop();
}
