//! **A fill read from what the swap's own call moved**
//! ([`accuracy::from_transfers`]), held to recorded trades: to the modules'
//! decoders where there is one, on every transaction recorded in the
//! repository, and to what the chain moved on venues that have none.

use std::path::{Path, PathBuf};

use dad_decode::{Decoders, Scratch, TxBuf};
use dad_selfcheck::{accuracy, Fill, SwapCalls};
use dad_source::{BalanceWrite, IxSeen, TxSeen};
use dad_venue::Address;

/// `buf` as a feed carries it: its keys, its calls and the token balances
/// it left, no logs.
fn seen(buf: &TxBuf) -> TxSeen {
    let view = buf.view();
    let tx = view.tx();
    TxSeen {
        signature: *tx.signature,
        slot: tx.slot,
        index: tx.index,
        ok: tx.ok,
        keys: tx.keys.to_vec(),
        writable: vec![true; tx.keys.len()],
        signers: Some(tx.header.signers),
        instructions: tx
            .calls
            .iter()
            .map(|c| IxSeen {
                program: c.program,
                accounts: c.accounts.to_vec(),
                data: c.data.to_vec(),
                outer: c.outer,
                inner: c.inner,
                stack_height: c.height.map(u32::from),
            })
            .collect(),
        balances: tx
            .tokens
            .unwrap_or(&[])
            .iter()
            .map(|t| BalanceWrite {
                account: tx.keys[usize::from(t.account)],
                mint: t.mint,
                wallet: t.owner.unwrap_or_default(),
                token_program: t.program.unwrap_or_default(),
                amount: t.after.unwrap_or(0),
                before: t.before,
                slot: tx.slot,
                tx_index: tx.index,
            })
            .collect(),
    }
}

