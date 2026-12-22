//! **What the `dad` tool works out on one's own machine**: a quote on one
//! pool, the unsigned transaction of that quote, a transaction's trades,
//! a module's row in a deploy's config, the module held to its recorded
//! cases, and the same quote side by side with a hosted endpoint's.
//!
//! Every account is read from a [`Source`]: a node ([`Rpc`], one request
//! a second is enough) or a recorded case ([`Case`]), which is what the
//! tool's tests read. Nothing here reads a key, signs or sends.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use dad_assembler::{
    build as assemble, BuildScratch, Built, Declined, Deploy, Fact, Planned, PlannedStep, Priority,
    Request, WalletFacts,
};
use dad_decode::{CallBuf, Decode, Decoded, Decoders, Header, TokenBalance, TxBuf};
use dad_search::route::Step;
use dad_token::address::{CLOCK_SYSVAR, RENT_SYSVAR};
use dad_tx::wire::Version;
use dad_venue::{
    Account, Accounts, Address, Clock, Decline, Held, Mode, Pool, Query, Quoted, Refusal, Venue,
    Walk,
};
use dad_wire::admin::Params;
use dad_wire::config::{ConfigMut, CANONICAL_T22_DENIED, CONFIG_LEN, ROW_LEN};
use serde_json::{json, Value};

use crate::bench::{wallet, Bench, TRADER_LAMPORTS, WALLETS};
use crate::case::{Case, ClockAt, Program, Recorded};
use crate::pairs::named_by;
use crate::proof::{holds, quote as quote_on, request, swap};
use crate::prove::modules;
use crate::rpc::{Fetched, Rpc};

/// **Where accounts are read from**: every address of `keys` at one
/// slot, each account or `None` where the chain has none.
pub trait Source {
    fn read(&self, keys: &[Address]) -> Result<(u64, Vec<Option<Fetched>>), String>;

    /// **The program at `address`**, what a case names it by, and its
    /// executable; `None` for one the runtime has built in. Only a source
    /// a case is recorded from has it.
    fn program(&self, address: &Address) -> Result<Option<(Program, Vec<u8>)>, String> {
        Err(format!("{address}: this source has no programs"))
    }
}

impl Source for Rpc {
    fn read(&self, keys: &[Address]) -> Result<(u64, Vec<Option<Fetched>>), String> {
        self.accounts(keys)
    }

    fn program(&self, address: &Address) -> Result<Option<(Program, Vec<u8>)>, String> {
        Rpc::program(self, address)
    }
}

/// A case answers for what it recorded, its clock and rent as the
/// sysvars write them, and for the bench's wallets as the bench funds
/// them; any other address is not on its chain, as on the bench's.
impl Source for Case {
    fn read(&self, keys: &[Address]) -> Result<(u64, Vec<Option<Fetched>>), String> {
        let accounts = keys
            .iter()
            .map(|key| {
                if *key == CLOCK_SYSVAR {
                    let c = &self.clock;
                    let mut data = Vec::with_capacity(40);
                    for word in [
                        c.slot,
                        c.epoch_start_timestamp as u64,
                        c.epoch,
                        c.leader_schedule_epoch,
                        c.unix_timestamp as u64,
                    ] {
                        data.extend_from_slice(&word.to_le_bytes());
                    }
                    return Ok(Some(sysvar(data)));
                }
                if *key == RENT_SYSVAR {
                    let mut data = self.rent_lamports_per_byte.to_le_bytes().to_vec();
                    data.extend_from_slice(&1f64.to_le_bytes());
                    data.push(50);
                    return Ok(Some(sysvar(data)));
                }
                if let Some(account) = self.accounts.get(key) {
                    return Ok(Some(Fetched {
                        owner: account.owner,
                        lamports: account.lamports,
                        executable: false,
                        data: account.data.clone(),
                    }));
                }
                if let Some(program) = self.programs.get(key) {
                    return Ok(Some(Fetched {
                        owner: program.loader,
                        lamports: 1,
                        executable: true,
                        data: Vec::new(),
                    }));
                }
                if (0..WALLETS).any(|n| wallet(n) == *key) {
                    return Ok(Some(Fetched {
                        owner: Address::default(),
                        lamports: TRADER_LAMPORTS,
                        executable: false,
                        data: Vec::new(),
                    }));
                }
                Ok(None)
            })
            .collect::<Result<_, String>>()?;
        Ok((self.slot, accounts))
    }
}

fn sysvar(data: Vec<u8>) -> Fetched {
    Fetched {
        owner: Address::from_str_const("Sysvar1111111111111111111111111111111111111"),
        lamports: 1,
        executable: false,
        data,
    }
}

/// **Accounts read at one slot**, as a module reads them: what was asked
/// and the chain has, what it does not have, and nothing else.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Read {
    pub slot: u64,
    pub accounts: BTreeMap<Address, Option<Fetched>>,
}

impl Accounts for Read {
    fn get(&self, key: &Address) -> Held {
        match self.accounts.get(key) {
            Some(Some(account)) => Held::Present(Account {
                data: Arc::from(account.data.as_slice()),
                owner: account.owner,
                lamports: account.lamports,
            }),
            Some(None) => Held::Absent,
            None => Held::NotHeld,
        }
    }
}

