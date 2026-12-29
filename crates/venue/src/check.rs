//! **What any pool of any module is held to**, without a program: the
//! descriptor of its venue and what its quotes and its legs do must be one
//! story.
//!
//! [`Info::pins`], [`Info::quotes_exact_out`] (and what a pool narrows it
//! to, [`Pool::quotes_exact_out`]) and [`Info::pays_another_wallet`] are
//! read by a route search and by an assembler BEFORE a leg is built. They
//! are worth something only if the module's own [`Pool::quote`] and
//! [`Pool::leg`] answer the same. A
//! module's tests call [`descriptor`] on its pools, and so does the proof
//! that runs the venue's real program; a module that says one thing in its
//! descriptor and does another fails here.
//!
//! What a venue says of a pool's account from its bytes alone, before the
//! pool is opened ([`Venue::names`], [`Venue::trading`], [`Venue::scan`]),
//! is how a caller puts the pool between its mints, learns that it
//! stopped, and finds it from a mint it does not derive: [`bytes`] holds
//! it to the pool opened from that account, and [`descriptor`] calls it.
//!
//! What a pool says an amount is worth before a swap moves it
//! ([`Pool::at_spot`]) is the reference its own quotes are measured
//! against, and is worth something only if it is the same rate at every
//! amount, both ways, and no quote beats it by more than the pool
//! declares ([`Pool::small_trade_bound`]). [`spot`] holds a pool to that
//! on a ladder of amounts.
//!
//! What a pool works out of its accounts ([`Pool::work_out`]) is worth
//! something only if it is what they read: [`worked_out`] holds a pool to
//! that, and its quotes to reading none of them.

mod worked;

pub use worked::{worked_out, worked_out_of, WorkedHeld};

use solana_address::Address;

use crate::account::{Account, Accounts, Clock, Held};
use crate::info::{Info, Role};
use crate::leg::{Decline, Leg, LegReq};
use crate::pool::{Pool, Side as PairSide};
use crate::quote::{Mode, Query, Refusal, Walk};
use crate::venue::{Named, Venue};

/// **Holds `pool` to its venue's descriptor on one swap**, and to what
/// `venue`, its module, says of its account ([`bytes`]).
///
/// `req` is a swap the pool prices and builds for its trader: an exact-in
/// request with the amounts of a quote on the state `accounts` holds,
/// neither of them zero. `another` is a wallet that is not the trader. A
/// request that is not such a swap is an error of the check's caller, and
/// is said so. The same swap is then asked four other ways, and each must
/// answer what the descriptor says:
///
/// 1. as an exact-out leg: built, with its data verbatim
///    (`amount_in_at` and `amount_in_mask` `None`), where [`Info::pins`]; declined as
///    `exact_out_shape` elsewhere;
/// 2. as an exact-out query for `req.amount_out`: anything but
///    `unsupported` (a number, or a refusal about the pool's state) where
///    the pool says it quotes one ([`Pool::quotes_exact_out`]);
///    `unsupported` elsewhere. A pool says so only where its venue's
///    descriptor does ([`Info::quotes_exact_out`]);
/// 3. for `another`: built, paying into another account than the trader's
///    and naming no other signer, where [`Info::pays_another_wallet`];
///    declined as `recipient` elsewhere;
/// 4. for twice the output, where the pool's own instruction may be sent
///    alone ([`Pool::requires_swap_program`] is `false`): declined, or
///    built with other data. An instruction that is the same whatever
///    minimum is asked holds none, and nothing else in a transaction that
///    sends it alone does.
///
/// Where the pool names accounts it must know of the trader
/// ([`Pool::trader_needs`]), the swap is asked once more with none of them
/// held: its leg is declined `not_held` on one of them, and the leg a
/// search measures ([`Pool::leg_shape`]) is built, counting no less than
/// the trader's own.
///
/// And where the leg names an address that holds lamports alone, or
/// nothing, a creation it declares there over nothing it declares over
/// the lamports too ([`funded`]), for `req`'s payer and for `another`.
///
/// The vaults the pool's account names ([`Venue::names`]) are accounts of
/// the trader's own leg. Every leg built here pays ahead of its swap no
/// more rent than it declares, and only by its `before`
/// ([`rent_ahead_fits`]).
///
/// The error says which of these does not hold.
pub fn descriptor(
    venue: &dyn Venue,
    pool: &dyn Pool,
    req: &LegReq,
    another: &Address,
    accounts: &dyn Accounts,
    clock: &Clock,
) -> Result<(), String> {
    let info: &Info = pool.info();
    let pair = pool.pair();
    let name = info.name;
    let named = held_bytes(venue, pool, accounts, clock)?;
    if req.mode != Mode::ExactIn || req.pays_another_wallet() || *another == req.trader {
        return Err(format!(
            "{name}: the check wants an exact-in request for its trader, and another wallet"
        ));
    }
    if req.amount_in == 0 || req.amount_out == 0 {
        return Err(format!(
            "{name}: the check wants the amounts of a quote, and one of the request's is zero"
        ));
    }
    let own = pool
        .leg(req, accounts, clock)
        .map_err(|d| format!("{name}: the request itself is declined: {d}"))?;
    rent_ahead_fits(name, &own)?;
    if own.amount_in_mask.is_some() && own.amount_in_at.is_none() {
        return Err(format!(
            "{name}: a leg names a mask for its input amount and no place for it"
        ));
    }
    let vaults = named.iter().flat_map(|named| named.vaults.iter().flatten());
    for vault in vaults {
        if !own.swap.accounts.iter().any(|meta| meta.pubkey == *vault) {
            return Err(format!(
                "{name}: the pool's account names {vault} a vault, and its leg does not name it"
            ));
        }
    }
    // What refuses the swap asked the ordinary way says nothing of the
    // others.
    let asked = Query {
        accounts,
        clock,
        input: req.input,
        amount: req.amount_in,
        mode: Mode::ExactIn,
        walk: req.walk,
    };
    if let Err(refusal) = pool.quote(&asked) {
        return Err(format!(
            "{name}: the request is not a swap the pool quotes: {}",
            refusal.label()
        ));
    }

    // 1. The exact-out leg.
    let pins = info.pins(&pair, &req.input);
    let exact_out = LegReq {
        mode: Mode::ExactOut,
        ..*req
    };
    match (pool.leg(&exact_out, accounts, clock), pins) {
        (Ok(leg), true) if leg.amount_in_at.is_none() && leg.amount_in_mask.is_none() => {}
        (Ok(_), true) => {
            return Err(format!(
                "{name}: an exact-out leg says where or how its input amount is written: it is \
                 sent verbatim"
            ))
        }
        (Ok(_), false) => {
            return Err(format!(
                "{name}: an exact-out leg is built where the venue does not pin"
            ))
        }
        (Err(Decline::ExactOutShape(_)), false) => {}
        (Err(d), false) => {
            return Err(format!(
                "{name}: where the venue does not pin, an exact-out leg is declined as \
                 exact_out_shape, not as {}",
                d.label()
            ))
        }
        (Err(d), true) => {
            return Err(format!(
                "{name}: the venue pins this side and its exact-out leg is declined: {d}"
            ))
        }
    }

    // 2. The exact-out query.
    let query = Query {
        accounts,
        clock,
        input: req.input,
        amount: req.amount_out,
        mode: Mode::ExactOut,
        walk: req.walk,
    };
    let quotes = pool.quotes_exact_out(&req.input);
    if quotes && !info.quotes_exact_out(&pair, &req.input) {
        return Err(format!(
            "{name}: the pool says it quotes an exact-out where its venue's descriptor says \
             the module does not"
        ));
    }
    match (pool.quote(&query), quotes) {
        (Err(Refusal::Unsupported(why)), true) => {
            return Err(format!(
                "{name}: the pool says exact-out is quoted here, and the query is \
                 unsupported: {why}"
            ))
        }
        (Err(Refusal::Unsupported(_)), false) | (_, true) => {}
        (other, false) => {
            return Err(format!(
                "{name}: an exact-out query is unsupported where the pool says it is not \
                 quoted, and this one answered {}",
                other.map_or_else(|r| r.label().to_string(), |q| q.amount.to_string())
            ))
        }
    }

    // 3. Another wallet.
    let pays = info.pays_another_wallet(&pair, &req.input);
    let theirs = LegReq {
        recipient: *another,
        ..*req
    };
    match (pool.leg(&theirs, accounts, clock), pays) {
        (Ok(leg), true) => {
            if leg.destination == own.destination {
                return Err(format!(
                    "{name}: a leg for another wallet pays into the trader's own account"
                ));
            }
            let stranger = leg
                .swap
                .accounts
                .iter()
                .chain(leg.before.iter().flat_map(|ix| ix.accounts.iter()))
                .find(|m| m.is_signer && m.pubkey != req.trader && m.pubkey != req.payer);
            if let Some(meta) = stranger {
                return Err(format!(
                    "{name}: a leg names {} as a signer, who is neither the trader nor the payer",
                    meta.pubkey
                ));
            }
        }
        (Ok(_), false) => {
            return Err(format!(
                "{name}: a leg for another wallet is built where the descriptor says the venue \
                 cannot pay one"
            ))
        }
        (Err(Decline::Recipient(_)), false) => {}
        (Err(d), false) => {
            return Err(format!(
                "{name}: where the venue cannot pay another wallet, the leg is declined as \
                 recipient, not as {}",
                d.label()
            ))
        }
        (Err(d), true) => {
            return Err(format!(
                "{name}: the descriptor says another wallet is paid, and the leg is declined: {d}"
            ))
        }
    }

    // 4. The minimum.
    let doubled = LegReq {
        amount_out: req.amount_out.saturating_mul(2),
        slippage_bps: 0,
        ..*req
    };
    if !pool.requires_swap_program(&req.input, req.mode) {
        if let Ok(leg) = pool.leg(&doubled, accounts, clock) {
            if leg.swap.data == own.swap.data {
                return Err(format!(
                    "{name}: a leg asked for twice the output is the same instruction: it \
                     carries no minimum, and the pool does not say it requires the `swap` \
                     program"
                ));
            }
        }
    }

    // 5. The trader's accounts the pool must know, none of them held.
    unjudged(pool, req, &own, accounts, clock)?;

    // An address that holds lamports alone, or nothing.
    funded(pool, req, another, accounts, clock).map(|_| ())
}

