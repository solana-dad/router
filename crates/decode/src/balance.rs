//! **What each account and each owner ended with**: the lamports and
//! tokens a transaction moved, the accounts it closed, and the Token-2022
//! fees it withheld.
//!
//! - **Lamports** ([`SolChange`]): every key whose lamports differ after,
//!   with its owner as a lamport's side has one ([`crate::transfer`]).
//! - **Tokens** ([`TokenChange`]): every token balance whose amount
//!   differs after, an account that was not one at a time counting 0
//!   then.
//! - **By owner** ([`OwnerChange`]): the two folded by owner, lamports
//!   (their own and their token accounts') and each mint apart; an owner
//!   whose sum is 0 is left out.
//! - **Closed** ([`Closed`]): a key with no lamports after that had some
//!   before, or that a token program's `CloseAccount` closed (an account
//!   opened and closed by the transaction among them), with its lamports
//!   before and the account the close sent its lamports to. What the close
//!   sent is not said: the transaction holds no account's lamports between
//!   its start and its end, and an account can gain or lose some before
//!   it is closed (rent paid in, wrapped SOL moved).
//! - **Withheld** ([`Withheld`]): for every account Token-2022 moved, what
//!   came in less what went out less what its balance gained: a fee held
//!   back in the receiving account, outside its balance. A mint into it
//!   is a flow in and a burn a flow out. Read only where the transaction
//!   has its token balances.

use solana_address::Address;

use crate::transfer::{balance, lamports_owner, Move, Opened, Transfer};
use crate::tx::Tx;
use crate::walk::TOKEN_2022_PROGRAM;

/// **An account's lamports, before and after.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SolChange {
    pub account: u8,
    pub owner: Option<Address>,
    pub before: u64,
    pub after: u64,
}

impl SolChange {
    pub fn delta(&self) -> i128 {
        i128::from(self.after) - i128::from(self.before)
    }
}

/// **A token account's amount, before and after**: 0 where it was not
/// one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenChange {
    pub account: u8,
    pub mint: Address,
    pub owner: Option<Address>,
    pub decimals: u8,
    pub before: u64,
    pub after: u64,
}

impl TokenChange {
    pub fn delta(&self) -> i128 {
        i128::from(self.after) - i128::from(self.before)
    }
}

/// **What an owner gained or lost of one asset**: lamports (`mint`
/// `None`) or a mint's atoms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct OwnerChange {
    pub owner: Address,
    pub mint: Option<Address>,
    pub delta: i128,
}

/// **An account the transaction closed**, and where a `CloseAccount`
/// sent its lamports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Closed {
    pub account: u8,
    /// Its lamports before the transaction: 0 for one it opened. Not what
    /// the close sent, which the transaction does not say.
    pub before: u64,
    /// The account a `CloseAccount` sent its lamports to, and its owner;
    /// `None` for an account whose program moved them itself.
    pub to: Option<u8>,
    pub to_owner: Option<Address>,
}

/// **A Token-2022 fee held back in an account.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Withheld {
    pub account: u8,
    pub mint: Address,
    pub atoms: u64,
}

/// What one account had moved into it by Token-2022, less what out.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Flow {
    net_in: i128,
    mint: Option<Address>,
    moved: bool,
}

/// **The lists the balances are read into**, kept from one transaction
/// to the next.
#[derive(Debug, Default)]
pub(crate) struct Balances {
    pub sol: Vec<SolChange>,
    pub tokens: Vec<TokenChange>,
    pub by_owner: Vec<OwnerChange>,
    pub closed: Vec<Closed>,
    pub withheld: Vec<Withheld>,
    flows: Vec<Flow>,
}

impl Balances {
    pub fn clear(&mut self) {
        self.sol.clear();
        self.tokens.clear();
        self.by_owner.clear();
        self.closed.clear();
        self.withheld.clear();
        self.flows.clear();
    }