impl Read {
    /// The chain's clock, from its sysvar.
    pub fn clock(&self) -> Result<Clock, String> {
        let data = match self.accounts.get(&CLOCK_SYSVAR) {
            Some(Some(account)) if account.data.len() >= 40 => &account.data,
            _ => return Err("the chain's clock was not read".into()),
        };
        let word = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
        Ok(Clock {
            slot: word(0),
            unix_timestamp: word(32) as i64,
            epoch: word(16),
        })
    }

    /// The chain's rent, lamports a byte, from its sysvar.
    pub fn rent(&self) -> Result<u64, String> {
        match self.accounts.get(&RENT_SYSVAR) {
            Some(Some(account)) if account.data.len() >= 8 => {
                Ok(u64::from_le_bytes(account.data[..8].try_into().unwrap()))
            }
            _ => Err("the chain's rent was not read".into()),
        }
    }
}

/// **What was read, as a case**: the accounts at their slot, those the
/// chain did not have, the clock and the rent; a program's account is
/// kept as an account. What a quote or a build read is worked out again
/// on it with no node.
pub fn case_of(read: &Read) -> Result<Case, String> {
    let data = match read.accounts.get(&CLOCK_SYSVAR) {
        Some(Some(account)) if account.data.len() >= 40 => &account.data,
        _ => return Err("the chain's clock was not read".into()),
    };
    let word = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
    let clock = ClockAt {
        slot: word(0),
        epoch_start_timestamp: word(8) as i64,
        epoch: word(16),
        leader_schedule_epoch: word(24),
        unix_timestamp: word(32) as i64,
    };
    let mut case = Case {
        slot: read.slot,
        clock,
        rent_lamports_per_byte: read.rent()?,
        accounts: BTreeMap::new(),
        absent: Vec::new(),
        programs: BTreeMap::new(),
    };
    for (key, account) in &read.accounts {
        match account {
            _ if *key == CLOCK_SYSVAR || *key == RENT_SYSVAR => {}
            None => case.absent.push(*key),
            Some(account) => {
                case.accounts.insert(
                    *key,
                    Recorded {
                        owner: account.owner,
                        lamports: account.lamports,
                        data: account.data.clone(),
                    },
                );
            }
        }
    }
    Ok(case)
}

/// The most rounds a read is asked again in, each with what the one
/// before found missing.
const ROUNDS: usize = 16;

/// **Reads `keys` and what `pass` asks for**, all again in one request,
/// until `pass` answers on what is read: `Err(Ok(more))` for more
/// addresses, `Err(Err(why))` for an answer that is no number.
fn settle<T>(
    source: &dyn Source,
    mut keys: BTreeSet<Address>,
    mut pass: impl FnMut(&Read) -> Pass<T>,
) -> Result<(Read, T), String> {
    for _ in 0..ROUNDS {
        let asked: Vec<Address> = keys.iter().copied().collect();
        let (slot, fetched) = source.read(&asked)?;
        let read = Read {
            slot,
            accounts: asked.into_iter().zip(fetched).collect(),
        };
        match pass(&read) {
            Ok(found) => return Ok((read, found)),
            Err(Err(why)) => return Err(why),
            Err(Ok(more)) => {
                let before = keys.len();
                keys.extend(more);
                if keys.len() == before {
                    return Err("the accounts asked for do not settle".into());
                }
            }
        }
    }
    Err("the accounts asked for do not settle".into())
}

/// **The module named `name`**: by the name of its folder in `venues/`,
/// its venue's name or label, as any spelling of them.
pub fn module(name: &str) -> Result<(&'static str, &'static dyn Venue), String> {
    let wanted = squash(name);
    modules()
        .into_iter()
        .find(|(folder, venue)| {
            let info = venue.info();
            [*folder, info.name, info.label]
                .into_iter()
                .chain(info.aliases.iter().copied())
                .any(|said| squash(said) == wanted)
        })
        .ok_or_else(|| format!("no module answers to `{name}`"))
}