/// `accounts`, but that `keys` are not held.
struct Without<'a> {
    accounts: &'a dyn Accounts,
    keys: &'a [Address],
}

impl Accounts for Without<'_> {
    fn get(&self, key: &Address) -> Held {
        match self.keys.contains(key) {
            true => Held::NotHeld,
            false => self.accounts.get(key),
        }
    }
}

/// **A wallet not known is measured and never built for**: `own` is the
/// leg of `req` on `accounts`.
fn unjudged(
    pool: &dyn Pool,
    req: &LegReq,
    own: &Leg,
    accounts: &dyn Accounts,
    clock: &Clock,
) -> Result<(), String> {
    let name = pool.info().name;
    let keys = pool.trader_needs(&req.trader);
    if keys.is_empty() {
        return Ok(());
    }
    let without = Without {
        accounts,
        keys: &keys,
    };
    match pool.leg(req, &without, clock) {
        Err(Decline::NotHeld(key)) if keys.contains(&key) => {}
        other => {
            return Err(format!(
                "{name}: with no account the pool must know of the trader held, the leg is \
                 declined as not_held on one of them, and this one is {}",
                other.map_or_else(|d| d.to_string(), |_| "built".to_string())
            ))
        }
    }
    let shape = pool.leg_shape(req, &without, clock).map_err(|d| {
        format!(
            "{name}: the leg a search measures is declined for an account of the trader's, and no \
             route through the pool can be quoted: {d}"
        )
    })?;
    let counts = |leg: &Leg| {
        let ixs = || leg.before.iter().chain([&leg.swap]);
        [
            ("instructions", ixs().count() as u64),
            ("accounts", ixs().map(|ix| ix.accounts.len() as u64).sum()),
            ("bytes of data", ixs().map(|ix| ix.data.len() as u64).sum()),
            ("token accounts", leg.token_accounts.len() as u64),
            ("lamports of rent", leg.payer_rent),
            ("compute units", u64::from(leg.compute_units)),
        ]
    };
    for ((what, measured), (_, built)) in counts(&shape).into_iter().zip(counts(own)) {
        if measured < built {
            return Err(format!(
                "{name}: the leg a search measures counts {measured} {what}, and the trader's own \
                 has {built}"
            ));
        }
    }
    Ok(())
}

/// **The rent a leg pays ahead is of its own rent, and is paid by its
/// `before`**: never more than [`Leg::payer_rent`], and nothing where the
/// leg has no instruction to run ahead of its swap.
pub fn rent_ahead_fits(name: &str, leg: &Leg) -> Result<(), String> {
    if leg.rent_ahead > leg.payer_rent {
        return Err(format!(
            "{name}: the leg pays {} of rent ahead of its swap, more than the {} it declares",
            leg.rent_ahead, leg.payer_rent
        ));
    }
    if leg.before.is_empty() && leg.rent_ahead != 0 {
        return Err(format!(
            "{name}: the leg pays {} of rent ahead of its swap, and runs nothing ahead of it",
            leg.rent_ahead
        ));
    }
    Ok(())
}

/// The System program's address: the owner of what is at an address
/// anyone has sent lamports to, and of nothing a program made there.
const SYSTEM_PROGRAM: Address = Address::new_from_array([0; 32]);

/// Lamports past the rent of any account: the largest an account can be,
/// ten mebibytes, at a rate a thousand times the chain's.
const PAST_ANY_RENT: u64 = 1 << 50;

/// What [`funded`] held, counted. A caller pins the counts: a state that
/// stops putting an address before the leg holds less, and shows here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FundedHeld {
    /// The addresses held, for each payer: each one a leg names writable
    /// and not as a signer, where nothing a program made is.
    pub addresses: u32,
    /// Of those, the ones at which the leg declares a rent.
    pub created: u32,
}

/// `accounts`, but for one address, which holds nothing (`lamports` 0)
/// or `lamports` and no data, as the System program's.
struct OnlyLamports<'a> {
    accounts: &'a dyn Accounts,
    key: Address,
    lamports: u64,
}

