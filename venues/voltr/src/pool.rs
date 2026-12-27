//! **A vault, opened**: an asset and the share issued for it. A quote reads
//! the program's settings, the share's supply and what the vault holds
//! idle, once for a state that stands ([`Pool::work_out`]); a leg reads
//! nothing.

use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_token::mint::{self, token_program_of, MintOf};
use dad_token::{account as token_account, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{lets, Vault};
use crate::price::Rate;
use crate::program::{IDLE_SEED, MINTER_SEED, PROGRAM, PROTOCOL};
use crate::trade::{self, Fixed};
use crate::INFO;

/// **What a swap is declared at**: a fifth over the most the bench
/// measured.
const COMPUTE_UNITS: u32 = 66_000;

const NOT_ITS_OWN: Refusal = Refusal::Degenerate("not the vault's own account");
const NO_OUTPUT_PINNED: &str = "the program pins no output";

/// A vault, opened.
///
/// # What a vault keeps across its states
///
/// The addresses of its accounts and its asset's token program: a vault
/// opened again ([`Pool::reopen`]) carries them over while it names the
/// same accounts.
#[derive(Debug, Clone)]
pub struct VoltrVault {
    state: Vault,
    at: Fixed,
    worked: Worked<Result<Read, Refusal>>,
}

/// What a quote reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Read {
    /// Whether the program lets every vault take deposits, and pay
    /// withdrawals.
    lets: [bool; 2],
    supply: u64,
    idle: u64,
}

impl VoltrVault {
    /// **The vault at `key`, from what `accounts` hold of it**: its own
    /// account and its asset's mint. What [`dad_venue::Venue::open`] opens,
    /// as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<VoltrVault, Refusal> {
        VoltrVault::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        before: Option<&VoltrVault>,
    ) -> Result<VoltrVault, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = Vault::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a vault"))?;
        if state.asset == state.share {
            return Err(Refusal::Degenerate("the vault's two mints are one"));
        }
        let named = |state: &Vault| (state.asset, state.share, state.idle);
        let at = match before.filter(|before| named(&before.state) == named(&state)) {
            Some(before) => before.at,
            None => {
                let signer = |seed: &[u8]| {
                    pda::find(&[seed, key.as_ref()], &PROGRAM)
                        .map(|(at, _)| at)
                        .ok_or(Refusal::Degenerate("the vault's signer cannot be derived"))
                };
                Fixed {
                    vault: key,
                    asset: state.asset,
                    asset_program: token_program_of(accounts, &state.asset)?,
                    share: state.share,
                    idle: state.idle,
                    idle_authority: signer(IDLE_SEED)?,
                    minter: signer(MINTER_SEED)?,
                }
            }
        };
        Ok(VoltrVault {
            state,
            at,
            worked: Worked::NONE,
        })
    }

    /// The vault's account, as it was opened.
    pub fn state(&self) -> &Vault {
        &self.state
    }

    fn read(&self, accounts: &dyn Accounts) -> Result<Read, Refusal> {
        let at = &self.at;
        let protocol = accounts.owned(&PROTOCOL, &PROGRAM)?;
        // The vault counts what it was sent: a mint that withholds a part
        // of a transfer would leave it short.
        if at.asset_program != TOKEN_PROGRAM {
            let asset = accounts.owned(&at.asset, &at.asset_program)?;
            let fee = mint::movable_fee(&asset.data, MintOf::Pair)?;
            if fee.is_some_and(|fee| fee.charges(None)) {
                return Err(Refusal::Unsupported("the asset withholds a transfer fee"));
            }
        }
        let share = accounts.owned(&at.share, &TOKEN_PROGRAM)?;
        let idle = accounts.owned(&at.idle, &at.asset_program)?;
        Ok(Read {
            lets: lets(&protocol.data).ok_or(NOT_ITS_OWN)?,
            supply: mint::supply(&share.data)
                .map_err(|_| Refusal::Degenerate("the vault's share is not a mint"))?,
            idle: token_account::decode(&idle.data, &at.asset_program)
                .filter(|account| account.mint == at.asset)
                .ok_or(NOT_ITS_OWN)?
                .amount,
        })
    }

    /// **What a swap of `q` meets**, in the contract's order: zero, the
    /// mint, the vault's accounts, what stops it, its rate at the second.
    /// The way first: whether it is a deposit.
    fn meet(&self, q: &Query<'_>) -> Result<(bool, Read, Rate), Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let (state, deposit) = (&self.state, q.input == self.at.asset);
        if !deposit && q.input != self.at.share {
            return Err(Refusal::NotThePool);
        }
        let read = match self.worked.at(q.accounts) {
            Some(read) => read.clone()?,
            None => self.read(q.accounts)?,
        };
        let now = u64::try_from(q.clock.unix_timestamp).unwrap_or(0);
        if deposit && (state.no_deposits || !read.lets[0] || now < state.opens) {
            return Err(Refusal::Inactive("the vault takes no deposits"));
        }
        if !deposit && (state.no_withdrawals || !read.lets[1]) {
            return Err(Refusal::Inactive("the vault pays no withdrawals"));
        }
        if !deposit && state.waits != 0 {
            return Err(Refusal::Unsupported("a withdrawal waits"));
        }
        let rate = Rate::at(state, read.supply, now).ok_or(Refusal::NoDepth)?;
        Ok((deposit, read, rate))
    }
}