fn squash(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The module whose program owns `owner`'s accounts.
fn module_of(owner: &Address) -> Option<(&'static str, &'static dyn Venue)> {
    modules()
        .into_iter()
        .find(|(_, venue)| venue.info().program == *owner)
}

/// **What a quote is asked**: a pool (or, with its module named, the
/// mint whose pool the module finds), the mint given, an amount of it
/// (`ExactIn`) or of the other mint (`ExactOut`).
#[derive(Debug, Clone)]
pub struct Ask {
    pub pool: Address,
    pub module: Option<String>,
    pub input: Address,
    pub amount: u64,
    pub mode: Mode,
}

/// **A quote worked out**: on which module and pool, at which slot, and
/// the step a build is asked for.
pub struct Priced {
    pub module: &'static str,
    pub venue: &'static dyn Venue,
    pub pool: Arc<dyn Pool>,
    pub read: Read,
    pub clock: Clock,
    pub quoted: Quoted,
    pub step: Step,
}

/// The pool `ask` names for `venue`: the account itself, or the pool the
/// venue keeps for that mint; of a pool of many pairs, the first of that
/// mint that trades the input.
fn open(venue: &dyn Venue, ask: &Ask, read: &Read) -> Pass<Arc<dyn Pool>> {
    let address = &ask.pool;
    let (mut first, mut another) = (None, None);
    for candidate in named_by(venue, address, read) {
        match venue.open(&candidate, read) {
            Ok(pool) if pool.pair().side(&ask.input).is_some() => return Ok(pool),
            Ok(pool) => {
                another.get_or_insert(pool);
            }
            Err(Refusal::NotHeld(key)) => return Err(Ok(vec![key, candidate.pool])),
            Err(refusal) => {
                first.get_or_insert(refusal);
            }
        }
    }
    if let Some(pool) = another {
        return Ok(pool);
    }
    let derived: Vec<Address> = venue.derive(address).into_iter().map(|c| c.pool).collect();
    if derived.iter().any(|pool| !read.accounts.contains_key(pool)) {
        return Err(Ok(derived));
    }
    Err(Err(format!(
        "{address}: {}",
        first.map_or("no pool".to_string(), |r| r.to_string())
    )))
}

/// The module `ask` names, or the one whose program owns the pool.
fn module_for(ask: &Ask, read: &Read) -> Result<(&'static str, &'static dyn Venue), String> {
    if let Some(name) = &ask.module {
        return module(name);
    }
    match read.accounts.get(&ask.pool) {
        Some(Some(account)) => module_of(&account.owner).ok_or_else(|| {
            format!(
                "{}: an account of {}, which no module trades; name the module for a mint",
                ask.pool, account.owner
            )
        }),
        _ => Err(format!(
            "{}: not on chain; name the module for a mint",
            ask.pool
        )),
    }
}

/// What one pass over a read answers: what it found, or the addresses it
/// still needs (`Ok`), or why there is no answer (`Err`).
type Pass<T> = Result<T, Result<Vec<Address>, String>>;

/// A quote found: the module's folder name, the module, the pool, the
/// clock and the number.
type Found = (
    &'static str,
    &'static dyn Venue,
    Arc<dyn Pool>,
    Clock,
    Quoted,
);

/// One pass of a quote over `read`: the pool opened and quoted, or what
/// is missing.
fn price(ask: &Ask, read: &Read) -> Pass<Found> {
    let clock = read.clock().map_err(Err)?;
    let (name, venue) = module_for(ask, read).map_err(Err)?;
    let pool = open(venue, ask, read)?;
    let pair = pool.pair();
    let Some(side) = pair.side(&ask.input) else {
        return Err(Err(format!(
            "{}: trades {} and {}, not {}",
            pool.key(),
            pair.base.mint,
            pair.quote.mint,
            ask.input
        )));
    };
    let mut wanted = vec![pool.key(), side.mint];
    wanted.extend(pool.reads(&ask.input, Walk::WIDEST, read));
    let missing: Vec<Address> = wanted
        .into_iter()
        .filter(|key| !read.accounts.contains_key(key))
        .collect();
    if !missing.is_empty() {
        return Err(Ok(missing));
    }
    let quoted = pool.quote(&Query {
        accounts: read,
        clock: &clock,
        input: ask.input,
        amount: ask.amount,
        mode: ask.mode,
        walk: Walk::WIDEST,
    });
    match quoted {
        Ok(quoted) => Ok((name, venue, pool, clock, quoted)),
        Err(Refusal::NotHeld(key)) => Err(Ok(vec![key])),
        Err(refusal) => Err(Err(format!("{}: {refusal}", pool.key()))),
    }
}

/// The step `quoted` prices on `pool`.
fn step_of(pool: &dyn Pool, ask: &Ask, quoted: &Quoted) -> Step {
    let output = pool
        .pair()
        .other(&ask.input)
        .map_or(Address::default(), |side| side.mint);
    let (amount_in, amount_out) = match ask.mode {
        Mode::ExactIn => (ask.amount, quoted.amount),
        Mode::ExactOut => (quoted.amount, ask.amount),
    };
    Step {
        pool: pool.key(),
        input: ask.input,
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

/// **A quote on one pool**, read from `source`: what the module says the
/// swap pays (`ExactIn`) or takes (`ExactOut`).
pub fn quote(source: &dyn Source, ask: &Ask) -> Result<Priced, String> {
    let keys = [ask.pool, CLOCK_SYSVAR, RENT_SYSVAR].into();
    let (read, (module, venue, pool, clock, quoted)) =
        settle(source, keys, |read| price(ask, read))?;
    let step = step_of(&*pool, ask, &quoted);
    Ok(Priced {
        module,
        venue,
        pool,
        read,
        clock,
        quoted,
        step,
    })
}

/// **What a build is asked**, besides its quote: the wallet that trades,
/// signs and pays, the slippage, the `swap` program's deploy a step goes
/// through where its config has the venue's row (none: the venue's own
/// instruction), and the version of the message.
#[derive(Debug, Clone)]
pub struct Order {
    pub ask: Ask,
    pub wallet: Address,
    pub slippage_bps: u32,
    pub deploy: Option<Address>,
    pub version: Version,
}

/// **A build**: the quote, the transaction as `dad-assembler` writes it
/// (its bytes where a blockhash was given), and the deploy it was built
/// for.
pub struct Assembled {
    pub priced: Priced,
    pub built: Built,
    pub deploy: Deploy,
}

/// What a build knows of the wallet: what was read for it.
struct ReadFacts<'a> {
    read: &'a Read,
    wallet: Address,
}

impl WalletFacts for ReadFacts<'_> {
    fn fact(&self, account: &Address) -> Fact {
        match self.read.accounts.get(account) {
            Some(Some(found)) if *account == self.wallet && found.data.is_empty() => {
                Fact::Lamports(found.lamports)
            }
            Some(Some(_)) => Fact::Exists,
            Some(None) => Fact::Absent,
            None => Fact::NotKnown,
        }
    }
}

/// A config of no row: every step is built as its venue's own
/// instruction.
fn no_deploy() -> Deploy {
    let program = dad_wire::consts::PROGRAM_ID;
    let (config, bump) = dad_wire::pda::config_pda(&program);
    let mut data = vec![0u8; CONFIG_LEN];
    if let Some(mut written) = ConfigMut::new(&mut data) {
        written.init(&[0; 32], bump);
        written.set_params(&Params {
            fee_authority: [0; 32],
            max_fee_bps: 0,
            max_slack_bps: 0,
            flags: 0,
            t22_denied_ext: CANONICAL_T22_DENIED,
        });
    }
    Deploy {
        program: Address::new_from_array(program),
        config: Address::new_from_array(config),
        config_data: data,
        program_bytes: 0,
    }
}

/// **The unsigned transaction of a quote**, read from `source`, with
/// `blockhash` its bytes too. It never signs: the wallet is a public key.
pub fn build(
    source: &dyn Source,
    order: &Order,
    blockhash: Option<[u8; 32]>,
) -> Result<Assembled, String> {
    let ask = &order.ask;
    let mut keys: BTreeSet<Address> = [ask.pool, CLOCK_SYSVAR, RENT_SYSVAR, order.wallet].into();
    let swap_accounts = order.deploy.map(dad_swap_admin::Deploy::at);
    if let Some(at) = swap_accounts {
        keys.extend([at.config, at.programdata]);
    }
    let (read, (priced, built, deploy)) = settle(source, keys, |read| {
        let (module, venue, pool, clock, quoted) = price(ask, read)?;
        let pair = pool.pair();
        // The wallet's token accounts of both mints: a build creates
        // what is not there.
        let atas: Vec<Address> = [pair.base, pair.quote]
            .iter()
            .filter_map(|side| dad_token::pda::ata(&order.wallet, &side.token_program, &side.mint))
            .filter(|key| !read.accounts.contains_key(key))
            .collect();
        if !atas.is_empty() {
            return Err(Ok(atas));
        }
        let deploy = match swap_accounts {
            None => no_deploy(),
            Some(at) => {
                let held = |key: &Address| match read.accounts.get(key) {
                    Some(Some(account)) => Ok(account),
                    _ => Err(Err(format!("{key}: not on chain"))),
                };
                Deploy {
                    program: at.program,
                    config: at.config,
                    config_data: held(&at.config)?.data.clone(),
                    program_bytes: u32::try_from(held(&at.programdata)?.data.len())
                        .unwrap_or(u32::MAX),
                }
            }
        };
        let step = step_of(&*pool, ask, &quoted);
        let rent = read.rent().map_err(Err)?;
        let facts = ReadFacts {
            read,
            wallet: order.wallet,
        };
        let planned = [PlannedStep {
            pool: &*pool,
            accounts: read,
            step: &step,
        }];
        let routes = [Planned {
            steps: &planned,
            share_bps: 10_000,
        }];
        let req = Request {
            trader: order.wallet,
            recipient: order.wallet,
            payer: order.wallet,
            mode: ask.mode,
            slippage_bps: order.slippage_bps,
            min_profit: None,
            fee: None,
            tip: None,
            priority: Priority::None,
            wrap_sol: true,
            version: order.version,
            deploy: &deploy,
            images: &[],
            blockhash,
            wallet: &facts,
            clock: &clock,
            rent,
        };
        let built = match assemble(&routes, &req, &mut BuildScratch::new()) {
            Ok(built) => built,
            Err(
                Declined::Leg {
                    why: Decline::NotHeld(key),
                    ..
                }
                | Declined::PoolMissing(key)
                | Declined::TokenProgram(key),
            ) if !read.accounts.contains_key(&key) => return Err(Ok(vec![key])),
            Err(why) => return Err(Err(format!("not built: {why}"))),
        };
        let priced = Priced {
            module,
            venue,
            pool: pool.clone(),
            read: Read::default(),
            clock,
            quoted,
            step,
        };
        Ok((priced, built, deploy))
    })?;
    Ok(Assembled {
        priced: Priced { read, ..priced },
        built,
        deploy,
    })
}

/// **The decoders of the modules that have one**, the trade decoder's
/// registry this tool reads transactions with.
pub fn decoders() -> Decoders {
    Decoders::new([
        &dad_venue_meteora_damm_v2::decode::DECODER as &'static dyn Decode,
        &dad_venue_meteora_dbc::decode::DECODER,
        &dad_venue_moonit::decode::DECODER,
        &dad_venue_orca_whirlpool::decode::DECODER,
        &dad_venue_orca_v1::DECODER,
        &dad_venue_orca_v2::DECODER,
        &dad_venue_penguin::DECODER,
        &dad_venue_dexlab::DECODER,
        &dad_venue_stepn::DECODER,
        &dad_venue_bonkswap::DECODER,
        &dad_venue_guacswap::DECODER,
        &dad_venue_omnipair::DECODER,
        &dad_venue_saros::DECODER,
        &dad_venue_token_swap::DECODER,
        &dad_venue_pumpfun::decode::DECODER,
        &dad_venue_pumpswap::decode::DECODER,
        &dad_venue_raydium_cpmm::decode::DECODER,
    ])
    .expect("the modules' decoders are one registry")
}

/// **A transaction as a node's `getTransaction` answers it** in JSON, as
/// the trade decoder reads it: every call with its height, the logs, the
/// lamports and the token balances before and after.
pub fn tx_of(answer: &Value) -> Result<TxBuf, String> {
    let message = &answer["transaction"]["message"];
    let meta = &answer["meta"];
    if meta.is_null() {
        return Err("the answer has no meta: what the transaction did is not known".into());
    }
    let number = |value: &Value, what: &str| value.as_u64().ok_or(format!("no {what}"));
    let small = |value: &Value, what: &str| -> Result<u8, String> {
        u8::try_from(number(value, what)?).map_err(|_| format!("{what} past 255"))
    };
    let address = |value: &Value| -> Result<Address, String> {
        value
            .as_str()
            .and_then(|text| text.parse().ok())
            .ok_or_else(|| format!("{value}: not an address"))
    };
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let signature: [u8; 64] = answer["transaction"]["signatures"][0]
        .as_str()
        .and_then(unbase58)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or("no signature")?;
    let mut keys = Vec::new();
    for key in list(&message["accountKeys"]) {
        keys.push(address(&key)?);
    }
    let loaded = &meta["loadedAddresses"];
    let (writable, readonly) = (list(&loaded["writable"]), list(&loaded["readonly"]));
    for key in writable.iter().chain(&readonly) {
        keys.push(address(key)?);
    }
    let h = &message["header"];
    let header = Header {
        signers: small(&h["numRequiredSignatures"], "signers")?,
        readonly_signed: small(&h["numReadonlySignedAccounts"], "read-only signers")?,
        readonly_unsigned: small(&h["numReadonlyUnsignedAccounts"], "read-only accounts")?,
        loaded_writable: u8::try_from(writable.len()).map_err(|_| "too many keys loaded")?,
        loaded_readonly: u8::try_from(readonly.len()).map_err(|_| "too many keys loaded")?,
    };
    let call = |ix: &Value, outer: u16, inner: Option<u16>| -> Result<CallBuf, String> {
        let mut accounts = Vec::new();
        for at in list(&ix["accounts"]) {
            accounts.push(small(&at, "an account's place")?);
        }
        Ok(CallBuf {
            program: small(&ix["programIdIndex"], "a program's place")?,
            accounts,
            data: ix["data"]
                .as_str()
                .and_then(unbase58)
                .ok_or("an instruction's data that is not base58")?,
            outer,
            inner,
            height: ix["stackHeight"]
                .as_u64()
                .and_then(|h| u8::try_from(h).ok()),
        })
    };
    let inner = list(&meta["innerInstructions"]);
    let mut calls = Vec::new();
    for (i, ix) in list(&message["instructions"]).iter().enumerate() {
        let outer = u16::try_from(i).map_err(|_| "too many instructions")?;
        let mut top = call(ix, outer, None)?;
        top.height = top.height.or(Some(1));
        calls.push(top);
        for group in inner
            .iter()
            .filter(|g| g["index"].as_u64() == Some(i as u64))
        {
            for (j, ix) in list(&group["instructions"]).iter().enumerate() {
                let j = u16::try_from(j).map_err(|_| "too many inner calls")?;
                calls.push(call(ix, outer, Some(j))?);
            }
        }
    }
    let balances = |name: &str| -> Result<Vec<u64>, String> {
        list(&meta[name]).iter().map(|v| number(v, name)).collect()
    };
    let mut tokens: BTreeMap<u8, TokenBalance> = BTreeMap::new();
    for (name, after) in [("preTokenBalances", false), ("postTokenBalances", true)] {
        for balance in list(&meta[name]) {
            let account = small(&balance["accountIndex"], "a token account's place")?;
            let amount: u64 = balance["uiTokenAmount"]["amount"]
                .as_str()
                .and_then(|text| text.parse().ok())
                .ok_or("a token balance with no amount")?;
            let entry = tokens.entry(account).or_insert(TokenBalance {
                account,
                mint: address(&balance["mint"])?,
                owner: None,
                program: None,
                decimals: small(&balance["uiTokenAmount"]["decimals"], "decimals")?,
                before: None,
                after: None,
            });
            entry.owner = entry.owner.or(address(&balance["owner"]).ok());
            entry.program = entry.program.or(address(&balance["programId"]).ok());
            if after {
                entry.after = Some(amount);
            } else {
                entry.before = Some(amount);
            }
        }
    }
    let logs = meta["logMessages"].as_array().map(|lines| {
        lines
            .iter()
            .filter_map(|line| line.as_str().map(str::to_string))
            .collect()
    });
    let buf = TxBuf {
        signature,
        slot: number(&answer["slot"], "slot")?,
        index: answer["transactionIndex"]
            .as_u64()
            .and_then(|i| u32::try_from(i).ok())
            .unwrap_or(0),
        block_time: answer["blockTime"].as_i64(),
        ok: meta["err"].is_null(),
        fee: number(&meta["fee"], "fee")?,
        compute_units: meta["computeUnitsConsumed"].as_u64(),
        keys,
        header,
        calls,
        logs,
        lamports: Some((balances("preBalances")?, balances("postBalances")?)),
        tokens: Some(tokens.into_values().collect()),
    };
    buf.view()
        .tx()
        .check()
        .map_err(|m| format!("the answer does not read as a transaction: {m}"))?;
    Ok(buf)
}

/// The label of the module whose program is `program`, or the address.
fn named(program: &Address) -> String {
    module_of(program).map_or_else(|| program.to_string(), |(name, _)| name.to_string())
}

/// **What the decoder read of a transaction**, a line each: every swap,
/// every trade, every launch, liquidity and agent record, and every call
/// a decoder did not read.
pub fn described(decoded: &Decoded) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(malformed) = decoded.malformed() {
        lines.push(format!("malformed: {malformed}"));
        return lines;
    }
    for leg in decoded.legs() {
        lines.push(format!(
            "swap   {} pool {} by {}: {} of {} for {} of {}",
            named(&leg.program),
            leg.pool.map_or("-".to_string(), |p| p.to_string()),
            leg.trader,
            leg.input.atoms,
            leg.input.mint,
            leg.output.atoms,
            leg.output.mint
        ));
    }
    for trade in decoded.trades() {
        lines.push(format!(
            "trade  {} {:?} {} of {} for {} of {} on {} pool {}",
            trade.wallet,
            trade.direction,
            trade.base.atoms,
            trade.base.mint,
            trade.quote.atoms,
            trade.quote.mint,
            named(&trade.program),
            trade.pool.map_or("-".to_string(), |p| p.to_string())
        ));
    }
    for launch in decoded.launches() {
        lines.push(format!("launch {launch:?}"));
    }
    for liquidity in decoded.liquidities() {
        lines.push(format!("liquidity {liquidity:?}"));
    }
    for agent in decoded.agents() {
        lines.push(format!("agent  {agent:?}"));
    }
    for (at, why) in decoded.undecoded() {
        lines.push(format!(
            "undecoded call {}{}: {why}",
            at.outer,
            at.inner.map_or(String::new(), |i| format!(".{i}"))
        ));
    }
    lines
}