impl Accounts for OnlyLamports<'_> {
    fn get(&self, key: &Address) -> Held {
        if *key != self.key {
            return self.accounts.get(key);
        }
        if self.lamports == 0 {
            return Held::Absent;
        }
        Held::Present(Account {
            data: std::sync::Arc::from(&[][..]),
            owner: SYSTEM_PROGRAM,
            lamports: self.lamports,
        })
    }
}

/// **A leg declares a creation over lamports alone as where nothing
/// is.** Anyone can send lamports to an address: what is there is then
/// an account of the System program with lamports and no data, and a
/// venue's program that creates its account there creates it all the
/// same, over the lamports, taking only what they lack of the rent. The
/// leg declares that creation: its rent less those lamports, to nothing,
/// and its compute.
///
/// For each payer, `req`'s and `another`, and each address the leg of
/// `req` names writable and not as a signer, which `accounts` holds as
/// absent or as such lamports, the leg is built again over the address
/// holding nothing, a lamport, and from there to past any rent. With `r`
/// what lamports past any rent lower the rent it declares over nothing
/// by (where it is declined past any rent, what one lamport lowers it
/// by):
///
/// 1. over `l` lamports it declares the rent it declares over nothing
///    less `min(l, r)`, at `l` of a lamport, `r − 1`, `r` and `r + 1`;
/// 2. where `r` is more than nothing, the leg declares a creation there
///    over nothing: over lamports it declares no less compute than over
///    nothing, and it is built at every one of these amounts, an address
///    of lamports being no reason to decline a creation it declares.
///
/// Where `r` is nothing the leg declares no creation there that the
/// lamports pay, and it may be declined over them: a program that calls
/// the System program's `create_account` itself is refused over lamports
/// (`AccountAlreadyInUse`), and the runtime refuses a transfer of less
/// than the rent into a wallet that holds nothing. A leg declined over
/// nothing declares nothing there, and the address is not held. A payer
/// whose leg is declined on `accounts` as they are is not held: no leg
/// names an address there ([`descriptor`] wants the request's own leg
/// built first).
///
/// **What this does not hold.** That `r` is the rent the program takes,
/// and that a leg which declares nothing at an address creates nothing
/// there: no bytes say what a program creates. Nor what a creation costs
/// in compute: the second point is a floor on the whole leg, not the cost
/// of the creation over lamports, which can be more (three calls of the
/// System program where one creates over nothing). The venue's program
/// run on the address funded holds both, and the bench holds each swap
/// to the compute it burns (`proof::holds` in the conformance bench).
///
/// The error says which does not hold, at which address.
pub fn funded(
    pool: &dyn Pool,
    req: &LegReq,
    another: &Address,
    accounts: &dyn Accounts,
    clock: &Clock,
) -> Result<FundedHeld, String> {
    let name = pool.info().name;
    let mut held = FundedHeld::default();
    for (n, payer) in [req.payer, *another].into_iter().enumerate() {
        if n == 1 && payer == req.payer {
            continue;
        }
        let req = LegReq { payer, ..*req };
        let Ok(leg) = pool.leg(&req, accounts, clock) else {
            continue;
        };
        let wallets = [req.trader, req.payer, req.recipient];
        let mut seen: Vec<Address> = Vec::new();
        let named = leg
            .before
            .iter()
            .chain([&leg.swap])
            .flat_map(|ix| ix.accounts.iter())
            .filter(|meta| meta.is_writable && !meta.is_signer);
        for meta in named {
            let key = meta.pubkey;
            if wallets.contains(&key) || seen.contains(&key) {
                continue;
            }
            seen.push(key);
            let empty = match accounts.get(&key) {
                Held::Absent => true,
                Held::Present(account) => {
                    account.owner == SYSTEM_PROGRAM && account.data.is_empty()
                }
                Held::NotHeld => false,
            };
            if !empty {
                continue;
            }
            let over = |lamports: u64| {
                let at = OnlyLamports {
                    accounts,
                    key,
                    lamports,
                };
                pool.leg(&req, &at, clock).map_err(|d| {
                    format!(
                        "{name}: paid by {payer}, the leg is declined where {key} holds {lamports} \
                         lamports and nothing a program made: {d}"
                    )
                })
            };
            // Declined over nothing: no creation is declared there.
            let Ok(nothing) = over(0) else {
                continue;
            };
            rent_ahead_fits(name, &nothing)?;
            let r = match over(PAST_ANY_RENT) {
                Ok(past) => nothing
                    .payer_rent
                    .checked_sub(past.payer_rent)
                    .ok_or_else(|| {
                        format!(
                            "{name}: paid by {payer}, the leg declares a rent of {} where {key} \
                             holds nothing, and more, {}, where it holds past any rent",
                            nothing.payer_rent, past.payer_rent
                        )
                    })?,
                // Declined past any rent: a decline of a creation the leg
                // declares over nothing, where a lamport lowers its rent.
                Err(declined) => match over(1) {
                    Ok(one) if one.payer_rent < nothing.payer_rent => return Err(declined),
                    _ => 0,
                },
            };
            held.addresses += 1;
            held.created += u32::from(r != 0);
            for lamports in [1, r.saturating_sub(1), r, r.saturating_add(1)] {
                if lamports == 0 {
                    continue;
                }
                let leg = match over(lamports) {
                    Ok(leg) => leg,
                    // No creation declared: a decline is the program's to
                    // have.
                    Err(_) if r == 0 => continue,
                    Err(declined) => return Err(declined),
                };
                rent_ahead_fits(name, &leg)?;
                let rent = nothing.payer_rent - lamports.min(r);
                if leg.payer_rent != rent {
                    return Err(format!(
                        "{name}: paid by {payer}, the leg declares a rent of {} where {key} holds \
                         {lamports} lamports and nothing a program made, and {} where it holds \
                         nothing: the lamports pay {} of the {r} it declares there, and the rent \
                         is {rent}",
                        leg.payer_rent,
                        nothing.payer_rent,
                        lamports.min(r)
                    ));
                }
                if r != 0 && leg.compute_units < nothing.compute_units {
                    return Err(format!(
                        "{name}: paid by {payer}, the leg creates an account at {key}, and \
                         declares {} compute units where the address holds {lamports} lamports, \
                         {} where it holds nothing: the creation is no cheaper over lamports",
                        leg.compute_units, nothing.compute_units
                    ));
                }
            }
        }
    }
    Ok(held)
}

/// The length of a token account, and where Token-2022 says what an
/// account longer than that is: an account (2) or a mint (1).
const TOKEN_ACCOUNT_LEN: usize = 165;
const ACCOUNT_TYPE_ACCOUNT: u8 = 2;
/// Where a token account says who holds it.
const OWNER_AT: usize = 32;

/// `true` for a token account of `side`'s mint, under its token program.
fn token_account_of(account: &Account, side: &PairSide) -> bool {
    let d = &account.data;
    account.owner == side.token_program
        && (d.len() == TOKEN_ACCOUNT_LEN || d.get(TOKEN_ACCOUNT_LEN) == Some(&ACCOUNT_TYPE_ACCOUNT))
        && d.get(..32) == Some(&side.mint.to_bytes()[..])
}

/// The amount the trading check quotes, each way: whether a pool trades
/// does not depend on it.
const TRADING_AMOUNT: u64 = 1_000;

