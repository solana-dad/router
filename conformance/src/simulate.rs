//! **The builder's whole transaction on a node**: routes built by
//! `dad_assembler::build` from saved pool frames or accounts read off the
//! chain, for a real wallet, and passed to a node's `simulateTransaction`: no signature
//! checked, its blockhash replaced, nothing sent.
//!
//! What the bench cannot see, a node does: the bytes a transaction loads
//! counted as the chain counts them (a program's data account among
//! them), the compute it burns on a validator, a version 1 transaction
//! longer than a packet, the wrap and unwrap of native SOL around a leg,
//! a leg inside the `swap` program of the deploy on chain, with its
//! config's rows.
//!
//! Each route is simulated three times: as built, the version 1 the service
//! sends; then with its loaded-bytes limit at what the node counted
//! (it runs) and one byte under it (the node refuses it,
//! `MaxLoadedAccountsDataSizeExceeded`). Each pool is opened from its
//! frame where supplied, or by its account otherwise. Supporting accounts
//! are read from the node until one pass needs nothing more.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use dad_assembler::{
    build, BuildScratch, Built, Declined, Deploy, Fact, Planned, PlannedStep, Priority, Request,
    WalletFacts,
};
use dad_frame::{Exact, Frame, Frames, Kind, Pos};
use dad_search::route::Step;
use dad_token::address::{CLOCK_SYSVAR, RENT_SYSVAR};
use dad_tx::wire::{self as tx_wire, Version};
use dad_venue::{
    Account, Accounts, Address, Candidate, Clock, Decline, Held, Mode, Pool, Query, Refusal, Role,
    Venue, Walk,
};
use dad_venue_pumpfun::{frame::PumpFunFrame, Curve};
use dad_wire::consts::PROGRAM_ID;
use serde_json::{json, Value};

use crate::route::public;
use crate::rpc::{Fetched, Rpc, ACCOUNTS_A_REQUEST, UPGRADEABLE_LOADER};

/// The most passes over the chain before a route is given up.
const PASSES: usize = 32;

/// **A route to simulate**: its pools in order, fed `amount` atoms of
/// `input`; native SOL is wrapped first and unwrapped last. With routes
/// in `also`, a split: `amount` divided evenly among them all, the first
/// taking what the division leaves over.
#[derive(Debug, Clone)]
pub struct Scenario {
    pub pools: Vec<Address>,
    pub amount: u64,
    pub input: Address,
    pub also: Vec<Vec<Address>>,
    /// Each route's atoms, where they are not an even division.
    pub shares: Vec<u64>,
}

impl Scenario {
    /// Every route, the first one first.
    fn routes(&self) -> impl Iterator<Item = &Vec<Address>> {
        std::iter::once(&self.pools).chain(&self.also)
    }
}

/// Pools opened from one saved notification, indexed by pool address.
/// The tool is not a feed follower: each swap must carry its own state,
/// closure and fees. No account is consulted while opening it.
#[derive(Default)]
pub struct FramePools(BTreeMap<Address, (Arc<dyn Pool>, Pos)>);

impl FramePools {
    /// Read a v2 `{"frames":[...]}` payload. Only Pump.fun implements a
    /// frame opener in the venue modules today.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let saved: Frames = serde_json::from_str(text).map_err(|why| why.to_string())?;
        let mut pools = BTreeMap::new();
        for frame in saved.frames {
            let Frame::Pool(frame) = frame else {
                return Err(
                    "expected a saved notification of pool swaps, not control frames".into(),
                );
            };
            let frame = frame
                .typed::<PumpFunFrame>()
                .map_err(|why| why.to_string())?;
            let key: Address = frame
                .pool
                .parse()
                .map_err(|_| format!("{}: not an address", frame.pool))?;
            if frame.kind != Kind::Swap || frame.exact != Exact::Yes {
                return Err(format!("{key}: not an exact swap frame"));
            }
            let closure = frame.closure.ok_or_else(|| format!("{key}: no closure"))?;
            let hash = closure
                .hash(&frame.pool)
                .map_err(|why| format!("{key}: {why:?}"))?;
            if frame.closure_hash.as_deref() != Some(&hash) {
                return Err(format!("{key}: closure hash mismatch"));
            }
            let state = frame.state.ok_or_else(|| format!("{key}: no state"))?;
            let rate = frame
                .fees
                .and_then(|fees| fees.creator_rate())
                .ok_or_else(|| format!("{key}: no creator rate in the frame"))?;
            let curve = Curve::from_frame(key, &closure, &state, rate)
                .map_err(|why| format!("{key}: {why}"))?;
            if pools
                .insert(key, (Arc::new(curve) as Arc<dyn Pool>, frame.pos))
                .is_some()
            {
                return Err(format!("{key}: more than one frame"));
            }
        }
        if pools.is_empty() {
            return Err("no pool frames".into());
        }
        Ok(Self(pools))
    }
}