/// **A module's row and a deploy's**: the row the module declares, and,
/// where a config is given, the slot of its program's live row there and
/// every byte that differs (none: the same).
pub struct RowCompared {
    pub module: &'static str,
    pub row: Result<[u8; ROW_LEN], String>,
    pub held: Option<(usize, Vec<dad_swap_admin::Difference>)>,
}

/// **The row of each module `names` names (every module where none)**,
/// compared with `config`'s where one is given.
pub fn rows(names: &[String], config: Option<&[u8]>) -> Result<Vec<RowCompared>, String> {
    let chosen: Vec<(&'static str, &'static dyn Venue)> = if names.is_empty() {
        modules().to_vec()
    } else {
        names.iter().map(|n| module(n)).collect::<Result<_, _>>()?
    };
    Ok(chosen
        .into_iter()
        .map(|(name, venue)| {
            let row = dad_swap_admin::row(venue).map_err(|e| e.to_string());
            let held = match (&row, config) {
                (Ok(ours), Some(config)) => dad_swap_admin::slot_of(config, &venue.info().program)
                    .and_then(|slot| {
                        dad_swap_admin::held_row(config, slot)
                            .map(|held| (slot, dad_swap_admin::differences(ours, &held)))
                    }),
                _ => None,
            };
            RowCompared {
                module: name,
                row,
                held,
            }
        })
        .collect())
}

