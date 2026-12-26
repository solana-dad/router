//! **A router that proves a build by itself** (`verify.own_proof`), whole:
//! the router as a build runs it, on a feed and a node that are this
//! bench. The venue's real program runs every trade of the feed and every
//! swap of ours the router asks its node to simulate.
//!
//! For each venue: the router starts on the build its module names and
//! serves it; the program is upgraded under it, and the venue leaves the
//! routes in that slot; other wallets go on trading. Then:
//!
//! - an upgrade that changes no trade brings the venue back by itself,
//!   said `own_proof`, every pool of it, and a router that starts again on
//!   the same folder serves it at once;
//! - one that refuses some pools brings the venue back without them;
//! - a build that prices otherwise (the denominator of its fee rates
//!   halved) stays out, said `build_refused`;
//! - one that charges a few basis points more than the module quotes, on
//!   one side of the trades or on some of them, stays out as well;
//! - a build that wants one account more than our swap names, while the
//!   trades of others that name it are priced as before, stays out the
//!   same way;
//! - while a venue stays out, the warning `held_out` says what is missing.
//!
//! The altered builds are made here from the one the case names.
//! `DAD_OWN_PROOF_BUILDS` names more builds to upgrade to, by hash,
//! separated by commas, each held in the programs' folder: the ones a
//! chain runs that no case names yet.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dad_api::{Code, PinnedRoute, PinnedRoutes, PinnedStep, Warning};
use dad_conformance::bench::Bench;
use dad_conformance::case::sha256;
use dad_conformance::proof::{programs_dir, quote, request};
use dad_conformance::prove::{executable, hex, swap_source_build, unhex};
use dad_conformance::route::Market;
use dad_conformance::rpc::UPGRADEABLE_LOADER;
use dad_decode::TxBuf;
use dad_router::{Extras, Module, Router, Settings};
use dad_search::guard::Limits;
use dad_search::route::{Ask, Scratch, VenueSet};
use dad_source::{
    Abilities, AccountWrite, BalanceWrite, Blockhash, Event, Feed, FeedError, IxSeen, Lane,
    PoolNote, Pushed, Read, ReadError, Reader, Reading, ScanFilter, SessionOpened, Simulated, Sink,
    SlotSeen, SlotStatus, Stop, TxSeen, WantCell, WriteOrder,
};
use dad_token::address::{CLOCK_SYSVAR, RENT_SYSVAR, WRAPPED_SOL_MINT};
use dad_tx::ix;
use dad_tx::wire;
use dad_venue::{
    Account, AccountMeta, Accounts, Address, Held, Instruction, Mode, Pool, Role, Walk,
};
use solana_transaction::versioned::VersionedTransaction;
use solana_transaction::VersionedMessage;

/// The chain: the bench, and the slot its trades are at.
struct World {
    bench: Bench,
    slot: u64,
    /// Whether the node runs what it is asked to simulate.
    simulates: bool,
}

impl World {
    fn read(&self, key: &Address) -> Option<Account> {
        match self.bench.chain().get(key) {
            Held::Present(a) => Some(a),
            _ => None,
        }
    }
}

/// **The node**: the bench read, and run on without being changed.
struct Node(Arc<Mutex<World>>);

fn none<'a, T: Send + 'a>() -> Reading<'a, T> {
    Box::pin(async { Err(ReadError::NotOffered) })
}

impl Reader for Node {
    fn abilities(&self) -> Abilities {
        Abilities::baseline()
    }

    fn accounts<'a>(&'a self, keys: &'a [Address], _lane: Lane) -> Reading<'a, Vec<Read>> {
        let world = self.0.lock().unwrap();
        let reads = (keys.iter())
            .map(|key| Read {
                key: *key,
                slot: world.slot,
                account: world.read(key),
            })
            .collect();
        Box::pin(async move { Ok(reads) })
    }

    fn block_writes<'a>(&'a self, _slot: u64) -> Reading<'a, Option<Vec<Address>>> {
        none()
    }

    fn scan<'a>(&'a self, _f: &'a ScanFilter) -> Reading<'a, Vec<Address>> {
        none()
    }

    fn pools_of<'a>(&'a self, _mint: &'a Address) -> Reading<'a, Option<Vec<PoolNote>>> {
        none()
    }

    fn blockhash<'a>(&'a self) -> Reading<'a, Blockhash> {
        let slot = self.0.lock().unwrap().slot;
        Box::pin(async move {
            Ok(Blockhash {
                hash: [7; 32],
                last_valid_block_height: slot + 150,
                slot,
            })
        })
    }

    fn priority_fees<'a>(&'a self, _accounts: &'a [Address]) -> Reading<'a, Vec<u64>> {
        none()
    }

    /// The bench's runtime runs no version 1: its instructions are run as
    /// a version 0 with the compute limit of the header, as every proof of
    /// a route here.
    fn simulate<'a>(&'a self, transaction: &'a [u8]) -> Reading<'a, Simulated> {
        let world = self.0.lock().unwrap();
        if !world.simulates {
            return none();
        }
        let said = simulated(&world, transaction).map_err(ReadError::Failed);
        Box::pin(async move { said })
    }
}