/// What the node said of one transaction.
#[derive(Debug, Clone, Default)]
pub struct Simulated {
    pub slot: u64,
    pub err: Option<Value>,
    pub units: Option<u64>,
    pub loaded: Option<u64>,
    pub logs: Vec<String>,
}

/// **What one route did on the node**, beside what its build declared.
#[derive(Debug, Clone)]
pub struct Report {
    pub venues: Vec<&'static str>,
    pub frames: Vec<(Address, Pos)>,
    pub slot: u64,
    pub form: String,
    pub bytes: usize,
    pub declared_units: u32,
    pub declared_loaded: u32,
    pub amount_out: u64,
    /// Every account the transaction's instructions ask to sign, the
    /// wallet first. The node is asked without checking signatures (it
    /// holds no key of the wallet's): a build that names any signer but
    /// the wallet could never be sent, whatever the simulation says.
    pub signers: Vec<Address>,
    pub as_built: Simulated,
    /// At the node's count, and one byte under it.
    pub tight: Option<Simulated>,
    pub short: Option<Simulated>,
}

/// The accounts read off the chain: present, absent, or not read.
#[derive(Default)]
struct Read {
    accounts: BTreeMap<Address, Option<Fetched>>,
    slot: u64,
}

impl Accounts for Read {
    fn get(&self, key: &Address) -> Held {
        match self.accounts.get(key) {
            Some(Some(a)) => Held::Present(Account {
                data: Arc::from(a.data.as_slice()),
                owner: a.owner,
                lamports: a.lamports,
            }),
            Some(None) => Held::Absent,
            None => Held::NotHeld,
        }
    }
}

/// What the build asks of the wallet, answered from what was read, and
/// every address it asked that was not.
struct Facts<'a> {
    read: &'a Read,
    asked: RefCell<BTreeSet<Address>>,
}

impl WalletFacts for Facts<'_> {
    fn fact(&self, account: &Address) -> Fact {
        match self.read.accounts.get(account) {
            Some(Some(_)) => Fact::Exists,
            Some(None) => Fact::Absent,
            None => {
                self.asked.borrow_mut().insert(*account);
                Fact::NotKnown
            }
        }
    }
}

impl Read {
    /// Every key held read again, and `more` with them, in requests of a
    /// hundred: the slot is the last answer's.
    fn again(&mut self, rpc: &Rpc, more: &BTreeSet<Address>) -> Result<(), String> {
        let keys: Vec<Address> = self.accounts.keys().chain(more).copied().collect();
        let mut keys: Vec<Address> = keys
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        keys.sort();
        for chunk in keys.chunks(ACCOUNTS_A_REQUEST) {
            let (slot, found) = rpc.accounts(chunk)?;
            self.slot = slot;
            for (key, account) in chunk.iter().zip(found) {
                self.accounts.insert(*key, account);
            }
        }
        Ok(())
    }

    fn clock(&self) -> Result<Clock, String> {
        let data = match self.accounts.get(&CLOCK_SYSVAR) {
            Some(Some(a)) if a.data.len() >= 40 => &a.data,
            _ => return Err("the clock was not read".into()),
        };
        let word = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
        Ok(Clock {
            slot: word(0),
            epoch: word(16),
            unix_timestamp: word(32) as i64,
        })
    }

