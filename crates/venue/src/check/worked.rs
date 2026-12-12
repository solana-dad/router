//! **What a pool works out of its accounts is what it reads of them**
//! ([`worked_out`]).

use std::cell::Cell;
use std::sync::Arc;

use solana_address::Address;

use crate::account::{Account, Accounts, Clock, Held};
use crate::pool::Pool;
use crate::quote::{Mode, Query, Quoted, Refusal, Walk};

/// Where a mint says how many of its atoms exist: eight bytes.
const SUPPLY_AT: usize = 36;
/// The least bytes of a mint.
const MINT_LEN: usize = 82;

/// What [`worked_out`] asked, and what it was answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WorkedHeld {
    /// The queries asked both ways.
    pub asked: u64,
    /// Of those, the quotes with a number.
    pub priced: u64,
    /// The states the pool was worked out on: the accounts handed, and
    /// each with one account of its reads changed, where the pool opens.
    pub states: u64,
}

/// A pool's accounts at a moment: those of `list`, counted, and whether
/// any other was asked for.
struct Listed<'a> {
    accounts: &'a dyn Accounts,
    list: Vec<Address>,
    moment: u64,
    /// Whether the supplies are those of the moment.
    supply: bool,
    gets: Cell<u64>,
    strayed: Cell<Option<Address>>,
}

impl<'a> Listed<'a> {
    /// The accounts of `pool` on `accounts`: its own, and what it reads
    /// either way at the widest walk.
    fn of(pool: &dyn Pool, accounts: &'a dyn Accounts, moment: u64) -> Listed<'a> {
        let pair = pool.pair();
        let mut list = vec![pool.key()];
        for input in [pair.base.mint, pair.quote.mint] {
            list.extend(pool.reads(&input, Walk::WIDEST, accounts));
        }
        list.sort_unstable();
        list.dedup();
        Listed {
            accounts,
            list,
            moment,
            supply: true,
            gets: Cell::new(0),
            strayed: Cell::new(None),
        }
    }
}

impl Accounts for Listed<'_> {
    fn get(&self, key: &Address) -> Held {
        self.gets.set(self.gets.get() + 1);
        if !self.list.contains(key) {
            self.strayed.set(Some(*key));
        }
        self.accounts.get(key)
    }

    fn moment(&self) -> u64 {
        self.moment
    }

    fn supply_moment(&self) -> u64 {
        if self.supply {
            self.moment
        } else {
            0
        }
    }
}

/// `accounts`, but for one.
struct But<'a> {
    accounts: &'a dyn Accounts,
    key: Address,
    held: Held,
}

impl Accounts for But<'_> {
    fn get(&self, key: &Address) -> Held {
        if *key == self.key {
            self.held.clone()
        } else {
            self.accounts.get(key)
        }
    }
}

/// `account` with other bytes.
fn with(account: &Account, change: impl FnOnce(&mut Vec<u8>)) -> Account {
    let mut data = account.data.to_vec();
    change(&mut data);
    Account {
        data: Arc::from(data),
        ..account.clone()
    }
}

/// What a pool answers of one query: its quote, its spot answer, its
/// small-trade bound.
type Answers = (Result<Quoted, Refusal>, Result<u64, Refusal>, u64);

fn answers(pool: &dyn Pool, q: &Query<'_>) -> Answers {
    (pool.quote(q), pool.at_spot(q), pool.small_trade_bound(q))
}

/// Every query of the check: both ways, both modes, three walks, zero and
/// each of `amounts`; and a mint that is none of the pool's.
fn queries<'a>(
    pool: &dyn Pool,
    amounts: &[u64],
    accounts: &'a dyn Accounts,
    clock: &'a Clock,
) -> Vec<Query<'a>> {
    let pair = pool.pair();
    let mut all = Vec::new();
    let stranger = Query {
        accounts,
        clock,
        input: pool.key(),
        amount: 1,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    };
    all.push(stranger);
    for input in [pair.base.mint, pair.quote.mint] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            for walk in [Walk(0), Walk(1), Walk::WIDEST] {
                for amount in std::iter::once(0).chain(amounts.iter().copied()) {
                    all.push(Query {
                        accounts,
                        clock,
                        input,
                        amount,
                        mode,
                        walk,
                    });
                }
            }
        }
    }
    all
}

/// How the check opens its pool on some accounts: `None` where it does not
/// open on them.
type Opens<'a> = &'a dyn Fn(&dyn Accounts) -> Option<Arc<dyn Pool>>;

