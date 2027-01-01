//! The module, from the outside: curves recorded from mainnet
//! (`data/README.md`), each trade held to what the program paid on the same
//! accounts in the conformance bench (`data/swaps.in`), and the contract's
//! checks (`dad_venue::check`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Moved, Pool,
    Query, Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_boop_fun::accounts::CurveState;
use dad_venue_boop_fun::program::{CONFIG, PROGRAM};
use dad_venue_boop_fun::{BoopPool, MODULE};

/// Each recorded curve, by its name in `data/README.md`.
const CURVES: [(&str, &str, &[u8], &[u8]); 5] = [
    (
        "deep",
        "58rUTtqSHM7UXV7xsLWR13WkvAjfJBbc5Lnyfnp3gAKQ",
        include_bytes!("data/deep-curve.bin"),
        include_bytes!("data/deep-mint.bin"),
    ),
    (
        "first-formula",
        "2Daf5A28Hy8xu1Puvw6DaZLajpqzreuCHaCj435rgix9",
        include_bytes!("data/first-formula-curve.bin"),
        include_bytes!("data/first-formula-mint.bin"),
    ),
    (
        "fee-200",
        "HbHqXf4sdhEDgTReeqTKaaz6irDdb9TaRLEHPcR1JuuZ",
        include_bytes!("data/fee-200-curve.bin"),
        include_bytes!("data/fee-200-mint.bin"),
    ),
    (
        "fresh",
        "117pAGKngQjaXogSXNzhNPMucMGammcUZNrFGiG8Jxf",
        include_bytes!("data/fresh-curve.bin"),
        include_bytes!("data/fresh-mint.bin"),
    ),
    (
        "graduated",
        "1ju9A7QC4s4NrtZVavFdnCZ8cGMso4ZvFrFq5iy6ZP7",
        include_bytes!("data/graduated-curve.bin"),
        include_bytes!("data/graduated-mint.bin"),
    ),
];

const CONFIG_BYTES: &[u8] = include_bytes!("data/config.bin");

/// A trade the program ran: the curve, whether it is a buy, the amount
/// given, what it paid, its fee, and what it took of the amount.
type Row = (&'static str, bool, u64, u64, u64, u64);

const SWAPS: &[Row] = &include!("data/swaps.in");

const TRADER: Address = Address::new_from_array([50; 32]);
const OTHER_WALLET: Address = Address::new_from_array([51; 32]);

const CLOCK: Clock = Clock {
    slot: 1,
    unix_timestamp: 1_700_000_000,
    epoch: 1,
};

/// What a caller holds: accounts by address. Anything else is not held.
#[derive(Default, Clone)]
struct Chain {
    held: HashMap<Address, Account>,
}

impl Accounts for Chain {
    fn get(&self, key: &Address) -> Held {
        self.held
            .get(key)
            .map_or(Held::NotHeld, |a| Held::Present(a.clone()))
    }
}

impl Chain {
    fn with(self, key: Address, data: &[u8]) -> Chain {
        self.owned(key, PROGRAM, data)
    }

    fn owned(mut self, key: Address, owner: Address, data: &[u8]) -> Chain {
        let account = Account {
            data: Arc::from(data),
            owner,
            lamports: 1,
        };
        self.held.insert(key, account);
        self
    }
}

fn curve(name: &str) -> &'static [u8] {
    CURVES.iter().find(|(n, _, _, _)| *n == name).unwrap().2
}

fn mint(name: &str) -> &'static [u8] {
    CURVES.iter().find(|(n, _, _, _)| *n == name).unwrap().3
}

/// The curve's address: the one the program derives from its coin.
fn key(name: &str) -> Address {
    let at = CURVES.iter().find(|(n, _, _, _)| *n == name).unwrap().1;
    at.parse().unwrap()
}

/// The curve `name` and the config, as recorded.
fn chain(name: &str) -> Chain {
    Chain::default()
        .with(key(name), curve(name))
        .with(CONFIG, CONFIG_BYTES)
        .owned(coin(name), TOKEN_PROGRAM, mint(name))
}

/// The config, paused.
fn paused(chain: Chain) -> Chain {
    let mut config = CONFIG_BYTES.to_vec();
    config[dad_venue_boop_fun::accounts::Config::PAUSED_AT] = 1;
    chain.with(CONFIG, &config)
}

fn opened(name: &str, chain: &Chain) -> Arc<dyn Pool> {
    MODULE.open(&Candidate::account(key(name)), chain).unwrap()
}

