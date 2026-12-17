//! **The blockhash a build is made on**: it follows the feed's block
//! meta, and the node is not asked; where the feed gives none, the node
//! is asked on its period, and a node gone silent leaves no blockhash
//! once its last one has fewer than 100 blocks of life left.

use std::time::{Duration, Instant};

use dad_source::{BlockSeen, Event};

use super::node::hand;
use super::*;

/// A router of the kit on `feed` and `reader`, its times [`SHORT`] but a
/// blockhash asked every `every`.
fn start_every(feed: Box<dyn Feed>, reader: Arc<dyn Reader>, every: Duration) -> Router {
    start_times(
        feed,
        reader,
        Times {
            blockhash_every: every,
            ..SHORT
        },
    )
}

/// A router of the kit on `feed` and `reader`, with `times`.
fn start_times(feed: Box<dyn Feed>, reader: Arc<dyn Reader>, times: Times) -> Router {
    begin(
        kit(),
        settings(),
        vec![feed],
        reader,
        None,
        Extras::default(),
        Inside {
            times,
            ..Inside::default()
        },
    )
    .expect("the router starts")
}

/// The gauge `line` of the router's scrape.
fn gauge(router: &Router, line: &str) -> i64 {
    let mut text = dad_metrics::Text::new("dad_router_");
    router.report(&mut text);
    let text = text.finish().expect("a scrape");
    text.lines()
        .find_map(|l| l.strip_prefix(line)?.strip_prefix(' ')?.parse().ok())
        .unwrap_or_else(|| panic!("no {line} in\n{text}"))
}

/// The block of `slot`, at `height`, its hash `[n; 32]`.
fn block(slot: u64, height: u64, n: u8) -> Event {
    Event::Block(BlockSeen {
        slot,
        height,
        blockhash: [n; 32],
        unix_timestamp: None,
    })
}

/// **The feed's block meta is followed**: each block's hash is the one a
/// build is made on, its last valid height 150 blocks past the block's,
/// and a later block's replaces it; the node, asked only after the feed
/// gave no block for its period (here an hour), is never asked. Red
/// without the rule: no blockhash at all, or the node asked.
#[test]
fn a_blockhash_follows_the_feeds_block_meta_and_the_node_is_not_asked() {
    let (feed, hands) = hand(Abilities {
        block_meta: true,
        ..abilities()
    });
    let router = start_every(
        Box::new(feed),
        hands.node.clone(),
        Duration::from_secs(3_600),
    );
    hands.all(genesis());
    hands.chain(block(FIRST, 900, 1));
    let first = dad_source::Blockhash {
        hash: [1; 32],
        last_valid_block_height: 1_050,
        slot: FIRST,
    };
    assert!(
        within(5, || router.blockhash() == Some(first)),
        "{:?}",
        router.blockhash()
    );
    hands.all(slots(FIRST + 1, FIRST + 2, |_| vec![0]));
    hands.chain(block(FIRST + 2, 902, 2));
    let second = dad_source::Blockhash {
        hash: [2; 32],
        last_valid_block_height: 1_052,
        slot: FIRST + 2,
    };
    assert!(within(5, || router.blockhash() == Some(second)));
    assert_eq!(hands.node.hashes(), 0, "the node was asked");
    assert_eq!(counter(&router, "dad_router_blockhash_blocks_total"), 2);
    router.stop();
}

/// **A silent node, and a feed with no block meta**: the node's hash is
/// held as it answers it; once the node is silent, the hash is served
/// while 100 blocks of its life are left, counting a block a slot the
/// head moved, and not past them. Red without the rule: the hash served
/// as long as the router holds it.
#[test]
fn a_silent_node_leaves_no_blockhash_once_51_slots_passed() {
    let (feed, hands) = hand(abilities());
    let router = start_every(
        Box::new(feed),
        hands.node.clone(),
        Duration::from_millis(10),
    );
    hands.all(genesis());
    // The node knows the block; the feed says none.
    hands.lose(block(FIRST, 900, 3));
    assert!(
        within(5, || router.blockhash().is_some_and(|b| b.hash == [3; 32])),
        "{:?}",
        router.blockhash()
    );
    let asked = hands.node.hashes();
    assert!(
        within(5, || hands.node.hashes() >= asked + 3),
        "asked on its period"
    );
    hands.node.fail_hashes(true);
    hands.all(slots(FIRST + 1, FIRST + 50, |_| vec![0]));
    assert!(within(5, || router.store().head() == FIRST + 50));
    assert!(router.blockhash().is_some(), "100 blocks left: served");
    hands.all(slots(FIRST + 51, FIRST + 51, |_| vec![0]));
    assert!(within(5, || router.store().head() == FIRST + 51));
    assert_eq!(router.blockhash(), None, "99 blocks left: not served");
    // The node is asked every 10 ms: its first failure may come after the
    // slots on a busy machine.
    let failed = || counter(&router, "dad_router_blockhash_reads_failed_total") > 0;
    assert!(within(5, failed), "no read failed");
    router.stop();
}

