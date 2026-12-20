//! **The self-check, on the writer's thread**: what it adds to each
//! transaction the feed streams and to each write it applies
//! ([`dad_selfcheck::Intake`]), on the kit's made-up venues.
//!
//! - a transaction of one swap of a venue, cut into its trade and offered
//!   to the queue (and the trade taken out again by the check's side, so
//!   that the queue's room is the same at every call);
//! - a transaction of one instruction of a venue that is no swap of it, a
//!   fee claimed: nothing is cut;
//! - a transaction that names no venue: nothing is cut;
//! - a write of a venue's pool, its slot told; a write of another account.

use std::hint::black_box;
use std::sync::Arc;
use std::time::Duration;

use dad_budget::Ledger;
use dad_selfcheck::sample::{Queue, PART};
use dad_selfcheck::Intake;
use dad_source::{BalanceWrite, IxSeen, TxSeen};
use dad_testkit::accounts::address;
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};
use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{Address, Registry, Venue};

use crate::ops::Op;

/// A transaction of a swap of the kit's vaults as a router's program
/// calls it: twelve keys, the program's instruction of six accounts and
/// the token program's two transfers below it, two balances; its first
/// instruction's data `data`, its program the key at `program`.
pub fn transaction(program: Address, data: &[u8]) -> TxSeen {
    let keys: Vec<Address> = [
        address("perf payer"),
        address("perf router program"),
        program,
        TOKEN_PROGRAM,
        address("perf pool"),
        address("perf base vault"),
        address("perf quote vault"),
        address("perf payer base"),
        address("perf payer quote"),
        WRAPPED_SOL_MINT,
        address("perf coin"),
        address("perf memo"),
    ]
    .to_vec();
    let ix = |program: u8, accounts: &[u8], data: &[u8], inner: Option<u16>, h: u32| IxSeen {
        program,
        accounts: accounts.to_vec(),
        data: data.to_vec(),
        outer: 0,
        inner,
        stack_height: Some(h),
    };
    let balance = |account: u8, mint: u8, amount: u64| BalanceWrite {
        account: keys[usize::from(account)],
        mint: keys[usize::from(mint)],
        wallet: keys[0],
        token_program: TOKEN_PROGRAM,
        amount,
        before: Some(amount + 1),
        slot: 40,
        tx_index: 3,
    };
    TxSeen {
        signature: [0; 64],
        slot: 40,
        index: 3,
        ok: true,
        writable: vec![true; keys.len()],
        signers: None,
        instructions: vec![
            ix(1, &[0, 2], &[1], None, 1),
            ix(2, &[4, 5, 6, 7, 8, 0], data, Some(0), 2),
            ix(3, &[7, 5, 0], &[3, 1, 0, 0, 0, 0, 0, 0, 0], Some(1), 3),
            ix(3, &[6, 8, 4], &[3, 1, 0, 0, 0, 0, 0, 0, 0], Some(2), 3),
        ],
        balances: vec![balance(7, 10, 5), balance(8, 9, 7)],
        keys,
    }
}

/// The intake of the kit's three venues, every transaction in the sample,
/// and its queue.
fn intake() -> Result<(Intake, Arc<Queue>), String> {
    let registry = Registry::new([&KIT_CURVE as &dyn Venue, &KIT_VAULTS, &KIT_WALK])
        .map_err(|e| e.to_string())?;
    let (ledger, ids) = Ledger::new(None, &[PART]).map_err(|e| e.to_string())?;
    let queue = Arc::new(Queue::new(Arc::new(ledger), ids[0]));
    Ok((Intake::new(Arc::new(registry), 1, queue.clone()), queue))
}

/// Adds the self-check's operations on the writer's thread.
pub fn ops(ops: &mut Vec<Op>) -> Result<(), String> {
    let program = KIT_VAULTS.info().program;
    let cases = [
        (
            "selfcheck.intake.swap",
            "a transaction of one swap of a venue: its trade cut and offered, then taken out",
            transaction(program, &[0, 1, 0, 0, 0, 0, 0, 0, 0]),
        ),
        (
            "selfcheck.intake.claim",
            "a transaction of one instruction of a venue that is no swap: nothing cut",
            transaction(program, &[7, 1]),
        ),
        (
            "selfcheck.intake.none",
            "a transaction that names no venue: nothing cut",
            transaction(address("perf another program"), &[0, 1]),
        ),
    ];
    for (name, what, tx) in cases {
        let (intake, queue) = intake()?;
        ops.push(Op::new(name, what, move |_| {
            intake.transaction(black_box(&tx));
            while queue.next(Duration::ZERO).is_some() {}
        }));
    }
    let pool = VaultsSpec::new(
        address("perf written pool"),
        address("perf coin"),
        WRAPPED_SOL_MINT,
        [1 << 30, 1 << 30],
    )
    .account();
    let (intake, _queue) = intake()?;
    let mut slot = 0u64;
    ops.push(Op::new(
        "selfcheck.intake.write",
        "a write of a venue's pool: its slot told",
        move |_| {
            slot += 1;
            intake.written(black_box(&pool.owner), black_box(&pool.data), slot);
        },
    ));
    Ok(())
}