/// **Holds what `venue` says of `pool`'s account from its bytes alone** to
/// the pool opened from it, on the state `accounts` holds at `clock`: the
/// pool's own account and every account its quotes read are held.
///
/// 1. **names** ([`Venue::names`], or [`Venue::names_pair`] of an account
///    of several pairs): the account's two mints are the
///    pool's pair, base then quote, and the vault named for a mint is the
///    token account of that mint the pool reads, where it reads one, and
///    a token account of that mint wherever it is held. None may be named
///    for a mint where the account does not carry the address of the one
///    the pool reads. Where the pool
///    reads several of a mint (a fee vault its leg reads to know whether
///    the swap creates it), the one named is held by the owner of the
///    other vault named, as a pool's two vaults are. No answer is held
///    only where the account does not carry both mints;
/// 2. **trading** ([`Venue::trading`]): an answer for every pool the venue
///    opens. Where the bytes stop the pool, a quote of it is `inactive`
///    either way. Where they do not, a quote can still be `inactive` for
///    the clock or another account, and the check cannot tell that from
///    the bytes': a caller pins which of its cases are;
/// 3. **scan** ([`Venue::scan`]): for each mint the account carries, a
///    scan of that mint finds the pool, where the pool is not derived
///    from one of its mints ([`Venue::derive`]) nor known for one
///    ([`Venue::known`]), or the venue gives scans of that mint at all.
///
/// The error says which does not hold.
pub fn bytes(
    venue: &dyn Venue,
    pool: &dyn Pool,
    accounts: &dyn Accounts,
    clock: &Clock,
) -> Result<(), String> {
    held_bytes(venue, pool, accounts, clock).map(|_| ())
}

/// [`bytes`], and the pair the account names, where it names one.
fn held_bytes(
    venue: &dyn Venue,
    pool: &dyn Pool,
    accounts: &dyn Accounts,
    clock: &Clock,
) -> Result<Option<Named>, String> {
    let info = venue.info();
    let name = info.name;
    if pool.info().id != info.id {
        return Err(format!(
            "{name}: the pool is a market of {}, not of this venue",
            pool.info().name
        ));
    }
    let key = pool.key();
    let Held::Present(account) = accounts.get(&key) else {
        return Err(format!("{name}: the pool's own account {key} is not held"));
    };
    let data = &account.data[..];
    if info.role(&account.owner, data) != Some(Role::Pool) {
        return Err(format!(
            "{name}: the pool's account is not one the venue watches as a pool"
        ));
    }
    let pair = pool.pair();
    let sides = [pair.base, pair.quote];
    let carries = |mint: &Address| {
        let mint = mint.to_bytes();
        data.windows(32).any(|field| field == mint)
    };

    // 1. The pair: of an account of several, the pool's own.
    let named = (0..venue.pairs(data))
        .filter_map(|at| venue.names_pair(Role::Pool, data, at))
        .find(|named| named.mints == sides.map(|side| side.mint))
        .or_else(|| venue.names(Role::Pool, data));
    match named {
        None if sides.iter().all(|side| carries(&side.mint)) => {
            return Err(format!(
                "{name}: the pool's account carries both its mints, and the venue names no pair \
                 from it"
            ))
        }
        None => {}
        Some(named) => {
            if named.mints != [pair.base.mint, pair.quote.mint] {
                return Err(format!(
                    "{name}: the account names the pair {} and {}, and the pool opens as a \
                     market of {} in {}",
                    named.mints[0], named.mints[1], pair.base.mint, pair.quote.mint
                ));
            }
            let mut read = pool.reads(&pair.base.mint, Walk::WIDEST, accounts);
            read.extend(pool.reads(&pair.quote.mint, Walk::WIDEST, accounts));
            // Who holds each vault named, as its token account says.
            let holder = |vault: Option<Address>, side: &PairSide| match vault
                .map(|vault| accounts.get(&vault))
            {
                Some(Held::Present(a)) if token_account_of(&a, side) => a
                    .data
                    .get(OWNER_AT..OWNER_AT + 32)
                    .and_then(|owner| <[u8; 32]>::try_from(owner).ok()),
                _ => None,
            };
            let holders = [
                holder(named.vaults[0], &sides[0]),
                holder(named.vaults[1], &sides[1]),
            ];
            for (at, (side, vault)) in sides.iter().zip(named.vaults).enumerate() {
                // The token account of the mint the pool reads, where it
                // reads one. Where it reads several (a fee vault a leg
                // reads to know whether its swap creates it is one too),
                // none is told apart as the vault by its address: the one
                // named is held by the owner of the other vault named, as
                // a pool's two vaults are, where a fee vault is another's.
                let mut vaults = read.iter().filter(|key| {
                    matches!(accounts.get(key), Held::Present(a) if token_account_of(&a, side))
                });
                let first = vaults.next();
                let several = vaults.any(|other| Some(other) != first);
                if several {
                    if let [Some(own), Some(other)] = [holders[at], holders[1 - at]] {
                        if own != other {
                            return Err(format!(
                                "{name}: the pool reads several token accounts of {}, and the \
                                 one its account names its vault is not held by the owner of \
                                 its other vault",
                                side.mint
                            ));
                        }
                    }
                }
                // One token account read, held by another than the owner of
                // both vaults the account names, is not the pool's vault: a
                // fee vault a leg reads where the pool reads none of its own.
                let anothers = |read: &Address| match [holders[at], holders[1 - at]] {
                    [Some(own), Some(other)] if own == other => {
                        matches!(holder(Some(*read), side), Some(h) if h != own)
                    }
                    _ => false,
                };
                // None named, of an address the account does not carry: it
                // names none.
                let unnamed = |read: &Address| vault.is_none() && !carries(read);
                if let Some(read) = first.filter(|read| {
                    !several && vault != Some(**read) && !anothers(read) && !unnamed(read)
                }) {
                    return Err(format!(
                        "{name}: the pool reads {read}, a token account of {}, and its account \
                         names {} its vault",
                        side.mint,
                        vault.map_or_else(|| "none".to_string(), |v| v.to_string())
                    ));
                }
                let held = vault.map(|vault| (vault, accounts.get(&vault)));
                if let Some((vault, Held::Present(a))) = held {
                    if !token_account_of(&a, side) {
                        return Err(format!(
                            "{name}: the account names {vault} the vault of {}, and it is no \
                             token account of that mint",
                            side.mint
                        ));
                    }
                }
            }
        }
    }

    // 2. Whether it trades: something, for a pool the venue opens; and
    // where the bytes stop it, no quote either way.
    let Some(trades) = venue.trading(Role::Pool, data) else {
        return Err(format!(
            "{name}: the venue does not say from its account whether a pool it opens trades"
        ));
    };
    for input in sides.map(|side| side.mint).iter().filter(|_| !trades) {
        let quoted = pool.quote(&Query {
            accounts,
            clock,
            input: *input,
            amount: TRADING_AMOUNT,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        });
        if !matches!(quoted, Err(Refusal::Inactive(_))) {
            return Err(format!(
                "{name}: the pool's account says it does not trade, and a quote of {input} \
                 answers {}",
                quoted.map_or_else(|r| r.label().to_string(), |q| q.amount.to_string())
            ));
        }
    }

    // 3. Found from its mints.
    let derived = sides.iter().any(|side| {
        venue.derive(&side.mint).iter().any(|c| c.pool == key)
            || venue.known(&side.mint).contains(&key)
    });
    for side in sides.iter().filter(|side| carries(&side.mint)) {
        let scans = venue.scan(&side.mint);
        let found = scans.iter().any(|scan| scan.matches(&account.owner, data));
        if !found && (!derived || !scans.is_empty()) {
            return Err(format!(
                "{name}: the pool's account carries {}, and no scan of that mint finds it",
                side.mint
            ));
        }
    }
    Ok(named)
}