/// The blocks of a hash's life left by the time since it was taken, the
/// head standing still: a slot every `most_age` / 50, rounded up.
fn left_after(age: Duration, most_age: Duration) -> i64 {
    let slots = (age.as_nanos() * 50).div_ceil(most_age.as_nanos());
    150 - i64::try_from(slots.min(150)).unwrap_or(150)
}

/// **The feed and the node silent together**: the head stops, and the
/// hash the node last answered is served only for its time (here 300 ms
/// for 50 slots) after the router took it, then not at all, its gauge
/// counting down by the time, while readiness is still green
/// (`feed_silent` comes later).
///
/// The router takes the hash between the moment the node is told its
/// block and the moment the hash is first served, so every check is
/// one of those two instants: a hash served is served at most 300 ms
/// after the first, one gone is gone more than 300 ms after the second,
/// and the gauge is within what the time since each of them gives. How
/// slowly the machine runs the router widens that window and never
/// fails it; a block is told again, a later one, until the window is
/// under 30 ms, twenty times at most, so that a hash served too long or
/// too short is seen. Red without the bound by time (the hash served as
/// long as the head stands still), and with a gauge of the head alone.
#[test]
fn the_feed_and_the_node_silent_together_leave_no_blockhash_past_its_time() {
    let most_age = Duration::from_millis(300);
    let (feed, hands) = hand(abilities());
    let router = start_times(
        Box::new(feed),
        hands.node.clone(),
        Times {
            silent: Duration::from_secs(30),
            blockhash_every: Duration::from_millis(10),
            blockhash_most_age: most_age,
            ..SHORT
        },
    );
    hands.all(genesis());
    hands.lose(block(FIRST, 900, 3));
    assert!(within(5, || router
        .blockhash()
        .is_some_and(|b| b.hash == [3; 32])));
    assert!(
        within(5, || router.ready().ready()),
        "{:?}",
        reds(&router.ready())
    );
    // The hash measured: told the node, and taken by the router.
    let (mut told, mut seen, mut n) = (Instant::now(), Instant::now(), 3);
    for _ in 0..20 {
        n += 1;
        told = Instant::now();
        hands.lose(block(FIRST, 900 + u64::from(n), n));
        assert!(within(5, || router
            .blockhash()
            .is_some_and(|b| b.hash == [n; 32])));
        seen = Instant::now();
        if seen - told < Duration::from_millis(30) {
            break;
        }
    }
    hands.node.fail_hashes(true);
    loop {
        let before = Instant::now();
        let served = router.blockhash();
        let left = gauge(&router, "dad_router_blockhash_blocks_left");
        let after = Instant::now();
        let (least, most) = (
            left_after(after - told, most_age),
            left_after(before.saturating_duration_since(seen), most_age),
        );
        assert!(
            (least..=most).contains(&left),
            "{left} blocks left, {:?} to {:?} after the hash was taken",
            before.saturating_duration_since(seen),
            after - told
        );
        match served {
            Some(hash) => {
                assert_eq!(hash.hash, [n; 32]);
                assert!(
                    before.saturating_duration_since(seen) <= most_age,
                    "served past its time: {:?} after it was taken at least",
                    before.saturating_duration_since(seen)
                );
            }
            None => {
                assert!(
                    after - told > most_age,
                    "gone before its time: {:?} after it was taken at most",
                    after - told
                );
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(router.store().head(), FIRST, "the head stood still");
    assert!(gauge(&router, "dad_router_blockhash_blocks_left") < 100);
    assert!(router.ready().ready(), "{:?}", reds(&router.ready()));
    router.stop();
}

/// **A hash from a node ahead of the feed**: the node answers a block 120
/// slots past the head, then goes silent; the hash is aged from where the
/// head was when it was taken, so it is served while the head moved 50
/// slots and not after 51, its gauge saying so, though the head is still
/// behind the hash's own slot. Red without the rule: served until the
/// head passed the hash's slot by 50.
#[test]
fn a_hash_from_a_node_ahead_of_the_feed_is_aged_from_the_head_then() {
    let (feed, hands) = hand(abilities());
    let router = start_times(
        Box::new(feed),
        hands.node.clone(),
        Times {
            blockhash_every: Duration::from_millis(10),
            blockhash_most_age: Duration::from_secs(3_600),
            ..SHORT
        },
    );
    hands.all(genesis());
    // The head is the feed's, before the node's hash is taken.
    assert!(within(5, || router.store().head() == FIRST));
    hands.lose(block(FIRST + 120, 1_020, 9));
    assert!(within(5, || router
        .blockhash()
        .is_some_and(|b| b.hash == [9; 32])));
    hands.node.fail_hashes(true);
    hands.all(slots(FIRST + 1, FIRST + 50, |_| vec![0]));
    assert!(within(5, || router.store().head() == FIRST + 50));
    assert!(router.blockhash().is_some(), "moved 50: served");
    assert_eq!(gauge(&router, "dad_router_blockhash_blocks_left"), 100);
    hands.all(slots(FIRST + 51, FIRST + 51, |_| vec![0]));
    assert!(within(5, || router.store().head() == FIRST + 51));
    assert_eq!(router.blockhash(), None, "moved 51: not served");
    assert_eq!(gauge(&router, "dad_router_blockhash_blocks_left"), 99);
    router.stop();
}

/// **Each loop reads on its own period**: over a second, the blockhash
/// every 20 ms and the chain's fees every 100 ms, about as many times as
/// the second holds, never more. Red on a loop that sleeps the other's
/// period.
#[test]
fn each_loop_reads_on_its_own_period() {
    let (feed, hands) = hand(abilities());
    let router = start_times(
        Box::new(feed),
        hands.node.clone(),
        Times {
            blockhash_every: Duration::from_millis(20),
            price_every: Duration::from_millis(100),
            ..SHORT
        },
    );
    hands.all(genesis());
    let (hashes, prices) = (
        counter(&router, "dad_router_blockhash_reads_total"),
        counter(&router, "dad_router_priority_reads_total"),
    );
    let started = Instant::now();
    std::thread::sleep(Duration::from_secs(1));
    let (hashes, prices) = (
        counter(&router, "dad_router_blockhash_reads_total") - hashes,
        counter(&router, "dad_router_priority_reads_total") - prices,
    );
    let window = started.elapsed().as_millis() as u64;
    assert!(
        (3..=window / 100 + 2).contains(&prices),
        "{prices} reads of the fees in {window} ms"
    );
    assert!(
        (10..=window / 20 + 2).contains(&hashes),
        "{hashes} reads of the blockhash in {window} ms"
    );
    router.stop();
}

/// A node whose recent fees panic the loop that asks them.
struct Panics(Arc<Node>);

impl Reader for Panics {
    fn abilities(&self) -> Abilities {
        self.0.abilities()
    }
    fn accounts<'a>(
        &'a self,
        keys: &'a [Address],
        lane: dad_source::Lane,
    ) -> dad_source::Reading<'a, Vec<dad_source::Read>> {
        self.0.accounts(keys, lane)
    }
    fn block_writes<'a>(&'a self, slot: u64) -> dad_source::Reading<'a, Option<Vec<Address>>> {
        self.0.block_writes(slot)
    }
    fn scan<'a>(&'a self, f: &'a dad_source::ScanFilter) -> dad_source::Reading<'a, Vec<Address>> {
        self.0.scan(f)
    }
    fn pools_of<'a>(
        &'a self,
        mint: &'a Address,
    ) -> dad_source::Reading<'a, Option<Vec<dad_source::PoolNote>>> {
        self.0.pools_of(mint)
    }
    fn blockhash<'a>(&'a self) -> dad_source::Reading<'a, dad_source::Blockhash> {
        self.0.blockhash()
    }
    fn priority_fees<'a>(&'a self, _accounts: &'a [Address]) -> dad_source::Reading<'a, Vec<u64>> {
        panic!("the fees panic")
    }
}

