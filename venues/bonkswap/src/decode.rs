//! **A swap's fill, read from the transfers under its call**: what the
//! trader's account sent the input's vault, and what the output's vault
//! sent the trader's, the referrer's share in it where the trader named
//! that account for it. Another referrer's share is a fee of the leg.

use dad_decode::{
    Address, CallAt, Cx, Decode, Fee, FeeKind, FeeList, Identity, Kind, Leg, Move, Needs, Records,
    Side, Undecoded,
};
use dad_token::address::TOKEN_PROGRAM;

use crate::program::{instruction::SWAP, PROGRAM};
use crate::trade;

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

/// Bonkswap's decoder.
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
        let x_in = match (call.data.len(), call.data.get(trade::DATA_LEN - 1)) {
            (trade::DATA_LEN, Some(0)) => false,
            (trade::DATA_LEN, Some(1)) => true,
            _ => return Err(Undecoded::Layout),
        };
        let key = |i| cx.account(at, i).copied().ok_or(Undecoded::Layout);
        let index = |i| call.accounts.get(i).copied().ok_or(Undecoded::Layout);
        let [x, y] = [
            [
                trade::MINT_X_AT,
                trade::VAULT_X_AT,
                trade::TRADER_X_AT,
                trade::REFERRER_X_AT,
            ],
            [
                trade::MINT_Y_AT,
                trade::VAULT_Y_AT,
                trade::TRADER_Y_AT,
                trade::REFERRER_Y_AT,
            ],
        ];
        let ([mint_in, vault_in, source, _], [mint_out, vault_out, destination, referrer]) =
            if x_in { (x, y) } else { (y, x) };
        let (vault_in, source) = (index(vault_in)?, index(source)?);
        let (vault_out, paid, referred) =
            (index(vault_out)?, index(destination)?, index(referrer)?);
        let (mut taken, mut pays, mut referral, mut decimals) = (0u64, 0u64, 0u64, [None; 2]);
        for moved in cx.transfers(at) {
            if moved.program != TOKEN_PROGRAM || moved.kind != Move::Transfer {
                continue;
            }
            let (from, to) = (moved.source, moved.destination);
            let (sum, side) = if from == Some(source) && to == Some(vault_in) {
                (&mut taken, 0)
            } else if from == Some(vault_out) && to == Some(paid) {
                (&mut pays, 1)
            } else if from == Some(vault_out) && to == Some(referred) {
                (&mut referral, 1)
            } else {
                return Err(Undecoded::Unbalanced);
            };
            *sum = sum.checked_add(moved.atoms).ok_or(Undecoded::Unbalanced)?;
            decimals[side] = moved.decimals;
        }
        if taken == 0 || pays == 0 {
            return Err(Undecoded::Layout);
        }
        let (mint_in, mint_out) = (key(mint_in)?, key(mint_out)?);
        let mut fees = FeeList::new();
        if referral != 0 {
            let fee = Fee {
                kind: FeeKind::Referral,
                mint: mint_out,
                atoms: referral,
                recipient: Some(key(trade::REFERRER_AT)?),
            };
            fees.push(fee).map_err(|_| Undecoded::Layout)?;
        }
        out.leg(Leg {
            at,
            program: *self.identity.programs.first().ok_or(Undecoded::Layout)?,
            pool: Some(key(trade::POOL_AT)?),
            base: None,
            trader: key(trade::TRADER_AT)?,
            input: Side {
                mint: mint_in,
                atoms: taken,
                decimals: decimals[0],
                account: Some(key(if x_in {
                    trade::TRADER_X_AT
                } else {
                    trade::TRADER_Y_AT
                })?),
            },
            output: Side {
                mint: mint_out,
                atoms: pays,
                decimals: decimals[1],
                account: Some(key(destination)?),
            },
            fees,
            reserves_after: None,
        });
        Ok(())
    }
}