    fn rent(&self) -> Result<u64, String> {
        match self.accounts.get(&RENT_SYSVAR) {
            Some(Some(a)) if a.data.len() >= 16 && a.data[8..16] == 1f64.to_le_bytes() => {
                Ok(u64::from_le_bytes(a.data[..8].try_into().unwrap()))
            }
            _ => Err("the rent was not read, or has a threshold other than one".into()),
        }
    }

    /// The deploy on chain: the config's bytes and the length of the
    /// program's data account.
    fn deploy(&self) -> Result<Deploy, String> {
        let program = Address::new_from_array(PROGRAM_ID);
        let config = Address::new_from_array(dad_wire::pda::config_pda(&PROGRAM_ID).0);
        let config_data = match self.accounts.get(&config) {
            Some(Some(a)) => a.data.clone(),
            _ => return Err(format!("the config {config} was not read")),
        };
        let program_bytes = match self.accounts.get(&data_account(self, &program)?) {
            Some(Some(a)) => u32::try_from(a.data.len()).map_err(|e| e.to_string())?,
            _ => return Err("the swap program's data was not read".into()),
        };
        Ok(Deploy {
            program,
            config,
            config_data,
            program_bytes,
        })
    }
}

/// The data account of an upgradeable program, as its account names it.
fn data_account(read: &Read, program: &Address) -> Result<Address, String> {
    match read.accounts.get(program) {
        Some(Some(a)) if a.owner == UPGRADEABLE_LOADER && a.data.len() >= 36 => {
            Ok(Address::new_from_array(a.data[4..36].try_into().unwrap()))
        }
        _ => Err(format!("{program} was not read as an upgradeable program")),
    }
}

/// The venue whose pool `key`'s account is.
fn venue_of(read: &Read, key: &Address) -> Option<&'static dyn Venue> {
    let Some(Some(a)) = read.accounts.get(key) else {
        return None;
    };
    public()
        .into_iter()
        .find(|v| v.info().role(&a.owner, &a.data) == Some(Role::Pool))
}

fn case_read(case: &crate::case::Case) -> Read {
    Read {
        accounts: case
            .accounts
            .iter()
            .map(|(key, a)| {
                let fetched = Fetched {
                    owner: a.owner,
                    lamports: a.lamports,
                    executable: false,
                    data: a.data.clone(),
                };
                (*key, Some(fetched))
            })
            .collect(),
        slot: 0,
    }
}

/// **The pools a recorded case holds**, each with its venue's name: what
/// a route of the tool names.
pub fn pools_of(case: &crate::case::Case) -> Vec<(Address, &'static str)> {
    let read = case_read(case);
    case.accounts
        .keys()
        .filter_map(|key| venue_of(&read, key).map(|v| (*key, v.info().name)))
        .collect()
}

