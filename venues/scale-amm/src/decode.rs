//! **A swap read back from its transaction**: the pool, the trader, and the
//! transfers of the token programs under the swap's call. A buy sends each
//! fee from the trader's own account beside what the vault takes, so what
//! went in is all that left it.

use dad_decode::{
    Address, CallAt, Cx, Decode, FeeList, Identity, Kind, Leg, Move, Needs, Records, Side,
    Undecoded,
};
use dad_token::address::is_token_program;

use crate::program::{instruction, PROGRAM};
use crate::trade;

/// The decoder of the program's swaps.
pub static DECODER: SwapDecoder = SwapDecoder;

/// See [`DECODER`].
pub struct SwapDecoder;

static IDENTITY: Identity = Identity {
    name: crate::INFO.name,
    label: crate::INFO.label,
    aliases: crate::INFO.aliases,
    programs: &[PROGRAM],
    kind: Kind::Venue,
    never_traders: &[],
};

impl Decode for SwapDecoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    fn needs(&self) -> Needs {
        Needs::TOKENS
    }

    fn decode(&self, at: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        let call = cx.call(at).ok_or(Undecoded::Layout)?;
        let a_in = if call.data.starts_with(&instruction::BUY) {
            true
        } else if call.data.starts_with(&instruction::SELL) {
            false
        } else {
            return Ok(());
        };
        if call.data.len() < trade::DATA_LEN {
            return Err(Undecoded::Layout);
        }
        let key = |i| cx.account(at, i).copied().ok_or(Undecoded::Layout);
        let index = |i| call.accounts.get(i).copied().ok_or(Undecoded::Layout);
        // What moved out of `from`, to `to` where it is given.
        let side = |from, to: Option<usize>, account: Address| {
            let from = index(from)?;
            let to = to.map(index).transpose()?;
            let mut side: Option<Side> = None;
            for moved in cx.transfers(at).filter(|moved| {
                is_token_program(&moved.program)
                    && moved.kind == Move::Transfer
                    && moved.source == Some(from)
                    && to.is_none_or(|to| moved.destination == Some(to))
            }) {
                let mint = moved.mint.ok_or(Undecoded::Layout)?;
                let atoms = side.as_ref().map_or(0, |side| side.atoms);
                if side.as_ref().is_some_and(|side| side.mint != mint) {
                    return Err(Undecoded::Layout);
                }
                side = Some(Side {
                    mint,
                    atoms: atoms.checked_add(moved.atoms).ok_or(Undecoded::Layout)?,
                    decimals: moved.decimals,
                    account: Some(account),
                });
            }
            side.filter(|side| side.atoms != 0).ok_or(Undecoded::Layout)
        };
        let (source, vault, destination) = if a_in {
            (trade::TRADER_A_AT, trade::VAULT_B_AT, trade::TRADER_B_AT)
        } else {
            (trade::TRADER_B_AT, trade::VAULT_A_AT, trade::TRADER_A_AT)
        };
        let input = side(source, None, key(source)?)?;
        let output = side(vault, Some(destination), key(destination)?)?;
        if input.mint == output.mint {
            return Err(Undecoded::Layout);
        }
        out.leg(Leg {
            at,
            program: PROGRAM,
            pool: Some(key(trade::POOL_AT)?),
            base: None,
            trader: key(trade::TRADER_AT)?,
            input,
            output,
            fees: FeeList::new(),
            reserves_after: None,
        });
        Ok(())
    }
}
