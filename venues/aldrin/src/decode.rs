//! **A swap read back from its transaction**: the pool, the trader, and the
//! two transfers of the token program under the swap's call.

use dad_decode::{
    Address, CallAt, Cx, Decode, FeeList, Identity, Kind, Leg, Move, Needs, Records, Side,
    Undecoded,
};
use dad_token::address::TOKEN_PROGRAM;

use crate::program::{ASK, BID, PROGRAM, SWAP};
use crate::trade::{
    BASE_VAULT_AT, DATA_LEN, POOL_AT, QUOTE_VAULT_AT, SIDE_AT, TOKEN_PROGRAM_AT, TRADER_AT,
    TRADER_BASE_AT, TRADER_QUOTE_AT,
};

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
        if !call.data.starts_with(&SWAP) {
            return Ok(());
        }
        if call.data.len() < DATA_LEN || cx.account(at, TOKEN_PROGRAM_AT) != Some(&TOKEN_PROGRAM) {
            return Err(Undecoded::Layout);
        }
        let base_in = match call.data.get(SIDE_AT) {
            Some(&ASK) => true,
            Some(&BID) => false,
            _ => return Err(Undecoded::Layout),
        };
        let key = |i| cx.account(at, i).copied().ok_or(Undecoded::Layout);
        let index = |i| call.accounts.get(i).copied().ok_or(Undecoded::Layout);
        let side = |from, to, account: Address| {
            let (from, to) = (index(from)?, index(to)?);
            let mut matching = cx.transfers(at).filter(|moved| {
                moved.program == TOKEN_PROGRAM
                    && moved.kind == Move::Transfer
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
        let base = (TRADER_BASE_AT, BASE_VAULT_AT);
        let quote = (TRADER_QUOTE_AT, QUOTE_VAULT_AT);
        let (gives, takes) = if base_in {
            (base, quote)
        } else {
            (quote, base)
        };
        let input = side(gives.0, gives.1, key(gives.0)?)?;
        let output = side(takes.1, takes.0, key(takes.0)?)?;
        if input.mint == output.mint {
            return Err(Undecoded::Layout);
        }
        out.leg(Leg {
            at,
            program: PROGRAM,
            pool: Some(key(POOL_AT)?),
            base: None,
            trader: key(TRADER_AT)?,
            input,
            output,
            fees: FeeList::new(),
            reserves_after: None,
        });
        Ok(())
    }
}
