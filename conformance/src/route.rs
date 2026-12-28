//! **A route on the real programs**: what `dad_assembler::build` writes,
//! run on a bench that holds every pool of the route, the venues'
//! programs and the `swap` program, and held to what the build declared.
//!
//! - [`Market`]: several recorded cases on one bench, or a route case
//!   recorded at one slot (`cases/routes/<name>`), with the `swap`
//!   program's executable from the case that holds it alone
//!   (`swap-deploy`);
//! - [`deploy`]: the `swap` program's config, written here from the rows
//!   the public modules declare ([`Venue::row`]) and from nothing else:
//!   no config is read from a chain, and [`rows_are_public`] holds a
//!   config to that;
//! - [`Market::build`]: the routes priced on the bench, built for the
//!   bench's trader, whose accounts the request reads off the bench;
//! - [`land`]: the transaction as built, its loaded bytes declared as the
//!   build declared them, run on the bench, and held to what it declared:
//!   only the payer signs, the compute it burns is under its limit (the
//!   runtime holds that), and the bytes it loads are within what it
//!   declared, counted as the chain counts them; the runtime's own count
//!   is seen to the byte;
//! - [`with_allowance`]: the same transaction with another allowance in
//!   a `swap` instruction's claim on the payer's lamports;
//! - [`payer_across_swap`]: what the payer's lamports did across one
//!   `swap` instruction alone, the instructions before it run first: what
//!   the program sees of them, and the only place its claims hold them.
//!
//! The bench's runtime counts an account's own bytes and not the data of
//! a program behind it: a program of the upgradeable loader loads, on
//! chain, its program data account too. [`land`] adds those, at the
//! length each case recorded, to what the runtime counted. An account
//! that is not there loads nothing, on the bench as on chain.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use dad_assembler::{
    build, BuildScratch, Built, Declined, Deploy, Fact, Planned, PlannedStep, Priority, Request,
    WalletFacts,
};
use dad_search::route::Step;
use dad_token::address::INSTRUCTIONS_SYSVAR;
use dad_tx::budget::{LOADED_BYTES_HEADROOM, UNKNOWN_ACCOUNT_BYTES};
use dad_tx::message::Message;
use dad_tx::wire::Version;
use dad_venue::{Accounts, Address, Held, Instruction, Mode, Pool, Role, Venue, VenueId, Walk};
use dad_wire::admin::Params;
use dad_wire::config::{ConfigMut, ConfigView, CANONICAL_T22_DENIED, CONFIG_LEN, ROW_LEN};
use dad_wire::consts::PROGRAM_ID;
use dad_wire::encode::SwapBuilder;
use dad_wire::wire::SwapView;
use solana_account::Account as Stored;

use crate::bench::{Bench, Chain, Outcome};
use crate::case::{Case, Program};
use crate::pairs::held_of;
use crate::proof::{cases_dir, programs_dir, quote};
use crate::rpc::UPGRADEABLE_LOADER;