fn simulated(world: &World, bytes: &[u8]) -> Result<Simulated, String> {
    let sent: VersionedTransaction = wincode::deserialize(bytes).map_err(|e| e.to_string())?;
    let message = &sent.message;
    let keys = message.static_account_keys();
    let nothing: Option<&HashSet<Address>> = None;
    // The limit the transaction declares, and the runtime holds it to.
    let VersionedMessage::V1(first) = message else {
        return Err("not of version 1".to_string());
    };
    let limit = (first.config.compute_unit_limit).ok_or("no compute limit declared")?;
    let mut instructions = vec![ix::compute_unit_limit(limit)];
    for called in message.instructions() {
        instructions.push(Instruction {
            program_id: keys[usize::from(called.program_id_index)],
            accounts: (called.accounts.iter())
                .map(|&at| AccountMeta {
                    pubkey: keys[usize::from(at)],
                    is_signer: message.is_signer(usize::from(at)),
                    is_writable: message
                        .is_maybe_writable_with_reserved_addresses(usize::from(at), nothing),
                })
                .collect(),
            data: called.data.clone(),
        });
    }
    let svm = &world.bench.svm;
    let blockhash = svm.latest_blockhash().to_bytes();
    let mut unsigned = wire::v0(&keys[0], &instructions, &blockhash).map_err(|e| e.to_string())?;
    for slot in 0..unsigned.signers().len() {
        unsigned.sign(slot, &[9; wire::SIGNATURE_LEN]);
    }
    let run: VersionedTransaction =
        wincode::deserialize(unsigned.bytes()).map_err(|e| e.to_string())?;
    let (err, ran) = match svm.simulate_transaction(run) {
        Ok(ran) => (None, ran.meta),
        Err(failed) => (Some(format!("{:?}", failed.err)), failed.meta),
    };
    let (logs, units) = (ran.logs, ran.compute_units_consumed);
    Ok(Simulated {
        slot: world.slot,
        err,
        logs,
        units: Some(units),
    })
}

/// **The feed**: what the bench's thread says, as it says it.
struct Live(Receiver<Event>);

fn abilities() -> Abilities {
    Abilities {
        transactions: true,
        cause: true,
        write_order: true,
        slot_parents: true,
        max_owner_filters: 64,
        ..Abilities::baseline()
    }
}

impl Feed for Live {
    fn abilities(&self) -> Abilities {
        abilities()
    }

    fn run(
        self: Box<Self>,
        _want: Arc<WantCell>,
        mut sink: Box<dyn Sink>,
        stop: Stop,
    ) -> Result<(), FeedError> {
        while !stop.is_stopped() {
            let Ok(mut event) = self.0.recv_timeout(Duration::from_millis(20)) else {
                continue;
            };
            while let Pushed::Full(back) = sink.push(event) {
                if stop.is_stopped() {
                    return Ok(());
                }
                event = back;
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        Ok(())
    }
}

/// **How a trade hides what the build charges.**
#[derive(Clone, Copy, PartialEq)]
enum Hides {
    Nothing,
    /// It pays a few atoms: the rounding holds the fee.
    Dust,
    /// Ten thousand times what the pool holds: it pays all there is, whatever
    /// the fee.
    Flood,
    /// Coins given to the vault it is paid from, in its transaction, before
    /// it: it is paid more than the state before says.
    Gift,
}

/// **A venue under proof**: its cases, on one bench, and its module.
struct Venue {
    cases: &'static [&'static str],
    name: &'static str,
    /// What its fee rates are parts of, in its program's code.
    denominator: i32,
    /// A case whose pool the chain refuses every trade on after an upgrade
    /// that changes no other, while its module still quotes it.
    shut: Option<&'static str>,
}

const LAUNCHLAB: Venue = Venue {
    cases: &["raydium-launchlab-sol", "raydium-launchlab-usd1"],
    name: "RaydiumLaunchLab",
    denominator: 1_000_000,
    shut: None,
};
const DLMM: Venue = Venue {
    cases: &["meteora-dlmm-sol-usdc", "meteora-dlmm-volatile"],
    name: "MeteoraDlmm",
    denominator: 1_000_000_000,
    shut: None,
};
const DAMM_V2: Venue = Venue {
    cases: &["meteora-damm-v2-compounding", "meteora-damm-v2-only-b"],
    name: "MeteoraDammV2",
    denominator: 1_000_000_000,
    shut: Some("meteora-damm-v2-both-token"),
};

const DAMM_V1: Venue = Venue {
    cases: &["meteora-damm-v1-sol-usdc", "meteora-damm-v1-migrated"],
    name: "MeteoraDammV1",
    denominator: 100_000,
    shut: None,
};

/// Its pools keep what they hold in their vaults alone: coins given to one
/// move the price.
const CPMM: Venue = Venue {
    cases: &[
        "raydium-cpmm-sol-usdc",
        "raydium-cpmm-trade-50",
        "raydium-cpmm-trade-300",
        "raydium-cpmm-trade-5000",
    ],
    name: "RaydiumCpmm",
    denominator: 1_000_000,
    shut: None,
};

/// The run of one venue: the bench, the feed's end and what was said.
struct Run {
    world: Arc<Mutex<World>>,
    feed: Sender<Event>,
    router: Option<Router>,
    module: Module,
    place: u16,
    program: Address,
    /// The build the cases name.
    build: [u8; 32],
    pools: Vec<Arc<dyn Pool>>,
    /// Accounts our own swap does not name that the trades of others do.
    beside: usize,
    /// The pool the upgrade shuts, and those the chain refused a trade on.
    shut: Option<Address>,
    refused: BTreeSet<Address>,
    sequence: u64,
    trades: u64,
    folder: PathBuf,
    /// What the trades hide of the price.
    hides: Hides,
    /// What the chain charges past what the router knows, once the program
    /// is upgraded.
    dearer: Option<Dearer>,
}

/// **A fee the module does not know of**, in millionths of the trade: the
/// rate in the config a Raydium CPMM pool names is raised on the chain for
/// one trade and put back, and the feed says nothing of it, as of a build
/// that adds a fee of its own.
#[derive(Clone, Copy)]
struct Dearer {
    millionths: u64,
    /// The sells alone, the buys alone, or both.
    sells: Option<bool>,
    /// One trade in so many of them.
    of: u64,
}

fn module(name: &str) -> Module {
    (dad_modules::public().into_iter())
        .find(|m| m.venue().info().name == name)
        .unwrap_or_else(|| panic!("no module {name}"))
}

fn settings(folder: &std::path::Path) -> Settings {
    let swap = hex(&swap_source_build());
    let folder = folder.to_str().expect("a folder's name").to_string();
    Settings::read(
        "",
        [
            ("DAD_ROUTER_SWAP_ACCEPT_BUILDS", swap.as_str()),
            ("DAD_ROUTER_SELFCHECK_SAMPLE", "1"),
            ("DAD_ROUTER_STATE_DIR", folder.as_str()),
            ("DAD_ROUTER_PROFILE_EXPERIMENTAL", "none"),
        ],
    )
    .expect("the settings")
}

impl Run {
    /// The router started on the bench as its cases have it.
    fn start(venue: &Venue, tag: &str) -> Run {
        let module = module(venue.name);
        let v = module.venue();
        let cases: Vec<&str> = (venue.cases.iter().copied()).chain(venue.shut).collect();
        let mut market = Market::of(&cases);
        market.deploy(&[v]);
        let shut = (market.cases.iter())
            .filter(|(name, _)| Some(name.as_str()) == venue.shut)
            .flat_map(|(_, case)| &case.accounts)
            .find(|(_, a)| v.info().role(&a.owner, &a.data) == Some(Role::Pool))
            .map(|(key, _)| *key);
        let pools = market.pools(v);
        let build = (market.cases.iter())
            .find_map(|(_, case)| case.programs.get(&v.info().program))
            .expect("the case names its program's build")
            .sha256;
        let slot = market.bench.clock().slot;
        let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("own-proof-{}-{tag}", venue.name));
        let _ = std::fs::remove_dir_all(&folder);
        let world = Arc::new(Mutex::new(World {
            bench: market.bench,
            slot,
            simulates: true,
        }));
        let (feed, _) = channel();
        let mut run = Run {
            world,
            feed,
            router: None,
            program: v.info().program,
            build,
            module,
            place: 0,
            pools,
            beside: 0,
            shut,
            refused: BTreeSet::new(),
            sequence: 0,
            trades: 0,
            folder,
            hides: Hides::Nothing,
            dearer: None,
        };
        run.starts();
        run
    }