/// **A loop that dies is said**: the price's loop, panicking on its read,
/// is counted among the tasks that panicked, and readiness is red
/// `internal`, as for any task of the router. Red where a task's panic is
/// not counted.
#[test]
fn a_loop_that_panics_turns_readiness_red() {
    let (feed, hands) = hand(abilities());
    let router = start(
        Box::new(feed),
        Arc::new(Panics(hands.node.clone())),
        settings(),
    );
    hands.all(genesis());
    assert!(
        within(5, || says(&router, Code::Internal)),
        "{:?}",
        reds(&router.ready())
    );
    assert!(counter(&router, "dad_router_task_panics_total") >= 1);
    router.stop();
}

/// A node that offers each block's priority prices (`block_stats`), its
/// blocks' prices `blocks` (`None`: the read fails), its recent fees at
/// 20,000 micro-lamports.
struct Priced {
    node: Arc<Node>,
    blocks: Option<Vec<u64>>,
}

impl Reader for Priced {
    fn abilities(&self) -> Abilities {
        Abilities {
            block_stats: true,
            ..self.node.abilities()
        }
    }
    fn accounts<'a>(
        &'a self,
        keys: &'a [Address],
        lane: dad_source::Lane,
    ) -> dad_source::Reading<'a, Vec<dad_source::Read>> {
        self.node.accounts(keys, lane)
    }
    fn block_writes<'a>(&'a self, slot: u64) -> dad_source::Reading<'a, Option<Vec<Address>>> {
        self.node.block_writes(slot)
    }
    fn scan<'a>(&'a self, f: &'a dad_source::ScanFilter) -> dad_source::Reading<'a, Vec<Address>> {
        self.node.scan(f)
    }
    fn pools_of<'a>(
        &'a self,
        mint: &'a Address,
    ) -> dad_source::Reading<'a, Option<Vec<dad_source::PoolNote>>> {
        self.node.pools_of(mint)
    }
    fn blockhash<'a>(&'a self) -> dad_source::Reading<'a, dad_source::Blockhash> {
        self.node.blockhash()
    }
    fn priority_fees<'a>(&'a self, _accounts: &'a [Address]) -> dad_source::Reading<'a, Vec<u64>> {
        Box::pin(async { Ok(vec![20_000; 150]) })
    }
    fn block_prices<'a>(&'a self, blocks: u32) -> dad_source::Reading<'a, Vec<u64>> {
        assert_eq!(blocks, 150);
        let read = self
            .blocks
            .clone()
            .ok_or(dad_source::ReadError::Transient("no answer".to_string()));
        Box::pin(async move { read })
    }
}

