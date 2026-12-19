//! **What the decoder reads of Meteora DLMM Pro's swaps**, on transactions
//! mainnet ran (`tests/data/tx/`, each a `TxBuf` file named by its hash,
//! with the transaction's token balances), and on those transactions
//! changed where a proof needs what the chain never wrote.

use std::path::Path;

use dad_decode::walk::NATIVE_MINT;
use dad_decode::{Address, Decode, Decoded, Decoders, Kind, Needs, Scratch, TxBuf, Undecoded};
use dad_venue::Venue;
use dad_venue_dlmm_pro::decode::{swap_at, DECODER};
use dad_venue_dlmm_pro::program::{instruction, POOL_AUTHORITY, PROGRAM};
use dad_venue_dlmm_pro::MODULE;

/// The files of the transactions read here: what each is.
mod tx {
    /// A swap of a coin for USDC as a hop of another program's route,
    /// beside a launch curve's (`2Xv4UFiX…`).
    pub const ROUTE: &str = "f2563490612d1899305237ac976801b2a49d6d27cf0180a01908664a38367cce";
    /// A swap of SOL for USDC at the top level (`3JN1ewaZ…`).
    pub const TOP: &str = "b859839fdcc57b8d236492f165477978d80c36dec619c37fcd271e9fb6e5c9f0";
    /// A hop whose input is a Token-2022 coin that withholds nothing,
    /// for SOL, beside a launch curve's (`5pJ419do…`).
    pub const TOKEN_2022: &str = "7d64ec8820c32ec893c6cda4592af6b3619823eea1aba5cb4191225fb6d1f361";
    /// A swap of 100,000 lamports for USDC at the top level, between
    /// three other calls of the program (`53jcZCbM…`).
    pub const SMALL: &str = "569941d2c239eeb7dfc2419638bf578231b1aaf1564281ddfe97ad34fc637f3a";
}

const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";

fn addr(s: &str) -> Address {
    s.parse().expect("an address")
}

fn read(name: &str) -> TxBuf {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/tx")
        .join(format!("{name}.dadtx"));
    let bytes = std::fs::read(path).expect("a recorded transaction");
    TxBuf::named(name, &bytes).expect("a file named by its hash")
}

static QUOTES: [Address; 1] = [NATIVE_MINT];

/// Reads `buf` with the decoder alone, and hands what it read to `check`.
fn decoded<T>(buf: &TxBuf, check: impl FnOnce(&Decoded) -> T) -> T {
    let decoders = Decoders::new([&DECODER as &dyn Decode])
        .expect("a registry")
        .with_quotes(&QUOTES);
    let view = buf.view();
    let tx = view.tx();
    let mut scratch = Scratch::default();
    check(decoders.decode(&tx, &mut scratch))
}

/// A leg as `(pool, trader, base, input mint, atoms, output mint,
/// atoms)`.
type Read = (
    Address,
    Address,
    Option<Address>,
    Address,
    u64,
    Address,
    u64,
);

/// What the decoder read of `buf`: its legs, and why each call it gave
/// back was not read.
fn read_back(buf: &TxBuf) -> (Vec<Read>, Vec<Undecoded>) {
    decoded(buf, |d| {
        (
            d.legs()
                .iter()
                .map(|l| {
                    assert_eq!(l.program, PROGRAM);
                    (
                        l.pool.expect("a pool"),
                        l.trader,
                        l.base,
                        l.input.mint,
                        l.input.atoms,
                        l.output.mint,
                        l.output.atoms,
                    )
                })
                .collect(),
            d.undecoded().iter().map(|(_, u)| *u).collect(),
        )
    })
}

/// The place among `buf`'s calls of its one swap of the program.
fn the_swap(buf: &TxBuf) -> usize {
    let program = buf
        .keys
        .iter()
        .position(|k| *k == PROGRAM)
        .expect("the program among the keys") as u8;
    let swaps: Vec<usize> = (0..buf.calls.len())
        .filter(|&i| {
            buf.calls[i].program == program && buf.calls[i].data.starts_with(&instruction::SWAP)
        })
        .collect();
    assert_eq!(swaps.len(), 1);
    swaps[0]
}

/// **The decoder is the module's venue**: its names and program are the
/// module's `Info`'s; the pool authority, which holds every pool's
/// reserves, never trades; it needs the token balances.
#[test]
fn the_decoder_is_the_modules_venue() {
    let (identity, info) = (DECODER.identity(), MODULE.info());
    assert_eq!(
        (identity.name, identity.label, identity.aliases),
        (info.name, info.label, info.aliases)
    );
    assert_eq!(identity.programs, [info.program]);
    assert_eq!(identity.kind, Kind::Venue);
    assert_eq!(identity.never_traders, [POOL_AUTHORITY]);
    assert_eq!(DECODER.needs(), Needs::TOKENS);
}