    /// A router started on the chain as it is now, and told of it whole.
    fn starts(&mut self) {
        if let Some(router) = self.router.take() {
            router.stop();
        }
        let (feed, said) = channel();
        self.feed = feed;
        self.sequence = 0;
        let router = Router::start(
            vec![self.module.clone()],
            settings(&self.folder),
            vec![Box::new(Live(said))],
            Arc::new(Node(self.world.clone())),
            None,
            Extras::default(),
        )
        .expect("the router starts");
        self.router = Some(router);
        self.say(Event::Opened(SessionOpened {
            session: 1,
            replays_from: None,
        }));
        let keys = self.everything();
        for key in keys {
            self.write(&key, None);
        }
        self.tick();
    }

    /// The accounts a router of the venue follows: what its pools' quotes
    /// and mints are read from, and the clock and the rent.
    fn everything(&self) -> Vec<Address> {
        let world = self.world.lock().unwrap();
        let chain = world.bench.chain();
        let mut keys = vec![CLOCK_SYSVAR, RENT_SYSVAR];
        for pool in &self.pools {
            let pair = pool.pair();
            keys.push(pool.key());
            for side in [pair.base, pair.quote] {
                keys.push(side.mint);
                keys.extend(pool.reads(&side.mint, Walk::WIDEST, &chain));
            }
        }
        let mut once = BTreeSet::new();
        keys.retain(|k| once.insert(*k));
        keys
    }

    fn say(&self, event: Event) {
        self.feed.send(event).expect("the feed listens");
    }

    /// The account at `key` as the chain has it now, written by `cause`.
    fn write(&mut self, key: &Address, cause: Option<[u8; 8]>) {
        let (slot, account) = {
            let world = self.world.lock().unwrap();
            (world.slot, world.read(key))
        };
        self.sequence += 1;
        let gone = Account {
            data: Arc::from(Vec::new()),
            owner: Address::default(),
            lamports: 0,
        };
        let a = account.unwrap_or(gone);
        self.say(Event::Account(AccountWrite {
            key: *key,
            owner: a.owner,
            lamports: a.lamports,
            data: a.data,
            slot,
            order: WriteOrder::new(1, self.sequence).expect("an order"),
            cause,
        }));
    }

    /// The slot ends: it is processed, the last confirmed, and the clock
    /// moves on a second.
    fn tick(&mut self) {
        let slot = self.world.lock().unwrap().slot;
        for (slot, status) in [(slot, SlotStatus::Processed), (slot, SlotStatus::Confirmed)] {
            self.say(Event::Slot(SlotSeen {
                slot,
                parent: None,
                status,
            }));
        }
        {
            let mut world = self.world.lock().unwrap();
            world.bench.advance(1);
            world.slot = world.bench.clock().slot;
        }
        self.write(&CLOCK_SYSVAR, None);
    }

    /// **The program upgraded** to `elf`, in the slot now, as the loader
    /// leaves it: its data account written, with the slot of the deploy.
    fn upgrade(&mut self, elf: &[u8]) {
        let key = dad_verify::image::program_data(&self.program).expect("an upgradeable program");
        {
            let mut world = self.world.lock().unwrap();
            let slot = world.slot;
            let svm = &mut world.bench.svm;
            svm.add_program_with_loader(self.program, elf, UPGRADEABLE_LOADER)
                .expect("the build loads");
            let mut code = svm.get_account(&key).expect("its data account");
            code.data[4..12].copy_from_slice(&slot.to_le_bytes());
            svm.set_account(key, code).expect("written");
        }
        self.write(&key, None);
        self.tick();
    }

    /// The pool to shut is: its vaults frozen, which no account of the
    /// venue says.
    fn shuts(&mut self) {
        let Some(key) = self.shut else {
            return;
        };
        let bench = &mut self.world.lock().unwrap().bench;
        let data = bench.account(&key).expect("the pool").data;
        let names = self.module.venue().names(Role::Pool, &data).expect("names");
        for vault in names.vaults.iter().flatten() {
            let mut account = bench.account(vault).expect("its vault");
            account.data[108] = 2;
            bench.svm.set_account(*vault, account).expect("written");
        }
    }

