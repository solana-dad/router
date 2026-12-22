//! **Rise's trades, read back from a transaction** ([`DECODER`], the module's
//! face for `dad-decode`).
//!
//! The decoder reads `buy` and `sell`: a [`Leg`] of the trader on the market,
//! from the event the program logs by calling itself ([`TradeEvent`]), which
//! a transaction holds with its lines or without them. The program's other
//! instructions (its loans, its launches) are none of the decoder's.
//!
//! An event names its market and its trader, which are held to the
//! instruction's accounts: one that names others, a trade that logged none
//! of its event or two, and one whose bytes do not read, are
//! [`Undecoded::Layout`], with nothing of the call kept.
//!
//! **A trade's two sides** are the collateral it gave or was paid and the
//! coins minted or burnt. Its fees are the creator's, the team's and the
//! floor's, and the holders' tax: what a sale's event leaves between what the
//! coins were worth, the fee and what was paid; what a buy, whose event
//! states none, moves into the market's reflection vault. A market has no
//! two reserves, and none is stated.

use dad_decode::{
    Address, CallAt, Cx, Decode, Fee, FeeKind, FeeList, Identity, Kind, Leg, Needs, Records, Side,
    Undecoded,
};

use crate::program::{instruction, PROGRAM};

/// **The decoder of Rise's markets**: what a registry is handed.
pub struct RiseDecoder;

/// The decoder's one value.
pub static DECODER: RiseDecoder = RiseDecoder;

static IDENTITY: Identity = Identity {
    name: crate::INFO.name,
    label: crate::INFO.label,
    aliases: crate::INFO.aliases,
    programs: &[PROGRAM],
    kind: Kind::Venue,
    never_traders: &[],
};

/// **The discriminators of the events the decoder reads**:
/// `sha256("event:<Name>")`.
pub mod discriminator {
    pub const BUY_EVENT: [u8; 8] = [103, 244, 82, 31, 44, 245, 119, 119];
    pub const SELL_EVENT: [u8; 8] = [62, 47, 55, 10, 165, 3, 220, 42];
}

use discriminator as d;

/// Whether an instruction is a trade, by its first eight bytes, and which
/// way.
fn way(data: &[u8]) -> Option<bool> {
    let disc = data.get(..8)?;
    if disc == instruction::BUY {
        Some(true)
    } else if disc == instruction::SELL {
        Some(false)
    } else {
        None
    }
}

impl Decode for RiseDecoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    fn needs(&self) -> Needs {
        Needs::CALLS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        match cx.data(call) {
            Some(data) => way(data).map_or(Ok(()), |buy| trade(call, buy, cx, out)),
            None => Ok(()),
        }
    }
}

/// **A `BuyEvent` or a `SellEvent`**: the market, the trader, the way, the
/// two amounts and the fee's three parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TradeEvent {
    pub market: Address,
    pub trader: Address,
    pub buy: bool,
    pub amount_in: u64,
    pub amount_out: u64,
    pub floor_fee: u64,
    pub creator_fee: u64,
    pub team_fee: u64,
    /// The holders' tax, of a sale: a buy's event states none.
    pub tax: u64,
}

impl TradeEvent {
    /// The part of an event the decoder reads past its discriminator, the
    /// same length both ways: the program adds fields after it.
    const LEN: usize = 120;

    /// An event's data, its discriminator first: `None` for one of another
    /// event, [`Undecoded::Layout`] for one cut short or whose sale pays
    /// more than its coins were worth.
    pub fn read(data: &[u8]) -> Option<Result<TradeEvent, Undecoded>> {
        let buy = match *data.first_chunk::<8>()? {
            d::BUY_EVENT => true,
            d::SELL_EVENT => false,
            _ => return None,
        };
        let Some(p) = data.get(8..8 + TradeEvent::LEN) else {
            return Some(Err(Undecoded::Layout));
        };
        let key = |at: usize| {
            let mut k = [0u8; 32];
            k.copy_from_slice(&p[at..at + 32]);
            Address::from(k)
        };
        let word = |at: usize| {
            let mut w = [0u8; 8];
            w.copy_from_slice(&p[at..at + 8]);
            u64::from_le_bytes(w)
        };
        // A sale states what its coins were worth between the two amounts.
        let (out, fees, tax) = if buy {
            (word(104), 80, Some(0))
        } else {
            let left = word(72).checked_sub(word(80));
            (
                word(112),
                88,
                left.and_then(|left| left.checked_sub(word(112))),
            )
        };
        let Some(tax) = tax else {
            return Some(Err(Undecoded::Layout));
        };
        Some(Ok(TradeEvent {
            market: key(0),
            trader: key(32),
            buy,
            amount_in: word(64),
            amount_out: out,
            floor_fee: word(fees),
            creator_fee: word(fees + 8),
            team_fee: word(fees + 16),
            tax,
        }))
    }
}