/// **The public modules**, each of a folder of `venues/`: the only rows a
/// config of the bench is written with.
pub fn public() -> [&'static dyn Venue; 67] {
    [
        &dad_venue_add_decimals::MODULE,
        &dad_venue_aldrin::MODULE,
        &dad_venue_archer::MODULE,
        &dad_venue_bankineco::MODULE,
        &dad_venue_bonkswap::MODULE,
        &dad_venue_boop_fun::MODULE,
        &dad_venue_byreal::MODULE,
        &dad_venue_crema::MODULE,
        &dad_venue_deriverse::MODULE,
        &dad_venue_dexlab::MODULE,
        &dad_venue_dlmm_pro::MODULE,
        &dad_venue_fluxbeam::MODULE,
        &dad_venue_gavel::MODULE,
        &dad_venue_guacswap::MODULE,
        &dad_venue_heaven::MODULE,
        &dad_venue_helium::MODULE,
        &dad_venue_huma::MODULE,
        &dad_venue_hylo_exchange::MODULE,
        &dad_venue_jup_earn::MODULE,
        &dad_venue_juplend::MODULE,
        &dad_venue_m_swap::MODULE,
        &dad_venue_manifest::MODULE,
        &dad_venue_memefun::MODULE,
        &dad_venue_metadao::MODULE,
        &dad_venue_meteora_damm_v1::MODULE,
        &dad_venue_meteora_damm_v2::MODULE,
        &dad_venue_meteora_dbc::MODULE,
        &dad_venue_meteora_dlmm::MODULE,
        &dad_venue_moonit::MODULE,
        &dad_venue_omnipair::MODULE,
        &dad_venue_openbook_v2::MODULE,
        &dad_venue_orca_v1::MODULE,
        &dad_venue_orca_v2::MODULE,
        &dad_venue_orca_whirlpool::MODULE,
        &dad_venue_pancakeswap::MODULE,
        &dad_venue_penguin::MODULE,
        &dad_venue_perena::MODULE,
        &dad_venue_pumpfun::MODULE,
        &dad_venue_pumpswap::MODULE,
        &dad_venue_raydium_clmm::MODULE,
        &dad_venue_raydium_cpmm::MODULE,
        &dad_venue_raydium_launchlab::MODULE,
        &dad_venue_raydium_v4::MODULE,
        &dad_venue_rise::MODULE,
        &dad_venue_saber::MODULE,
        &dad_venue_sanctum_infinity::MODULE,
        &dad_venue_sanctum_multi::MODULE,
        &dad_venue_sanctum_single::MODULE,
        &dad_venue_sanctum_sols::MODULE,
        &dad_venue_saros::MODULE,
        &dad_venue_saros_dlmm::MODULE,
        &dad_venue_scale_amm::MODULE,
        &dad_venue_sendfun_amm::MODULE,
        &dad_venue_sendfun_launchpad::MODULE,
        &dad_venue_solayer::MODULE,
        &dad_venue_stabble_clmm::MODULE,
        &dad_venue_stabble_stable::MODULE,
        &dad_venue_stabble_weighted::MODULE,
        &dad_venue_stableswap::MODULE,
        &dad_venue_stake_pool::MODULE,
        &dad_venue_stepn::MODULE,
        &dad_venue_token_swap::MODULE,
        &dad_venue_trends::MODULE,
        &dad_venue_vault_liquid::MODULE,
        &dad_venue_virtuals::MODULE,
        &dad_venue_voltr::MODULE,
        &dad_venue_xorca::MODULE,
    ]
}

/// The case that holds the `swap` program alone.
pub const SWAP_CASE: &str = "swap-deploy";

/// Where the route cases are: `routes/` among the cases.
pub fn routes_dir() -> PathBuf {
    cases_dir().join("routes")
}

/// **Several pools on one bench**, with the `swap` program.
pub struct Market {
    pub bench: Bench,
    /// Every case on the bench, in the order they were put there.
    pub cases: Vec<(String, Case)>,
    /// Every program the cases name, as the first case to name it does.
    pub programs: BTreeMap<Address, Program>,
    /// Lamports of rent a byte, as the first case says.
    pub rent: u64,
    /// The lengths a build is told it read of the programs' accounts
    /// ([`Request::images`]). None unless a proof writes them.
    pub images: Vec<(Address, u32)>,
}

/// Puts `case`'s programs and accounts on `bench`, but those it holds;
/// a program `DAD_CONFORMANCE_UPGRADE` names runs the build it names, as
/// on [`Bench::new`].
fn add(bench: &mut Bench, case: &Case) -> Result<(), String> {
    let programs = programs_dir();
    for (address, program) in &case.programs {
        if bench.account(address).is_none() {
            let executable = crate::prove::loaded(address, program, &programs)?;
            bench
                .svm
                .add_program_with_loader(*address, &executable, program.loader)
                .map_err(|e| format!("program {address}: {e:?}"))?;
        }
    }
    for (address, account) in &case.accounts {
        if bench.account(address).is_none() {
            let stored = Stored {
                lamports: account.lamports,
                data: account.data.clone(),
                owner: account.owner,
                executable: false,
                rent_epoch: u64::MAX,
            };
            bench
                .svm
                .set_account(*address, stored)
                .map_err(|e| format!("account {address}: {e:?}"))?;
        }
    }
    Ok(())
}

impl Market {
    /// **The cases named, on one bench**: the first's slot, clock and
    /// rent, and of every later one what the bench does not hold yet;
    /// then the `swap` program. A proof without its cases or their
    /// programs stops here, and says what is missing.
    pub fn of(names: &[&str]) -> Market {
        let found: Vec<(String, Case)> = names
            .iter()
            .chain([&SWAP_CASE])
            .map(|name| {
                let case = Case::load(&cases_dir().join(name))
                    .unwrap_or_else(|why| panic!("case {name}: {why}"));
                (name.to_string(), case)
            })
            .collect();
        Market::on(found)
    }