    /// **Somebody trades**: wallet `n` on pool `n`, one way then the
    /// other, by the venue's program directly.
    fn trade(&mut self) {
        let n = self.trades;
        self.trades += 1;
        let pool = &self.pools[(n / 2) as usize % self.pools.len()];
        let key = pool.key();
        let pair = pool.pair();
        let sell = n % 2 == 1;
        let input = if sell { pair.base } else { pair.quote };
        let tx = {
            let mut world = self.world.lock().unwrap();
            let wallet = 1 + (n / 2 % 6) as u8;
            // Its accounts are the bench's: a clone's trades would be lost.
            world.bench.trader = dad_conformance::bench::wallet(wallet);
            world.bench.payer = world.bench.trader;
            let pool = reopened(&world.bench, &self.module, &**pool);
            let bench = &mut world.bench;
            let output = if input.mint == pair.base.mint {
                pair.quote
            } else {
                pair.base
            };
            let vault = |bench: &Bench, mint: &Address| {
                let data = bench.account(&key).expect("the pool").data;
                let names = self.module.venue().names(Role::Pool, &data).expect("names");
                let held = |v: &Address| {
                    let data = bench.account(v)?.data;
                    let amount = u64::from_le_bytes(data.get(64..72)?.try_into().ok()?);
                    (data[..32] == *mint.as_ref()).then_some((*v, amount))
                };
                (names.vaults.iter().flatten().find_map(held)).expect("its vault")
            };
            let amount = match self.hides {
                Hides::Dust => {
                    // The largest that pays 60 atoms at most.
                    let pays = |amount: &u64| {
                        let walk = Walk::WIDEST;
                        quote(bench, &*pool, &input.mint, *amount, Mode::ExactIn, walk)
                            .is_ok_and(|q| (1..=60).contains(&q.amount))
                    };
                    (0..60).map(|p| 1u64 << p).rfind(pays).unwrap_or(1)
                }
                Hides::Flood => {
                    let held = vault(bench, &input.mint).1;
                    held.saturating_mul(10_000).min(1 << 56)
                }
                Hides::Nothing | Hides::Gift => size(bench, &*pool, &input.mint, n),
            };
            let trader = bench.trader;
            bench
                .fund(&trader, &input.mint, &input.token_program, amount * 4)
                .expect("funded");
            let req = request(bench, &*pool, &input.mint, amount, 1, Mode::ExactIn);
            let mut leg = pool
                .leg(&req, &bench.chain(), &bench.clock())
                .expect("a leg");
            for _ in 0..self.beside {
                leg.swap.accounts.push(AccountMeta {
                    pubkey: RENT_SYSVAR,
                    is_signer: false,
                    is_writable: false,
                });
            }
            if self.hides == Hides::Gift {
                let (to, held) = vault(bench, &output.mint);
                let gift = held / 2_000 + 10;
                (bench.fund(&trader, &output.mint, &output.token_program, gift * 2))
                    .expect("funded");
                let from = dad_token::pda::ata(&trader, &output.token_program, &output.mint);
                let meta = |pubkey, is_signer, is_writable| AccountMeta {
                    pubkey,
                    is_signer,
                    is_writable,
                };
                let mut data = vec![3u8];
                data.extend(gift.to_le_bytes());
                leg.before.push(Instruction {
                    program_id: output.token_program,
                    accounts: vec![
                        meta(from.expect("its account"), false, true),
                        meta(to, false, true),
                        meta(trader, true, false),
                    ],
                    data,
                });
            }
            let more = (self.dearer)
                .filter(|d| d.sells.is_none_or(|s| s == sell) && (n / 2).is_multiple_of(d.of));
            let config = more.map(|more| {
                let config: [u8; 32] = bench.account(&key).expect("the pool").data[8..40]
                    .try_into()
                    .expect("its config's address");
                let config = Address::new_from_array(config);
                let was = bench.account(&config).expect("its config");
                let mut raised = was.clone();
                let rate = u64::from_le_bytes(was.data[12..20].try_into().unwrap());
                raised.data[12..20].copy_from_slice(&(rate + more.millionths).to_le_bytes());
                bench.svm.set_account(config, raised).expect("written");
                (config, was)
            });
            let ran = dad_conformance::decode::run(bench, &leg).expect("the trade is sent");
            if let Some((config, was)) = config {
                bench.svm.set_account(config, was).expect("put back");
            }
            ran
        };
        if tx.ok {
            self.seen(tx);
        } else if self.hides == Hides::Nothing {
            // Nothing of it stands on chain but its fee.
            assert_eq!(Some(key), self.shut, "{:?}", tx.logs);
            self.refused.insert(key);
        }
        self.tick();
    }

    /// Whether the router quotes `pool` alone, both ways.
    fn quotes(&self, pool: &dyn Pool) -> bool {
        let pair = pool.pair();
        let sides = [(pair.base, pair.quote), (pair.quote, pair.base)];
        let router = self.router.as_ref().unwrap();
        let answers = sides.map(|(input, output)| {
            let amount = {
                let world = self.world.lock().unwrap();
                let pool = reopened(&world.bench, &self.module, pool);
                size(&world.bench, &*pool, &input.mint, 0)
            };
            let ask = Ask {
                input: input.mint,
                output: output.mint,
                amount,
                mode: Mode::ExactIn,
                slippage_bps: 50,
                max_steps: 1,
                venues: VenueSet::ALL,
                split: false,
                deposit: None,
                reserve_keys: 0,
                limits: Limits::NONE,
                work: 1_024,
                until: None,
                sample_deep: false,
            };
            let answer = router.quote(&ask, &mut Scratch::new());
            answer.is_ok_and(|found| found.routes[0].steps[0].pool == pool.key())
        });
        assert_eq!(answers[0], answers[1], "{}: one side alone", pool.key());
        answers[0]
    }