/// One pass: the route built, or the addresses it lacks.
enum Pass {
    Built(Box<Built>, Vec<&'static str>),
    Lacks(BTreeSet<Address>),
}

fn pass(
    read: &Read,
    scenario: &Scenario,
    frames: &FramePools,
    wallet: &Address,
    version: Version,
    blockhash: [u8; 32],
) -> Result<Pass, String> {
    let mut lacks = BTreeSet::new();
    let clock = read.clock()?;
    let deploy = read.deploy()?;
    let routes: Vec<&Vec<Address>> = scenario.routes().collect();
    let parts = routes.len() as u64;
    let mut all_pools: Vec<Vec<Arc<dyn Pool>>> = Vec::new();
    let mut venues = Vec::new();
    for keys in &routes {
        let mut pools: Vec<Arc<dyn Pool>> = Vec::new();
        for key in keys.iter() {
            if let Some((curve, _)) = frames.0.get(key) {
                pools.push(Arc::clone(curve));
                venues.push(dad_venue_pumpfun::MODULE.info().name);
                continue;
            }
            let (venue, candidate) = match venue_of(read, key) {
                Some(venue) => (venue, Candidate::account(*key)),
                // A curve, named by its coin's mint.
                None => {
                    let found = public().into_iter().find_map(|v| {
                        let c = v.derive(key).into_iter().next()?;
                        match read.accounts.get(&c.pool) {
                            Some(Some(_)) => Some((v, c)),
                            Some(None) => None,
                            None => {
                                lacks.insert(c.pool);
                                None
                            }
                        }
                    });
                    match found {
                        Some(found) => found,
                        None if !lacks.is_empty() => return Ok(Pass::Lacks(lacks)),
                        None => return Err(format!("{key}: no public venue's pool or curve")),
                    }
                }
            };
            match venue.open(&candidate, read) {
                Ok(pool) => pools.push(pool),
                Err(Refusal::NotHeld(k)) => {
                    lacks.insert(k);
                }
                Err(why) => return Err(format!("{key}: {why}")),
            }
            venues.push(venue.info().name);
        }
        all_pools.push(pools);
    }
    if !lacks.is_empty() {
        return Ok(Pass::Lacks(lacks));
    }
    let mut all_steps: Vec<Vec<Step>> = Vec::new();
    for (n, pools) in all_pools.iter().enumerate() {
        let share = match scenario.shares.get(n) {
            Some(&share) => share,
            None => scenario.amount / parts + if n == 0 { scenario.amount % parts } else { 0 },
        };
        let (mut input, mut amount) = (scenario.input, share);
        let mut steps = Vec::new();
        for pool in pools {
            let output = pool
                .pair()
                .other(&input)
                .ok_or_else(|| format!("{} does not trade {input}", pool.key()))?
                .mint;
            let quoted = pool.quote(&Query {
                accounts: read,
                clock: &clock,
                input,
                amount,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            });
            let quoted = match quoted {
                Ok(q) => q,
                Err(Refusal::NotHeld(k)) => {
                    lacks.insert(k);
                    lacks.extend(pool.reads(&input, Walk::WIDEST, read));
                    return Ok(Pass::Lacks(lacks));
                }
                Err(why) => return Err(format!("{}: {amount} of {input}: {why:?}", pool.key())),
            };
            steps.push(Step {
                pool: pool.key(),
                input,
                output,
                amount_in: amount,
                amount_out: quoted.amount,
                fee_amount: quoted.fee_amount,
                fee_mint: quoted.fee_mint,
                walk: Walk::WIDEST,
                walk_steps: quoted.walk_steps,
                ..Step::default()
            });
            (input, amount) = (output, quoted.amount);
        }
        all_steps.push(steps);
    }
    let planned: Vec<Vec<PlannedStep<'_>>> = all_pools
        .iter()
        .zip(&all_steps)
        .map(|(pools, steps)| {
            pools
                .iter()
                .zip(steps)
                .map(|(pool, step)| PlannedStep {
                    pool: &**pool,
                    accounts: read,
                    step,
                })
                .collect()
        })
        .collect();
    // Each route's share of the whole, in basis points, the first taking
    // what the division leaves over.
    let total: u64 = all_steps.iter().map(|steps| steps[0].amount_in).sum();
    let plans: Vec<Planned<'_>> = planned
        .iter()
        .enumerate()
        .map(|(n, steps)| Planned {
            steps,
            share_bps: if scenario.shares.is_empty() {
                (10_000 / parts as u16) + if n == 0 { 10_000 % parts as u16 } else { 0 }
            } else {
                let bps = |k: usize| {
                    u16::try_from(
                        u128::from(all_steps[k][0].amount_in) * 10_000 / u128::from(total.max(1)),
                    )
                    .unwrap_or(10_000)
                };
                if n + 1 == planned.len() {
                    10_000 - (0..n).map(bps).sum::<u16>()
                } else {
                    bps(n)
                }
            },
        })
        .collect();
    let facts = Facts {
        read,
        asked: RefCell::new(BTreeSet::new()),
    };
    let req = Request {
        trader: *wallet,
        recipient: *wallet,
        payer: *wallet,
        mode: Mode::ExactIn,
        slippage_bps: 50,
        min_profit: None,
        fee: None,
        tip: None,
        priority: Priority::None,
        wrap_sol: true,
        version,
        deploy: &deploy,
        images: &[],
        blockhash: Some(blockhash),
        wallet: &facts,
        clock: &clock,
        rent: read.rent()?,
    };
    let built = build(&plans, &req, &mut BuildScratch::new());
    let asked = facts.asked.into_inner();
    match built {
        Err(Declined::Leg {
            why: Decline::NotHeld(k),
            ..
        }) => {
            lacks.insert(k);
            lacks.extend(asked);
            Ok(Pass::Lacks(lacks))
        }
        Err(Declined::PoolMissing(k)) => {
            lacks.insert(k);
            Ok(Pass::Lacks(lacks))
        }
        Err(why) => Err(format!("declined: {why}")),
        Ok(_) if !asked.is_empty() => Ok(Pass::Lacks(asked)),
        Ok(built) => {
            let built = if std::env::var_os("DAD_JIT").is_some() && !all_pools.is_empty() {
                let reads: Option<Vec<_>> = all_pools
                    .iter()
                    .map(|p| p[0].jit(&scenario.input, read, &clock))
                    .collect();
                let reads = reads.ok_or("a pool has no JIT reads")?;
                let legs = std::env::var("DAD_JIT_LEGS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(all_pools.len() as u8);
                let f = dad_assembler::jit::fold(&built, &reads, legs, None)
                    .map_err(|e| format!("fold: {e:?}"))?;
                let data = |key: &Address| match read.accounts.get(key) {
                    Some(Some(fetched)) => Some(std::sync::Arc::from(fetched.data.as_slice())),
                    _ => None,
                };
                let priced = dad_assembler::jit::priced(
                    &f,
                    &data,
                    dad_assembler::jit::Sharing::Sixteenths,
                    clock.unix_timestamp,
                );
                eprintln!(
                    "JIT: {} swap instructions folded into {}, max_legs {legs}; the router \
                     prices the group at {priced:?}, the split quoted {}",
                    built.swaps.len(),
                    f.swaps.len(),
                    built.amount_out
                );
                f
            } else {
                built
            };
            Ok(Pass::Built(Box::new(built), venues))
        }
    }
}

/// **`bytes` simulated on the node**: no signature checked, its blockhash
/// the node's.
pub fn simulate(rpc: &Rpc, bytes: &[u8]) -> Result<Simulated, String> {
    let answer = rpc.call(
        "simulateTransaction",
        json!([tx_wire::base64(bytes), {
            "encoding": "base64",
            "sigVerify": false,
            "replaceRecentBlockhash": true,
            "commitment": "processed",
        }]),
    )?;
    let value = &answer["value"];
    if value.is_null() {
        return Err(format!("no value: {answer}"));
    }
    Ok(Simulated {
        slot: answer["context"]["slot"]
            .as_u64()
            .ok_or("no simulation slot")?,
        err: Some(value["err"].clone()).filter(|e| !e.is_null()),
        units: value["unitsConsumed"].as_u64(),
        loaded: value["loadedAccountsDataSize"].as_u64(),
        logs: value["logs"]
            .as_array()
            .map(|l| {
                l.iter()
                    .filter_map(|s| s.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
    })
}

/// **One route, read, built and simulated**, for `wallet`, who pays.
pub fn run(
    rpc: &Rpc,
    wallet: &Address,
    scenario: &Scenario,
    frames: &FramePools,
) -> Result<Report, String> {
    let used_frames: Vec<_> = scenario
        .routes()
        .flatten()
        .filter_map(|key| frames.0.get(key).map(|(_, pos)| (*key, *pos)))
        .collect();
    if !frames.0.is_empty() && used_frames.is_empty() {
        return Err(
            "the route names no pool from the saved frames; use the pool address, not its mint"
                .into(),
        );
    }
    let blockhash = [7u8; 32];
    let program = Address::new_from_array(PROGRAM_ID);
    let mut read = Read::default();
    let mut first: BTreeSet<Address> = scenario
        .routes()
        .flatten()
        .filter(|key| !frames.0.contains_key(*key))
        .copied()
        .collect();
    first.extend([
        CLOCK_SYSVAR,
        RENT_SYSVAR,
        program,
        Address::new_from_array(dad_wire::pda::config_pda(&PROGRAM_ID).0),
        *wallet,
    ]);
    read.again(rpc, &first)?;
    read.again(rpc, &[data_account(&read, &program)?].into())?;
    let mut done = None;
    for _ in 0..PASSES {
        match pass(&read, scenario, frames, wallet, Version::V1, blockhash)? {
            Pass::Built(built, venues) => {
                done = Some((built, venues));
                break;
            }
            Pass::Lacks(lacks) => {
                let new: BTreeSet<Address> = lacks
                    .iter()
                    .filter(|k| !read.accounts.contains_key(k))
                    .copied()
                    .collect();
                if new.is_empty() {
                    return Err(format!("asks again for what was read: {lacks:?}"));
                }
                read.again(rpc, &new)?;
            }
        }
    }
    let (built, venues) = done.ok_or("the reads never settled")?;
    let bytes = match built.transaction.clone() {
        Some(b) => b,
        None => tx_wire::v1(wallet, &built.instructions, &blockhash, &built.config)
            .map_err(|e| format!("{e:?}"))?
            .bytes()
            .to_vec(),
    };
    let mut signers = vec![*wallet];
    for meta in built.instructions.iter().flat_map(|ix| &ix.accounts) {
        if meta.is_signer && !signers.contains(&meta.pubkey) {
            signers.push(meta.pubkey);
        }
    }
    let as_built = simulate(rpc, &bytes)?;
    if std::env::var_os("DAD_JIT").is_some() {
        for l in as_built
            .logs
            .iter()
            .filter(|l| l.contains("DADMM") || l.contains("Program data: U1dBUEV"))
        {
            eprintln!("  log: {l}");
        }
    }
    let mut report = Report {
        signers,
        venues,
        frames: used_frames,
        slot: read.slot,
        form: format!("{:?}", built.form),
        bytes: bytes.len(),
        declared_units: built.compute_units,
        declared_loaded: built.loaded_bytes,
        amount_out: built.amount_out,
        as_built,
        tight: None,
        short: None,
    };
    if let (None, Some(loaded)) = (&report.as_built.err, report.as_built.loaded) {
        let at = |limit: u64| -> Result<Simulated, String> {
            let config = tx_wire::Config {
                loaded_accounts_data_size_limit: Some(
                    u32::try_from(limit).map_err(|e| e.to_string())?,
                ),
                ..built.config
            };
            let unsigned = tx_wire::v1(wallet, &built.instructions, &blockhash, &config)
                .map_err(|e| format!("{e:?}"))?;
            simulate(rpc, unsigned.bytes())
        };
        report.tight = Some(at(loaded)?);
        report.short = Some(at(loaded.checked_sub(1).ok_or("zero bytes loaded")?)?);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_token::address::WRAPPED_SOL_MINT;

    const FRAMES: &str = include_str!("../tests/data/pumpfun-frames.json");

    #[test]
    fn quotes_from_the_frame_without_holding_the_curve_account() {
        let saved = FramePools::from_json(FRAMES).unwrap();
        let (key, (pool, _)) = saved.0.first_key_value().unwrap();
        // Use the recorded configs, not the pool bytes: the case is of
        // another curve, and holds none of the frame's.
        let case = crate::case::Case::load(&crate::proof::cases_dir().join("pumpfun-sol")).unwrap();
        let mut read = case_read(&case);
        read.accounts.remove(key);
        assert!(matches!(read.get(key), Held::NotHeld));
        let quoted = pool
            .quote(&Query {
                accounts: &read,
                clock: &Clock {
                    slot: case.clock.slot,
                    epoch: case.clock.epoch,
                    unix_timestamp: case.clock.unix_timestamp,
                },
                input: WRAPPED_SOL_MINT,
                amount: 10_000_000,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            })
            .unwrap();
        assert_eq!(quoted.amount, 346_999_845_450);
    }

    #[test]
    fn a_frame_without_its_own_state_does_not_open_a_pool() {
        let mut saved: Value = serde_json::from_str(FRAMES).unwrap();
        saved["frames"][0]["state"] = Value::Null;
        assert!(
            matches!(FramePools::from_json(&saved.to_string()), Err(why) if why.ends_with(": no state"))
        );
    }
}