    /// **A route case**: pools recorded together at one slot, in
    /// `cases/routes/<name>`, and the `swap` program.
    pub fn recorded(name: &str) -> Market {
        let route = Case::load(&routes_dir().join(name))
            .unwrap_or_else(|why| panic!("route case {name}: {why}"));
        let swap = Case::load(&cases_dir().join(SWAP_CASE))
            .unwrap_or_else(|why| panic!("case {SWAP_CASE}: {why}"));
        Market::on(vec![
            (format!("routes/{name}"), route),
            (SWAP_CASE.to_string(), swap),
        ])
    }

    /// **`cases` on one bench**, the `swap` program's among them.
    pub fn on(cases: Vec<(String, Case)>) -> Market {
        let (first, case) = &cases[0];
        let mut bench =
            Bench::new(case, &programs_dir()).unwrap_or_else(|why| panic!("{first}: {why}"));
        let mut programs = BTreeMap::new();
        for (name, case) in &cases {
            add(&mut bench, case).unwrap_or_else(|why| panic!("{name}: {why}"));
            for (address, program) in &case.programs {
                programs.entry(*address).or_insert(*program);
            }
        }
        Market {
            bench,
            rent: case.rent_lamports_per_byte,
            cases,
            programs,
            images: Vec::new(),
        }
    }

    /// **Every pool of `venue` the cases hold**, opened by its module on
    /// the bench, in the order of their addresses.
    pub fn pools(&self, venue: &dyn Venue) -> Vec<Arc<dyn Pool>> {
        let mut keys: Vec<Address> = self
            .cases
            .iter()
            .flat_map(|(_, case)| &case.accounts)
            .filter(|(_, a)| venue.info().role(&a.owner, &a.data) == Some(Role::Pool))
            .map(|(key, _)| *key)
            .collect();
        keys.sort();
        keys.dedup();
        let chain = self.bench.chain();
        let held = |mint: &Address| self.bench.account(mint).is_some();
        keys.into_iter()
            .flat_map(|key| {
                let data = self.bench.account(&key).unwrap_or_default().data;
                let pairs = held_of(venue, &key, &data, held);
                pairs.into_iter().map(move |pair| (key, pair))
            })
            .map(|(key, candidate)| {
                venue
                    .open(&candidate, &chain)
                    .or_else(|refusal| {
                        // A pool the venue finds from its coin's mint.
                        self.mints()
                            .flat_map(|mint| venue.derive(&mint))
                            .find(|found| found.pool == key)
                            .map_or(Err(refusal), |found| venue.open(&found, &chain))
                    })
                    .unwrap_or_else(|why| panic!("{key}: {why:?}"))
            })
            .collect()
    }

