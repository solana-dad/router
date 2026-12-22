//! **send.fun AMM's trades, read back from a transaction** ([`DECODER`],
//! the module's face for `dad-decode`).
//!
//! The decoder reads the four trades (`buy_exact_in`, `sell_exact_in`,
//! `buy_exact_out`, `sell_exact_out`): a [`Leg`] of the trader on the pool,
//! from the event the program logs by calling itself ([`TradeEvent`]),
//! which a transaction holds with its lines or without them.
//!
//! An event names its pool, its coin and its trader, which are held to the
//! instruction's accounts: one that names others, a trade that logged none
//! of its event or two, and one whose bytes do not read, are
//! [`Undecoded::Layout`], with nothing of the call kept.
//!
//! **A trade's two sides** are the wrapped SOL it gave or was paid, the
//! fees in it, and the coins. Its fees are the creator's, the program's and
//! the pool's. The pool's reserves after the trade are the event's.

use dad_decode::{
    Address, CallAt, Cx, Decode, Fee, FeeKind, FeeList, Identity, Kind, Leg, Needs, Records, Side,
    Undecoded,
};

use crate::program::{instruction, PROGRAM};

/// **The decoder of send.fun's pools**: what a registry is handed.
pub struct SendFunAmmDecoder;

/// The decoder's one value.
pub static DECODER: SendFunAmmDecoder = SendFunAmmDecoder;

static IDENTITY: Identity = Identity {
    name: crate::INFO.name,
    label: crate::INFO.label,
    aliases: crate::INFO.aliases,
    programs: &[PROGRAM],
    kind: Kind::Venue,
    never_traders: &[],
};

/// **The discriminators the decoder reads** that [`crate::program`] does
/// not hold: `sha256("global:<name>")` of an instruction, and
/// `sha256("event:<Name>")` of an event.
pub mod discriminator {
    pub const BUY_EXACT_OUT: [u8; 8] = [24, 211, 116, 40, 105, 3, 153, 56];
    pub const SELL_EXACT_OUT: [u8; 8] = [95, 200, 71, 34, 8, 9, 11, 166];
    pub const TRADE_EVENT: [u8; 8] = [189, 219, 127, 211, 78, 230, 97, 238];
}

use discriminator as d;

/// Whether an instruction is one of the four trades, by its first eight
/// bytes.
fn is_trade(data: &[u8]) -> bool {
    data.get(..8).is_some_and(|disc| {
        [
            instruction::BUY_EXACT_IN,
            instruction::SELL_EXACT_IN,
            d::BUY_EXACT_OUT,
            d::SELL_EXACT_OUT,
        ]
        .iter()
        .any(|known| disc == known)
    })
}

impl Decode for SendFunAmmDecoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    fn needs(&self) -> Needs {
        Needs::CALLS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        match cx.data(call) {
            Some(data) if is_trade(data) => trade(call, cx, out),
            _ => Ok(()),
        }
    }
}

/// **A `TradeEvent`**: the pool, its mints and the trader, the way, the
/// coins, the wrapped SOL before and after the fees, the three fees and the
/// pool's reserves after the trade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TradeEvent {
    pub pool: Address,
    pub base_mint: Address,
    pub quote_mint: Address,
    pub trader: Address,
    pub buy: bool,
    pub base_amount: u64,
    /// What the trader gave on a buy, what the pool paid out on a sale,
    /// the fees in it.
    pub quote_gross: u64,
    /// The same, the fees off.
    pub quote_net: u64,
    pub protocol_fee: u64,
    pub lp_fee: u64,
    pub creator_fee: u64,
    pub base_reserves: u64,
    pub quote_reserves: u64,
}

impl TradeEvent {
    /// The length of the event past its discriminator.
    const LEN: usize = 349;

    /// An event's data, its discriminator first: `None` for one of another
    /// event, [`Undecoded::Layout`] for one cut short or of no way.
    pub fn read(data: &[u8]) -> Option<Result<TradeEvent, Undecoded>> {
        if data.get(..8)? != d::TRADE_EVENT {
            return None;
        }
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
        let buy = match p[248] {
            0 => true,
            1 => false,
            _ => return Some(Err(Undecoded::Layout)),
        };
        Some(Ok(TradeEvent {
            pool: key(0),
            base_mint: key(32),
            quote_mint: key(64),
            trader: key(96),
            buy,
            base_amount: word(224),
            quote_gross: word(232),
            quote_net: word(240),
            protocol_fee: word(282),
            lp_fee: word(290),
            creator_fee: word(298),
            base_reserves: word(322),
            quote_reserves: word(330),
        }))
    }
}

/// The address the `i`-th account of `call` names, or `Layout`.
fn need(cx: &Cx<'_>, call: CallAt, i: usize) -> Result<Address, Undecoded> {
    cx.account(call, i).copied().ok_or(Undecoded::Layout)
}

/// **A trade**, from its one event.
fn trade(call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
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
    if (e.trader, e.pool, e.base_mint, e.quote_mint) != (at(0)?, at(2)?, at(3)?, at(4)?) {
        return Err(Undecoded::Layout);
    }
    let (base_account, quote_account) = (at(7)?, at(8)?);
    let side = |mint: Address, atoms: u64, account: Address| Side {
        mint,
        atoms,
        decimals: None,
        account: Some(account),
    };
    let coins = side(e.base_mint, e.base_amount, base_account);
    let (input, output, reserves_after) = if e.buy {
        (
            side(e.quote_mint, e.quote_gross, quote_account),
            coins,
            [e.quote_reserves, e.base_reserves],
        )
    } else {
        (
            coins,
            side(e.quote_mint, e.quote_net, quote_account),
            [e.base_reserves, e.quote_reserves],
        )
    };
    let mut fees = FeeList::new();
    for (kind, atoms) in [
        (FeeKind::Creator, e.creator_fee),
        (FeeKind::Protocol, e.protocol_fee),
        (FeeKind::Lp, e.lp_fee),
    ] {
        if atoms > 0 {
            // Three fit: a list holds four.
            let _ = fees.push(Fee {
                kind,
                mint: e.quote_mint,
                atoms,
                recipient: None,
            });
        }
    }
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(e.pool),
        base: Some(e.base_mint),
        trader: e.trader,
        input,
        output,
        fees,
        reserves_after: Some(reserves_after),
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
        assert_eq!(d::BUY_EXACT_OUT, sighash("global", "buy_exact_out"));
        assert_eq!(d::SELL_EXACT_OUT, sighash("global", "sell_exact_out"));
        assert_eq!(d::TRADE_EVENT, sighash("event", "TradeEvent"));
    }

    /// An event cut short, or of no way, is a layout error; one of another
    /// event is none of the decoder's.
    #[test]
    fn an_event_cut_short_does_not_read() {
        let mut data = d::TRADE_EVENT.to_vec();
        data.resize(8 + TradeEvent::LEN, 0);
        assert!(matches!(TradeEvent::read(&data), Some(Ok(e)) if e.buy));
        data[8 + 248] = 2;
        assert!(matches!(
            TradeEvent::read(&data),
            Some(Err(Undecoded::Layout))
        ));
        assert!(matches!(
            TradeEvent::read(&data[..8 + TradeEvent::LEN - 1]),
            Some(Err(Undecoded::Layout))
        ));
        data[0] ^= 1;
        assert!(TradeEvent::read(&data).is_none());
    }
}
