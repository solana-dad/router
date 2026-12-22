//! **A swap's fill, read from the transfers under its call**: what the
//! trader's account sent the input's vault, and what the output's vault
//! sent the trader's, less what a Token-2022 mint withheld of it there.
//! The program logs no event. No fee and no reserves, which no transfer
//! says.

use dad_decode::{
    CallAt, Cx, Decode, FeeList, Identity, Kind, Leg, Move, Needs, Records, Side, Transfer,
    Undecoded,
};
use dad_token::address::TOKEN_2022_PROGRAM;
use dad_venue::Address;

use crate::program::instruction::SWAP;
use crate::trade::{DATA_LEN, MINT_IN_AT, MINT_OUT_AT, POOL_AT};

/// The places of the trader, its two token accounts and the two vaults
/// among the instruction's accounts ([`crate::trade::Accounts`]).
const TRADER_AT: usize = 2;
const SOURCE_AT: usize = 3;
const VAULT_IN_AT: usize = 4;
const VAULT_OUT_AT: usize = 5;
const DESTINATION_AT: usize = 6;

/// **The decoder of a deploy**: the swaps of the one program its identity
/// names.
pub struct SwapDecoder {
    pub identity: &'static Identity,
}

/// The identity of a deploy's decoder: its venue's names and its one
/// program.
pub const fn identity(info: &'static dad_venue::Info, programs: &'static [Address]) -> Identity {
    Identity {
        name: info.name,
        label: info.label,
        aliases: info.aliases,
        programs,
        kind: Kind::Venue,
        never_traders: &[],
    }
}

impl Decode for SwapDecoder {
    fn identity(&self) -> &'static Identity {
        self.identity
    }

    fn needs(&self) -> Needs {
        Needs::TOKENS
    }

    fn decode(&self, at: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        let call = cx.call(at).ok_or(Undecoded::Layout)?;
        if !call.data.starts_with(&SWAP) {
            return Ok(());
        }
        if call.data.len() < DATA_LEN {
            return Err(Undecoded::Layout);
        }
        let key = |i| cx.account(at, i).copied().ok_or(Undecoded::Layout);
        let index = |i| call.accounts.get(i).copied().ok_or(Undecoded::Layout);
        // The one transfer between two of the instruction's accounts: the
        // owner's fee is minted, so no other is made between them.
        let moved = |from, to, mint: Address| {
            let (from, to) = (index(from)?, index(to)?);
            let mut between = cx.transfers(at).filter(|moved| {
                matches!(moved.kind, Move::Transfer | Move::TransferChecked)
                    && moved.source == Some(from)
                    && moved.destination == Some(to)
            });
            let moved = between.next().ok_or(Undecoded::Layout)?;
            if between.next().is_some()
                || moved.atoms == 0
                || moved.mint.is_some_and(|named| named != mint)
            {
                return Err(Undecoded::Layout);
            }
            Ok(moved)
        };
        let (mint_in, mint_out) = (key(MINT_IN_AT)?, key(MINT_OUT_AT)?);
        if mint_in == mint_out {
            return Err(Undecoded::Layout);
        }
        let paid = moved(SOURCE_AT, VAULT_IN_AT, mint_in)?;
        let sent = moved(VAULT_OUT_AT, DESTINATION_AT, mint_out)?;
        out.leg(Leg {
            at,
            program: *self.identity.programs.first().ok_or(Undecoded::Layout)?,
            pool: Some(key(POOL_AT)?),
            base: None,
            trader: key(TRADER_AT)?,
            input: Side {
                mint: mint_in,
                atoms: paid.atoms,
                decimals: paid.decimals,
                account: Some(key(SOURCE_AT)?),
            },
            output: Side {
                mint: mint_out,
                atoms: sent.atoms - withheld(cx, sent)?,
                decimals: sent.decimals,
                account: Some(key(DESTINATION_AT)?),
            },
            fees: FeeList::new(),
            reserves_after: None,
        });
        Ok(())
    }
}

/// **What the mint withheld of the move `t` in the account it reached**:
/// none of the token program's, the fee of a move that states one. Of
/// Token-2022's, what it withheld there over the transaction is what it
/// moved into the account, less what it moved out and less what the
/// account's balance gained: none there is none of `t`, and where some,
/// all of it is `t`'s where `t` is the one move into the account. `Needs`
/// of the balances where some was withheld and the transaction lists
/// none; `Unbalanced` where another move reached the account too, or
/// where it is more than `t` moved, or less than nothing.
fn withheld(cx: &Cx<'_>, t: &Transfer) -> Result<u64, Undecoded> {
    if let Some(fee) = t.fee {
        return Ok(fee);
    }
    if t.program != TOKEN_2022_PROGRAM {
        return Ok(0);
    }
    let account = t.destination.ok_or(Undecoded::Layout)?;
    let (mut net, mut into) = (0i128, 0);
    for x in cx.all_transfers() {
        if x.program != TOKEN_2022_PROGRAM {
            continue;
        }
        if x.destination == Some(account) {
            net += i128::from(x.atoms);
            into += 1;
        }
        if x.source == Some(account) {
            net -= i128::from(x.atoms);
        }
    }
    let b = cx.balance(account);
    let gained = b.map_or(0, |b| {
        i128::from(b.after.unwrap_or(0)) - i128::from(b.before.unwrap_or(0))
    });
    let all = u64::try_from(net - gained).map_err(|_| Undecoded::Unbalanced)?;
    if all == 0 {
        return Ok(0);
    }
    if b.is_none() && cx.tx().tokens.is_none_or(|t| t.is_empty()) {
        return Err(Undecoded::Needs(Needs::TOKENS));
    }
    if into != 1 || all > t.atoms {
        return Err(Undecoded::Unbalanced);
    }
    Ok(all)
}