    /// Whether a plan pinned through `pool` may be built.
    fn builds_through(&self, pool: &dyn Pool) -> bool {
        let pair = pool.pair();
        let (input, output) = (pair.base.mint, pair.quote.mint);
        let (amount_in, amount_out) = (10, 9);
        let plan = PinnedRoutes {
            input,
            output,
            mode: Mode::ExactIn,
            amount_in,
            amount_out,
            slippage_bps: 50,
            min_profit: None,
            routes: vec![PinnedRoute {
                steps: vec![PinnedStep {
                    pool: pool.key(),
                    venue: self.module.venue().info().id,
                    input,
                    output,
                    amount_in,
                    amount_out,
                    walk_steps: None,
                }],
                share_bps: 10_000,
            }],
            fee: None,
            requested: None,
            quote_id: None,
        };
        let router = self.router.as_ref().unwrap();
        match router.pinned_through(&plan) {
            Ok(()) => true,
            Err((code, _)) => {
                assert_eq!(code, Code::VenueUnverified);
                false
            }
        }
    }

    /// **What is served is what the chain takes**: every pool the chain
    /// refused no trade on, and none of the others.
    fn serves_what_runs(&mut self) {
        let mut good = self.pools.clone();
        good.retain(|pool| !self.refused.contains(&pool.key()));
        self.until("every pool that trades", |run| {
            good.iter().all(|pool| run.quotes(&**pool))
        });
        for pool in &self.pools {
            let refused = self.refused.contains(&pool.key());
            assert_eq!(self.quotes(&**pool), !refused, "{}", pool.key());
            assert_eq!(self.builds_through(&**pool), !refused, "{}", pool.key());
        }
    }

    /// A transaction of the bench, as a feed says it: what it wrote, then
    /// itself.
    fn seen(&mut self, tx: TxBuf) {
        let mut signature = [0u8; 64];
        signature[..8].copy_from_slice(&(self.trades + 1_000).to_le_bytes());
        let cause: [u8; 8] = signature[..8].try_into().unwrap();
        let slot = self.world.lock().unwrap().slot;
        let h = &tx.header;
        let (signers, n) = (usize::from(h.signers), tx.keys.len());
        let writable: Vec<bool> = (0..n)
            .map(|at| match at < signers {
                true => at < signers - usize::from(h.readonly_signed),
                false => at < n - usize::from(h.readonly_unsigned),
            })
            .collect();
        for (key, _) in tx.keys.iter().zip(&writable).filter(|(_, w)| **w) {
            self.write(key, Some(cause));
        }
        let balances = (tx.tokens.iter().flatten())
            .filter_map(|t| {
                Some(BalanceWrite {
                    account: tx.keys[usize::from(t.account)],
                    mint: t.mint,
                    wallet: t.owner?,
                    token_program: t.program?,
                    amount: t.after.unwrap_or(0),
                    before: t.before,
                    slot,
                    tx_index: 0,
                })
            })
            .collect();
        self.say(Event::Transaction(TxSeen {
            signature,
            slot,
            index: 0,
            ok: tx.ok,
            keys: tx.keys,
            writable,
            signers: Some(h.signers),
            instructions: (tx.calls.into_iter())
                .map(|c| IxSeen {
                    program: c.program,
                    accounts: c.accounts,
                    data: c.data,
                    outer: c.outer,
                    inner: c.inner,
                    stack_height: c.height.map(u32::from),
                })
                .collect(),
            balances,
        }));
    }

    fn held_out(&self) -> bool {
        let router = self.router.as_ref().unwrap();
        (router.held().held_out).has(dad_search::market::VenueIx(self.place))
    }

    fn warned(&self, code: Warning) -> Option<String> {
        let view = self.router.as_ref().unwrap().ready();
        (view.warnings.iter())
            .find(|w| w.code == code)
            .map(|w| w.detail.clone())
    }

    /// Whether `f` comes to hold, while others trade.
    fn until(&mut self, what: &str, f: impl Fn(&Run) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(120);
        while !f(self) {
            assert!(
                Instant::now() < deadline,
                "{what}: not in {} trades; {:?}",
                self.trades,
                self.router.as_ref().unwrap().ready().warnings
            );
            self.trade();
            std::thread::sleep(Duration::from_millis(60));
        }
    }

    /// Up, and the venue served on the build its module names.
    fn served(&mut self) {
        self.until("served on the build its module names", |r| !r.held_out());
        for _ in 0..4 {
            self.trade();
        }
        assert!(self.warned(Warning::OwnProof).is_none());
    }