    /// **What the balances of `tx` say**, with its transfers and the
    /// accounts its `CloseAccount`s closed.
    pub fn read(
        &mut self,
        tx: &Tx<'_>,
        of: &[u16],
        opened: &[Opened],
        transfers: &[Transfer],
        closes: &[(u8, u8)],
    ) {
        if let Some(l) = tx.lamports {
            for (i, (&before, &after)) in l.before.iter().zip(l.after).enumerate() {
                let key = i as u8;
                if before != after {
                    self.sol.push(SolChange {
                        account: key,
                        owner: lamports_owner(tx, of, opened, key),
                        before,
                        after,
                    });
                }
                let to = closes.iter().find(|&&(a, _)| a == key).map(|&(_, d)| d);
                if after == 0 && (before > 0 || to.is_some()) {
                    self.closed.push(Closed {
                        account: key,
                        before,
                        to,
                        to_owner: to.and_then(|d| lamports_owner(tx, of, opened, d)),
                    });
                }
            }
        }
        for b in tx.tokens.unwrap_or_default() {
            let (before, after) = (b.before.unwrap_or(0), b.after.unwrap_or(0));
            if before != after {
                self.tokens.push(TokenChange {
                    account: b.account,
                    mint: b.mint,
                    owner: b.owner,
                    decimals: b.decimals,
                    before,
                    after,
                });
            }
        }
        fold(&self.sol, &self.tokens, &mut self.by_owner);
        if tx.tokens.is_some() {
            self.withheld(tx, of, transfers);
        }
    }

    /// What Token-2022 moved into each account it moved, less what it
    /// moved out, less what the account's balance gained.
    fn withheld(&mut self, tx: &Tx<'_>, of: &[u16], transfers: &[Transfer]) {
        self.flows.resize(tx.keys.len(), Flow::default());
        for t in transfers.iter().filter(|t| t.program == TOKEN_2022_PROGRAM) {
            let atoms = i128::from(t.atoms);
            let (into, out_of) = match t.kind {
                Move::MintTo | Move::MintToChecked => (t.destination, None),
                Move::Burn | Move::BurnChecked => (None, t.source),
                _ => (t.destination, t.source),
            };
            for (key, flow) in [(into, atoms), (out_of, -atoms)] {
                if let Some(f) = key.and_then(|k| self.flows.get_mut(k as usize)) {
                    f.net_in += flow;
                    f.mint = f.mint.or(t.mint);
                    f.moved = true;
                }
            }
        }
        for (i, f) in self.flows.iter().enumerate() {
            if !f.moved {
                continue;
            }
            let key = i as u8;
            let b = balance(tx, of, key);
            let gained = b.map_or(0, |b| {
                i128::from(b.after.unwrap_or(0)) - i128::from(b.before.unwrap_or(0))
            });
            let held = f.net_in - gained;
            let (Some(mint), Ok(atoms)) = (b.map(|b| b.mint).or(f.mint), u64::try_from(held))
            else {
                continue;
            };
            if atoms > 0 {
                self.withheld.push(Withheld {
                    account: key,
                    mint,
                    atoms,
                });
            }
        }
    }
}

/// The lamport and token changes folded by owner.
fn fold(sol: &[SolChange], tokens: &[TokenChange], by_owner: &mut Vec<OwnerChange>) {
    for s in sol {
        if let Some(owner) = s.owner {
            by_owner.push(OwnerChange {
                owner,
                mint: None,
                delta: s.delta(),
            });
        }
    }
    for t in tokens {
        if let Some(owner) = t.owner {
            by_owner.push(OwnerChange {
                owner,
                mint: Some(t.mint),
                delta: t.delta(),
            });
        }
    }
    by_owner.sort_unstable();
    by_owner.dedup_by(|later, kept| {
        let same = later.owner == kept.owner && later.mint == kept.mint;
        if same {
            kept.delta += later.delta;
        }
        same
    });
    by_owner.retain(|c| c.delta != 0);
}