    /// The accounts of the cases a token program owns: every mint among
    /// them.
    fn mints(&self) -> impl Iterator<Item = Address> + '_ {
        self.cases
            .iter()
            .flat_map(|(_, case)| &case.accounts)
            .filter(|(_, a)| dad_token::address::is_token_program(&a.owner))
            .map(|(key, _)| *key)
    }

    /// The one pool of `venue` the cases hold.
    pub fn pool(&self, venue: &dyn Venue) -> Arc<dyn Pool> {
        let mut pools = self.pools(venue);
        assert_eq!(pools.len(), 1, "one pool of {}", venue.info().name);
        pools.remove(0)
    }

    /// **The `swap` program as the case that holds it names it.**
    pub fn swap_program(&self) -> Program {
        self.programs
            .get(&Address::new_from_array(PROGRAM_ID))
            .copied()
            .expect("the swap program is on the bench")
    }

    /// **A deploy of the `swap` program with a row for each of `venues`**
    /// ([`deploy`]).
    pub fn deploy(&mut self, venues: &[&dyn Venue]) -> Deploy {
        let program = self.swap_program();
        deploy(&mut self.bench, venues, &program)
    }

    /// **`routes` built for the bench's trader**, who pays, as `ask`
    /// says, with the legs reading `accounts` (the bench's chain, or less
    /// of it) and the request knowing of the wallet what the bench holds:
    /// the form the bench runs, version 0 with its compute limit as an
    /// instruction.
    ///
    /// The same routes are built first as the service sends them: version
    /// 1, its budget in its header, its bytes written for the bench's
    /// blockhash and held to that version's limit. A route that does not
    /// fit is declined as the service declines it. The bench's form is
    /// held to carry the same instructions after its compute budget's,
    /// and to declare the same budgets.
    pub fn build(
        &self,
        deploy: &Deploy,
        routes: &[RouteOf<'_>],
        ask: &Ask,
        accounts: &dyn Accounts,
    ) -> Result<Built, Declined> {
        let blockhash = self.bench.svm.latest_blockhash().to_bytes();
        let sent = self.build_as(deploy, routes, ask, accounts, Version::V1, Some(blockhash))?;
        let bytes = sent
            .transaction
            .as_ref()
            .map_or(usize::MAX, |transaction| transaction.len());
        assert!(
            bytes <= Version::V1.limit(),
            "the service's transaction is {bytes} bytes, past {}",
            Version::V1.limit()
        );
        let run = self.build_as(deploy, routes, ask, accounts, Version::V0, None)?;
        assert_eq!(
            run.instructions[after_budget(&run.instructions)..],
            sent.instructions[..],
            "the bench runs the service's instructions"
        );
        // The bench's form names the compute budget program, which a
        // version 1 message does not: it loads that program's account more.
        let budget_program = dad_tx::budget::image(&dad_token::address::COMPUTE_BUDGET_PROGRAM)
            .expect("the compute budget program's image")
            .loaded_bytes();
        assert_eq!(
            (
                run.compute_units,
                run.loaded_bytes,
                run.min_return,
                run.max_amount_in
            ),
            (
                sent.compute_units,
                sent.loaded_bytes + budget_program,
                sent.min_return,
                sent.max_amount_in
            ),
            "the bench's form declares what the service's does"
        );
        Ok(run)
    }

    /// **`routes` built in `version`**, with its bytes written where a
    /// blockhash is given ([`Market::build`] for the rest).
    pub fn build_as(
        &self,
        deploy: &Deploy,
        routes: &[RouteOf<'_>],
        ask: &Ask,
        accounts: &dyn Accounts,
        version: Version,
        blockhash: Option<[u8; 32]>,
    ) -> Result<Built, Declined> {
        let facts = ReadNow(self.bench.chain());
        let clock = self.bench.clock();
        let planned: Vec<Vec<PlannedStep<'_>>> = routes
            .iter()
            .map(|(steps, _)| {
                steps
                    .iter()
                    .map(|(pool, step)| PlannedStep {
                        pool: *pool,
                        accounts,
                        step,
                    })
                    .collect()
            })
            .collect();
        let planned: Vec<Planned<'_>> = planned
            .iter()
            .zip(routes)
            .map(|(steps, (_, share_bps))| Planned {
                steps,
                share_bps: *share_bps,
            })
            .collect();
        let req = Request {
            trader: self.bench.trader,
            recipient: self.bench.trader,
            payer: self.bench.payer,
            mode: ask.mode,
            slippage_bps: ask.slippage_bps,
            min_profit: None,
            fee: None,
            tip: None,
            priority: Priority::None,
            wrap_sol: ask.wrap_sol,
            version,
            deploy,
            images: &self.images,
            blockhash,
            wallet: &facts,
            clock: &clock,
            rent: self.rent,
        };
        build(&planned, &req, &mut BuildScratch::new())
    }
}

/// **A route to build**: its steps, each on its pool, and the share of
/// the input it takes (10,000 alone).
pub type RouteOf<'a> = (&'a [(&'a dyn Pool, Step)], u16);

/// **What a route is built with**, of what a request says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ask {
    pub mode: Mode,
    pub slippage_bps: u32,
    pub wrap_sol: bool,
}

impl Ask {
    /// Exact-in, no slippage, native SOL wrapped and unwrapped.
    pub const EXACT_IN: Ask = Ask {
        mode: Mode::ExactIn,
        slippage_bps: 0,
        wrap_sol: true,
    };
}

/// **What the request knows of the wallet**: read off the bench, the whole
/// chain of the proof, in this request. An account it holds is there, any
/// other is not.
pub struct ReadNow<'a>(pub Chain<'a>);

impl WalletFacts for ReadNow<'_> {
    fn fact(&self, account: &Address) -> Fact {
        match self.0.get(account) {
            Held::Present(_) => Fact::Exists,
            Held::Absent | Held::NotHeld => Fact::Absent,
        }
    }
}

/// **A step priced on the bench**: `amount` of `input` in, or of the
/// other mint out, on the widest walk.
pub fn step(bench: &Bench, pool: &dyn Pool, input: Address, amount: u64, mode: Mode) -> Step {
    let output = pool
        .pair()
        .other(&input)
        .unwrap_or_else(|| panic!("{} does not trade {input}", pool.key()))
        .mint;
    let quoted = quote(bench, pool, &input, amount, mode, Walk::WIDEST)
        .unwrap_or_else(|why| panic!("{}: {amount} of {input}: {why:?}", pool.key()));
    let (amount_in, amount_out) = match mode {
        Mode::ExactIn => (amount, quoted.amount),
        Mode::ExactOut => (quoted.amount, amount),
    };
    Step {
        pool: pool.key(),
        input,
        output,
        amount_in,
        amount_out,
        fee_amount: quoted.fee_amount,
        fee_mint: quoted.fee_mint,
        walk: Walk::WIDEST,
        walk_steps: quoted.walk_steps,
        ..Step::default()
    }
}