/// Every transaction recorded in the repository.
fn recorded() -> Vec<(PathBuf, TxBuf)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut dirs = vec![root.join("venues"), root.join("conformance/transactions")];
    let mut out = Vec::new();
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).expect("a folder") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                if path.file_name().is_some_and(|n| n != "target") {
                    dirs.push(path);
                }
            } else if path.extension().is_some_and(|e| e == "dadtx") {
                let bytes = std::fs::read(&path).expect("a recorded transaction");
                let name = path.file_stem().expect("a name").to_string_lossy();
                let buf = TxBuf::named(&name, &bytes).expect("a file named by its hash");
                out.push((path, buf));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// **What a swap's call moved is the fill its module's decoder reads**, on
/// every recorded transaction: where both read one, the same mints and the
/// same atoms; where the decoder reads two swaps of one call, their sum.
#[test]
fn what_the_call_moved_is_the_decoders_fill() {
    let modules = dad_modules::public();
    let decoders = Decoders::new(modules.iter().filter_map(|m| m.decoded())).expect("one build");
    let (mut scratch, mut other) = (Scratch::default(), Scratch::default());
    let (mut same, mut none, mut differ) = (0, 0, Vec::new());
    for (path, buf) in recorded() {
        let seen = seen(&buf);
        let view = buf.view();
        let mut pools: Vec<(Address, Address, [Address; 2])> = Vec::new();
        for leg in decoders.decode(&view.tx(), &mut scratch).legs() {
            let Some(pool) = leg.pool else { continue };
            if !pools.iter().any(|(_, p, _)| *p == pool) {
                pools.push((leg.program, pool, [leg.input.mint, leg.output.mint]));
            }
        }
        for (program, pool, pair) in pools {
            let module = (modules.iter())
                .find(|m| m.venue().info().program == program)
                .expect("a public module's leg");
            let calls = module.swap_calls_of();
            let theirs = accuracy::decoded(&decoders, &mut scratch, &seen, &pool, &[], &calls);
            let ours = accuracy::from_transfers(
                &decoders,
                &mut other,
                &seen,
                &pool,
                &program,
                pair.map(|mint| (mint, false)),
                &[],
                &calls,
            );
            if ours.is_empty() {
                none += 1;
                continue;
            }
            let of = |f: &Fill| (f.input, f.amount_in, f.output, f.amount_out, f.side);
            let sum = |o: &Fill| {
                let all = |of: fn(&Fill) -> u64| theirs.iter().map(of).sum::<u64>();
                ours.len() == 1
                    && theirs
                        .iter()
                        .all(|t| (t.input, t.output) == (o.input, o.output))
                    && all(|t| t.amount_in) == o.amount_in
                    && all(|t| t.amount_out) == o.amount_out
            };
            if ours
                .iter()
                .all(|o| sum(o) || theirs.iter().any(|t| of(o) == of(t)))
            {
                same += 1;
            } else {
                differ.push(format!(
                    "{} {}: {ours:?}\n  decoder: {theirs:?}",
                    path.display(),
                    module.venue().info().name
                ));
            }
        }
    }
    println!("{same} the same, {none} not read, {} other", differ.len());
    assert!(differ.is_empty(), "{}", differ.join("\n"));
    assert!(same > 100, "{same} read both ways");
}

/// The mint of wrapped SOL, a side of which the program may pay in lamports.
const WRAPPED_SOL: &str = "So11111111111111111111111111111111111111112";

/// A recorded swap of a venue with no decoder, and what the chain moved.
struct Shape {
    file: &'static str,
    pool: &'static str,
    vaults: &'static [&'static str],
    input: (&'static str, u64),
    output: (&'static str, u64),
}

/// The recorded swaps of venues with no decoder.
fn shapes() -> [Shape; 6] {
    [
        Shape {
            // A leg of a route, its input paid to the pool and its output by it.
            file: "deriverse/tests/data/tx/cb999dc020524f81e68bfffa8cd24d53ed59e38c85415e71c83eabb4fa0742da.dadtx",
            pool: "8Wk2L1yDovBJifCN1o86X7g7pDcqLau39m6tEsJ9Sheh",
            vaults: &[
                "CJ1fhvsz9FwFM54JyXpNvAj6dvxtiRQjMhYmG1aQVVX8",
                "EPUHjseXG3izk3MVUJ1PcyWT9xeBhtAnq8gUpq3j8Uni",
            ],
            input: ("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v", 150_000_000),
            output: ("So11111111111111111111111111111111111111112", 2_501_487_390),
        },
        Shape {
            // Its output minted, its fee paid beside the input.
            file: "hylo-exchange/tests/data/tx/1cd3a370c9626e44052d35f93d9718dc25e042d168a4fbc9aeecaed0a69f415e.dadtx",
            pool: "8mgw2TsNxTMndWPyswLELw3V2tPrPvtqS7Ex9RyiGhML",
            vaults: &[
                "Hrdm1Q417g1kChwzZbdV1KhyPVGgzWvKnCSdafpqXNy",
            ],
            input: ("cbbtcf3aa214zXHbiAZQwf4122FBYbraNdFqgw4iMij", 418),
            output: ("2zCo6bUowJMvr89ajxuWsPadAqJ2F9akCkxumNsSdgsL", 609_536),
        },
        Shape {
            // A cut of the output paid to a third account.
            file: "stabble-weighted/tests/data/tx/f6c17308f3cd3598d3f6c0530758198603bfe6da256707cced66a4a2d8ac1c5c.dadtx",
            pool: "4gM5FgWXzBkygJw5toyc3YmAej386dQnp92uXYVJeaxX",
            vaults: &[
                "HoAHDQss5qzYkoKPXtRJRHCQrUWxcHvs4vmZ8QsN4nSq",
                "2PkFYJpyum86qkAM46hZ7bNvUGq157RoaPKFrgTAWLub",
            ],
            input: ("So11111111111111111111111111111111111111112", 21_228_655),
            output: ("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v", 1_272_908),
        },
        Shape {
            // Its input burnt and a part of it paid as the fee, its output lamports of the reserve.
            file: "stake-pool/tests/data/tx/5cab8ece9ef02a99da1cbc31ce7fef1728fcb9d962e29da9642b75561849e481.dadtx",
            pool: "2zeXA69dFoMLFLdzCfcff35aL7Y7uBZnjKBGWtESgVfS",
            vaults: &[
                "pRERruHknFdCVq4vU21TR7NWPmxh3CB7kNJoEtH8ew5",
            ],
            input: ("pSo1f9nQXWgXibFtKf7NWYxb5enAM4qfP6UJSiXRQfL", 24_133_440),
            output: ("So11111111111111111111111111111111111111112", 26_837_718),
        },
        Shape {
            // One hop of a longer route, on a pool of four dollars three of
            // which the transaction shows.
            file: "stabble-stable/tests/data/tx/e7c979626cb3e4cc7295288bee7653759686a80bbf9f313d8f0f933866acda43.dadtx",
            pool: "CXeH7npzb5UPWfB1TesjwxjXMT31XT4pjeUAQ4z65Wpg",
            vaults: &[
                "95QUtvDkuoDZrNJiuh9MdahkpRNtSVhZRe83oepd8AM7",
                "4MAgGtM9WZWWC3qcp52MYT9De6RQN3QFZzEC9gRev7GY",
            ],
            input: ("Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB", 1_000_000),
            output: ("USD1ttGY1N17NEEHLmELoaybftRBUSErhqYiQzvEmuB", 1_000_055),
        },
        Shape {
            // Its transfers made two and three calls below it, a side of Token-2022.
            file: "juplend/tests/data/tx/c79666fc9cb8a0f55ffbe37677e2951ed02d7d5ff8ade80df4ceffac6b59e6d7.dadtx",
            pool: "B5UUGqshnzEp5XzkbnMn64rpJy5WMFJFU2JP8zd1yBX8",
            vaults: &[
                "EA4wj2Bw792ngZJTgU1T5Qggjfm6p1b1Lq8xS1D6KMRt",
                "BmkUoKMFYBxNSzWXyUjyMJjMAaVz4d8ZnxwwmhDCUXFB",
            ],
            input: ("72puLt71H93Z9CzHuBRTwFpL4TG3WZUhnoCC7p8gxigu", 24_323_804),
            output: ("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v", 24_330_775),
        },
    ]
}

impl Shape {
    /// The transaction, as a feed carries it.
    fn tx(&self) -> TxSeen {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../venues")
            .join(self.file);
        let bytes = std::fs::read(&path).expect("a recorded transaction");
        let name = path.file_stem().expect("a name").to_string_lossy();
        seen(&TxBuf::named(&name, &bytes).expect("a file named by its hash"))
    }

    /// The fills read of `tx` on the pool.
    fn fills(&self, tx: &TxSeen) -> Vec<Fill> {
        let at = Address::from_str_const;
        let (decoders, program, calls) = self.read_with(tx);
        accuracy::from_transfers(
            &decoders,
            &mut Scratch::default(),
            tx,
            &at(self.pool),
            &program,
            [self.input, self.output].map(|(mint, _)| (at(mint), mint == WRAPPED_SOL)),
            &self.vaults.iter().map(|v| at(v)).collect::<Vec<_>>(),
            &calls,
        )
    }

    /// The mints the pool's swaps in `tx` moved.
    fn traded(&self, tx: &TxSeen) -> Vec<Address> {
        let (decoders, program, calls) = self.read_with(tx);
        let pool = Address::from_str_const(self.pool);
        accuracy::mints_traded(
            &decoders,
            &mut Scratch::default(),
            tx,
            &pool,
            &program,
            &calls,
        )
    }

    /// The modules' decoders, and the program and the swaps of the pool's.
    fn read_with(&self, tx: &TxSeen) -> (Decoders, Address, SwapCalls) {
        let modules = dad_modules::public();
        let decoders =
            Decoders::new(modules.iter().filter_map(|m| m.decoded())).expect("one build");
        let pool = Address::from_str_const(self.pool);
        let names = |program: &Address| {
            tx.instructions.iter().any(|ix| {
                tx.keys.get(usize::from(ix.program)) == Some(program)
                    && (ix.accounts.iter()).any(|a| tx.keys[usize::from(*a)] == pool)
            })
        };
        let module = (modules.iter())
            .find(|m| names(&m.venue().info().program))
            .expect("a public module's pool");
        (
            decoders,
            module.venue().info().program,
            module.swap_calls_of(),
        )
    }
}

/// **The swaps no decoder reads are read at what the chain moved**: a leg
/// of a route, a side minted, burnt or paid in lamports, a fee beside the
/// input and one out of the output, transfers some calls below the swap.
#[test]
fn a_swap_with_no_decoder_is_read_at_what_it_moved() {
    let at = Address::from_str_const;
    for s in shapes() {
        let fills = s.fills(&s.tx());
        let [fill] = &fills[..] else {
            panic!("{}: {fills:?}", s.file);
        };
        assert_eq!((fill.input, fill.amount_in), (at(s.input.0), s.input.1));
        assert_eq!((fill.output, fill.amount_out), (at(s.output.0), s.output.1));
        assert_eq!(fill.unquoted, None, "{}", s.file);
    }
}

/// **The mints a pool's own swaps moved say the pair it traded**, whatever
/// else the transaction shows: the two of the swap, but for a side paid in
/// lamports, which are no mint's; and none where the feed gives no depths.
#[test]
fn the_mints_a_swap_moved_are_its_pairs() {
    let at = Address::from_str_const;
    for s in shapes() {
        let mut tx = s.tx();
        let traded = s.traded(&tx);
        let mut pair = vec![at(s.input.0), at(s.output.0)];
        if s.file.starts_with("stake-pool") {
            pair.pop();
        }
        assert!(
            traded.len() == pair.len() && pair.iter().all(|mint| traded.contains(mint)),
            "{}: {traded:?}",
            s.file
        );
        for ix in &mut tx.instructions {
            ix.stack_height = None;
        }
        if s.file.starts_with("stabble-stable") {
            assert_eq!(s.traded(&tx), [], "a call of no depth");
        }
    }
}

/// **A swap delivered to a wallet that does nothing else is not read as
/// another's**: neither backwards, as the pool's authority's which moves
/// elsewhere in the transaction and whose vaults the module does not name,
/// nor as the trader's where the trader got a share of the fee alone.
#[test]
fn a_swap_delivered_elsewhere_is_not_read_as_anothers() {
    let at = Address::from_str_const;
    let stranger = Address::new_from_array([7; 32]);
    let [.., lent] = shapes();
    // The account the output came to.
    let got = |tx: &TxSeen, s: &Shape, atoms: u64| {
        (tx.balances.iter())
            .position(|b| {
                b.mint == at(s.output.0) && b.amount == b.before.unwrap_or(0).wrapping_add(atoms)
            })
            .expect("an account the output came to")
    };

    // The output to a stranger; the authority moves a token of its own
    // before the swap.
    let mut tx = lent.tx();
    let to = got(&tx, &lent, lent.output.1);
    let vault = (tx.balances.iter())
        .position(|b| b.account == at(lent.vaults[1]))
        .expect("the vault it is paid from");
    tx.balances[to].wallet = stranger;
    let token = tx.balances[vault].token_program;
    let key = |k: Address| tx.keys.iter().position(|x| *x == k).expect("a key") as u8;
    let lend = IxSeen {
        program: key(token),
        accounts: vec![
            key(tx.balances[vault].account),
            key(tx.balances[to].account),
            0,
        ],
        data: [&[3][..], &1u64.to_le_bytes()].concat(),
        outer: 0,
        inner: None,
        stack_height: Some(1),
    };
    for ix in &mut tx.instructions {
        ix.outer += 1;
    }
    tx.instructions.insert(0, lend);
    let unnamed = Shape {
        vaults: &[],
        ..lent
    };
    let fills = unnamed.fills(&tx);
    assert!(
        fills.iter().all(|f| f.input == at(unnamed.input.0)),
        "backwards: {fills:?}"
    );

    // A deposit that pays its referrer, delivered to a stranger, with the
    // trader for its referrer.
    let shared = referred();
    let mut tx = shared.tx();
    let to = got(&tx, &shared, shared.output.1);
    let trader = tx.balances[to].wallet;
    for (i, b) in tx.balances.iter_mut().enumerate() {
        b.wallet = if i == to { stranger } else { trader };
    }
    let fills = shared.fills(&tx);
    assert!(fills.is_empty(), "the share read as the output: {fills:?}");
}

/// A deposit whose referrer is another account than the one it pays.
fn referred() -> Shape {
    Shape {
        file: "stake-pool/tests/data/tx/d1067433cd3073e3c4bb72c3c577af926f17cc45c34af76531fad8fc4b58ba06.dadtx",
        pool: "stk9ApL5HeVAwPLr3TLhDXdZS8ptVu7zp6ov8HFDuMi",
        vaults: &[],
        input: (WRAPPED_SOL, 20_700_000),
        output: ("bSo13r4TkiE4KumL71LsHTPpL2euBYLFx6h9HP3piy1", 15_519_398),
    }
}

/// **A deposit whose referrer is another account** is read at what its
/// trader got, and is not the module's to quote: its share of the fee went
/// elsewhere.
#[test]
fn a_deposit_that_pays_its_referrer_is_not_quoted() {
    let shared = referred();
    let fills = shared.fills(&shared.tx());
    let [fill] = &fills[..] else {
        panic!("{fills:?}");
    };
    assert_eq!(
        (fill.amount_in, fill.amount_out),
        (shared.input.1, shared.output.1)
    );
    assert_eq!(fill.unquoted, Some(accuracy::Abstain::UnquotedCall));
}