/// **Where the node offers each block's prices, the chain's price is the
/// middle block's**, the price nine in ten of its transactions paid at
/// most; where that read has no answer, the recent fees' (red: the fees
/// read where the blocks answered, or no price where they did not).
#[test]
fn the_chain_price_is_the_middle_blocks_where_the_node_offers_them() {
    for (blocks, price, from) in [
        (Some(vec![243_169, 1_000_000, 596_491]), 596_491, "blocks"),
        (None, 20_000, "fees"),
        (Some(Vec::new()), 20_000, "fees"),
    ] {
        let (feed, hands) = hand(abilities());
        let reader = Arc::new(Priced {
            node: hands.node.clone(),
            blocks,
        });
        let router = start_times(
            Box::new(feed),
            reader,
            Times {
                price_every: Duration::from_millis(50),
                ..SHORT
            },
        );
        hands.all(genesis());
        let read = within(5, || {
            counter(&router, "dad_router_priority_reads_total") >= 1
        });
        assert!(read, "the price was never read");
        assert!(
            within(5, || gauge(
                &router,
                "dad_router_priority_micro_lamports_per_cu"
            ) == price),
            "{from}: {}",
            gauge(&router, "dad_router_priority_micro_lamports_per_cu")
        );
        let line = format!("dad_router_priority_read_from{{from=\"{from}\"}}");
        assert_eq!(gauge(&router, &line), 1, "{from}");
        router.stop();
    }
}