/// **An exact-in chain priced on the bench**: `amount` of `input` into
/// the first pool, each later pool fed what the one before it pays.
pub fn chain(bench: &Bench, pools: &[&dyn Pool], input: Address, amount: u64) -> Vec<Step> {
    let (mut input, mut amount) = (input, amount);
    pools
        .iter()
        .map(|pool| {
            let priced = step(bench, *pool, input, amount, Mode::ExactIn);
            (input, amount) = (priced.output, priced.amount_out);
            priced
        })
        .collect()
}

/// **The `swap` program's config**: rows for `venues` in that order, each
/// as its module declares it ([`Venue::row`]), and the program's
/// parameters as an admin of its own deploy writes them. What it writes
/// is held to [`rows_are_public`]: a venue of no public module has no row
/// here. It is put on `bench` at the program's config address. Nothing
/// of it is read from a chain: the deploy is the one anyone makes of the
/// same build.
pub fn deploy(bench: &mut Bench, venues: &[&dyn Venue], program: &Program) -> Deploy {
    let (config, bump) = dad_wire::pda::config_pda(&PROGRAM_ID);
    let mut data = vec![0u8; CONFIG_LEN];
    let mut written = ConfigMut::new(&mut data).expect("a config's length");
    written.init(&[0xad; 32], bump);
    written.set_params(&Params {
        fee_authority: [0xad; 32],
        max_fee_bps: 1_000,
        max_slack_bps: 10_000,
        flags: 0,
        t22_denied_ext: CANONICAL_T22_DENIED,
    });
    for (slot, venue) in venues.iter().enumerate() {
        let row = venue
            .row()
            .of(venue.info())
            .unwrap_or_else(|why| panic!("{}: {why}", venue.info().name));
        assert!(written.set_row(slot, &row.encode()), "slot {slot}");
    }
    written.set_n_slots(u16::try_from(venues.len()).expect("a few venues"));
    // What is written is public rows only, whoever asks.
    rows_are_public(&data).unwrap_or_else(|why| panic!("{why}"));
    let address = Address::new_from_array(config);
    let lamports = bench.svm.minimum_balance_for_rent_exemption(CONFIG_LEN);
    bench
        .svm
        .set_account(
            address,
            Stored {
                lamports,
                data: data.clone(),
                owner: Address::new_from_array(PROGRAM_ID),
                executable: false,
                rent_epoch: u64::MAX,
            },
        )
        .expect("the config is put on the bench");
    Deploy {
        program: Address::new_from_array(PROGRAM_ID),
        config: address,
        config_data: data,
        program_bytes: program.image,
    }
}

/// **Whether every row of `config` is a public module's**, to the byte,
/// as that module declares it: the venues the rows are of, in the order
/// of their slots. A row of any other program, or a public venue's row
/// written otherwise than its module declares it, is an error that says
/// which slot.
pub fn rows_are_public(config: &[u8]) -> Result<Vec<VenueId>, String> {
    let view = ConfigView::new(config).ok_or("not a config")?;
    let declared: Vec<(VenueId, [u8; ROW_LEN])> = public()
        .iter()
        .map(|venue| {
            let row = venue
                .row()
                .of(venue.info())
                .map_err(|why| why.to_string())?;
            Ok((venue.info().id, row.encode()))
        })
        .collect::<Result<_, String>>()?;
    (0..usize::from(view.n_slots()))
        .map(|slot| {
            let row = view.row(slot).ok_or(format!("slot {slot}: no row"))?;
            let bytes: [u8; ROW_LEN] = *row.bytes();
            declared
                .iter()
                .find(|(_, public)| *public == bytes)
                .map(|(id, _)| *id)
                .ok_or_else(|| {
                    format!(
                        "slot {slot}: a row of {} that no public module declares",
                        Address::new_from_array(bytes[..32].try_into().unwrap())
                    )
                })
        })
        .collect()
}

/// **What a transaction loads**, in bytes: what it declared, what the
/// bench's runtime counted, and what the chain counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Loaded {
    /// What the build declared ([`Built::loaded_bytes`]).
    pub declared: u32,
    /// What the bench's runtime counted, seen to the byte: the
    /// transaction lands with this as its limit and is refused with one
    /// byte less.
    pub runtime: u32,
    /// The runtime's count, with the program data the chain loads behind
    /// each program of the upgradeable loader the message names, at the
    /// length its case recorded. An account the message names that is
    /// not there loads nothing, as the chain's loader counts it.
    pub chain: u32,
    /// The accounts the message names that are not there when it loads:
    /// what it creates, and what a venue names and finds missing.
    pub missing: u32,
}