/// The address the `i`-th account of `call` names, or `Layout`.
fn need(cx: &Cx<'_>, call: CallAt, i: usize) -> Result<Address, Undecoded> {
    cx.account(call, i).copied().ok_or(Undecoded::Layout)
}

/// **A trade**, from its one event.
fn trade(call: CallAt, buy: bool, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
    let mut found = None;
    for (_, data) in cx.events(call) {
        if let Some(event) = TradeEvent::read(data) {
            if found.replace(event?).is_some() {
                return Err(Undecoded::Layout);
            }
        }
    }
    let e = found.ok_or(Undecoded::Layout)?;
    let at = |i: usize| need(cx, call, i);
    if (e.trader, e.market, e.buy) != (at(0)?, at(1)?, buy) {
        return Err(Undecoded::Layout);
    }
    let (coin, collateral) = (at(6)?, at(7)?);
    let side = |mint: Address, atoms: u64, account: Address| Side {
        mint,
        atoms,
        decimals: None,
        account: Some(account),
    };
    let (cash_account, coin_account) = (at(8)?, at(9)?);
    let (input, output) = if buy {
        (
            side(collateral, e.amount_in, cash_account),
            side(coin, e.amount_out, coin_account),
        )
    } else {
        (
            side(coin, e.amount_in, coin_account),
            side(collateral, e.amount_out, cash_account),
        )
    };
    let tax = if buy {
        let holders = at(5)?;
        let key = |k: Option<u8>| k.and_then(|k| cx.tx().key(k)).copied();
        cx.transfers(call)
            .filter(|t| key(t.destination) == Some(holders))
            .fold(0, |sum: u64, t| sum.saturating_add(t.atoms))
    } else {
        e.tax
    };
    let mut fees = FeeList::new();
    for (kind, atoms) in [
        (FeeKind::Creator, e.creator_fee),
        (FeeKind::Protocol, e.team_fee),
        (FeeKind::Lp, e.floor_fee),
        (FeeKind::Other, tax),
    ] {
        if atoms > 0 {
            // Four fit: a list holds four.
            let _ = fees.push(Fee {
                kind,
                mint: collateral,
                atoms,
                recipient: None,
            });
        }
    }
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(e.market),
        base: Some(coin),
        trader: e.trader,
        input,
        output,
        fees,
        reserves_after: None,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sighash(namespace: &str, name: &str) -> [u8; 8] {
        let digest = dad_wire::pda::sha256v(&[namespace.as_bytes(), b":", name.as_bytes()]);
        let mut out = [0u8; 8];
        out.copy_from_slice(&digest[..8]);
        out
    }

    #[test]
    fn the_discriminators_are_the_hashes_of_their_names() {
        assert_eq!(d::BUY_EVENT, sighash("event", "BuyEvent"));
        assert_eq!(d::SELL_EVENT, sighash("event", "SellEvent"));
    }

    /// An event cut short, or whose sale pays more than its coins were
    /// worth, is a layout error; one of another event is none of the
    /// decoder's.
    #[test]
    fn an_event_cut_short_does_not_read() {
        for disc in [d::BUY_EVENT, d::SELL_EVENT] {
            let mut data = disc.to_vec();
            data.resize(8 + TradeEvent::LEN, 0);
            assert!(matches!(TradeEvent::read(&data), Some(Ok(_))));
            assert!(matches!(
                TradeEvent::read(&data[..8 + TradeEvent::LEN - 1]),
                Some(Err(Undecoded::Layout))
            ));
            data[8 + 112] = 1;
            assert_eq!(
                matches!(TradeEvent::read(&data), Some(Ok(_))),
                disc == d::BUY_EVENT
            );
            data[0] ^= 1;
            assert!(TradeEvent::read(&data).is_none());
        }
    }
}
