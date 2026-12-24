//! **A swap's fill, read from the two transfers under its call.**

use dad_decode::{
    Address, CallAt, Cx, Decode, FeeList, Identity, Kind, Leg, Move, Needs, Records, Side,
    Undecoded,
};
use dad_token::address::TOKEN_PROGRAM;

use crate::program::{instruction::SWAP, PROGRAM};
use crate::trade;

/// The decoder.
pub static DECODER: SwapDecoder = SwapDecoder;

/// The program's swaps.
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
        if !call.data.starts_with(&SWAP) {
            return Ok(());
        }
        if call.data.len() < trade::DATA_LEN {
            return Err(Undecoded::Layout);
        }
        let key = |i| cx.account(at, i).copied().ok_or(Undecoded::Layout);
        let index = |i| call.accounts.get(i).copied().ok_or(Undecoded::Layout);
        let side = |from, to, account: Address| {
            let (from, to) = (index(from)?, index(to)?);
            let mut matching = cx.transfers(at).filter(|moved| {
                moved.program == TOKEN_PROGRAM
                    && matches!(moved.kind, Move::Transfer | Move::TransferChecked)
                    && moved.source == Some(from)
                    && moved.destination == Some(to)
            });
            let moved = matching.next().ok_or(Undecoded::Layout)?;
            if matching.next().is_some() || moved.atoms == 0 {
                return Err(Undecoded::Layout);
            }
            Ok(Side {
                mint: moved.mint.ok_or(Undecoded::Layout)?,
                atoms: moved.atoms,
                decimals: moved.decimals,
                account: Some(account),
            })
        };
        let input = side(trade::SOURCE_AT, trade::VAULT_IN_AT, key(trade::SOURCE_AT)?)?;
        let output = side(
            trade::VAULT_OUT_AT,
            trade::DESTINATION_AT,
            key(trade::DESTINATION_AT)?,
        )?;
        if input.mint == output.mint {
            return Err(Undecoded::Layout);
        }
        out.leg(Leg {
            at,
            program: PROGRAM,
            pool: Some(key(trade::PAIR_AT)?),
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