/// **A route that landed**: what the transaction did, and what it
/// loaded.
#[derive(Debug, Clone)]
pub struct Landed {
    pub outcome: Outcome,
    pub loaded: Loaded,
}

/// Where a transaction's compute budget instructions end: they lead it.
fn after_budget(instructions: &[Instruction]) -> usize {
    instructions
        .iter()
        .take_while(|ix| ix.program_id == dad_token::address::COMPUTE_BUDGET_PROGRAM)
        .count()
}

/// `instructions` with the loaded bytes declared as `bytes`, after the
/// compute budget's own.
pub fn with_loaded_limit(instructions: &[Instruction], bytes: u32) -> Vec<Instruction> {
    let mut sent = instructions.to_vec();
    sent.insert(
        after_budget(instructions),
        dad_tx::ix::loaded_accounts_data_size_limit(bytes),
    );
    sent
}

/// **What the bench's runtime counts `instructions` loading**, as it
/// counts it: 64 bytes and its data for each account the message names
/// that is there, none for one that is not, none for the instructions
/// sysvar. And what the chain adds: the program data behind each program
/// of the upgradeable loader; an account that is not there loads nothing
/// there either. Last, how many of the accounts named are not there.
pub fn counted(market: &Market, instructions: &[Instruction]) -> Result<(u32, u32, u32), String> {
    let message = Message::compile(&market.bench.payer, instructions).map_err(|e| e.to_string())?;
    let (mut runtime, mut chain, mut missing) = (0u64, 0u64, 0u32);
    for key in &message.keys {
        if *key == INSTRUCTIONS_SYSVAR {
            continue;
        }
        match market.bench.account(key) {
            Some(account) => {
                runtime += 64 + account.data.len() as u64;
                if account.owner == UPGRADEABLE_LOADER && account.executable {
                    let program = market
                        .programs
                        .get(key)
                        .ok_or_else(|| format!("{key}: a program no case names"))?;
                    chain += 64 + u64::from(program.image);
                }
            }
            None => missing += 1,
        }
    }
    let runtime = u32::try_from(runtime).map_err(|_| "past a u32")?;
    let chain = u32::try_from(u64::from(runtime) + chain).map_err(|_| "past a u32")?;
    Ok((runtime, chain, missing))
}

/// Whether `why` is the runtime refusing a transaction for the bytes it
/// loads.
pub fn is_over_its_loaded_bytes(why: &str) -> bool {
    why.starts_with("MaxLoadedAccountsDataSizeExceeded")
}

/// **Runs `built` on a copy of the market's bench, as built**, with the
/// loaded bytes it declared, and holds it to what it declared:
///
/// - it lands, and only the payer signs;
/// - it burns no more compute than its limit: the runtime meters it;
/// - the bytes it loads, counted as the chain counts them, are within
///   what it declared before the headroom over its count
///   ([`LOADED_BYTES_HEADROOM`]): the count alone covers the chain's.
///   And to the byte: the count is the chain's, but for each account
///   that is not there, which loads nothing and which the count takes
///   at 64 bytes and [`UNKNOWN_ACCOUNT_BYTES`] of data, as it takes any
///   account it does not hold;
/// - the runtime's own count is the bytes it loads, to the byte: the
///   transaction lands with that as its limit and is refused with one
///   byte less.
///
/// `instructions` are the transaction's, `built.instructions` or the same
/// changed by a proof.
pub fn land(
    market: &Market,
    built: &Built,
    instructions: &[Instruction],
) -> Result<Landed, String> {
    let (runtime, chain, missing) = counted(market, instructions)?;
    let loaded = Loaded {
        declared: built.loaded_bytes,
        runtime,
        chain,
        missing,
    };
    let mut bench = market.bench.clone();
    let outcome = bench.send(&with_loaded_limit(instructions, built.loaded_bytes))?;
    if outcome.signers != [market.bench.payer] {
        return Err(format!("signed by {:?}", outcome.signers));
    }
    let counted_at = built.loaded_bytes.saturating_sub(LOADED_BYTES_HEADROOM);
    if chain > counted_at {
        return Err(format!(
            "loads {chain} bytes as the chain counts them, declared {} ({counted_at} before the \
             headroom)",
            built.loaded_bytes
        ));
    }
    // To the byte: what the count says of an account nobody holds, 64
    // bytes and a kilobyte of data, is all it says over the chain's, where
    // such an account loads nothing.
    let over = u64::from(missing)
        * u64::from(dad_venue::Image::LOADED_ACCOUNT_BASE + UNKNOWN_ACCOUNT_BYTES);
    if u64::from(counted_at) != u64::from(chain) + over {
        return Err(format!(
            "declared {counted_at} before the headroom, where the chain counts {chain} and \
             {missing} accounts are not there"
        ));
    }
    market
        .bench
        .clone()
        .send(&with_loaded_limit(instructions, runtime))
        .map_err(|why| format!("refused at the runtime's own count, {runtime}: {why}"))?;
    match market
        .bench
        .clone()
        .send(&with_loaded_limit(instructions, runtime - 1))
    {
        Err(why) if is_over_its_loaded_bytes(&why) => {}
        Err(why) => {
            return Err(format!(
                "one byte under its count: refused otherwise: {why}"
            ))
        }
        Ok(_) => {
            return Err(format!(
                "lands one byte under the runtime's count, {runtime}"
            ))
        }
    }
    Ok(Landed { outcome, loaded })
}