fn coin(name: &str) -> Address {
    CurveState::decode(curve(name)).unwrap().mint
}

fn query<'a>(chain: &'a Chain, input: Address, amount: u64, mode: Mode) -> Query<'a> {
    Query {
        accounts: chain,
        clock: &CLOCK,
        input,
        amount,
        mode,
        walk: Walk::WIDEST,
    }
}

fn request(name: &str, buy: bool, amount_in: u64, amount_out: u64, mode: Mode) -> LegReq {
    let (input, output) = if buy {
        (WRAPPED_SOL_MINT, coin(name))
    } else {
        (coin(name), WRAPPED_SOL_MINT)
    };
    LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: TRADER,
        input,
        output,
        amount_in,
        amount_out,
        slippage_bps: 0,
        mode,
        walk_steps: None,
        walk: Walk::WIDEST,
    }
}

/// A registry takes the module: its number, names and row are valid.
#[test]
fn a_registry_takes_the_module() {
    let registry = Registry::new([&MODULE as &'static dyn Venue]).unwrap();
    assert_eq!(registry.len(), 1);
    MODULE.row().of(MODULE.info()).unwrap();
}

/// **Every trade the program ran is priced to the atom**: what it paid,
/// its fee and what it took. A buy the program took only in part is
/// refused by the quote (`no_depth`) and priced by `BoopPool::traded`.
#[test]
fn every_trade_the_program_ran_is_priced_to_the_atom() {
    let mut whole = 0;
    let mut in_part = 0;
    for &(name, buy, amount, paid, fee, took) in SWAPS {
        let chain = chain(name);
        let input = if buy { WRAPPED_SOL_MINT } else { coin(name) };
        let what = format!("{name}: {amount}, buy {buy}");
        let trade = BoopPool::at(key(name), &chain)
            .unwrap()
            .traded(&query(&chain, input, amount, Mode::ExactIn))
            .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
        assert_eq!(
            (trade.amount, trade.fee, trade.takes),
            (paid, fee, took),
            "{what}"
        );
        let quoted = opened(name, &chain).quote(&query(&chain, input, amount, Mode::ExactIn));
        if took == amount {
            let quoted = quoted.unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
            assert_eq!((quoted.amount, quoted.fee_amount), (paid, fee), "{what}");
            assert_eq!(quoted.fee_mint, WRAPPED_SOL_MINT, "{what}");
            whole += 1;
        } else {
            assert_eq!(quoted, Err(Refusal::NoDepth), "{what}");
            in_part += 1;
        }
    }
    assert_eq!((whole, in_part), (42, 4));
}

/// What a curve's account says before it is opened, held to the curve
/// opened from it, and the descriptor's facts held to the legs it builds.
#[test]
fn the_descriptor_and_the_bytes_hold() {
    for (name, _, _, _) in CURVES.iter().filter(|(n, _, _, _)| *n != "graduated") {
        let chain = chain(name);
        let pool = opened(name, &chain);
        for buy in [true, false] {
            let input = if buy { WRAPPED_SOL_MINT } else { coin(name) };
            // A sale of under a lamport's worth is refused: ten thousand
            // times more coins than lamports.
            let amount = if buy { 1_000_000 } else { 10_000_000_000 };
            // A curve that has sold nothing has no lamports to pay a sale.
            let quoted = match pool.quote(&query(&chain, input, amount, Mode::ExactIn)) {
                Err(Refusal::NoDepth) if *name == "fresh" && !buy => continue,
                quoted => quoted.unwrap(),
            };
            let req = request(name, buy, amount, quoted.amount, Mode::ExactIn);
            check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK)
                .unwrap_or_else(|why| panic!("{name}, buy {buy}: {why}"));
        }
        check::bytes(&MODULE, &*pool, &chain, &CLOCK).unwrap();
    }
}

/// No quote beats the spot answer and the bound the curve declares, both
/// ways, over a ladder of amounts.
#[test]
fn the_spot_answer_holds() {
    let ladder = [
        1,
        10,
        1_000,
        1_000_003,
        100_000_000,
        123_456_789_012,
        u64::MAX,
    ];
    for (name, _, _, _) in CURVES.iter().filter(|(n, _, _, _)| *n != "graduated") {
        let chain = chain(name);
        let pool = opened(name, &chain);
        for input in [WRAPPED_SOL_MINT, coin(name)] {
            check::spot(&*pool, &input, &ladder, Walk::WIDEST, &chain, &CLOCK)
                .unwrap_or_else(|why| panic!("{name}, {input}: {why}"));
        }
    }
}

/// What the curve works out is what it reads, on its accounts and on each
/// state one of them can move to.
#[test]
fn what_is_worked_out_is_what_is_read() {
    for (name, _, _, _) in CURVES.iter().filter(|(n, _, _, _)| *n != "graduated") {
        let chain = chain(name);
        let pool = opened(name, &chain);
        check::worked_out(&*pool, &[1, 1_000_003, 100_000_000], &chain, &CLOCK)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
    }
}

/// A graduated curve, and every curve while the config is paused, answers
/// no quote and builds no leg; the graduated one's account says it does
/// not trade.
#[test]
fn a_graduated_or_paused_curve_is_inactive() {
    assert_eq!(MODULE.trading(Role::Pool, curve("graduated")), Some(false));
    assert_eq!(MODULE.trading(Role::Pool, curve("deep")), Some(true));
    for (name, chain) in [
        ("graduated", chain("graduated")),
        ("deep", paused(chain("deep"))),
    ] {
        let pool = opened(name, &chain);
        for buy in [true, false] {
            let input = if buy { WRAPPED_SOL_MINT } else { coin(name) };
            assert!(
                matches!(
                    pool.quote(&query(&chain, input, 1_000_000, Mode::ExactIn)),
                    Err(Refusal::Inactive(_))
                ),
                "{name}, buy {buy}"
            );
            let req = request(name, buy, 1_000_000, 1, Mode::ExactIn);
            assert!(
                matches!(pool.leg(&req, &chain, &CLOCK), Err(Decline::Layout(_))),
                "{name}, buy {buy}"
            );
        }
    }
}

/// A graduated curve waits until the program provisions its pool, and says
/// then what it raised; one that trades says nothing.
#[test]
fn a_graduated_curve_says_whether_it_moved() {
    let raised = CurveState::decode(curve("deep")).unwrap().graduation_target;
    for (status, moved) in [
        (0, Moved::Unsaid),
        (1, Moved::Waits),
        (2, Moved::Waits),
        (3, Moved::Landed { raised }),
        (4, Moved::Landed { raised }),
    ] {
        let mut data = curve("deep").to_vec();
        data[CurveState::STATUS_AT] = status;
        let chain = chain("deep").with(key("deep"), &data);
        assert_eq!(opened("deep", &chain).moved(), moved, "{status}");
    }
}

/// The program pins no output: an exact-out quote is unsupported and an
/// exact-out leg is declined for its shape.
#[test]
fn an_exact_output_is_neither_quoted_nor_built() {
    let chain = chain("deep");
    let pool = opened("deep", &chain);
    for buy in [true, false] {
        let input = if buy { WRAPPED_SOL_MINT } else { coin("deep") };
        assert!(matches!(
            pool.quote(&query(&chain, input, 1_000, Mode::ExactOut)),
            Err(Refusal::Unsupported(_))
        ));
        let req = request("deep", buy, 1_000, 1_000, Mode::ExactOut);
        assert!(matches!(
            pool.leg(&req, &chain, &CLOCK),
            Err(Decline::ExactOutShape(_))
        ));
    }
}

/// A sale pays its lamports to the signer: its leg for another wallet is
/// declined; a buy's coins go to the other wallet's token account.
#[test]
fn a_sale_for_another_wallet_is_declined() {
    let chain = chain("deep");
    let pool = opened("deep", &chain);
    let sale = LegReq {
        recipient: OTHER_WALLET,
        ..request("deep", false, 1_000_000, 1, Mode::ExactIn)
    };
    assert!(matches!(
        pool.leg(&sale, &chain, &CLOCK),
        Err(Decline::Recipient(_))
    ));
    let buy = LegReq {
        recipient: OTHER_WALLET,
        ..request("deep", true, 1_000_000, 1, Mode::ExactIn)
    };
    pool.leg(&buy, &chain, &CLOCK).unwrap();
}

/// The config not held is refused with its address, never taken as
/// unpaused.
#[test]
fn a_config_not_held_is_named() {
    let mut chain = chain("deep");
    chain.held.remove(&CONFIG);
    let pool = MODULE
        .open(&Candidate::account(key("deep")), &chain)
        .unwrap();
    assert_eq!(
        pool.quote(&query(&chain, WRAPPED_SOL_MINT, 1_000, Mode::ExactIn)),
        Err(Refusal::NotHeld(CONFIG))
    );
}