/// What [`spot`] held, counted. A caller pins the counts: a ladder that
/// stops meeting the pool's quotes holds less, and shows here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpotHeld {
    /// The amounts the pool answered for, each as an input and as an
    /// output.
    pub answered: u32,
    /// The exact-in quotes held to the answer: each pays no more.
    pub quoted: u32,
    /// The exact-out quotes held to the answer: each takes no less.
    pub pinned: u32,
    /// **Of those, the quotes that beat their answer**, each within the
    /// bound its pool declares ([`Pool::small_trade_bound`]): an exact-in
    /// quote paid over it, a pinned one that takes under it. Nothing on a
    /// pool that declares none.
    pub beaten: u32,
    /// The amounts the pool refused, each as an input and as an output,
    /// for the one reason it gave them all.
    pub refused: u32,
    /// **How near a quote of the ladder came to the answer**: the least
    /// an exact-in quote fell short of what its amount is worth at the
    /// spot rate, in parts per million of it, rounded up. `None` where no
    /// quote was held.
    pub nearest_ppm: Option<u64>,
    /// **The amounts at which the pool's own quotes point to the answer**
    /// (the twelfth point of [`spot`]). Nothing where no amount of the
    /// ladder could tell: the rate is then held by nothing here, and a
    /// caller that pins this sees it.
    pub pointed: u32,
}

/// What the atoms a swap rounds are held under, where a pool's quotes are
/// asked what price they point to ([`spot`], the twelfth point): an amount
/// tells where it is worth this many times what one atom is worth, and an
/// atom.
pub const SPOT_DEPTH: u128 = 1 << 20;

/// How near the answer is to the price a pool's quotes point to, where
/// they tell ([`spot`], the twelfth point): within one part in this many.
/// A rate that leaves out a fee of less passes.
pub const SPOT_SLACK: u128 = 1 << 14;

/// One side of what an answer says of the rate: a fraction, output over
/// input.
type Side = Option<(u128, u128)>;

/// Something a pool said at its spot rate: `answer` for `amount`.
#[derive(Debug, Clone, Copy)]
struct Said {
    amount: u64,
    mode: Mode,
    answer: u64,
}

impl std::fmt::Display for Said {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.mode {
            Mode::ExactIn => write!(f, "{} of the input is worth {}", self.amount, self.answer),
            Mode::ExactOut => write!(f, "{} of the output costs {}", self.amount, self.answer),
        }
    }
}

/// **The rates every answer heard so far is the exact rounding of**: more
/// than `over`, and `at_most` at most, each a fraction of two numbers
/// under 2⁶⁴ (output over input) with the answer that says so.
///
/// `⌈a · r⌉ = w` says `(w − 1) / a < r ≤ w / a`, and `⌊a / r⌋ = c` says
/// `a / (c + 1) < r ≤ a / c`. An answer that is the most a u64 holds is
/// that much at least, and says one side only; so does a cost of nothing.
#[derive(Debug, Default)]
struct OneRate {
    over: Option<((u128, u128), Said)>,
    at_most: Option<((u128, u128), Said)>,
}

impl OneRate {
    /// The two sides an answer says of the rate, between the amounts the
    /// pool itself moves: what `kept` leaves of a transfer of the input
    /// and of the output. `Err` where the answer is not one a transfer
    /// leaves.
    fn sides(said: Said, kept: Option<&Kept<'_>>) -> Result<(Side, Side), String> {
        let most = u64::MAX;
        let wide = |x: u64| u128::from(x);
        // What the pool takes for an input, what it sends for an output:
        // each a span where a mint withholds, since two amounts sent can
        // leave the same.
        let Some(kept) = kept else {
            let (amount, answer) = (wide(said.amount), wide(said.answer));
            return Ok(match said.mode {
                Mode::ExactIn if said.answer == most => (Some((answer - 1, amount)), None),
                Mode::ExactIn => (
                    answer.checked_sub(1).map(|under| (under, amount)),
                    Some((answer, amount)),
                ),
                // A cost cut at a u64 says one side, a cost of nothing
                // the other.
                Mode::ExactOut => (
                    (said.answer != most).then_some((amount, answer + 1)),
                    (said.answer != 0).then_some((amount, answer)),
                ),
            });
        };
        match said.mode {
            Mode::ExactIn => {
                // `said.amount` is sent, `taken` arrives; the pool sends
                // `⌈taken · r⌉`, of which `said.answer` is left.
                let taken = wide((kept.input)(said.amount));
                if said.answer == most {
                    return Ok(((taken != 0).then_some((wide(most) - 1, taken)), None));
                }
                let least = least_sent(kept.output, said.answer);
                // The last that leaves it: an atom under the first that
                // leaves more, where one does.
                let more = least_sent(kept.output, said.answer + 1);
                let greatest = if (kept.output)(more) > said.answer {
                    more - 1
                } else {
                    most
                };
                if taken == 0 {
                    // Nothing arrives: the pool sends nothing.
                    return if least == 0 {
                        Ok((None, None))
                    } else {
                        Err(format!("{said}, and its mint leaves nothing of the amount"))
                    };
                }
                // Something arrives: the pool sends an atom at least.
                Ok((
                    Some((wide(least.max(1)) - 1, taken)),
                    Some((wide(greatest), taken)),
                ))
            }
            Mode::ExactOut => {
                // The pool sends `sent` for `said.amount` to be left, and
                // takes `⌊sent / r⌋`: the least amount sent that leaves
                // it is `said.answer`.
                let sent = least_sent(kept.output, said.amount);
                if (kept.output)(sent) < said.amount {
                    // No transfer leaves that much: it costs more than
                    // there is.
                    return Ok((None, None));
                }
                let sent = wide(sent);
                let takes_at_most = wide((kept.input)(said.answer));
                let takes_at_least = match said.answer.checked_sub(1) {
                    Some(less) => wide((kept.input)(less)) + 1,
                    None => 0,
                };
                let over = (said.answer != most).then_some((sent, takes_at_most + 1));
                let at_most = (takes_at_least != 0).then_some((sent, takes_at_least));
                Ok((over, at_most))
            }
        }
    }

    /// Takes one more answer. `Err` where no rate gives it and the ones
    /// before it, with the two answers that leave none.
    fn hear(&mut self, said: Said, kept: Option<&Kept<'_>>) -> Result<(), String> {
        let (over, at_most) = Self::sides(said, kept)?;
        // `x` is under `y`, as fractions: every number is under 2⁶⁵.
        let under = |x: (u128, u128), y: (u128, u128)| x.0 * y.1 < y.0 * x.1;
        if let Some(over) = over {
            if self.over.is_none_or(|(held, _)| under(held, over)) {
                self.over = Some((over, said));
            }
        }
        if let Some(at_most) = at_most {
            if self.at_most.is_none_or(|(held, _)| under(at_most, held)) {
                self.at_most = Some((at_most, said));
            }
        }
        match (self.over, self.at_most) {
            (Some((over, low)), Some((at_most, high))) if !under(over, at_most) => Err(format!(
                "no one rate gives both answers: {low}, and {high}. An answer is the exact \
                 rounding of its amount at the pool's rate, between the amounts its mints leave"
            )),
            _ => Ok(()),
        }
    }
}