/// **`built`'s instructions with `allowance` in place of the allowance in
/// its `swap` instruction `nth`**: the claim on the payer's lamports, the
/// rent the venues may take in their calls. `None` where that
/// instruction carries no such claim.
pub fn with_allowance(built: &Built, nth: usize, allowance: u64) -> Option<Vec<Instruction>> {
    let at = usize::from(*built.swaps.get(nth)?);
    let swap = &built.instructions[at];
    let view = SwapView::parse(&swap.data, swap.accounts.len()).ok()?;
    let mut builder = SwapBuilder::from_view(&view);
    let claim = builder
        .claims
        .iter_mut()
        .find(|claim| claim.acct_ix == 0 && claim.hi == i64::MAX && claim.lo <= 0)?;
    claim.lo = -i64::try_from(allowance).ok()?;
    let data = builder.try_build(swap.accounts.len()).ok()?;
    let mut instructions = built.instructions.clone();
    instructions[at].data = data;
    Some(instructions)
}

/// **The allowance a `swap` instruction carries**: the most of the
/// payer's lamports its claim lets the venues take. `None` where it has
/// no such claim.
pub fn allowance_of(built: &Built, nth: usize) -> Option<u64> {
    let swap = &built.instructions[usize::from(*built.swaps.get(nth)?)];
    let view = SwapView::parse(&swap.data, swap.accounts.len()).ok()?;
    view.claims()
        .find(|claim| claim.acct_ix == 0 && claim.hi == i64::MAX && claim.lo <= 0)
        .map(|claim| claim.lo.unsigned_abs())
}

/// **The floor a `swap` instruction holds its destination to**: the
/// least its claim on the route's output account lets that account gain.
/// Where that account is the payer's own lamports (a route that ends in
/// native SOL), the floor is the least return less the allowance (the
/// rent the venues take inside the instruction), the payer having one
/// change of lamports. `None` where the instruction has no such claim.
pub fn floor_of(built: &Built, nth: usize) -> Option<u64> {
    let swap = &built.instructions[usize::from(*built.swaps.get(nth)?)];
    let view = SwapView::parse(&swap.data, swap.accounts.len()).ok()?;
    view.claims()
        .find(|claim| claim.lo > 0 && claim.hi == i64::MAX)
        .map(|claim| claim.lo.unsigned_abs())
}

/// **What the payer's lamports did across the `nth` `swap` instruction of
/// `built` alone**, beside the fee: on a copy of the bench, every
/// instruction of `built` before it is sent first, and then the swap,
/// after the compute budget's instructions. What a leg's `before` pays
/// is in the first transaction and not here; what the venues' calls take
/// inside the swap is. The fee of the second transaction is given back.
pub fn payer_across_swap(market: &Market, built: &Built, nth: usize) -> Result<i128, String> {
    let at = usize::from(
        *built
            .swaps
            .get(nth)
            .ok_or_else(|| format!("no swap instruction {nth}"))?,
    );
    let mut bench = market.bench.clone();
    bench
        .send(&built.instructions[..at])
        .map_err(|why| format!("what runs before the swap: {why}"))?;
    let budget = after_budget(&built.instructions);
    let mut alone = built.instructions[..budget].to_vec();
    alone.push(built.instructions[at].clone());
    let outcome = bench
        .send(&alone)
        .map_err(|why| format!("the swap alone: {why}"))?;
    Ok(outcome.lamport_delta(&market.bench.payer) + i128::from(outcome.fee))
}

