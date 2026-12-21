//! A swap's observed amounts from the SPL Token transfers under that call.

use dad_decode::{
    Address, CallAt, Cx, Decode, FeeList, Identity, Kind, Leg, Move, Needs, Records, Side,
    Undecoded,
};
use dad_token::address::TOKEN_PROGRAM;

use crate::program::{PROGRAM, SWAP};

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

/// SPL Token Swap's own deploy's decoder.
pub static DECODER: SwapDecoder = SwapDecoder {
    identity: &IDENTITY,
};

static IDENTITY: Identity = identity(&crate::INFO, &[PROGRAM]);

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
        if call.data.len() < crate::trade::DATA_LEN || cx.account(at, 9) != Some(&TOKEN_PROGRAM) {
            return Err(Undecoded::Layout);
        }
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
        let input = side(3, 4, key(3)?)?;
        let output = side(5, 6, key(6)?)?;
        if input.mint == output.mint {
            return Err(Undecoded::Layout);
        }
        out.leg(Leg {
            at,
            program: *self.identity.programs.first().ok_or(Undecoded::Layout)?,
            pool: Some(key(0)?),
            base: None,
            trader: key(2)?,
            input,
            output,
            fees: FeeList::new(),
            reserves_after: None,
        });
        Ok(())
    }
}