/// **Each swap is its two moves**, read by hand from the transfers under
/// its call: what left the trader's account into the input's reserve, and
/// what the output's reserve sent into the trader's account; X is the base,
/// at the top level or in another program's route, a Token-2022 input
/// that withholds nothing included. The other venues' calls of a route are
/// not the decoder's.
#[test]
fn each_swap_is_its_two_moves() {
    let sol = NATIVE_MINT;
    let cases: [(&str, Read); 4] = [
        (
            tx::ROUTE,
            (
                addr("3sHMhyGB7T9nqaQZ4PdKn2BSfg4Un5ZXDsESo4RR2Aod"),
                addr("EKKnLp35KoMuogqoXoDEESZUJBcK25WAykKXJatRx4eE"),
                Some(addr("58QyXQ1UDgHh64EiTsCeevVM9cLPqBDNf3qZE6EdfUhZ")),
                addr("58QyXQ1UDgHh64EiTsCeevVM9cLPqBDNf3qZE6EdfUhZ"),
                11_232_412,
                addr(USDC),
                10_410_925,
            ),
        ),
        (
            tx::TOP,
            (
                addr("HHyt94dsHAh53r4dXHzrgE7RPp2hBaR9ibz6UNcgto1B"),
                addr("4h4ZbAPF62fJ4CWJhg1AsrKtTz6zbKeHWhqP9TtggBou"),
                Some(sol),
                sol,
                40_000_000,
                addr(USDC),
                2_396_765,
            ),
        ),
        (
            tx::TOKEN_2022,
            (
                addr("HVsEedg7WuPY7qd1dhGBUbsEWp5VUwZFUdQiGufx27qL"),
                addr("PnLgG6aFD44ABbwHVwzezd533zb3gbTTU86EELNua2Q"),
                Some(addr("7JLhxzRpRNCYVDFWwsrToGxVjKjzQv4nHQfZutyZpump")),
                addr("7JLhxzRpRNCYVDFWwsrToGxVjKjzQv4nHQfZutyZpump"),
                3_129_289_987,
                sol,
                596_549,
            ),
        ),
        (
            tx::SMALL,
            (
                addr("J8yK7EMcfcyf8YAqkx4MuqCepEL46g6kvD3oYjwkuSBW"),
                addr("KENEQu5BpRcHZwxSt23KdP3F1YKMbpkGoSQgcc1MpfQ"),
                Some(sol),
                sol,
                100_000,
                addr(USDC),
                5_986,
            ),
        ),
    ];
    for (name, want) in cases {
        assert_eq!(read_back(&read(name)), (vec![want], vec![]), "{name}");
    }
}

/// **A swap read otherwise is not read**: one that names a referral's
/// account, whose pay no recorded swap shows (`Layout`); one that names
/// too few accounts (`Layout`); one whose input's mint is not its side's
/// (`Layout`); one whose output comes from no reserve it names, or reaches
/// another account than the trader's (`Unbalanced`).
#[test]
fn a_swap_read_otherwise_is_not_read() {
    let buf = read(tx::ROUTE);
    let swap = the_swap(&buf);
    let layout = (vec![], vec![Undecoded::Layout]);
    let unbalanced = (vec![], vec![Undecoded::Unbalanced]);
    let changed = |change: &dyn Fn(&mut Vec<u8>)| {
        let mut b = buf.clone();
        change(&mut b.calls[swap].accounts);
        read_back(&b)
    };
    let at = |i: usize| buf.calls[swap].accounts[i];
    assert_eq!(
        changed(&|a| a[swap_at::REFERRAL] = at(swap_at::USER_OUT)),
        layout,
        "a referral"
    );
    assert_eq!(changed(&|a| a.truncate(swap_at::LEN - 1)), layout, "short");
    assert_eq!(
        changed(&|a| a[swap_at::MINT_X] = at(swap_at::MINT_Y)),
        layout,
        "another mint"
    );
    assert_eq!(
        changed(&|a| a[swap_at::RESERVE_Y] = at(swap_at::RESERVE_X)),
        unbalanced,
        "out of no reserve"
    );
    assert_eq!(
        changed(&|a| a[swap_at::USER_OUT] = at(swap_at::USER_IN)),
        unbalanced,
        "to another account"
    );
}