/// **The box a `swap` instruction holds its source to**: how far the
/// account the route is fed from may fall, and rise, across it. `None`
/// where the instruction has no such claim.
pub fn source_box_of(built: &Built, nth: usize) -> Option<(i64, i64)> {
    let swap = &built.instructions[usize::from(*built.swaps.get(nth)?)];
    let view = SwapView::parse(&swap.data, swap.accounts.len()).ok()?;
    view.claims()
        .find(|claim| claim.lo < 0 && claim.hi <= 0)
        .map(|claim| (claim.lo, claim.hi))
}

/// **What a `swap` instruction burnt itself**, from the runtime's lines:
/// what its program logged it consumed, less what each program it called
/// logged it consumed (the venues' calls, which the legs declare). A
/// program it called that logs no units (one of the runtime's own) is
/// counted as the swap's. The `nth` instruction of `program`; `None`
/// where it logged no units.
pub fn own_burn(logs: &[String], program: &Address, nth: usize) -> Option<u64> {
    let invoke = format!("Program {program} invoke [1]");
    let at = logs
        .iter()
        .enumerate()
        .filter(|(_, line)| **line == invoke)
        .nth(nth)?
        .0;
    let mut frames: Vec<Option<u64>> = vec![None];
    let mut children = 0u64;
    for line in &logs[at + 1..] {
        let Some(rest) = line.strip_prefix("Program ") else {
            continue;
        };
        if rest.contains(" invoke [") {
            frames.push(None);
        } else if let Some((_, after)) = rest.split_once(" consumed ") {
            if let Some(top) = frames.last_mut() {
                *top = after
                    .split_once(' ')
                    .and_then(|(units, _)| units.parse().ok());
            }
        } else if rest.ends_with(" success") || rest.contains(" failed: ") {
            let units = frames.pop()?;
            match frames.len() {
                0 => return units.map(|own| own.saturating_sub(children)),
                1 => children += units.unwrap_or(0),
                _ => {}
            }
        }
    }
    None
}

/// **What the build declares for its `swap` instruction `nth` itself**,
/// on the bench's accounts: the model its compute limit counts it at,
/// with the guard's reading of the instructions after it.
pub fn declared_envelope(bench: &Bench, built: &Built, nth: usize) -> u64 {
    let at = usize::from(built.swaps[nth]);
    let swap = &built.instructions[at];
    let chain = bench.chain();
    u64::from(dad_assembler::envelope_units(
        swap,
        built.instructions.len() - at - 1,
        &|key| match chain.get(key) {
            Held::Present(account) => Some(account.data.len()),
            Held::Absent | Held::NotHeld => None,
        },
        &|mint| match chain.get(mint) {
            Held::Present(account) => {
                Some((account.owner, dad_wire::budget::tlv_entries(&account.data)))
            }
            Held::Absent | Held::NotHeld => None,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_swaps_own_burn_is_read_off_its_lines_the_nth_of_them() {
        let swap = Address::new_from_array(PROGRAM_ID);
        let run = |own: u64, called: u64| {
            [
                format!("Program {swap} invoke [1]"),
                "Program 11111111111111111111111111111111 invoke [2]".to_string(),
                "Program 11111111111111111111111111111111 success".to_string(),
                "Program LBUZKhRxPF3XUpBCjp4YzTKgLccjZhTSDM9YuVaPwxo invoke [2]".to_string(),
                format!(
                    "Program LBUZKhRxPF3XUpBCjp4YzTKgLccjZhTSDM9YuVaPwxo consumed {called} of \
                     100000 compute units"
                ),
                "Program LBUZKhRxPF3XUpBCjp4YzTKgLccjZhTSDM9YuVaPwxo success".to_string(),
                format!("Program {swap} consumed {own} of 200000 compute units"),
                format!("Program {swap} success"),
            ]
        };
        let lines: Vec<String> = run(42_000, 30_000)
            .into_iter()
            .chain(run(50_000, 45_000))
            .collect();
        assert_eq!(own_burn(&lines, &swap, 0), Some(12_000));
        assert_eq!(own_burn(&lines, &swap, 1), Some(5_000));
        assert_eq!(own_burn(&lines, &swap, 2), None);
        assert_eq!(own_burn(&lines[..2], &swap, 0), None);
    }

    #[test]
    fn the_public_modules_are_each_once() {
        let mut ids: Vec<u16> = public().iter().map(|venue| venue.info().id.0).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), public().len());
    }
}