/// The least amount sent of which `kept` leaves `left` at least; the most
/// a u64 holds where none does. `kept` never falls as the amount rises.
fn least_sent(kept: &dyn Fn(u64) -> u64, left: u64) -> u64 {
    let (mut under, mut reaches) = (0u64, u64::MAX);
    if kept(under) >= left {
        return under;
    }
    // `kept(under) < left`, and `reaches` is the answer or past it.
    while reaches - under > 1 {
        let middle = under + (reaches - under) / 2;
        if kept(middle) >= left {
            reaches = middle;
        } else {
            under = middle;
        }
    }
    reaches
}

/// **What the mints of a pool leave of a transfer**, for [`spot_net`]:
/// what arrives of an amount sent of the input, and of an amount the pool
/// sends of the output. Each is the mint's own arithmetic at the clock of
/// the check, worked by the caller and not by the module: it never falls
/// as the amount rises, and leaves an atom more for an atom more at most.
pub struct Kept<'a> {
    pub input: &'a dyn Fn(u64) -> u64,
    pub output: &'a dyn Fn(u64) -> u64,
}

/// Three mints: a pool has two, so one of them is not a pool's.
const NO_MINT: [Address; 3] = [
    Address::new_from_array([0xA5; 32]),
    Address::new_from_array([0x5A; 32]),
    Address::new_from_array([0xC3; 32]),
];

/// The amounts at which [`spot`] asks of every pool whether it answers: one
/// atom, an amount as the search asks, and the most there is.
pub const SPOT_ENDS: [u64; 3] = [1, 1 << 32, u64::MAX];

/// **Holds what `pool` says amounts of `input` are worth at its spot rate
/// ([`Pool::at_spot`]) to the page of [`crate::spot`]**, on `amounts`,
/// none of them zero, and on the state `accounts` holds.
///
/// Whatever the pool's state:
///
/// 1. an amount of zero is `degenerate`, both ways;
/// 2. a mint that is not the pool's is refused as a quote of it is;
/// 3. whether there is a number does not depend on the amount or on the
///    mode: every amount is answered both ways, or every one is refused
///    for one reason. Held at [`SPOT_ENDS`] too, whatever `amounts` are:
///    the search asks a pool that refuses once, and not at each amount.
///
/// Where the pool refuses:
///
/// 4. no quote of any of the amounts has a number, either way: a pool
///    that prices a swap has a price.
///
/// Where it answers, for every amount `a`:
///
/// 5. **never worse than a swap**: an exact-in quote of `a` pays no more
///    than the answer, and a quote that pins `a` of the output, where the
///    pool quotes one ([`Pool::quotes_exact_out`]), takes no less, but by
///    the bound the pool declares for `a` that way
///    ([`Pool::small_trade_bound`]); a pool with no spot answer declares
///    none ([`SpotHeld::beaten`] counts the quotes that beat it);
/// 6. a quote refused because the pool does not trade or is of a kind the
///    module does not price (`inactive`, `unsupported`, with the input
///    pinned) is a refusal of the spot answer too: it does not answer
///    there. A way whose venue only pins the output is `unsupported` with
///    the input pinned and has its answer: the pool quotes it the other
///    way ([`Pool::quotes_exact_out`]);
/// 7. **linear**: the answer for `2a` is twice the answer for `a`, an
///    atom of rounding apart: one less at most as an input (rounded up),
///    one more at most as an output (rounded down); past a u64 it is
///    [`u64::MAX`];
/// 8. **one rate both ways**: what `a` of the input is worth costs `a` at
///    least, and what `a` of the output costs is worth `a` at most;
/// 9. **monotone**: a larger amount is never worth less, nor costs less;
/// 10. an amount of the input is worth an atom at least: the answer is
///     rounded up, and a rate of nothing is a refusal;
/// 11. **one rate, rounded once**: there is a rate of which every answer
///     the check has is the exact rounding, as an input and as an
///     output: the answers for `a`, for `2a`, for what `a` is worth and
///     costs, and for an atom less and an atom more than `a`, which are
///     amounts of no ladder. An answer cut at a u64 is that much at
///     least;
/// 12. **the rate the pool's quotes point to**. Two swaps on one curve, of
///     `a` and of `2a`, paid `q₁` and `q₂`, point to the price before
///     either: `a` is worth `q₁ · q₂ / (2 · (q₂ − q₁))` there, the venue's
///     fee taken as the swaps were charged it. That holds of a constant
///     product, of a range of concentrated liquidity, and of orders at
///     one price. The check takes each amount of the ladder that can
///     tell: its answer is not cut at a u64 and is worth
///     [`SPOT_DEPTH`] times what one atom is worth and an atom, so that
///     the atoms a swap rounds are nothing of it; it is quoted with its
///     double and its quadruple; the double loses a sixteenth an atom at
///     most to its own size; and the quotes of `2a` and `4a` point to the
///     same price as those of `a` and `2a`, to a part in [`SPOT_SLACK`]:
///     the three are on one curve. At one such amount at least, the
///     answer is within a part in [`SPOT_SLACK`] of what the quotes point
///     to ([`SpotHeld::pointed`] counts them). A rate with a fee left out
///     is over it by the fee, at every amount.
///
/// The fifth holds where the pool's price only falls as a swap takes from
/// it: a caller gives the amounts its module says that of, and proves
/// what holds past them by itself.
///
/// **What this does not hold.** The twelfth says nothing where no amount
/// of the ladder can tell: a pool of few atoms, or one whose quotes are
/// on no one curve at any amount it has. [`SpotHeld::pointed`] is then
/// nothing, and the rate is held by nothing here. It cannot tell a fee
/// under a part in [`SPOT_SLACK`] from none. It fails a state whose first
/// atoms trade at a price its larger swaps never see (a few atoms of
/// liquidity at the pool's price, the rest elsewhere): there the answer
/// is right and the quotes point elsewhere, and a module holds such a
/// state by its own numbers. And nothing here holds that the quotes are
/// the program's, nor an answer at an amount the check did not ask: a
/// swap run on the venue's program at its quote does.
///
/// The error says which does not hold, and at which amount.
pub fn spot(
    pool: &dyn Pool,
    input: &Address,
    amounts: &[u64],
    walk: Walk,
    accounts: &dyn Accounts,
    clock: &Clock,
) -> Result<SpotHeld, String> {
    spot_net(pool, input, amounts, walk, accounts, clock, None)
}