/// **`pool`, worked out, answers what it answers on its accounts read one
/// by one**, and reads none of them. `pool` is a pool of `accounts`; it is
/// opened again from them ([`Pool::reopen`]) for the check, and worked out
/// ([`Pool::work_out`]). One that is opened from its venue alone is held by
/// [`worked_out_of`].
///
/// On the accounts handed, and on each state with one account of the
/// pool's reads absent, not held, another program's, empty, cut short,
/// or with one of its bytes changed (a byte in every quarter of it), where
/// the pool opens:
///
/// 1. it is worked out reading only its own account and those it reads;
/// 2. each quote, spot answer and small-trade bound at the moment it was
///    worked out on is the one on the accounts read one by one, and reads
///    no account;
/// 3. so is each on accounts of the same moment where a mint of the pair
///    has another supply, which a pool that keeps one reads, and where an
///    account other than the pool's own holds other lamports, which none
///    reads;
/// 4. at another moment, and at none, the accounts handed are read: each
///    answer on a changed state is the one it gives read one by one;
/// 5. so are those of the pool a quote leaves ([`Pool::quote_after`]);
/// 6. it is touched first ([`Pool::touch`]), worked out and not, each way
///    at every amount and at the ends of what one can be, and the answers
///    are those;
/// 7. a refusal names an account as the accounts hold it, of a quote, a
///    spot answer and an open again alike: `not_held` one they do not
///    hold, `absent` one they hold not on chain. An account held not on
///    chain is a state the caller knows, which no read changes: priced
///    (as none, where the pool reads it so) or refused `absent`, never
///    asked for again.
pub fn worked_out(
    pool: &dyn Pool,
    amounts: &[u64],
    accounts: &dyn Accounts,
    clock: &Clock,
) -> Result<WorkedHeld, String> {
    // What its list derives is kept by the pools opened from it.
    let _ = Listed::of(pool, accounts, 0);
    let misnamed = Cell::new(None);
    let opens = |accounts: &dyn Accounts| match pool.reopen(accounts)? {
        Ok(opened) => Some(opened),
        Err(refusal) => {
            if let Err(why) = named_as_held(Some(&refusal), accounts) {
                misnamed.set(Some(format!("{}: opened again, {why}", pool.info().name)));
            }
            None
        }
    };
    let held = worked_out_of(&opens, amounts, accounts, clock);
    match misnamed.take() {
        Some(why) => Err(why),
        None => held,
    }
}

/// **[`worked_out`], of the pool `opens` opens** on some accounts: `None`
/// where it does not open on them.
pub fn worked_out_of(
    opens: Opens<'_>,
    amounts: &[u64],
    accounts: &dyn Accounts,
    clock: &Clock,
) -> Result<WorkedHeld, String> {
    let mut held = WorkedHeld::default();
    let first = out(opens, accounts, 7)?.ok_or("the pool does not open again on its accounts")?;
    agree(&first, amounts, accounts, clock, 7, &mut held)?;

    // A mint's supply is nothing of an answer.
    let pair = first.worked.pair();
    for mint in [pair.base.mint, pair.quote.mint] {
        let Held::Present(account) = accounts.get(&mint) else {
            continue;
        };
        if account.data.len() < MINT_LEN {
            continue;
        }
        for supply in [0, 1, u64::MAX] {
            let changed = But {
                accounts,
                key: mint,
                held: Held::Present(with(&account, |d| {
                    d[SUPPLY_AT..SUPPLY_AT + 8].copy_from_slice(&supply.to_le_bytes());
                })),
            };
            same(&first, amounts, &changed, clock, 7, Asks::Supply, &mut held)?;
        }
    }

    // Nor are the lamports of an account that is not its own.
    let own = first.worked.key();
    for key in Listed::of(&*first.worked, accounts, 7).list {
        let Held::Present(account) = accounts.get(&key) else {
            continue;
        };
        if key == own {
            continue;
        }
        for lamports in [1, account.lamports.wrapping_add(1), u64::MAX] {
            let changed = But {
                accounts,
                key,
                held: Held::Present(Account {
                    lamports,
                    ..account.clone()
                }),
            };
            same(&first, amounts, &changed, clock, 7, Asks::Quiet, &mut held)?;
        }
    }

    // The same pool on states with one account changed, and the moved
    // accounts under the pool worked out before them.
    for key in Listed::of(&*first.worked, accounts, 7).list {
        let Held::Present(account) = accounts.get(&key) else {
            continue;
        };
        let len = account.data.len();
        let mut states = vec![
            Held::Absent,
            Held::NotHeld,
            Held::Present(Account {
                owner: Address::new_from_array([0xEE; 32]),
                ..account.clone()
            }),
            Held::Present(with(&account, Vec::clear)),
            Held::Present(with(&account, |d| d.truncate(len.saturating_sub(1)))),
        ];
        for at in 0..4 {
            states.push(Held::Present(with(&account, |d| {
                if let Some(byte) = d.get_mut(at * len / 4 + len / 8) {
                    *byte ^= 0x41;
                }
            })));
        }
        for state in states {
            let changed = But {
                accounts,
                key,
                held: state,
            };
            for moment in [0, 8] {
                same(
                    &first,
                    amounts,
                    &changed,
                    clock,
                    moment,
                    Asks::Reads,
                    &mut held,
                )?;
            }
            if let Some(opened) = out(opens, &changed, 9)? {
                agree(&opened, amounts, &changed, clock, 9, &mut held)?;
            }
        }
    }
    Ok(held)
}

