//! **A fill read from the balances, held to a recorded trade**: a module
//! with no decoder has its fills read from what the payer's and the
//! pool's token accounts moved, where the transaction's one swap is the
//! trade; and not where the pool's program was called on the pool again.

use std::path::Path;

use dad_decode::TxBuf;
use dad_selfcheck::{accuracy, Abstain};
use dad_source::{BalanceWrite, IxSeen, TxSeen};
use dad_venue::Address;
use dad_venue_meteora_dlmm::program::PROGRAM;

/// **The transaction recorded as `name` in the tests of the module of
/// `folder`**, as a feed carries it: its keys, its calls and the token
/// balances it left.
fn seen(folder: &str, name: &str) -> TxSeen {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../venues")
        .join(folder)
        .join("tests/data/tx");
    let bytes = std::fs::read(dir.join(format!("{name}.dadtx"))).expect("a recorded transaction");
    let buf = TxBuf::named(name, &bytes).expect("a file named by its hash");
    let view = buf.view();
    let tx = view.tx();
    TxSeen {
        signature: *tx.signature,
        slot: tx.slot,
        index: tx.index,
        ok: tx.ok,
        keys: tx.keys.to_vec(),
        writable: vec![true; tx.keys.len()],
        signers: None,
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

/// The swaps of every public module's venue in `tx`, as the router
/// counts them.
fn swaps(tx: &TxSeen) -> usize {
    let modules = dad_modules::public();
    tx.instructions
        .iter()
        .filter(|ix| {
            modules.iter().any(|m| {
                tx.keys.get(usize::from(ix.program)) == Some(&m.venue().info().program)
                    && m.venue().swaps().iter().any(|s| ix.data.starts_with(s))
            })
        })
        .count()
}

/// **A swap into a pool of price bins, then a position opened on the
/// same pool and liquidity added to it, in one transaction, is not
/// judged** (`other_call`). The swap (routed) paid 59 475 of the coin
/// for its USDC; the deposit then put 58 876 of the coin and 150 609 536
/// USDC into the pool. Payer and pool agree on 216 719 621 USDC in for
/// 599 of the coin out: the net, which a quote of 216 719 621 USDC reads
/// as a breach far past any bar. Without the pool's other calls, the
/// same balances are read as that fill.
#[test]
fn a_swap_beside_a_deposit_on_its_pool_of_bins_is_not_judged() {
    let tx = seen(
        "meteora-dlmm",
        "5641d49ddfbf4d3d66a4417e18e68b5595f32e31d5f2d430a6f3b0e2b4b67ade",
    );
    assert_eq!(swaps(&tx), 1);
    let names = |ix: &IxSeen, prefix: [u8; 8]| {
        tx.keys[usize::from(ix.program)] == PROGRAM && ix.data.starts_with(&prefix)
    };
    // The pool: the one the swap names first; its pair, the mints of its
    // own token accounts.
    let swap = tx
        .instructions
        .iter()
        .find(|ix| names(ix, dad_venue_meteora_dlmm::program::instruction::SWAP2))
        .expect("the swap");
    let pool = tx.keys[usize::from(swap.accounts[0])];
    let mut pair: Vec<Address> = tx
        .balances
        .iter()
        .filter(|b| b.wallet == pool)
        .map(|b| b.mint)
        .collect();
    pair.sort();
    let pair: [Address; 2] = pair.try_into().expect("two reserves");
    let read = |tx: &TxSeen| accuracy::from_balances(tx, &pool, &PROGRAM, pair, &[], swaps(tx));
    assert_eq!(read(&tx), Err(Abstain::OtherCall));
    // The pool's other calls (a position opened, liquidity added) and
    // those under them left out: the balances alone say the net.
    let mut alone = tx.clone();
    let others: Vec<u16> = tx
        .instructions
        .iter()
        .filter(|ix| ix.inner.is_none() && tx.keys[usize::from(ix.program)] == PROGRAM)
        .map(|ix| ix.outer)
        .collect();
    assert_eq!(others.len(), 2, "a position opened, liquidity added");
    alone.instructions.retain(|ix| !others.contains(&ix.outer));
    let net = read(&alone).expect("the net, read as a fill");
    assert_eq!((net.amount_in, net.amount_out), (216_719_621, 599));
}