/// **Whether `pool` has a spot answer for `input` does not depend on the
/// amount**: it is asked at [`SPOT_ENDS`], both ways, and answers each or
/// refuses each for one reason, which is returned. The third point of
/// [`spot`], alone: what holds a module whose ladder is its own.
pub fn spot_ends(
    pool: &dyn Pool,
    input: &Address,
    walk: Walk,
    accounts: &dyn Accounts,
    clock: &Clock,
) -> Result<Option<Refusal>, String> {
    let at_spot = |amount: u64, mode: Mode| {
        pool.at_spot(&Query {
            accounts,
            clock,
            input: *input,
            amount,
            mode,
            walk,
        })
    };
    let reason = at_spot(SPOT_ENDS[0], Mode::ExactIn).err();
    let said = |refusal: Option<&Refusal>| {
        refusal.map_or_else(|| "a number".to_string(), Refusal::to_string)
    };
    for amount in SPOT_ENDS {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            let refusal = at_spot(amount, mode).err();
            if refusal != reason {
                return Err(format!(
                    "{}: whether there is a spot answer depends on the pool's state alone, and \
                     {amount}, {mode:?}, is answered {} where 1 as an input was answered {}",
                    pool.info().name,
                    said(refusal.as_ref()),
                    said(reason.as_ref())
                ));
            }
        }
    }
    Ok(reason)
}