/// **A refusal names an account as the caller holds it**: `not_held` one
/// it does not hold, `absent` one it holds not on chain. An account held
/// not on chain is a state the caller knows, which no read changes: a
/// refusal that calls it not held asks for a read that brings nothing,
/// again and again.
fn named_as_held(refusal: Option<&Refusal>, accounts: &dyn Accounts) -> Result<(), String> {
    let (key, says) = match refusal {
        Some(Refusal::NotHeld(key)) => (key, "not_held"),
        Some(Refusal::Absent(key)) => (key, "absent"),
        _ => return Ok(()),
    };
    let held = match accounts.get(key) {
        Held::Present(_) => "present",
        Held::Absent => "absent",
        Held::NotHeld => "not_held",
    };
    if held == says {
        return Ok(());
    }
    Err(format!("refused {says} with {key}, which is held {held}"))
}

/// One pool opened twice on the same accounts: worked out of them, and
/// not, which reads.
struct Both {
    worked: Arc<dyn Pool>,
    reads: Arc<dyn Pool>,
}

/// The pool opened again on `accounts` and worked out of them at `moment`,
/// beside one that is not; `None` where it does not open.
fn out(opens: Opens<'_>, accounts: &dyn Accounts, moment: u64) -> Result<Option<Both>, String> {
    let (Some(mut opened), Some(reads)) = (opens(accounts), opens(accounts)) else {
        return Ok(None);
    };
    let name = opened.info().name;
    let listed = Listed::of(&*opened, accounts, moment);
    let Some(own) = Arc::get_mut(&mut opened) else {
        return Err(format!("{name}: a pool opened again is held elsewhere"));
    };
    own.work_out(&listed);
    match listed.strayed.get() {
        Some(key) => Err(format!(
            "{name}: what it works out reads {key}, which is not of its reads"
        )),
        None => Ok(Some(Both {
            worked: opened,
            reads,
        })),
    }
}

/// The pool worked out of `accounts` at `moment` answers as the one that
/// reads them, and so does the pool one of its quotes leaves.
fn agree(
    both: &Both,
    amounts: &[u64],
    accounts: &dyn Accounts,
    clock: &Clock,
    moment: u64,
    held: &mut WorkedHeld,
) -> Result<(), String> {
    held.states += 1;
    for pool in [&both.worked, &both.reads] {
        for amount in amounts.iter().copied().chain([0, u64::MAX]) {
            std::hint::black_box((pool.touch(true, amount), pool.touch(false, amount)));
        }
    }
    same(both, amounts, accounts, clock, moment, Asks::Quiet, held)?;
    let pool = &*both.worked;
    let listed = Listed::of(pool, accounts, moment);
    for (q, read) in queries(pool, amounts, &listed, clock)
        .iter()
        .zip(&queries(pool, amounts, accounts, clock))
    {
        let after = [(pool, q), (&*both.reads, read)]
            .map(|(pool, q)| pool.quote_after(q).and_then(Result::ok));
        let [Some((paid, after)), Some((read_paid, read_after))] = after else {
            if after.iter().any(Option::is_some) {
                return Err(format!(
                    "{}: a quote leaves a pool worked out and none read, or the other way",
                    pool.info().name
                ));
            }
            continue;
        };
        if paid != read_paid || answers(&*after, q) != answers(&*read_after, read) {
            return Err(format!(
                "{}: the pool a quote of {} leaves is not the one it leaves read",
                pool.info().name,
                q.amount
            ));
        }
    }
    Ok(())
}

/// What the pool worked out is asked on.
#[derive(Clone, Copy, PartialEq)]
enum Asks {
    /// The accounts it was worked out of: none is read.
    Quiet,
    /// The same, a supply moved.
    Supply,
    /// Others.
    Reads,
}

/// Every answer of the pool worked out, on `accounts` at `moment`, is the
/// one of the pool that reads them.
fn same(
    both: &Both,
    amounts: &[u64],
    accounts: &dyn Accounts,
    clock: &Clock,
    moment: u64,
    asks: Asks,
    held: &mut WorkedHeld,
) -> Result<(), String> {
    let pool = &*both.worked;
    let name = pool.info().name;
    let mut listed = Listed::of(pool, accounts, moment);
    listed.supply = asks != Asks::Supply;
    for (q, read) in queries(pool, amounts, &listed, clock)
        .iter()
        .zip(&queries(pool, amounts, accounts, clock))
    {
        listed.gets.set(0);
        let worked = answers(pool, q);
        let gets = listed.gets.get();
        let wanted = answers(&*both.reads, read);
        let said = || {
            format!(
                "{name}: {:?} of {} of {} at walk {} (moment {moment})",
                q.mode, q.amount, q.input, q.walk.0
            )
        };
        if worked != wanted {
            return Err(format!(
                "{}: worked out {worked:?}, read {wanted:?}",
                said()
            ));
        }
        for refusal in [wanted.0.as_ref().err(), wanted.1.as_ref().err()] {
            named_as_held(refusal, accounts).map_err(|why| format!("{}: {why}", said()))?;
        }
        if asks == Asks::Quiet && gets > 0 {
            return Err(format!("{}: {gets} accounts read", said()));
        }
        held.asked += 1;
        held.priced += u64::from(wanted.0.is_ok());
    }
    Ok(())
}