impl Pool for VoltrVault {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.at.vault
    }

    fn pair(&self) -> Pair {
        let side = |mint, token_program| Side {
            mint,
            token_program,
            native: false,
        };
        Pair {
            base: side(self.at.share, TOKEN_PROGRAM),
            quote: side(self.at.asset, self.at.asset_program),
        }
    }

    /// Neither instruction carries a least output: a vault goes through
    /// the `swap` program, which holds what is received to one.
    fn requires_swap_program(&self, _input: &Address, _mode: Mode) -> bool {
        true
    }

    /// The program's settings, the share's supply, the idle asset, and the
    /// asset itself where it is under Token-2022.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let mut keys = vec![PROTOCOL, self.at.share, self.at.idle];
        if self.at.asset_program == TOKEN_2022_PROGRAM {
            keys.push(self.at.asset);
        }
        keys
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let (deposit, read, rate) = self.meet(q)?;
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported(NO_OUTPUT_PINNED));
        }
        let amount = if deposit {
            let after = self.state.total.checked_add(q.amount);
            after
                .filter(|after| *after <= self.state.cap)
                .and_then(|_| rate.shares(q.amount))
                .filter(|shares| read.supply.checked_add(*shares).is_some())
        } else {
            rate.paid(q.amount)
                .filter(|paid| q.amount <= read.supply && *paid <= read.idle)
        };
        Ok(Quoted {
            amount: amount
                .filter(|amount| *amount != 0)
                .ok_or(Refusal::NoDepth)?,
            // Taken in the vault's favour, inside the rate.
            fee_amount: 0,
            fee_mint: q.input,
            walk_steps: None,
        })
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let (deposit, _, rate) = self.meet(q)?;
        rate.at_spot(deposit, q.amount, q.mode == Mode::ExactIn)
            .ok_or(Refusal::NoDepth)
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            VoltrVault::open(self.at.vault, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// The accounts a quote reads, decoded; the rate is the clock's.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out_with_supply(accounts, |accounts| self.read(accounts));
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let at = &self.at;
        let deposit = (req.input, req.output) == (at.asset, at.share);
        if !deposit && (req.input, req.output) != (at.share, at.asset) {
            return Err(Decline::Layout("the mints are not the pool's"));
        }
        // What the program cannot do is answered from the descriptor,
        // before anything is read.
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape(NO_OUTPUT_PINNED));
        }
        if req.recipient != req.trader {
            return Err(Decline::Recipient(
                "the program pays the trader's own account",
            ));
        }
        let own = |mint: Address, token_program: Address| {
            pda::ata(&req.trader, &token_program, &mint)
                .map(|address| TokenAccount {
                    address,
                    owner: req.trader,
                    mint,
                    token_program,
                })
                .ok_or(Decline::Layout("an address of the swap cannot be derived"))
        };
        let asset = own(at.asset, at.asset_program)?;
        let share = own(at.share, TOKEN_PROGRAM)?;
        let (source, destination) = if deposit {
            (asset, share)
        } else {
            (share, asset)
        };
        Ok(Leg {
            swap: trade::swap(
                at,
                deposit,
                req.trader,
                [source.address, destination.address],
                req.amount_in,
            ),
            amount_in_at: Some(trade::AMOUNT_IN_AT),
            amount_in_mask: None,
            source: source.address,
            destination: destination.address,
            input_token_program: source.token_program,
            output_token_program: destination.token_program,
            before: Vec::new(),
            token_accounts: vec![source, destination],
            // A swap creates nothing.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: COMPUTE_UNITS,
        })
    }
}