/// **[`spot`] on a pool one of whose mints withholds a part of a
/// transfer.** The answer takes what each mint withholds as it is charged
/// at the amount ([`crate::spot`]), so it is the exact rounding of one
/// rate between the amounts the pool itself moves, and not between the
/// trader's: `kept` says what those are. The seventh, eighth and tenth
/// points are then held as the eleventh holds them, between those
/// amounts, and an amount of which nothing arrives is worth nothing.
///
/// With no `kept` this is [`spot`].
pub fn spot_net(
    pool: &dyn Pool,
    input: &Address,
    amounts: &[u64],
    walk: Walk,
    accounts: &dyn Accounts,
    clock: &Clock,
    kept: Option<&Kept<'_>>,
) -> Result<SpotHeld, String> {
    let name = pool.info().name;
    let pair = pool.pair();
    if amounts.is_empty() || amounts.contains(&0) {
        return Err(format!(
            "{name}: the check wants amounts, and none of them zero"
        ));
    }
    let query = |input: &Address, amount: u64, mode: Mode| Query {
        accounts,
        clock,
        input: *input,
        amount,
        mode,
        walk,
    };
    let at_spot = |amount: u64, mode: Mode| pool.at_spot(&query(input, amount, mode));
    let quote = |amount: u64, mode: Mode| pool.quote(&query(input, amount, mode));
    let label = |answer: &Result<u64, Refusal>| match answer {
        Ok(amount) => amount.to_string(),
        Err(refusal) => refusal.to_string(),
    };

    // 1. Zero.
    for mode in [Mode::ExactIn, Mode::ExactOut] {
        let answer = at_spot(0, mode);
        if !matches!(answer, Err(Refusal::Degenerate(_))) {
            return Err(format!(
                "{name}: an amount of zero, {mode:?}, is degenerate, and the pool answers {}",
                label(&answer)
            ));
        }
    }

    // 2. A mint that is not the pool's.
    let Some(stranger) = NO_MINT.iter().find(|mint| !pair.has(mint)) else {
        return Err(format!(
            "{name}: the check has no mint that is not the pool's"
        ));
    };
    let first = amounts[0];
    let asked = pool.at_spot(&query(stranger, first, Mode::ExactIn));
    let quoted = pool
        .quote(&query(stranger, first, Mode::ExactIn))
        .map(|quoted| quoted.amount);
    if asked.is_ok() || asked != quoted {
        return Err(format!(
            "{name}: a mint that is not the pool's is refused as a quote of it is ({}), and the \
             pool answers {}",
            label(&quoted),
            label(&asked)
        ));
    }

    // 3. One answer for every amount and both modes: a number, or one
    // reason.
    let reason = spot_ends(pool, input, walk, accounts, clock)?;
    let mut held = SpotHeld::default();
    let mut answers = Vec::with_capacity(amounts.len());
    // Every answer the pool gives below, for the eleventh point; and the
    // amounts it quotes with what they are worth, for the twelfth.
    let mut said: Vec<Said> = Vec::new();
    let mut priced: Vec<(u64, u64, u64)> = Vec::new();
    let mut unpinned = 0u32;
    let hears = |amount: u64, mode: Mode, answer: &Result<u64, Refusal>| {
        answer.as_ref().ok().map(|answer| Said {
            amount,
            mode,
            answer: *answer,
        })
    };
    for &amount in amounts {
        let (worth, cost) = (
            at_spot(amount, Mode::ExactIn),
            at_spot(amount, Mode::ExactOut),
        );
        let (pays, takes) = (quote(amount, Mode::ExactIn), quote(amount, Mode::ExactOut));
        match (&reason, &worth, &cost) {
            (None, Ok(worth), Ok(cost)) => answers.push((amount, *worth, *cost)),
            (Some(reason), Err(worth), Err(cost)) if worth == reason && cost == reason => {
                // 4. A pool that prices a swap has a price; and one that
                // has none declares no bound of it.
                if let Some(quoted) = pays.as_ref().ok().or(takes.as_ref().ok()) {
                    return Err(format!(
                        "{name}: the pool has no spot answer ({reason}) and quotes {amount}: {}",
                        quoted.amount
                    ));
                }
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    let beat = pool.small_trade_bound(&query(input, amount, mode));
                    if beat != 0 {
                        return Err(format!(
                            "{name}: the pool has no spot answer ({reason}) and declares that a \
                             swap of {amount}, {mode:?}, beats it by {beat}"
                        ));
                    }
                }
                held.refused += 1;
                continue;
            }
            _ => {
                return Err(format!(
                    "{name}: whether there is a spot answer depends on the pool's state alone, \
                     and {amount} is answered {} as an input and {} as an output where 1 as an \
                     input was answered {}",
                    label(&worth),
                    label(&cost),
                    reason
                        .as_ref()
                        .map_or_else(|| "a number".to_string(), Refusal::to_string)
                ))
            }
        }
        said.extend(hears(amount, Mode::ExactIn, &worth));
        said.extend(hears(amount, Mode::ExactOut, &cost));
        let (worth, cost) = (worth.unwrap_or(0), cost.unwrap_or(0));
        held.answered += 1;

        // 10. Rounded up from a rate above nothing.
        if worth == 0 && kept.is_none() {
            return Err(format!(
                "{name}: {amount} of the input is worth nothing at the spot rate: the answer is \
                 rounded up, and a rate of nothing is a refusal"
            ));
        }

        // 5. Never worse than a swap, but by the bound the pool
        // declares; 6. no answer where the pool does not trade.
        let beat = |mode: Mode| pool.small_trade_bound(&query(input, amount, mode));
        let declared = |beat: u64| match beat {
            0 => String::new(),
            beat => format!(", and the {beat} the pool declares a swap beats it by"),
        };
        match &pays {
            Ok(quoted) if quoted.amount > worth.saturating_add(beat(Mode::ExactIn)) => {
                return Err(format!(
                    "{name}: a quote of {amount} pays {}, more than the {worth} it is worth at \
                     the spot rate{}",
                    quoted.amount,
                    declared(beat(Mode::ExactIn))
                ))
            }
            Ok(quoted) => {
                held.quoted += 1;
                held.beaten += u32::from(quoted.amount > worth);
                priced.push((amount, worth, quoted.amount));
                // An amount worth nothing, of which a mint leaves nothing,
                // is quoted nothing: held, and no measure of how near. A
                // quote over its answer is at it.
                if worth != 0 {
                    let short = u128::from(worth.saturating_sub(quoted.amount)) * 1_000_000;
                    let ppm = u64::try_from(short.div_ceil(u128::from(worth))).unwrap_or(u64::MAX);
                    held.nearest_ppm = Some(held.nearest_ppm.map_or(ppm, |least| least.min(ppm)));
                }
            }
            // A venue that only pins the output on that side is quoted there
            // the other way.
            Err(Refusal::Unsupported(_)) if pool.quotes_exact_out(input) => unpinned += 1,
            Err(refusal @ (Refusal::Inactive(_) | Refusal::Unsupported(_))) => {
                return Err(format!(
                    "{name}: a quote of {amount} is refused for the pool's state ({refusal}), \
                     and the spot answers {worth}"
                ))
            }
            Err(_) => {}
        }
        if pool.quotes_exact_out(input) {
            if let Ok(quoted) = &takes {
                let beat = beat(Mode::ExactOut);
                if quoted.amount.saturating_add(beat) < cost {
                    return Err(format!(
                        "{name}: a quote that pins {amount} of the output takes {}, less than \
                         the {cost} it costs at the spot rate{}",
                        quoted.amount,
                        declared(beat)
                    ));
                }
                held.pinned += 1;
                held.beaten += u32::from(quoted.amount < cost);
            }
        }

        // 7. Linear.
        if let Some(twice) = amount.checked_mul(2) {
            let (worth_2, cost_2) = (
                at_spot(twice, Mode::ExactIn),
                at_spot(twice, Mode::ExactOut),
            );
            said.extend(hears(twice, Mode::ExactIn, &worth_2));
            said.extend(hears(twice, Mode::ExactOut, &cost_2));
            let double = |x: u64| u128::from(x) * 2;
            let linear_in = match worth_2 {
                Ok(u64::MAX) => double(worth) >= u128::from(u64::MAX),
                Ok(w) => u128::from(w) == double(worth) || u128::from(w) + 1 == double(worth),
                Err(_) => false,
            };
            let linear_out = match cost_2 {
                Ok(u64::MAX) => double(cost) + 1 >= u128::from(u64::MAX),
                Ok(c) => u128::from(c) == double(cost) || u128::from(c) == double(cost) + 1,
                Err(_) => false,
            };
            if !linear_in && kept.is_none() {
                return Err(format!(
                    "{name}: {amount} of the input is worth {worth} and twice as much {}: not \
                     twice the answer, an atom of rounding apart",
                    label(&worth_2)
                ));
            }
            if !linear_out && kept.is_none() {
                return Err(format!(
                    "{name}: {amount} of the output costs {cost} and twice as much {}: not \
                     twice the answer, an atom of rounding apart",
                    label(&cost_2)
                ));
            }
        }

        // 8. One rate both ways.
        if worth != u64::MAX {
            let back = at_spot(worth, Mode::ExactOut);
            said.extend(hears(worth, Mode::ExactOut, &back));
            if !matches!(back, Ok(back) if back >= amount) && kept.is_none() {
                return Err(format!(
                    "{name}: {amount} of the input is worth {worth}, and {worth} of the output \
                     costs {}: less than {amount}",
                    label(&back)
                ));
            }
        }
        if cost != 0 && cost != u64::MAX {
            let back = at_spot(cost, Mode::ExactIn);
            said.extend(hears(cost, Mode::ExactIn, &back));
            if !matches!(back, Ok(back) if back <= amount) && kept.is_none() {
                return Err(format!(
                    "{name}: {amount} of the output costs {cost}, and {cost} of the input is \
                     worth {}: more than {amount}",
                    label(&back)
                ));
            }
        }
    }

    if unpinned != 0 && held.quoted != 0 {
        return Err(format!(
            "{name}: whether an input is quoted depends on the side alone, and {unpinned} \
             amounts are unsupported beside {} that are quoted",
            held.quoted
        ));
    }

    // 9. Monotone.
    answers.sort_unstable();
    for pair in answers.windows(2) {
        let ((less, worth, cost), (more, worth_more, cost_more)) = (pair[0], pair[1]);
        if worth_more < worth || cost_more < cost {
            return Err(format!(
                "{name}: {more} is worth {worth_more} and costs {cost_more}, less than {less} \
                 does ({worth}, {cost})"
            ));
        }
    }
    if answers.is_empty() {
        return Ok(held);
    }

    // 11. One rate. An atom more and an atom less than each amount are
    // asked too: amounts of no ladder.
    for &(amount, _, _) in &answers {
        let beside = [
            amount.checked_sub(1).filter(|less| *less != 0),
            amount.checked_add(1),
        ];
        for beside in beside.into_iter().flatten() {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                match at_spot(beside, mode) {
                    Ok(answer) => said.push(Said {
                        amount: beside,
                        mode,
                        answer,
                    }),
                    Err(refusal) => {
                        return Err(format!(
                            "{name}: whether there is a spot answer depends on the pool's state \
                             alone, and {beside}, {mode:?}, is refused ({refusal}) where \
                             {amount} is answered"
                        ))
                    }
                }
            }
        }
    }
    let mut rate = OneRate::default();
    for answer in &said {
        rate.hear(*answer, kept)
            .map_err(|why| format!("{name}: {why}"))?;
    }

    // 12. The rate the pool's quotes point to.
    let paid = |amount: u64| {
        quote(amount, Mode::ExactIn)
            .ok()
            .map(|quoted| quoted.amount)
    };
    let atom = u128::from(at_spot(1, Mode::ExactIn).unwrap_or(u64::MAX));
    let mut off: Option<(u64, u128, u64)> = None;
    for &(amount, worth, pays) in &priced {
        // An answer cut at a u64 is not the worth; and the atoms a swap
        // rounds must be nothing of it.
        if worth == u64::MAX || u128::from(worth) < SPOT_DEPTH * (atom + 1) {
            continue;
        }
        let Some((twice, four)) = amount.checked_mul(2).zip(amount.checked_mul(4)) else {
            continue;
        };
        let Some((pays_2, pays_4)) = paid(twice).zip(paid(four)) else {
            continue;
        };
        let (q1, q2, q4) = (u128::from(pays), u128::from(pays_2), u128::from(pays_4));
        // The swap twice the size loses a sixteenth an atom at most to
        // its own size, and the next one is paid more still.
        if q1 == 0 || 8 * q2 < 15 * q1 || q4 <= q2 {
            continue;
        }
        // What two quotes on one curve say the smaller amount is worth
        // before either: products of two numbers under 2⁶⁴.
        let points_to = q1 * q2 / (2 * (q2 - q1));
        let twice_points_to = q2 * q4 / (2 * (q4 - q2));
        // The three quotes are on one curve: both pairs point to one
        // price.
        if twice_points_to.abs_diff(2 * points_to) > 2 * points_to / SPOT_SLACK {
            continue;
        }
        if points_to.abs_diff(u128::from(worth)) <= u128::from(worth) / SPOT_SLACK {
            held.pointed += 1;
        } else if off.is_none() {
            off = Some((amount, points_to, worth));
        }
    }
    if let (0, Some((amount, points_to, worth))) = (held.pointed, off) {
        return Err(format!(
            "{name}: the quotes of {amount}, of twice and of four times as much point to \
             {points_to} for it at the price before a swap, and the pool answers {worth}: \
             more than a part in {SPOT_SLACK} apart, as at every amount of the ladder whose \
             quotes tell. A rate with a fee left out, or of another state, reads so"
        ));
    }
    Ok(held)
}