/// **What [`prove`] ran on a module's cases**, counted, and the first
/// trades that were not held.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Proved {
    pub cases: usize,
    pub pools: usize,
    /// The trades priced, built and run.
    pub trades: usize,
    /// Of them, those held to their quote and to what a swap is held to.
    pub held: usize,
    /// Amounts the module prices no trade of, or builds no leg for.
    pub not_traded: usize,
    pub failures: Vec<String>,
}

/// The amounts [`prove`] asks every pool for, each way and in each mode.
pub const LADDER: [u64; 6] = [
    1_000,
    100_000,
    10_000_000,
    1_000_000_000,
    20_000_000_000,
    500_000_000_000,
];

/// **A module held to its recorded cases**: on every pool of each case,
/// each way and in each mode the module quotes, over [`LADDER`], the
/// quote is built, run by the venue's own program on the bench, and held
/// to what a swap is held to and to the quote, to the atom. A refusal of
/// the program is a failure too: the module quoted it.
pub fn prove(venue: &dyn Venue, cases: &[(String, Case)]) -> Result<Proved, String> {
    let programs = crate::proof::programs_dir();
    let mut proved = Proved::default();
    for (name, case) in cases {
        let bench = Bench::new(case, &programs).map_err(|why| format!("{name}: {why}"))?;
        proved.cases += 1;
        for pool in crate::prove::pools(venue, case, &bench).map_err(|e| format!("{name}: {e}"))? {
            proved.pools += 1;
            let pair = pool.pair();
            for (input, mode) in [
                (pair.quote.mint, Mode::ExactIn),
                (pair.base.mint, Mode::ExactIn),
                (pair.quote.mint, Mode::ExactOut),
                (pair.base.mint, Mode::ExactOut),
            ] {
                if mode == Mode::ExactOut && !pool.quotes_exact_out(&input) {
                    continue;
                }
                for amount in LADDER {
                    let what = format!("{name}: {amount} of {input}, {mode:?}");
                    let Ok(quoted) = quote_on(&bench, &*pool, &input, amount, mode, Walk::WIDEST)
                    else {
                        proved.not_traded += 1;
                        continue;
                    };
                    let (amount_in, least, pays) = match mode {
                        Mode::ExactIn => (amount, quoted.amount, quoted.amount),
                        Mode::ExactOut => (quoted.amount, amount, amount),
                    };
                    let mut req = request(&bench, &*pool, &input, amount_in, least, mode);
                    req.walk_steps = quoted.walk_steps;
                    let mut ran_on = bench.clone();
                    let Ok(sent) = swap(&mut ran_on, &*pool, &req) else {
                        proved.not_traded += 1;
                        continue;
                    };
                    proved.trades += 1;
                    let output = pair.side(&req.output).expect("a mint of the pool");
                    let verdict = sent.ran().and_then(|ran| {
                        holds(&ran_on, case, &*pool, &req, &ran, (req.amount_in, pays))?;
                        if !output.native
                            && ran.outcome.token_delta(&ran.leg.destination) != i128::from(pays)
                        {
                            return Err("the output is not the quote's".into());
                        }
                        Ok(())
                    });
                    match verdict {
                        Ok(()) => proved.held += 1,
                        Err(why) => {
                            if proved.failures.len() < 10 {
                                proved.failures.push(format!("{what}: {why}"));
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(proved)
}

/// **One step of a hosted route, worked out again here.**
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepCompared {
    pub pool: Address,
    pub label: String,
    pub input: Address,
    pub output: Address,
    pub mode: Mode,
    /// What the hosted answer says the step takes and pays.
    pub hosted: (u64, u64),
    /// The slot of the state the hosted step was priced on, where it says.
    pub hosted_slot: Option<u64>,
    /// The same step priced here, on the same amount, and the slot read;
    /// or why it was not.
    pub local: Result<((u64, u64), u64), String>,
    /// What the step was priced on here.
    pub read: Option<Read>,
}

impl StepCompared {
    /// Whether the step takes and pays the same here.
    pub fn same(&self) -> bool {
        matches!(&self.local, Ok((amounts, _)) if *amounts == self.hosted)
    }
}

/// **A hosted `getQuote` answer** (its `result`), each step priced again
/// on accounts read from `source_of` that step (a node: the same for
/// every step): the step's own amount in (`ExactIn`) or out (`ExactOut`),
/// on its pool.
pub fn compare_quote<'a>(
    hosted: &Value,
    source_of: &dyn Fn(usize) -> Result<&'a dyn Source, String>,
) -> Result<Vec<StepCompared>, String> {
    let mode = match hosted["swapMode"].as_str() {
        Some("ExactOut") => Mode::ExactOut,
        Some("ExactIn") | None => Mode::ExactIn,
        Some(other) => return Err(format!("a swap mode of {other}")),
    };
    let steps = hosted["routePlan"]
        .as_array()
        .ok_or("the hosted answer has no route")?;
    let mut compared = Vec::new();
    for (n, step) in steps.iter().enumerate() {
        let source = source_of(n)?;
        let info = &step["swapInfo"];
        let address = |field: &str| -> Result<Address, String> {
            info[field]
                .as_str()
                .and_then(|text| text.parse().ok())
                .ok_or_else(|| format!("a step with no {field}"))
        };
        let amount = |field: &str| -> Result<u64, String> {
            info[field]
                .as_str()
                .and_then(|text| text.parse().ok())
                .ok_or_else(|| format!("a step with no {field}"))
        };
        let hosted = (amount("inAmount")?, amount("outAmount")?);
        let ask = Ask {
            pool: address("ammKey")?,
            module: None,
            input: address("inputMint")?,
            amount: match mode {
                Mode::ExactIn => hosted.0,
                Mode::ExactOut => hosted.1,
            },
            mode,
        };
        let (local, read) = match quote(source, &ask) {
            Ok(priced) => (
                Ok((
                    (priced.step.amount_in, priced.step.amount_out),
                    priced.read.slot,
                )),
                Some(priced.read),
            ),
            Err(why) => (Err(why), None),
        };
        compared.push(StepCompared {
            pool: ask.pool,
            label: info["label"].as_str().unwrap_or("").to_string(),
            input: ask.input,
            output: address("outputMint")?,
            mode,
            hosted,
            hosted_slot: info["stateSlot"].as_u64(),
            local,
            read,
        });
    }
    Ok(compared)
}

/// The parameters of a hosted `getQuote` for `amount` of `input` (or of
/// `output`, `ExactOut`) at `slippage_bps`.
pub fn quote_params(
    input: &Address,
    output: &Address,
    amount: u64,
    mode: Mode,
    slippage_bps: u32,
    direct: bool,
) -> Value {
    json!({
        "inputMint": input.to_string(),
        "outputMint": output.to_string(),
        "amount": amount.to_string(),
        "swapMode": format!("{mode:?}"),
        "slippageBps": slippage_bps,
        "onlyDirectRoutes": direct,
    })
}

/// **A hosted `buildSwap` answer and a build of the same quote here**,
/// side by side: the form, the amounts, the compute limit and every
/// instruction but the compute budget's, which this build need not ask
/// at the same price.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildCompared {
    pub hosted: Vec<String>,
    pub local: Vec<String>,
}

impl BuildCompared {
    pub fn same(&self) -> bool {
        self.hosted == self.local
    }
}

/// The compute budget program.
const COMPUTE_BUDGET: Address =
    Address::from_str_const("ComputeBudget111111111111111111111111111111");

/// Every instruction of a message paid by `payer`, a line each, but the
/// compute budget's: its program, its accounts with the flags the message
/// gives each key (a signer or writable anywhere is so everywhere, as a
/// compiled message says it), its data in hex.
fn instruction_lines(payer: &Address, ixs: &[dad_venue::Instruction]) -> Vec<String> {
    let metas = || ixs.iter().flat_map(|ix| ix.accounts.iter());
    let signer = |key: &Address| key == payer || metas().any(|m| m.pubkey == *key && m.is_signer);
    let writable =
        |key: &Address| key == payer || metas().any(|m| m.pubkey == *key && m.is_writable);
    ixs.iter()
        .filter(|ix| ix.program_id != COMPUTE_BUDGET)
        .map(|ix| {
            let accounts: Vec<String> = ix
                .accounts
                .iter()
                .map(|meta| {
                    format!(
                        "{}{}{}",
                        meta.pubkey,
                        if signer(&meta.pubkey) { "+s" } else { "" },
                        if writable(&meta.pubkey) { "+w" } else { "" }
                    )
                })
                .collect();
            format!(
                "{} [{}] {}",
                ix.program_id,
                accounts.join(" "),
                hex(&ix.data)
            )
        })
        .collect()
}

/// The instructions of a hosted `buildSwap` answer's transaction, of
/// version 0, with no lookup table.
pub fn hosted_instructions(hosted: &Value) -> Result<Vec<dad_venue::Instruction>, String> {
    let bytes = hosted["swapTransaction"]
        .as_str()
        .and_then(crate::rpc::unbase64)
        .ok_or("the hosted answer has no transaction")?;
    let transaction: solana_transaction::versioned::VersionedTransaction =
        wincode::deserialize(&bytes).map_err(|e| format!("the hosted transaction: {e}"))?;
    let message = &transaction.message;
    if message
        .address_table_lookups()
        .is_some_and(|l| !l.is_empty())
    {
        return Err("the hosted transaction loads accounts from a table".into());
    }
    let keys = message.static_account_keys();
    let header = message.header();
    let signers = usize::from(header.num_required_signatures);
    let writable = |at: usize| {
        if at < signers {
            at < signers.saturating_sub(usize::from(header.num_readonly_signed_accounts))
        } else {
            at < keys
                .len()
                .saturating_sub(usize::from(header.num_readonly_unsigned_accounts))
        }
    };
    let key = |at: u8| {
        keys.get(usize::from(at))
            .copied()
            .ok_or("the hosted transaction names a key it does not have")
    };
    message
        .instructions()
        .iter()
        .map(|ix| {
            Ok(dad_venue::Instruction {
                program_id: key(ix.program_id_index)?,
                accounts: ix
                    .accounts
                    .iter()
                    .map(|&at| {
                        Ok(dad_venue::AccountMeta {
                            pubkey: key(at)?,
                            is_signer: usize::from(at) < signers,
                            is_writable: writable(usize::from(at)),
                        })
                    })
                    .collect::<Result<_, String>>()?,
                data: ix.data.clone(),
            })
        })
        .collect()
}

/// **A hosted `buildSwap` answer against `built`**, the same quote built
/// here.
pub fn compare_build(
    hosted: &Value,
    built: &Built,
    payer: &Address,
) -> Result<BuildCompared, String> {
    let text = |field: &str| hosted[field].as_str().unwrap_or("").to_string();
    let mut theirs = vec![
        format!("form {}", text("form")),
        format!("in {}", text("inAmount")),
        format!("out {}", text("outAmount")),
        format!("threshold {}", text("otherAmountThreshold")),
    ];
    theirs.extend(instruction_lines(payer, &hosted_instructions(hosted)?));
    // The hosted word for a route through the `swap` program.
    let form = match built.form {
        dad_assembler::Form::Direct => "direct",
        dad_assembler::Form::Route => "swap",
    };
    let threshold = match built.min_return {
        0 => built.max_amount_in,
        floor => floor,
    };
    let mut ours = vec![
        format!("form {form}"),
        format!("in {}", built.amount_in),
        format!("out {}", built.amount_out),
        format!("threshold {threshold}"),
    ];
    ours.extend(instruction_lines(payer, &built.instructions));
    Ok(BuildCompared {
        hosted: theirs,
        local: ours,
    })
}

/// The parameters of a hosted `buildSwap` of `quote` for `wallet`, in a
/// message of version 0.
pub fn build_params(quote: &Value, wallet: &Address) -> Value {
    json!({
        "quoteResponse": quote,
        "userPublicKey": wallet.to_string(),
        "wrapAndUnwrapSol": true,
        "txVersion": 0,
    })
}

/// A wallet of the bench's, for a build that names none.
pub fn a_wallet() -> Address {
    wallet(0)
}

/// Bytes in lower-case hex.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Bytes in base64 with the standard alphabet and padding.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let group = chunk
            .iter()
            .enumerate()
            .fold(0u32, |g, (i, b)| g | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(group >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Base58 with Bitcoin's alphabet, read. `None` for text that is not it.
pub fn unbase58(text: &str) -> Option<Vec<u8>> {
    const ALPHABET: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let mut digits: Vec<u8> = Vec::new();
    for c in text.bytes() {
        let mut carry = ALPHABET.iter().position(|a| *a == c)? as u32;
        for digit in digits.iter_mut() {
            carry += u32::from(*digit) * 58;
            *digit = carry as u8;
            carry >>= 8;
        }
        while carry > 0 {
            digits.push(carry as u8);
            carry >>= 8;
        }
    }
    let zeros = text.bytes().take_while(|c| *c == b'1').count();
    let mut out = vec![0u8; zeros];
    out.extend(digits.iter().rev());
    Some(out)
}