    /// The venue is out in the slot of the upgrade.
    fn leaves(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.held_out() {
            assert!(Instant::now() < deadline, "the venue is still served");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// The pool as the bench has it now.
fn reopened(bench: &Bench, module: &Module, pool: &dyn Pool) -> Arc<dyn Pool> {
    let v = module.venue();
    let pair = pool.pair();
    let chain = bench.chain();
    let named = dad_venue::Candidate::account(pool.key());
    v.open(&named, &chain)
        .or_else(|why| {
            [pair.base.mint, pair.quote.mint]
                .iter()
                .flat_map(|m| v.derive(m))
                .find(|c| c.pool == pool.key())
                .map_or(Err(why), |c| v.open(&c, &chain))
        })
        .unwrap_or_else(|why| panic!("{}: {why:?}", pool.key()))
}

/// An amount of `input` the pool takes: a sixty-fourth of the largest
/// power of four it is deep enough for, and a little more each time.
fn size(bench: &Bench, pool: &dyn Pool, input: &Address, n: u64) -> u64 {
    let paid = |amount| {
        quote(bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST).map_or(0, |q| q.amount)
    };
    // A curve quotes any amount: past what the pool holds, a quarter of it
    // is paid as much as the whole.
    let quoted = |amount| paid(amount) / 2 > paid(amount / 4);
    let most = (4..30).map(|p| 1u64 << (2 * p)).rfind(|a| quoted(*a));
    let most = most.unwrap_or_else(|| panic!("{} quotes nothing of {input}", pool.key()));
    let amount = (most / 64).max(200_000).min(most) + 977 * (n % 11);
    if *input == WRAPPED_SOL_MINT {
        amount.max(100_000_000)
    } else {
        amount
    }
}

/// The build the case names for `program`.
fn named(run: &Run) -> Vec<u8> {
    let build = run.build;
    executable(&programs_dir(), &build).unwrap_or_else(|why| panic!("{why}"))
}

/// **An upgrade that changes no trade**: the same code under another
/// hash, a letter of the name of a source file changed, which the program
/// says where it panics.
fn same(elf: &[u8]) -> Vec<u8> {
    let at = elf.windows(7).position(|w| w == b"/lib.rs");
    let mut other = elf.to_vec();
    other[at.expect("a source file's name") + 1] ^= 1;
    other
}

/// A 64-bit ELF's section `name`: its address, its place and its length.
fn section(elf: &[u8], name: &str) -> Option<(u64, usize, usize)> {
    let word = |at: usize| u64::from_le_bytes(elf[at..at + 8].try_into().unwrap());
    let half = |at: usize| usize::from(u16::from_le_bytes([elf[at], elf[at + 1]]));
    let (headers, size, n, names) = (word(40) as usize, half(58), half(60), half(62));
    let at = |i: usize| headers + i * size;
    let names = word(at(names) + 24) as usize;
    (0..n).map(at).find_map(|h| {
        let said = names + u32::from_le_bytes(elf[h..h + 4].try_into().unwrap()) as usize;
        let end = said + elf[said..].iter().position(|b| *b == 0)?;
        (&elf[said..end] == name.as_bytes())
            .then(|| (word(h + 16), word(h + 24) as usize, word(h + 32) as usize))
    })
}

/// **A build that prices otherwise**: what its fee rates are parts of,
/// halved wherever its code loads or divides by it.
fn dearer(elf: &[u8], denominator: i32) -> Vec<u8> {
    let (_, at, len) = section(elf, ".text").expect("code");
    let mut other = elf.to_vec();
    let mut changed = 0;
    // `lddw`, and the moves, multiplications and divisions by a number.
    const TAKES: [u8; 8] = [0x18, 0xb7, 0xb4, 0x27, 0x37, 0x86, 0x96, 0x46];
    for i in (at..at + len).step_by(8) {
        let number = i32::from_le_bytes(other[i + 4..i + 8].try_into().unwrap());
        if number == denominator && TAKES.contains(&other[i]) {
            other[i + 4..i + 8].copy_from_slice(&(denominator / 2).to_le_bytes());
            changed += 1;
        }
    }
    assert!(changed > 0, "no denominator in the code");
    other
}

/// **A build that wants `accounts` accounts at least**, of a file of the
/// first version of the code: its entry is a check of how many it was
/// given, written over code at `cave` its swaps do not run, which then
/// calls the entry it had.
fn wants(elf: &[u8], accounts: i32, cave: usize) -> Option<Vec<u8>> {
    let (address, at, len) = section(elf, ".text")?;
    let entry = u64::from_le_bytes(elf[24..32].try_into().unwrap());
    let old = ((entry - address) / 8) as i64;
    let op = |code: u8, regs: u8, off: i16, imm: i32| -> [u8; 8] {
        let (o, i) = (off.to_le_bytes(), imm.to_le_bytes());
        [code, regs, o[0], o[1], i[0], i[1], i[2], i[3]]
    };
    // A call of its own, to log an event, names an account or two.
    let check = [
        op(0x79, 0x13, 0, 0),                                // r3 = accounts given
        op(0xa5, 0x03, 1, 3),                                // its own call: go on
        op(0xa5, 0x03, 2, accounts),                         // fewer: refuse
        op(0x85, 0x10, 0, (old - (cave as i64 + 4)) as i32), // the entry it had
        op(0x95, 0, 0, 0),
        op(0xb7, 0x00, 0, 0x99),
        op(0x95, 0, 0, 0),
    ];
    let (from, to) = (at + cave * 8, at + (cave + check.len()) * 8);
    if to > at + len {
        return None;
    }
    // A place the loader writes itself is no place for the check.
    if let Some((_, rel, n)) = section(elf, ".rel.dyn") {
        let of = |r: usize| u64::from_le_bytes(elf[r..r + 8].try_into().unwrap()) as usize;
        let near = from.saturating_sub(16)..to + 8;
        if (rel..rel + n).step_by(16).any(|r| near.contains(&of(r))) {
            return None;
        }
    }
    let mut other = elf.to_vec();
    for (i, op) in check.iter().enumerate() {
        other[from + 8 * i..from + 8 * i + 8].copy_from_slice(op);
    }
    other[24..32].copy_from_slice(&(address + 8 * cave as u64).to_le_bytes());
    Some(other)
}

/// The most accounts a leg of ours names on the pools of `run`.
fn most_accounts(run: &Run) -> usize {
    let world = run.world.lock().unwrap();
    let bench = &world.bench;
    (run.pools.iter())
        .flat_map(|pool| [(pool, pool.pair().base), (pool, pool.pair().quote)])
        .map(|(pool, side)| {
            let pool = reopened(bench, &run.module, &**pool);
            let amount = size(bench, &*pool, &side.mint, 0);
            let req = request(bench, &*pool, &side.mint, amount, 1, Mode::ExactIn);
            let leg = pool.leg(&req, &bench.chain(), &bench.clock());
            leg.expect("a leg").swap.accounts.len()
        })
        .max()
        .expect("a pool")
}

/// **A build that wants one account more than any swap of ours names**,
/// on which the swaps that name it still run, both ways on every pool.
fn wants_one_more(run: &mut Run) -> Vec<u8> {
    let elf = named(run);
    let most = most_accounts(run);
    let wanted = i32::try_from(most + 1).unwrap();
    let (_, _, len) = section(&elf, ".text").expect("code");
    let whole = len / 8;
    run.beside = most + 1;
    for part in 1..64 {
        let Some(other) = wants(&elf, wanted, whole / 64 * part + 11) else {
            continue;
        };
        let mut bench = run.world.lock().unwrap().bench.clone();
        let loaded = bench
            .svm
            .add_program_with_loader(run.program, &other, UPGRADEABLE_LOADER);
        if loaded.is_err() {
            continue;
        }
        let runs = (run.pools.iter())
            .flat_map(|pool| [(pool, pool.pair().base), (pool, pool.pair().quote)])
            .all(|(pool, side)| {
                let pool = reopened(&bench, &run.module, &**pool);
                let amount = size(&bench, &*pool, &side.mint, 0);
                let trader = bench.trader;
                let mut bench = bench.clone();
                bench
                    .fund(&trader, &side.mint, &side.token_program, amount * 4)
                    .expect("funded");
                let req = request(&bench, &*pool, &side.mint, amount, 1, Mode::ExactIn);
                let mut leg = pool
                    .leg(&req, &bench.chain(), &bench.clock())
                    .expect("a leg");
                let refused = bench.clone().run(&leg).is_err();
                let extra = AccountMeta {
                    pubkey: RENT_SYSVAR,
                    is_signer: false,
                    is_writable: false,
                };
                leg.swap.accounts.extend(vec![extra; run.beside]);
                refused && bench.run(&leg).is_ok()
            });
        if runs {
            return other;
        }
    }
    panic!("no place for the check in the code");
}

/// **The venue comes back by itself** on `elf`, and is served at once by
/// a router that starts again on the same folder.
fn comes_back(venue: &Venue, tag: &str, elf: &[u8]) -> BTreeSet<Address> {
    let mut run = Run::start(venue, tag);
    run.served();
    run.upgrade(elf);
    run.shuts();
    run.leaves();
    let (since, before) = (Instant::now(), run.trades);
    run.until("back on its own proof", |r| !r.held_out());
    let build = hex(&sha256(elf));
    let (trades, took) = (run.trades - before, since.elapsed());
    run.until("said so", |r| r.warned(Warning::OwnProof).is_some());
    let said = run.warned(Warning::OwnProof).unwrap();
    assert!(said.contains(&build), "{said}");
    assert!(run.warned(Warning::BuildRefused).is_none());
    println!(
        "{} {tag} {build}: back after {trades} trades, {took:?}",
        venue.name
    );
    run.serves_what_runs();
    let since = (run.trades - before, since.elapsed());
    println!(
        "  and every pool that trades after {} trades, {:?}: {said}",
        since.0, since.1
    );
    println!("  the chain refuses {:?}", run.refused);
    // The folder's file is written after the verdict.
    let file = run.folder.join("proved-builds");
    run.until("kept", |_| {
        std::fs::read_to_string(&file).is_ok_and(|text| text.contains(&build))
    });
    run.starts();
    let deadline = Instant::now() + Duration::from_secs(30);
    let good = |run: &Run| {
        let good = |pool: &&Arc<dyn Pool>| !run.refused.contains(&pool.key());
        !run.held_out() && run.pools.iter().filter(good).all(|p| run.quotes(&**p))
    };
    while !good(&run) {
        assert!(Instant::now() < deadline, "held out at the next start");
        std::thread::sleep(Duration::from_millis(5));
    }
    for pool in run.pools.iter().filter(|p| run.refused.contains(&p.key())) {
        assert!(!run.quotes(&**pool), "{} at the next start", pool.key());
    }
    run.refused
}

/// **The venue stays out** on `elf`, refused for `why`, and out it stays
/// while others go on trading.
fn stays_out(mut run: Run, tag: &str, elf: &[u8], why: &str) {
    run.upgrade(elf);
    run.leaves();
    run.until("refused", |r| {
        assert!(
            r.held_out(),
            "{tag}: served on a build that is not the same"
        );
        r.warned(Warning::BuildRefused).is_some()
    });
    let said = run.warned(Warning::BuildRefused).unwrap();
    println!("{} {tag}: {said}", run.module.venue().info().name);
    assert!(said.contains(why), "{tag}: {said}");
    for _ in 0..40 {
        run.trade();
        assert!(
            run.held_out(),
            "{tag}: served on a build that is not the same"
        );
    }
    assert!(run.warned(Warning::OwnProof).is_none());
}

/// The builds of `DAD_OWN_PROOF_BUILDS`.
fn more() -> BTreeMap<String, Vec<u8>> {
    let named = std::env::var("DAD_OWN_PROOF_BUILDS").unwrap_or_default();
    (named.split(',').map(str::trim).filter(|b| !b.is_empty()))
        .map(|b| {
            let build = unhex(b).unwrap_or_else(|| panic!("{b}: no hash"));
            let elf = executable(&programs_dir(), &build).unwrap_or_else(|why| panic!("{why}"));
            (b.to_string(), elf)
        })
        .collect()
}

/// Whether `elf` is a build of the program at `program`: its address is
/// in the code, as each of these programs names itself.
fn is_of(elf: &[u8], program: &Address) -> bool {
    elf.windows(32).any(|w| w == program.as_ref())
}

fn an_upgrade_that_changes_no_trade(venue: &Venue) {
    let run = Run::start(venue, "named");
    let (elf, program) = (named(&run), run.program);
    let proved = run.module.venue().info().proved;
    drop(run);
    let refused = comes_back(venue, "same", &same(&elf));
    let shut = usize::from(venue.shut.is_some());
    assert_eq!(refused.len(), shut, "the same code refuses {refused:?}");
    for (build, elf) in more() {
        if is_of(&elf, &program) {
            // One the module names by now needs no proof: its code is run
            // under another hash.
            let listed = proved.iter().any(|b| hex(&b.sha256) == build);
            let elf = if listed { same(&elf) } else { elf };
            let refused = comes_back(venue, &build[..8], &elf);
            println!("{} {build}: refuses {} pools", venue.name, refused.len());
        }
    }
}

fn a_build_that_prices_otherwise(venue: &Venue) {
    let mut run = Run::start(venue, "dearer");
    run.served();
    let elf = dearer(&named(&run), venue.denominator);
    stays_out(run, "dearer", &elf, "quoted");
}

/// **A build that charges a few basis points more, on one side of the
/// trades or on some of them**, stays out: the first of them says so.
fn a_build_that_charges_a_little_more(venue: &Venue) {
    let side = |points: u64, sells: bool| Dearer {
        millionths: points * 100,
        sells: Some(sells),
        of: 1,
    };
    let seldom = Dearer {
        millionths: 1_000,
        sells: None,
        of: 9,
    };
    for (tag, dearer) in [
        ("sells-5", side(5, true)),
        ("buys-10", side(10, false)),
        ("sells-50", side(50, true)),
        ("one-in-nine", seldom),
    ] {
        let mut run = Run::start(venue, tag);
        run.served();
        run.dearer = Some(dearer);
        let elf = same(&named(&run));
        stays_out(run, tag, &elf, "quoted");
    }
    // Under a basis point, no one trade says it: all of them do.
    let mut run = Run::start(venue, "half-a-point");
    run.served();
    run.dearer = Some(Dearer {
        millionths: 50,
        sells: Some(true),
        of: 1,
    });
    let elf = same(&named(&run));
    stays_out(run, "half-a-point", &elf, "on average");
}

/// **A dearer build is not shown by trades that hide what it charges**:
/// held out on them alone, whatever their number.
fn a_dearer_build_traded_so_that_it_hides(venue: &Venue, hides: Hides, tag: &str) {
    let mut run = Run::start(venue, tag);
    run.served();
    let elf = dearer(&named(&run), venue.denominator);
    run.upgrade(&elf);
    run.leaves();
    run.hides = hides;
    for n in 0..100 {
        run.trade();
        std::thread::sleep(Duration::from_millis(40));
        assert!(run.held_out(), "{tag}: served after {n} trades");
    }
    // Nothing of it was seen either: the trades do hide it.
    assert!(run.warned(Warning::BuildRefused).is_none());
    assert!(run.warned(Warning::OwnProof).is_none());
}

/// **Coins given to a vault before the swap refuse no build**: the fill is
/// not of the state the transaction found, and is not judged.
fn a_gift_to_a_vault_takes_no_venue_out(venue: &Venue) {
    let mut run = Run::start(venue, "gifts");
    run.served();
    let elf = same(&named(&run));
    run.upgrade(&elf);
    run.leaves();
    run.until("back", |r| !r.held_out());
    run.hides = Hides::Gift;
    for n in 0..40 {
        run.trade();
        std::thread::sleep(Duration::from_millis(40));
        assert!(!run.held_out(), "out after {n} trades");
        assert!(run.warned(Warning::BuildRefused).is_none());
    }
}

/// **A venue that stays out says why**: on a node that simulates nothing
/// the warning that holds it out names the node, and the venue is back once
/// the node simulates (red: the warning said the build alone, and the venue
/// stayed out for hours with nothing to read).
fn a_node_that_simulates_nothing_is_said(venue: &Venue) {
    let mut run = Run::start(venue, "no-simulation");
    run.served();
    run.world.lock().unwrap().simulates = false;
    let elf = same(&named(&run));
    run.upgrade(&elf);
    run.leaves();
    run.until("the node named", |r| {
        assert!(r.held_out(), "served with no swap of ours run");
        r.warned(Warning::HeldOut)
            .is_some_and(|said| said.contains("the node ran none of our swaps"))
    });
    let said = run.warned(Warning::HeldOut).unwrap();
    println!("{}: {said}", venue.name);
    assert!(said.contains(&hex(&sha256(&elf))), "{said}");
    assert!(said.contains("does not offer this call"), "{said}");
    run.world.lock().unwrap().simulates = true;
    run.until("back", |r| !r.held_out());
}

fn a_build_that_wants_an_account_more(venue: &Venue) {
    let mut run = Run::start(venue, "wants");
    run.served();
    let elf = wants_one_more(&mut run);
    stays_out(run, "wants", &elf, "fails");
}

#[test]
fn launchlab_comes_back_by_itself_from_an_upgrade_that_changes_no_trade() {
    an_upgrade_that_changes_no_trade(&LAUNCHLAB);
}

#[test]
fn dlmm_comes_back_by_itself_from_an_upgrade_that_changes_no_trade() {
    an_upgrade_that_changes_no_trade(&DLMM);
}

#[test]
fn damm_v2_comes_back_by_itself_from_an_upgrade_that_changes_no_trade() {
    an_upgrade_that_changes_no_trade(&DAMM_V2);
}

#[test]
fn damm_v1_comes_back_by_itself_from_an_upgrade_that_changes_no_trade() {
    an_upgrade_that_changes_no_trade(&DAMM_V1);
}

#[test]
fn cpmm_stays_out_on_a_build_that_charges_a_little_more() {
    a_build_that_charges_a_little_more(&CPMM);
}

#[test]
fn launchlab_stays_out_on_a_build_that_prices_otherwise() {
    a_build_that_prices_otherwise(&LAUNCHLAB);
}

#[test]
fn dlmm_stays_out_on_a_build_that_prices_otherwise() {
    a_build_that_prices_otherwise(&DLMM);
}

#[test]
fn damm_v2_stays_out_on_a_build_that_prices_otherwise() {
    a_build_that_prices_otherwise(&DAMM_V2);
}

#[test]
fn dlmm_stays_out_on_a_build_that_wants_an_account_more() {
    a_build_that_wants_an_account_more(&DLMM);
}

#[test]
fn damm_v2_stays_out_on_a_build_that_wants_an_account_more() {
    a_build_that_wants_an_account_more(&DAMM_V2);
}

#[test]
fn dlmm_stays_out_on_a_dearer_build_traded_in_dust() {
    a_dearer_build_traded_so_that_it_hides(&DLMM, Hides::Dust, "dust");
}

#[test]
fn cpmm_stays_out_on_a_dearer_build_traded_ten_thousand_times_the_pool() {
    a_dearer_build_traded_so_that_it_hides(&CPMM, Hides::Flood, "flood");
}

#[test]
fn cpmm_says_that_the_node_simulates_nothing() {
    a_node_that_simulates_nothing_is_said(&CPMM);
}

#[test]
fn cpmm_stays_in_when_coins_are_given_to_its_vaults() {
    a_gift_to_a_vault_takes_no_venue_out(&CPMM);
}
