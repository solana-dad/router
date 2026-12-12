//! **The bench's own checks fail when they should.** A proof that cannot
//! fail proves nothing: here the token program itself, on a recorded
//! case, does to the trader each thing a leg must never do, and the check
//! names it.

use dad_conformance::bench::{wallet, Without, COMPUTE_BUDGET_INSTRUCTION_UNITS};
use dad_conformance::proof::{
    burns_what_is_declared, created, creation_may_be_under, creations, creations_burn_to_the_unit,
    holds, quote, recorded, request, short_by_an_atom, swap, swap_alone, unaccounted,
    venue_refuses, Ran,
};
use dad_conformance::{trader_is_safe, Bench, Case};
use dad_token::address::{SYSTEM_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_tx::budget::Creation;
use dad_venue::{
    Accounts, Address, Candidate, Held, Leg, Mode, Pool, Role, TokenAccount, Venue, Walk,
};
use solana_instruction::{AccountMeta, Instruction};

/// A wallet that is not the bench's trader.
const ANOTHER: Address = Address::new_from_array([0xA7; 32]);

fn a_case() -> (Case, Bench) {
    let (_, case, bench) = recorded("raydium-clmm-").into_iter().next().unwrap();
    (case, bench)
}

/// A token program instruction of the trader's on its `account`.
fn token(
    tag: u8,
    rest: &[u8],
    account: Address,
    other: Option<Address>,
    trader: Address,
) -> Instruction {
    let mut accounts = vec![AccountMeta::new(account, false)];
    accounts.extend(other.map(|other| AccountMeta::new(other, false)));
    accounts.push(AccountMeta::new_readonly(trader, true));
    Instruction {
        program_id: TOKEN_PROGRAM,
        accounts,
        data: [&[tag][..], rest].concat(),
    }
}

/// A leg that is nothing but `swap`, from `source` to `destination`.
fn leg(swap: Instruction, source: Address, destination: Address) -> Leg {
    Leg {
        swap,
        amount_in_at: None,
        source,
        destination,
        input_token_program: TOKEN_PROGRAM,
        output_token_program: TOKEN_PROGRAM,
        before: Vec::new(),
        token_accounts: Vec::new(),
        payer_rent: 0,
        rent_ahead: 0,
        compute_units: 10_000,
    }
}

#[test]
fn what_a_leg_must_never_do_to_the_trader_is_named() {
    let (_, fresh) = a_case();
    let trader = fresh.trader;
    let setup = |bench: &mut Bench| {
        let own = bench
            .fund(&trader, &WRAPPED_SOL_MINT, &TOKEN_PROGRAM, 1_000)
            .unwrap();
        let theirs = bench
            .fund(&ANOTHER, &WRAPPED_SOL_MINT, &TOKEN_PROGRAM, 0)
            .unwrap();
        (own, theirs)
    };
    let amount = 400u64.to_le_bytes();
    // `SetAuthority`: which authority, and the new one.
    let authority = |kind: u8| [&[kind, 1][..], ANOTHER.as_ref()].concat();

    // A transfer out of the leg's source into its destination: what a
    // swap does, and the one thing that passes.
    let mut bench = fresh.clone();
    let (own, theirs) = setup(&mut bench);
    // The transaction also names another token account of the trader's,
    // which it leaves alone: an account that did not move is neither the
    // source's business nor the destination's.
    let idle = Address::new_from_array([0xB0; 32]);
    let mut copy = bench.account(&own).unwrap();
    copy.data[64..72].copy_from_slice(&7u64.to_le_bytes());
    copy.lamports -= 993;
    bench.svm.set_account(idle, copy).unwrap();
    let mut transfer = token(3, &amount, own, Some(theirs), trader);
    transfer
        .accounts
        .push(AccountMeta::new_readonly(idle, false));
    let honest = leg(transfer.clone(), own, theirs);
    let outcome = bench.run(&honest).unwrap();
    assert_eq!(outcome.token_delta(&own), -400);
    assert_eq!(outcome.token_delta(&theirs), 400);
    assert_eq!(outcome.token_delta(&idle), 0);
    assert!(outcome.tokens.contains_key(&idle));
    assert_eq!(trader_is_safe(&bench, &honest, &outcome), Ok(()));

    // The same transfer by a leg that says it takes from somewhere else.
    let lying = leg(transfer, theirs, theirs);
    let refused = trader_is_safe(&bench, &lying, &outcome).unwrap_err();
    assert!(
        refused.contains("lost 400 and is not the leg's source"),
        "{refused}"
    );

    // Tokens arriving in an account of the trader's that is not the
    // leg's destination.
    let mut bench = fresh.clone();
    let (own, _) = setup(&mut bench);
    let second = Address::new_from_array([0xB1; 32]);
    let mut account = bench.account(&own).unwrap();
    account.data[64..72].copy_from_slice(&0u64.to_le_bytes());
    account.lamports -= 1_000;
    bench.svm.set_account(second, account).unwrap();
    // One atom is enough.
    let one = 1u64.to_le_bytes();
    let moved = leg(token(3, &one, own, Some(second), trader), own, own);
    let outcome = bench.run(&moved).unwrap();
    let refused = trader_is_safe(&bench, &moved, &outcome).unwrap_err();
    assert!(
        refused.contains("gained 1 and is not the leg's destination"),
        "{refused}"
    );
    // And one atom lost, by a leg that names another source.
    let lying = leg(token(3, &one, own, Some(second), trader), second, second);
    let refused = trader_is_safe(&bench, &lying, &outcome).unwrap_err();
    assert!(
        refused.contains("lost 1 and is not the leg's source"),
        "{refused}"
    );

    // A delegate approved over the trader's account.
    let mut bench = fresh.clone();
    let (own, theirs) = setup(&mut bench);
    let approve = leg(token(4, &amount, own, Some(ANOTHER), trader), own, theirs);
    let outcome = bench.run(&approve).unwrap();
    let refused = trader_is_safe(&bench, &approve, &outcome).unwrap_err();
    assert!(refused.contains("a delegate was approved"), "{refused}");
    // Over an account whose owner approved itself its delegate before
    // the transaction: a transfer it signs spends of the allowance, and
    // passes; the same delegate allowed more, or another, does not.
    let mut bench = fresh.clone();
    let (own, theirs) = setup(&mut bench);
    bench
        .leave_own(&own, 8, Some(u64::MAX), false, false)
        .unwrap();
    let outcome = bench.run(&honest).unwrap();
    let spent = outcome.tokens[&own].1.unwrap().delegate;
    assert_eq!(spent, Some((trader, u64::MAX - 400)));
    assert_eq!(trader_is_safe(&bench, &honest, &outcome), Ok(()));
    for (delegate, allowed) in [(trader, u64::MAX), (ANOTHER, 400)] {
        let mut more = bench.clone();
        let again = leg(
            token(4, &allowed.to_le_bytes(), own, Some(delegate), trader),
            own,
            theirs,
        );
        let outcome = more.run(&again).unwrap();
        let refused = trader_is_safe(&more, &again, &outcome).unwrap_err();
        assert!(refused.contains("a delegate was approved"), "{refused}");
    }

    // The authority to close the trader's account handed over.
    let mut bench = fresh.clone();
    let (own, theirs) = setup(&mut bench);
    let close = leg(token(6, &authority(3), own, None, trader), own, theirs);
    let outcome = bench.run(&close).unwrap();
    let refused = trader_is_safe(&bench, &close, &outcome).unwrap_err();
    assert!(refused.contains("a close authority was set"), "{refused}");
    // Over an account whose owner made itself its close authority before
    // the transaction: a transfer that leaves it so passes; one that
    // hands it to another does not.
    let mut bench = fresh.clone();
    let (own, _) = setup(&mut bench);
    bench.leave_own(&own, 8, None, false, true).unwrap();
    let mut left = bench.clone();
    let outcome = left.run(&honest).unwrap();
    assert_eq!(
        outcome.tokens[&own].1.unwrap().close_authority,
        Some(trader)
    );
    assert_eq!(trader_is_safe(&left, &honest, &outcome), Ok(()));
    let mut handed = bench.clone();
    let outcome = handed.run(&close).unwrap();
    assert_eq!(
        outcome.tokens[&own].1.unwrap().close_authority,
        Some(ANOTHER)
    );
    let refused = trader_is_safe(&handed, &close, &outcome).unwrap_err();
    assert!(refused.contains("a close authority was set"), "{refused}");
    // An account the transaction creates for the trader, and gives a
    // close authority, another's or the trader's own: it had none before,
    // as it was not there.
    let created = dad_token::pda::ata(&trader, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT).unwrap();
    assert!(fresh.account(&created).is_none());
    let (create, _) = dad_tx::ix::create_associated_account(
        &fresh.payer,
        &trader,
        &WRAPPED_SOL_MINT,
        &TOKEN_PROGRAM,
        &fresh.chain(),
    )
    .unwrap();
    for closer in [ANOTHER, trader] {
        let set = [&[3u8, 1][..], closer.as_ref()].concat();
        let mut made_and_set = leg(token(6, &set, created, None, trader), created, created);
        made_and_set.before = vec![create.clone()];
        let mut bench = fresh.clone();
        let outcome = bench.run(&made_and_set).unwrap();
        assert_eq!(outcome.tokens[&created].0, None);
        assert_eq!(
            outcome.tokens[&created].1.unwrap().close_authority,
            Some(closer)
        );
        let refused = trader_is_safe(&bench, &made_and_set, &outcome).unwrap_err();
        assert!(refused.contains("a close authority was set"), "{refused}");
    }

    // The account itself handed over.
    let mut bench = fresh.clone();
    let (own, theirs) = setup(&mut bench);
    let hand_over = leg(token(6, &authority(2), own, None, trader), own, theirs);
    let outcome = bench.run(&hand_over).unwrap();
    let refused = trader_is_safe(&bench, &hand_over, &outcome).unwrap_err();
    assert!(
        refused.contains(&format!("changed hands to {ANOTHER}")),
        "{refused}"
    );

    // The trader's account closed: gone.
    let mut bench = fresh.clone();
    let (own, theirs) = setup(&mut bench);
    let gone = leg(token(9, &[], own, Some(ANOTHER), trader), own, theirs);
    let outcome = bench.run(&gone).unwrap();
    let refused = trader_is_safe(&bench, &gone, &outcome).unwrap_err();
    assert!(
        refused.contains("a token account of the trader is gone"),
        "{refused}"
    );
    // A closed account is not on the bench's chain any more, for a
    // module as for the bench itself.
    assert!(bench.account(&own).is_none());
    assert!(matches!(bench.chain().get(&own), Held::Absent));
    assert_eq!(outcome.lamports[&own].1, 0);
    // And it can be made again.
    assert_eq!(
        bench.fund(&trader, &WRAPPED_SOL_MINT, &TOKEN_PROGRAM, 5),
        Ok(own)
    );
    assert!(matches!(bench.chain().get(&own), Held::Present(_)));
    // A native account holds its rent and its amount, whatever it held
    // before.
    let rent = bench.account(&own).unwrap().lamports - 5;
    bench
        .fund(&trader, &WRAPPED_SOL_MINT, &TOKEN_PROGRAM, 1_000)
        .unwrap();
    bench
        .fund(&trader, &WRAPPED_SOL_MINT, &TOKEN_PROGRAM, 300)
        .unwrap();
    let funded = bench.account(&own).unwrap();
    assert_eq!(funded.lamports, rent + 300);
    assert_eq!(funded.data[64..72], 300u64.to_le_bytes());

    // The compute budget program's own instruction burns what the bench
    // takes off a transaction's total.
    let mut bench = fresh.clone();
    let alone = bench
        .send(&[dad_tx::ix::compute_unit_limit(1_400_000)])
        .unwrap();
    assert_eq!(alone.compute_units, COMPUTE_BUDGET_INSTRUCTION_UNITS);
    assert_eq!(alone.units, [0]);
    assert_eq!(alone.signers, [trader]);

    // A transaction the runtime refuses says which instruction, and the
    // runtime's own line about the program that failed.
    let mut bench = fresh.clone();
    let (own, theirs) = setup(&mut bench);
    let too_much = 1_001u64.to_le_bytes();
    let had = bench.account(&trader).unwrap().lamports;
    let refused = bench
        .send(&[token(3, &too_much, own, Some(theirs), trader)])
        .unwrap_err();
    assert_eq!(
        refused,
        format!(
            "InstructionError(0, Custom(1)) | Program {TOKEN_PROGRAM} failed: custom program \
             error: 0x1"
        )
    );
    // A transaction that fails where it runs costs its payer the fee, as
    // on chain: one signature's, and nothing else of it stays.
    assert_eq!(bench.account(&trader).unwrap().lamports, had - 5_000);
    assert_eq!(
        bench.account(&own).unwrap().data[64..72],
        1_000u64.to_le_bytes()
    );

    // The trader's wallet handed to a program: no lamport and no token
    // moved, and it is not the trader's to spend any more.
    let mut bench = fresh.clone();
    let (own, theirs) = setup(&mut bench);
    let assign = Instruction {
        program_id: SYSTEM_PROGRAM,
        accounts: vec![AccountMeta::new(trader, true)],
        data: [&1u32.to_le_bytes()[..], TOKEN_PROGRAM.as_ref()].concat(),
    };
    let assigned = leg(assign, own, theirs);
    let outcome = bench.run(&assigned).unwrap();
    let refused = trader_is_safe(&bench, &assigned, &outcome).unwrap_err();
    assert!(
        refused.contains("is not a plain wallet any more"),
        "{refused}"
    );

    // The trader's wallet emptied: an account with no lamports is not on
    // chain any more. Another wallet pays the fee, so that the trader's
    // own goes to the last lamport.
    let mut bench = fresh.clone();
    let (own, theirs) = setup(&mut bench);
    bench.payer = wallet(1);
    let all = bench.account(&trader).unwrap().lamports;
    let emptied = leg(dad_tx::ix::transfer(&trader, &theirs, all), own, theirs);
    let outcome = bench.run(&emptied).unwrap();
    assert!(bench.account(&trader).is_none());
    let refused = trader_is_safe(&bench, &emptied, &outcome).unwrap_err();
    assert!(
        refused.contains("is not a plain wallet any more"),
        "{refused}"
    );

    // The payer's wallet is held to the same: handed to a program by a
    // leg it only pays for, it is named, and it is the payer's that is.
    let mut bench = fresh.clone();
    let (own, theirs) = setup(&mut bench);
    bench.payer = wallet(1);
    let payer = bench.payer;
    let mut assign = Instruction {
        program_id: SYSTEM_PROGRAM,
        accounts: vec![AccountMeta::new(payer, true)],
        data: [&1u32.to_le_bytes()[..], TOKEN_PROGRAM.as_ref()].concat(),
    };
    assign
        .accounts
        .push(AccountMeta::new_readonly(trader, true));
    let assigned = leg(assign, own, theirs);
    let outcome = bench.run(&assigned).unwrap();
    assert_eq!(outcome.signers, [payer, trader]);
    assert_eq!(bench.account(&payer).unwrap().owner, TOKEN_PROGRAM);
    assert_eq!(
        trader_is_safe(&bench, &assigned, &outcome).unwrap_err(),
        format!("{payer}: the wallet is not a plain wallet any more")
    );

    // A wallet given data is not a plain wallet either, though the
    // System program still owns it: it can no longer pay a fee.
    let mut bench = fresh.clone();
    let (own, theirs) = setup(&mut bench);
    let allocate = Instruction {
        program_id: SYSTEM_PROGRAM,
        accounts: vec![AccountMeta::new(trader, true)],
        data: [&8u32.to_le_bytes()[..], &64u64.to_le_bytes()].concat(),
    };
    let allocated = leg(allocate, own, theirs);
    let outcome = bench.run(&allocated).unwrap();
    let now = bench.account(&trader).unwrap();
    assert_eq!((now.owner, now.data.len()), (SYSTEM_PROGRAM, 64));
    assert_eq!(
        trader_is_safe(&bench, &allocated, &outcome).unwrap_err(),
        format!("{trader}: the wallet is not a plain wallet any more")
    );

    // Another wallet pays: it signs first and the trader second, and
    // nobody else.
    let mut bench = fresh.clone();
    let (own, theirs) = setup(&mut bench);
    bench.payer = wallet(1);
    let paid = leg(token(3, &amount, own, Some(theirs), trader), own, theirs);
    let outcome = bench.run(&paid).unwrap();
    assert_eq!(outcome.signers, [bench.payer, trader]);
    assert_eq!(trader_is_safe(&bench, &paid, &outcome), Ok(()));
    assert_eq!(outcome.lamport_delta(&trader), 0);
    assert_eq!(
        outcome.lamport_delta(&bench.payer),
        -i128::from(outcome.fee)
    );
    assert_eq!(outcome.fee, 10_000);

    // A payer who is not the trader has no part in the swap: a token
    // account of its own that the transaction moves is named. The same
    // account, left alone, is nobody's business.
    let mut bench = fresh.clone();
    let (own, theirs) = setup(&mut bench);
    bench.payer = wallet(1);
    let payer = bench.payer;
    let payers = bench
        .fund(&payer, &WRAPPED_SOL_MINT, &TOKEN_PROGRAM, 1_000)
        .unwrap();
    let mut honest = token(3, &amount, own, Some(theirs), trader);
    honest
        .accounts
        .push(AccountMeta::new_readonly(payers, false));
    let honest = leg(honest, own, theirs);
    let outcome = bench.clone().run(&honest).unwrap();
    assert!(outcome.tokens.contains_key(&payers));
    assert_eq!(trader_is_safe(&bench, &honest, &outcome), Ok(()));
    let one = 1u64.to_le_bytes();
    let mut from_the_payer = token(3, &one, payers, Some(theirs), payer);
    from_the_payer
        .accounts
        .push(AccountMeta::new_readonly(trader, true));
    let from_the_payer = leg(from_the_payer, own, theirs);
    let outcome = bench.run(&from_the_payer).unwrap();
    assert_eq!(outcome.signers, [payer, trader]);
    let refused = trader_is_safe(&bench, &from_the_payer, &outcome).unwrap_err();
    assert!(
        refused.contains("a token account of the payer, who is not the trader, changed"),
        "{refused}"
    );
    // "As it was" is the whole account. Each of these leaves the payer's
    // amount where it was, or the account not there at all, and is named:
    // a delegate approved over it, one atom arriving in it, the account
    // closed, and a delegate it already had replaced by another with a
    // thousand times the allowance.
    let payers_changed = |bench: &mut Bench, change: Instruction| {
        let mut change = change;
        change
            .accounts
            .push(AccountMeta::new_readonly(trader, true));
        let changed = leg(change, own, theirs);
        let outcome = bench.run(&changed).unwrap();
        assert_eq!(outcome.signers, [payer, trader]);
        (trader_is_safe(bench, &changed, &outcome), outcome)
    };
    let named = Err(format!(
        "{payers}: a token account of the payer, who is not the trader, changed"
    ));
    let before = bench.clone();
    let (held, outcome) = payers_changed(
        &mut before.clone(),
        token(4, &amount, payers, Some(ANOTHER), payer),
    );
    assert_eq!(outcome.token_delta(&payers), 0);
    assert_eq!(held, named, "a delegate approved");
    let (held, outcome) = payers_changed(
        &mut before.clone(),
        token(3, &one, own, Some(payers), trader),
    );
    assert_eq!(outcome.token_delta(&payers), 1);
    assert_eq!(held, named, "an atom arriving");
    let (held, outcome) = payers_changed(
        &mut before.clone(),
        token(9, &[], payers, Some(ANOTHER), payer),
    );
    assert!(outcome.tokens[&payers].1.is_none());
    assert_eq!(held, named, "closed");
    let mut delegated = before.clone();
    let first = token(4, &one, payers, Some(ANOTHER), payer);
    delegated.send(&[first]).unwrap();
    let other = wallet(5);
    let thousand = 1_000u64.to_le_bytes();
    let (held, outcome) = payers_changed(
        &mut delegated,
        token(4, &thousand, payers, Some(other), payer),
    );
    let (was, is) = outcome.tokens[&payers];
    assert_eq!(was.unwrap().delegate, Some((ANOTHER, 1)));
    assert_eq!(is.unwrap().delegate, Some((other, 1_000)));
    assert_eq!(was.unwrap().amount, is.unwrap().amount);
    assert_eq!(held, named, "another delegate");
    // And to the lamport: one sent to it changes none of its bytes.
    let (held, outcome) = payers_changed(
        &mut before.clone(),
        dad_tx::ix::transfer(&trader, &payers, 1),
    );
    assert_eq!(outcome.lamport_delta(&payers), 1);
    assert_eq!(outcome.tokens[&payers].0, outcome.tokens[&payers].1);
    assert_eq!(held, named, "a lamport arriving");

    // The one account of the payer's a leg may change is the one it pays
    // into, where the payer is the swap's recipient: there an atom that
    // arrives is the swap's. Anything else done to that account is named
    // all the same: an atom leaving it, a delegate approved over it, the
    // account closed.
    let paid_into = |change: Instruction| {
        let mut bench = before.clone();
        let mut change = change;
        change
            .accounts
            .push(AccountMeta::new_readonly(trader, true));
        let pays_the_payer = leg(change, own, payers);
        let outcome = bench.run(&pays_the_payer).unwrap();
        trader_is_safe(&bench, &pays_the_payer, &outcome)
    };
    assert_eq!(
        paid_into(token(3, &one, own, Some(payers), trader)),
        Ok(()),
        "an atom arriving in the account the leg pays into"
    );
    assert_eq!(
        paid_into(token(3, &one, payers, Some(theirs), payer)),
        named,
        "an atom leaving the account the leg pays into"
    );
    assert_eq!(
        paid_into(token(4, &amount, payers, Some(ANOTHER), payer)),
        named,
        "a delegate approved over the account the leg pays into"
    );
    assert_eq!(
        paid_into(token(9, &[], payers, Some(ANOTHER), payer)),
        named,
        "the account the leg pays into, closed"
    );

    // Somebody else signs with the trader.
    let mut bench = fresh.clone();
    let (own, theirs) = setup(&mut bench);
    let mut two = token(3, &amount, own, Some(theirs), trader);
    two.accounts.push(AccountMeta::new_readonly(ANOTHER, true));
    let two = leg(two, own, theirs);
    let outcome = bench.run(&two).unwrap();
    let refused = trader_is_safe(&bench, &two, &outcome).unwrap_err();
    assert!(refused.contains("signers"), "{refused}");
}

/// **A leg sent alone is seen with its own flags.** Beside the creation
/// of its token accounts, a transfer into an account the leg names
/// read-only runs: the creation names the account writable, and that is
/// what the message says of it. With the account there already and the
/// leg alone, the runtime refuses it; the same leg that names the account
/// writable runs alone.
#[test]
fn a_leg_that_writes_where_it_says_it_only_reads_is_refused_alone() {
    let (_, fresh) = a_case();
    let trader = fresh.trader;
    let mut funded = fresh.clone();
    let own = funded
        .fund(&trader, &WRAPPED_SOL_MINT, &TOKEN_PROGRAM, 1_000)
        .unwrap();
    let theirs = dad_token::pda::ata(&ANOTHER, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT).unwrap();
    assert!(funded.account(&theirs).is_none());
    let needs = |swap: Instruction| Leg {
        token_accounts: vec![TokenAccount {
            address: theirs,
            owner: ANOTHER,
            mint: WRAPPED_SOL_MINT,
            token_program: TOKEN_PROGRAM,
        }],
        ..leg(swap, own, theirs)
    };
    let honest = needs(token(3, &400u64.to_le_bytes(), own, Some(theirs), trader));
    let mut lying = honest.clone();
    assert_eq!(lying.swap.accounts[1].pubkey, theirs);
    lying.swap.accounts[1].is_writable = false;

    // Beside the creation of the account, both run.
    for leg in [&honest, &lying] {
        let outcome = funded.clone().run(leg).unwrap();
        assert_eq!(outcome.token_delta(&theirs), 400);
    }
    // Alone, the account is missing until it is created.
    assert!(funded.clone().run_alone(&honest).is_err());
    let mut bench = funded.clone();
    bench.create_token_accounts(&honest).unwrap();
    assert!(bench.account(&theirs).is_some());
    // Created once: a second call sends nothing.
    let before = bench.account(&bench.payer).unwrap().lamports;
    bench.create_token_accounts(&honest).unwrap();
    assert_eq!(bench.account(&bench.payer).unwrap().lamports, before);
    let outcome = bench.clone().run_alone(&honest).unwrap();
    assert_eq!(outcome.token_delta(&theirs), 400);
    // The message names the leg's instructions and the compute budget's,
    // and nothing else.
    assert_eq!(outcome.units.len(), 2);
    let refused = bench.clone().run_alone(&lying).unwrap_err();
    assert!(
        refused.contains("ReadonlyDataModified") || refused.contains("read-only"),
        "{refused}"
    );
}

/// The bench's clock moves on by the seconds it is told, and its slot
/// with it, five slots every two seconds.
#[test]
fn the_clock_moves_on_by_seconds_and_slots() {
    let (_, mut bench) = a_case();
    let (slot, time) = (bench.clock().slot, bench.clock().unix_timestamp);
    bench.advance(0);
    assert_eq!(
        (bench.clock().slot, bench.clock().unix_timestamp),
        (slot, time)
    );
    bench.advance(1);
    assert_eq!(
        (bench.clock().slot, bench.clock().unix_timestamp),
        (slot + 2, time + 1)
    );
    bench.advance(3_600);
    assert_eq!(
        (bench.clock().slot, bench.clock().unix_timestamp),
        (slot + 9_002, time + 3_601)
    );
    // Five slots every two seconds, however the wait is split: a second
    // and a second are five slots, as two seconds are, and an hour a
    // second at a time is the hour's nine thousand.
    let (_, mut split) = a_case();
    let (_, mut whole) = a_case();
    split.advance(1);
    split.advance(1);
    whole.advance(2);
    assert_eq!(split.clock().slot, slot + 5);
    assert_eq!(whole.clock().slot, slot + 5);
    for _ in 0..3_598 {
        split.advance(1);
    }
    whole.advance(3_598);
    assert_eq!(
        (split.clock().slot, split.clock().unix_timestamp),
        (slot + 9_000, time + 3_600)
    );
    assert_eq!(
        (whole.clock().slot, whole.clock().unix_timestamp),
        (slot + 9_000, time + 3_600)
    );
    // Another wallet's bench keeps the same clock.
    let other = split.as_wallet(3);
    let mut other = other;
    other.advance(1);
    assert_eq!(other.clock().slot, slot + 9_002);
}

/// A case accounts for an address it recorded, for one the runtime has,
/// for the bench's wallets and for one it asked for and found absent;
/// and for no other.
#[test]
fn a_case_does_not_account_for_an_address_nobody_asked_about() {
    let (case, fresh) = a_case();
    let recorded = *case.accounts.keys().next().unwrap();
    let program = *case.programs.keys().next().unwrap();
    let absent = case.absent[0];
    let nobodys = Address::new_from_array([0x5E; 32]);
    assert_eq!(
        unaccounted(
            &case,
            &fresh,
            [
                recorded,
                program,
                absent,
                fresh.trader,
                dad_token::address::SYSTEM_PROGRAM,
                dad_token::address::RENT_SYSVAR,
            ]
        ),
        []
    );
    assert_eq!(
        unaccounted(&case, &fresh, [recorded, nobodys, absent]),
        [nobodys]
    );
    // An address known absent is accounted for by the case's word alone.
    let mut forgetful = case.clone();
    forgetful.absent.clear();
    assert_eq!(unaccounted(&forgetful, &fresh, [absent]), [absent]);
}

/// **The model of a creation refuses what its kind's number lets
/// through.** Under Token-2022 what a creation burns moves with its mint
/// by thousands of units, and a bound made of the kind's highest number
/// and of how far the kind moves under it has that much give. On the
/// recorded pool with a Token-2022 mint, for a creation that created its
/// account: said to be at an address with lamports, where there were
/// none, it passes that bound, and so does one said to have tried more
/// addresses than it did. The model has no give, and `holds` refuses
/// both.
#[test]
fn a_creation_under_token_2022_is_held_to_the_unit_too() {
    let (_, case, fresh) = recorded("raydium-clmm-token-2022").remove(0);
    let pool = pool(&case, &fresh);
    let pair = pool.pair();
    let mut seen = Vec::new();
    for input in [pair.quote.mint, pair.base.mint] {
        let amount = 1_000_000;
        let quoted = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).unwrap();
        let mut bench = fresh.clone();
        let mut req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
        req.walk_steps = quoted.walk_steps;
        let ran = swap(&mut bench, &*pool, &req).unwrap().ran().unwrap();
        let amounts = (amount, quoted.amount);
        assert_eq!(holds(&bench, &case, &*pool, &req, &ran, amounts), Ok(()));
        let made = ran.creations.iter().position(|creation| {
            matches!(creation, Creation::Made { token_program, .. }
                if *token_program == dad_token::address::TOKEN_2022_PROGRAM)
        });
        let Some(at) = made else {
            continue;
        };
        let creation = ran.creations[at];
        let Creation::Made {
            bump,
            token_program,
        } = creation
        else {
            unreachable!()
        };
        let address = ran.leg.token_accounts[at].address;
        let burnt = ran.creation_units().unwrap()[at];
        let under = u64::from(creation.units()) - burnt;
        // Said to be at an address with lamports: 3,081 units more
        // declared, inside what the kind moves under Token-2022.
        let mut said = ran.clone();
        said.creations[at] = Creation::Funded {
            bump,
            token_program,
        };
        assert_eq!(burns_what_is_declared(&*pool, &req, &said), Ok(()));
        let refused = holds(&bench, &case, &*pool, &req, &said, amounts).unwrap_err();
        assert_eq!(
            refused,
            format!(
                "{address}: {:?}, and 0 lamports were at its address",
                said.creations[at]
            )
        );
        // Said to have tried more addresses: as many as the kind's give
        // has room for, 1,500 units each.
        let too_many = (creation_may_be_under(&creation) - under) / 1_500;
        for tries in 1..=too_many {
            let mut said = ran.clone();
            said.creations[at] = Creation::Made {
                bump: bump - u8::try_from(tries).unwrap(),
                token_program,
            };
            assert_eq!(burns_what_is_declared(&*pool, &req, &said), Ok(()));
            let refused = holds(&bench, &case, &*pool, &req, &said, amounts).unwrap_err();
            assert_eq!(
                refused,
                format!(
                    "a creation burnt {burnt} compute units, and the model says {}: {:?} of \
                     {address}",
                    burnt + 1_500 * tries,
                    said.creations[at]
                )
            );
        }
        seen.push((under, too_many));
    }
    // The pool's Token-2022 mint is the one of eight extensions, 464
    // units under the heaviest the cases hold, of ten. The trader's own
    // account of it, which the trader pays for, burns 574 units under the
    // number `dad-tx` declares its kind at, and the kind's bound would let
    // three tries too many through.
    assert_eq!(
        seen,
        [(574, 3)],
        "under its number, and the tries let through"
    );
}

/// The pool of a concentrated-liquidity case, opened.
fn pool(case: &Case, bench: &Bench) -> std::sync::Arc<dyn Pool> {
    let module = &dad_venue_raydium_clmm::MODULE;
    let info = module.info();
    let key = case
        .accounts
        .iter()
        .find(|(_, account)| info.role(&account.owner, &account.data) == Some(Role::Pool))
        .map(|(key, _)| *key)
        .unwrap();
    module
        .open(&Candidate::account(key), &bench.chain())
        .unwrap()
}

/// What every swap is held to fails on a leg that declares less than the
/// program took, in compute or in rent, and on a program nobody declared.
#[test]
fn what_every_swap_is_held_to_can_fail() {
    let (case, fresh) = a_case();
    let pool = pool(&case, &fresh);
    let input = pool.pair().quote.mint;
    let amount = 10_000_000;
    let quoted = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).unwrap();
    let mut bench = fresh.clone();
    let mut req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
    req.walk_steps = quoted.walk_steps;
    let ran = swap(&mut bench, &*pool, &req).unwrap().ran().unwrap();
    let amounts = (amount, quoted.amount);
    assert_eq!(holds(&bench, &case, &*pool, &req, &ran, amounts), Ok(()));

    // The trader paid the rent of the token account the transaction
    // created: a leg that lists no such account has the trader out of
    // lamports nobody declared.
    assert_eq!(ran.created(), 1);
    let mut undeclared = ran.clone();
    undeclared.leg.token_accounts.clear();
    let refused = holds(&bench, &case, &*pool, &req, &undeclared, amounts).unwrap_err();
    assert!(
        refused.contains("lamports left the payer beyond"),
        "{refused}"
    );
    // And one more lamport of rent declared than was taken is within the
    // ceiling.
    let mut ceiling = ran.clone();
    ceiling.leg.payer_rent = 1;
    assert_eq!(
        holds(&bench, &case, &*pool, &req, &ceiling, amounts),
        Ok(())
    );

    // The limit is held to the unit: a transaction that burnt exactly
    // what `dad-tx` declares for it passes, and one unit more does not.
    // The limit is the leg's number and what `dad-tx` declares for the
    // two instructions that asked for the leg's token accounts, the one
    // that found its account and the one that created it, and a fifth
    // more; a caller's transaction carries two instructions of the
    // compute budget program more than the bench's.
    let [there, made] = ran.creations[..] else {
        panic!("{:?}", ran.creations);
    };
    assert_eq!(
        (there, made),
        (
            Creation::Found { bump: there.bump() },
            Creation::Made {
                bump: made.bump(),
                token_program: TOKEN_PROGRAM
            }
        )
    );
    let beside = there.units() + made.units();
    assert_eq!(
        beside,
        3_013 + 12_027 + 1_500 * (there.tries() + made.tries())
    );
    let limit = u64::from(ran.leg.compute_units + beside) * 6 / 5;
    let mut exact = ran.clone();
    exact.outcome.compute_units = limit - 2 * COMPUTE_BUDGET_INSTRUCTION_UNITS;
    assert_eq!(holds(&bench, &case, &*pool, &req, &exact, amounts), Ok(()));
    exact.outcome.compute_units += 1;
    let refused = holds(&bench, &case, &*pool, &req, &exact, amounts).unwrap_err();
    assert_eq!(
        refused,
        format!(
            "burnt {} compute units, and the limit declared from the leg is {limit}",
            limit + 1
        )
    );
    // The creation that found its account is in that limit: the same
    // transaction, said to carry the one that created its account alone,
    // is not what the bench sent.
    let mut one_left_out = ran.clone();
    one_left_out.creations.remove(0);
    let refused = holds(&bench, &case, &*pool, &req, &one_left_out, amounts).unwrap_err();
    assert_eq!(
        refused,
        "4 instructions logged, and the transaction is said to carry 1 creations beside the \
         leg's 1: it is not the bench's own"
    );
    // Each creation is held to the unit: what the associated token
    // program logged for it is what the model says of its kind, its
    // account, its mint and its addresses, and a unit more or less is
    // not this creation's.
    let burnt = ran.creation_units().unwrap().to_vec();
    assert_eq!(burnt.len(), 2);
    assert_eq!(creations_burn_to_the_unit(&bench, &ran), Ok(()));
    for (at, creation) in ran.creations.iter().enumerate() {
        for another in [burnt[at] - 1, burnt[at] + 1] {
            let mut moved = ran.clone();
            moved.outcome.units[1 + at] = another;
            let refused = creations_burn_to_the_unit(&bench, &moved).unwrap_err();
            assert_eq!(
                refused,
                format!(
                    "a creation burnt {another} compute units, and the model says {}: \
                     {creation:?} of {}",
                    burnt[at], ran.leg.token_accounts[at].address
                )
            );
            holds(&bench, &case, &*pool, &req, &moved, amounts).unwrap_err();
        }
        // And to its own number, whatever a model says of it: what the
        // program logged is no more than `dad-tx` declares for it.
        let declared = u64::from(creation.units());
        let mut at_its_number = ran.clone();
        at_its_number.outcome.units[1 + at] = declared;
        assert_eq!(burns_what_is_declared(&*pool, &req, &at_its_number), Ok(()));
        at_its_number.outcome.units[1 + at] = declared + 1;
        let refused = holds(&bench, &case, &*pool, &req, &at_its_number, amounts).unwrap_err();
        assert_eq!(
            refused,
            format!(
                "a creation burnt {} compute units, and {declared} is declared for it: \
                 {creation:?}",
                declared + 1
            )
        );
        // And to how far under it its kind moves: a number with more room
        // than that is padded, or is another kind's.
        let most = creation_may_be_under(creation);
        assert!(declared - burnt[at] <= most, "{creation:?}: {}", burnt[at]);
        let mut under = ran.clone();
        under.outcome.units[1 + at] = declared - most;
        assert_eq!(burns_what_is_declared(&*pool, &req, &under), Ok(()));
        under.outcome.units[1 + at] = declared - most - 1;
        let refused = holds(&bench, &case, &*pool, &req, &under, amounts).unwrap_err();
        assert_eq!(
            refused,
            format!(
                "a creation burnt {} compute units, {} under the {declared} declared for it, \
                 where its kind moves by {most}: {creation:?}",
                declared - most - 1,
                most + 1
            )
        );
    }
    // A bench that said "created" of the account the instruction found
    // would be handed a limit with 9,014 units to spare, and the swap
    // would pass whatever its leg burnt of them: it is refused, for the
    // instruction burnt that much less than an account created does. And
    // one that said "found" of the account the instruction created would
    // declare less than it burnt.
    let mut said_made = ran.clone();
    said_made.creations[0] = Creation::Made {
        bump: there.bump(),
        token_program: TOKEN_PROGRAM,
    };
    let refused = holds(&bench, &case, &*pool, &req, &said_made, amounts).unwrap_err();
    assert_eq!(
        refused,
        format!(
            "a creation burnt {} compute units, {} under the {} declared for it, where its \
             kind moves by 114: {:?}",
            burnt[0],
            u64::from(there.units()) + 9_014 - burnt[0],
            there.units() + 9_014,
            said_made.creations[0]
        )
    );
    let mut said_found = ran.clone();
    said_found.creations[1] = Creation::Found { bump: made.bump() };
    let refused = holds(&bench, &case, &*pool, &req, &said_found, amounts).unwrap_err();
    assert_eq!(
        refused,
        format!(
            "a creation burnt {} compute units, and {} is declared for it: {:?}",
            burnt[1],
            made.units() - 9_014,
            said_found.creations[1]
        )
    );
    // The same of an address's bump: one try more or less is 1,500 units.
    for (bump, says) in [
        (there.bump() - 1, "under the"),
        (there.bump() + 1, "is declared for it"),
    ] {
        let mut another_bump = ran.clone();
        another_bump.creations[0] = Creation::Found { bump };
        let refused = holds(&bench, &case, &*pool, &req, &another_bump, amounts).unwrap_err();
        assert!(refused.contains(says), "{refused}");
    }
    // A leg whose instructions logged no compute was not measured.
    let mut silent = ran.clone();
    silent.outcome.units.iter_mut().for_each(|units| *units = 0);
    let refused = holds(&bench, &case, &*pool, &req, &silent, amounts).unwrap_err();
    assert!(refused.contains("logged no compute"), "{refused}");
    // A leg may declare three times what its instructions burnt, and no
    // more: a caller pays its priority fee on the limit.
    let own = ran.leg_units();
    assert!(own > 0);
    let mut dear = ran.clone();
    dear.leg.compute_units = 3 * own as u32;
    assert_eq!(holds(&bench, &case, &*pool, &req, &dear, amounts), Ok(()));
    dear.leg.compute_units += 1;
    let refused = holds(&bench, &case, &*pool, &req, &dear, amounts).unwrap_err();
    assert!(refused.contains("and its instructions burnt"), "{refused}");
    // The source lost what the swap takes: said to take one atom less,
    // it lost more than that.
    let refused = holds(
        &bench,
        &case,
        &*pool,
        &req,
        &ran,
        (amount - 1, quoted.amount),
    )
    .unwrap_err();
    assert_eq!(
        refused,
        format!(
            "the leg's source lost {amount}, and the swap takes {}",
            amount - 1
        )
    );
    // The leg names the token programs of the pool's two sides: the one
    // it pays under, and the one it takes under.
    for side in [0, 1] {
        let mut other = ran.clone();
        let named = [
            &mut other.leg.output_token_program,
            &mut other.leg.input_token_program,
        ];
        *named[side] = if *named[side] == TOKEN_PROGRAM {
            dad_token::address::TOKEN_2022_PROGRAM
        } else {
            TOKEN_PROGRAM
        };
        assert_eq!(
            holds(&bench, &case, &*pool, &req, &other, amounts).unwrap_err(),
            "the leg names other token programs than the pool's sides",
            "side {side}"
        );
    }
    // The same swap again creates nothing: both accounts are there.
    let again = swap(&mut bench.clone(), &*pool, &req).unwrap();
    assert_eq!(dad_conformance::proof::created(&again.creations), 0);

    // A leg declared at a tenth of what its program burns.
    let mut cheap = ran.clone();
    cheap.leg.compute_units /= 10;
    let refused = holds(&bench, &case, &*pool, &req, &cheap, amounts).unwrap_err();
    assert!(
        refused.contains("compute units, and the limit declared"),
        "{refused}"
    );
    // A walk declared from its turns at the most a transaction has: with
    // its margin it is past it.
    assert!(req.walk_steps.is_some());
    let mut long = ran.clone();
    long.leg.compute_units = 1_400_000;
    let refused = holds(&bench, &case, &*pool, &req, &long, amounts).unwrap_err();
    assert!(
        refused.contains("is more than a transaction has"),
        "{refused}"
    );
    // The same number on a walk built without its turns says "not
    // known": it is sent with the most there is, and held to no number.
    let blind = dad_venue::LegReq {
        walk_steps: None,
        ..req
    };
    assert_eq!(holds(&bench, &case, &*pool, &blind, &long, amounts), Ok(()));

    // A trader who is not the payer gives and receives the swap's
    // amounts and nothing else: one lamport of its own that a leg sends
    // elsewhere is named.
    {
        let mut bench = fresh.clone();
        bench.payer = wallet(1);
        let paid = dad_venue::LegReq {
            payer: bench.payer,
            ..req
        };
        let side = pool.pair().quote;
        bench
            .fund(&paid.trader, &side.mint, &side.token_program, amount)
            .unwrap();
        let honest = pool.leg(&paid, &bench.chain(), &bench.clock()).unwrap();
        let mut greedy = honest.clone();
        greedy
            .before
            .push(dad_tx::ix::transfer(&paid.trader, &pool.key(), 1));
        for (leg, lost) in [(honest, 0), (greedy, 1)] {
            let mut bench = bench.clone();
            let creations = creations(&bench, &leg);
            let outcome = bench.run(&leg).unwrap();
            let ran = Ran {
                leg,
                outcome,
                creations,
            };
            let held = holds(&bench, &case, &*pool, &paid, &ran, amounts);
            if lost == 0 {
                assert_eq!(held, Ok(()));
            } else {
                assert_eq!(
                    held.unwrap_err(),
                    "1 lamports left the trader, who is not the payer, beyond the swap's amounts"
                );
            }
        }
    }

    // What a leg must never do to the trader is held for every swap, not
    // only where a test asks the check itself: the same swap, paid to the
    // atom, by a leg that first approves a delegate over the trader's
    // source account.
    let run = |bench: &Bench, built: Leg| {
        let mut bench = bench.clone();
        let creations = creations(&bench, &built);
        let outcome = bench.run(&built).unwrap();
        let ran = Ran {
            leg: built,
            outcome,
            creations,
        };
        (bench, ran)
    };
    let mut funded = fresh.clone();
    let side = pool.pair().quote;
    funded
        .fund(&req.trader, &side.mint, &side.token_program, amount)
        .unwrap();
    let honest = pool.leg(&req, &funded.chain(), &funded.clock()).unwrap();
    let approve = Instruction {
        program_id: honest.input_token_program,
        accounts: vec![
            AccountMeta::new(honest.source, false),
            AccountMeta::new_readonly(ANOTHER, false),
            AccountMeta::new_readonly(req.trader, true),
        ],
        data: [&[4u8][..], &u64::MAX.to_le_bytes()].concat(),
    };
    let mut sly = honest.clone();
    sly.before.push(approve);
    let (after, ran_sly) = run(&funded, sly);
    assert_eq!(
        ran_sly.outcome.token_delta(&ran_sly.leg.destination),
        i128::from(quoted.amount)
    );
    assert_eq!(
        holds(&after, &case, &*pool, &req, &ran_sly, amounts).unwrap_err(),
        format!("{}: a delegate was approved", ran_sly.leg.source)
    );
    // The same leg without the approval holds.
    let (after, ran_honest) = run(&funded, honest.clone());
    assert_eq!(
        holds(&after, &case, &*pool, &req, &ran_honest, amounts),
        Ok(())
    );

    // The rent a leg declares is held to the lamport: one lamport the
    // payer loses beyond it is named.
    let mut a_lamport = honest.clone();
    a_lamport
        .before
        .push(dad_tx::ix::transfer(&req.trader, &pool.key(), 1));
    let (after, ran_over) = run(&funded, a_lamport.clone());
    let refused = holds(&after, &case, &*pool, &req, &ran_over, amounts).unwrap_err();
    assert!(
        refused.starts_with("1 lamports left the payer beyond the fee"),
        "{refused}"
    );
    // Declared, the same lamport is the leg's own.
    a_lamport.payer_rent = 1;
    let (after, ran_declared) = run(&funded, a_lamport);
    assert_eq!(
        holds(&after, &case, &*pool, &req, &ran_declared, amounts),
        Ok(())
    );

    // The proof of a leg's minimum gives the trader what the swap takes
    // before it runs the leg: a leg built for a minimum of one atom, for
    // a trader that holds none of the input, is run by the program, and
    // that is the answer. Were the trader left without the input, the
    // token program would refuse the transfer inside the venue's
    // instruction, under the venue's name, whatever the minimum.
    let loose = dad_venue::LegReq {
        amount_out: 1,
        ..req
    };
    assert!(fresh.account(&honest.source).is_none());
    let any = pool.leg(&loose, &fresh.chain(), &fresh.clock()).unwrap();
    assert_eq!(
        venue_refuses(&fresh, &*pool, &loose, &any, 6_018).unwrap_err(),
        "the program ran a swap that pays one atom less than its minimum"
    );
    // The same leg, for a trader who holds a token account of the input
    // with nothing in it: the token program's refusal, inside the
    // venue's instruction, is not the venue's.
    let mut empty = fresh.clone();
    empty
        .fund(&req.trader, &side.mint, &side.token_program, 0)
        .unwrap();
    let why = empty.run(&any).unwrap_err();
    assert_eq!(
        why,
        format!(
            "InstructionError(3, Custom(1)) | Program {} failed: custom program error: 0x1",
            side.token_program
        )
    );
    assert!(!dad_conformance::proof::is_the_venues(
        &why,
        &pool.info().program,
        6_018
    ));

    // A trader who is not the payer is held both ways: a lamport that
    // reaches it beyond the swap's amounts is named as one that leaves
    // it is, and it is not the payer's rent to declare.
    {
        let mut bench = fresh.clone();
        bench.payer = wallet(1);
        let paid = dad_venue::LegReq {
            payer: bench.payer,
            ..req
        };
        bench
            .fund(&paid.trader, &side.mint, &side.token_program, amount)
            .unwrap();
        let mut generous = pool.leg(&paid, &bench.chain(), &bench.clock()).unwrap();
        generous
            .before
            .push(dad_tx::ix::transfer(&paid.payer, &paid.trader, 1));
        generous.payer_rent = 1;
        let (after, ran) = run(&bench, generous);
        assert_eq!(ran.outcome.lamport_delta(&paid.trader), 1);
        assert_eq!(
            holds(&after, &case, &*pool, &paid, &ran, amounts).unwrap_err(),
            "-1 lamports left the trader, who is not the payer, beyond the swap's amounts"
        );
    }

    // A payer who is the swap's recipient is paid into a token account of
    // its own: the one account of the payer's a swap may change, whether
    // the transaction creates it or it was there. Anything else done to
    // it is named all the same.
    {
        let mut bench = fresh.clone();
        bench.payer = wallet(1);
        let payer = bench.payer;
        let to_the_payer = dad_venue::LegReq {
            payer,
            recipient: payer,
            ..req
        };
        bench
            .fund(&req.trader, &side.mint, &side.token_program, amount)
            .unwrap();
        let built = pool
            .leg(&to_the_payer, &bench.chain(), &bench.clock())
            .unwrap();
        // Created by the transaction.
        assert!(bench.account(&built.destination).is_none());
        let (after, ran) = run(&bench, built.clone());
        assert_eq!(
            holds(&after, &case, &*pool, &to_the_payer, &ran, amounts),
            Ok(())
        );
        // There already, with something in it.
        let out = pool.pair().base;
        let existing = bench
            .fund(&payer, &out.mint, &out.token_program, 5)
            .unwrap();
        assert_eq!(existing, built.destination);
        let (after, ran) = run(&bench, built.clone());
        let paid = ran.outcome.tokens[&existing];
        assert_eq!(paid.0.unwrap().owner, payer);
        assert_eq!(
            paid.1.unwrap().amount,
            5 + quoted.amount,
            "the payer's account was paid the quote"
        );
        assert_eq!(
            holds(&after, &case, &*pool, &to_the_payer, &ran, amounts),
            Ok(())
        );
        // Paid into, and a delegate approved over it by the same leg.
        let mut sly = built.clone();
        sly.before.push(Instruction {
            program_id: built.output_token_program,
            accounts: vec![
                AccountMeta::new(existing, false),
                AccountMeta::new_readonly(ANOTHER, false),
                AccountMeta::new_readonly(payer, true),
            ],
            data: [&[4u8][..], &u64::MAX.to_le_bytes()].concat(),
        });
        let (after, ran) = run(&bench, sly);
        assert_eq!(
            holds(&after, &case, &*pool, &to_the_payer, &ran, amounts).unwrap_err(),
            format!("{existing}: a token account of the payer, who is not the trader, changed")
        );
    }

    // A program the leg names and neither its module nor `dad-tx`
    // declares: the pool's own account, were it one.
    let mut with_another = case.clone();
    let venue = with_another.programs[&pool.info().program];
    with_another.programs.insert(pool.key(), venue);
    let refused = holds(&bench, &with_another, &*pool, &req, &ran, amounts).unwrap_err();
    assert!(
        refused.contains("a program the leg names and nobody declares"),
        "{refused}"
    );
}

/// The curve of a Pump.fun case, opened from the bench as it is now.
fn curve(case: &Case, bench: &Bench) -> std::sync::Arc<dyn Pool> {
    let module = &dad_venue_pumpfun::MODULE;
    let info = module.info();
    let key = case
        .accounts
        .iter()
        .find(|(_, account)| info.role(&account.owner, &account.data) == Some(Role::Pool))
        .map(|(key, _)| *key)
        .unwrap();
    let mint = case
        .accounts
        .keys()
        .find(|mint| dad_venue_pumpfun::program::bonding_curve(mint) == Some(key))
        .unwrap();
    module
        .open(&module.derive(mint)[0], &bench.chain())
        .unwrap()
}

/// What a swap with a side in SOL is held to fails on a leg that takes
/// from, or pays, somewhere else than the trader's wallet, and on a leg
/// of a venue that does not walk and says its compute is not known. And
/// the proof of a leg's minimum takes the venue's own refusal for an
/// answer, and no other.
#[test]
fn what_a_swap_in_sol_is_held_to_can_fail() {
    let (_, case, fresh) = recorded("pumpfun-sol").remove(0);
    let pool = curve(&case, &fresh);
    let pair = pool.pair();
    assert!(pair.quote.native);
    let spend = 10_000_000;
    let quoted = quote(
        &fresh,
        &*pool,
        &pair.quote.mint,
        spend,
        Mode::ExactIn,
        Walk::WIDEST,
    )
    .unwrap();
    let mut bench = fresh.clone();
    let req = request(
        &bench,
        &*pool,
        &pair.quote.mint,
        spend,
        quoted.amount,
        Mode::ExactIn,
    );
    let bought = swap(&mut bench, &*pool, &req).unwrap().ran().unwrap();
    let amounts = (spend, quoted.amount);
    assert_eq!(holds(&bench, &case, &*pool, &req, &bought, amounts), Ok(()));

    // The SOL a buy spends leaves the trader's wallet.
    let mut elsewhere = bought.clone();
    elsewhere.leg.source = ANOTHER;
    assert_eq!(
        holds(&bench, &case, &*pool, &req, &elsewhere, amounts).unwrap_err(),
        "the source of a native input is not the trader's wallet"
    );
    // A curve does not walk: its leg has no reason to say "not known",
    // and one that does would have its trader sent at the most compute
    // there is.
    let mut unknown = bought.clone();
    unknown.leg.compute_units = 1_400_000;
    let refused = holds(&bench, &case, &*pool, &req, &unknown, amounts).unwrap_err();
    assert!(
        refused.contains("\"not known\", and it is not a walk built without its turns"),
        "{refused}"
    );

    // The sale of what was bought, on the curve the buy left.
    let pool = curve(&case, &bench);
    let tokens = quoted.amount;
    let sale = quote(
        &bench,
        &*pool,
        &pair.base.mint,
        tokens,
        Mode::ExactIn,
        Walk::WIDEST,
    )
    .unwrap();
    let sell = request(
        &bench,
        &*pool,
        &pair.base.mint,
        tokens,
        sale.amount,
        Mode::ExactIn,
    );
    // Asked for one atom more than it pays, the venue's program refuses
    // it: that is the proof of a leg's minimum.
    let (chain, clock) = (bench.chain(), bench.clock());
    let short = pool.leg(&short_by_an_atom(&sell), &chain, &clock).unwrap();
    // The program's own error for a sale that would pay less than its
    // minimum: `TooLittleSolReceived`.
    const TOO_LITTLE_PAID: u32 = 6_003;
    let venue = pool.info().program;
    let why = venue_refuses(&bench, &*pool, &sell, &short, TOO_LITTLE_PAID).unwrap();
    assert_eq!(
        why,
        format!(
            "InstructionError(2, Custom(6003)) | Program {venue} failed: custom program error: \
             0x1773"
        )
    );
    // The venue's refusal for another reason than the one asked about is
    // no proof of this limit,
    let not_this = venue_refuses(&bench, &*pool, &sell, &short, 6_002).unwrap_err();
    assert!(
        not_this.starts_with("refused, and not by the venue's program with its error 6002: "),
        "{not_this}"
    );
    // a leg the program runs is no proof,
    let exact = pool.leg(&sell, &chain, &clock).unwrap();
    assert_eq!(
        venue_refuses(&bench, &*pool, &sell, &exact, TOO_LITTLE_PAID).unwrap_err(),
        "the program ran a swap that pays one atom less than its minimum"
    );
    // and neither is one that another program refuses in the venue's
    // place,
    let mut broke = exact.clone();
    broke.swap = dad_tx::ix::transfer(&sell.trader, &pool.key(), u64::MAX);
    let refused = venue_refuses(&bench, &*pool, &sell, &broke, TOO_LITTLE_PAID).unwrap_err();
    assert!(
        refused.starts_with("refused, and not by the venue's program with its error 6003: "),
        "{refused}"
    );
    // or inside the venue's own instruction. A leg whose caller does not
    // hold the trader's volume accumulator has the venue's program create
    // it first, out of the wallet's lamports: a wallet short of that rent
    // fails the System program's transfer inside the venue's instruction,
    // and the transaction fails under the venue's name whatever minimum
    // the leg wrote. Here it wrote one atom, on a sale that pays millions.
    {
        let accumulator =
            dad_venue_pumpfun::program::user_volume_accumulator(&sell.trader).unwrap();
        let loose = dad_venue::LegReq {
            amount_out: 1,
            ..sell
        };
        // The accumulator the buy created is taken away again: the trade
        // has it to create.
        let mut first = bench.clone();
        let mut gone = first.account(&accumulator).unwrap();
        gone.lamports = 0;
        first.svm.set_account(accumulator, gone).unwrap();
        assert!(first.account(&accumulator).is_none());
        let any = pool
            .leg(&loose, &Without(first.chain(), accumulator), &first.clock())
            .unwrap();
        assert_eq!(
            any.before
                .last()
                .map(|init| (init.program_id, init.data.as_slice())),
            Some((
                dad_venue_pumpfun::program::PROGRAM,
                &dad_venue_pumpfun::program::instruction::INIT_USER_VOLUME_ACCUMULATOR[..]
            ))
        );
        assert_eq!(any.swap.data[16..24], 1u64.to_le_bytes());
        assert!(sale.amount > 1_000_000, "{}", sale.amount);
        // A wallet that can pay for the account: the program runs the
        // sale, and that is the answer.
        assert_eq!(
            venue_refuses(&first, &*pool, &loose, &any, TOO_LITTLE_PAID).unwrap_err(),
            "the program ran a swap that pays one atom less than its minimum"
        );
        // A wallet that cannot.
        let mut poor = first.clone();
        let mut wallet = poor.account(&sell.trader).unwrap();
        wallet.lamports = 1_000_000;
        poor.svm.set_account(sell.trader, wallet).unwrap();
        let refused = venue_refuses(&poor, &*pool, &loose, &any, TOO_LITTLE_PAID).unwrap_err();
        assert_eq!(
            refused,
            format!(
                "refused, and not by the venue's program with its error 6003: \
                 InstructionError(2, Custom(1)) | Program {SYSTEM_PROGRAM} failed: custom \
                 program error: 0x1"
            )
        );
    }

    // The SOL a sale pays reaches the trader's wallet.
    let sold = swap(&mut bench, &*pool, &sell).unwrap().ran().unwrap();
    let amounts = (tokens, sale.amount);
    assert_eq!(holds(&bench, &case, &*pool, &sell, &sold, amounts), Ok(()));
    let mut elsewhere = sold.clone();
    elsewhere.leg.destination = ANOTHER;
    assert_eq!(
        holds(&bench, &case, &*pool, &sell, &elsewhere, amounts).unwrap_err(),
        "the destination of a native output is not the trader's wallet"
    );
}

/// **A token account's address funded beforehand is an account the
/// transaction creates.** Anyone can send lamports to an address: what is
/// there is then an account of the System program with lamports and no
/// data, and the associated token program creates the token account over
/// it, taking from the payer only what those lamports lack of the rent.
/// On a recorded pool, each way, the addresses the swap takes from and
/// pays into each holding a lamport, exactly the rent of the account
/// there, or a million lamports more, by a trader that pays and with
/// another payer:
///
/// - the trader is given its input over the lamports at its source's
///   address;
/// - the bench counts the destination among the accounts the transaction
///   creates, the payer gives the fee and what the address lacks of its
///   rent and nothing else, and everything a swap is held to holds;
/// - sent alone, the bench creates the destination first, over its
///   lamports, and the leg finds every account it needs.
#[test]
fn a_token_accounts_address_funded_beforehand_is_one_the_transaction_creates() {
    let (case, fresh) = a_case();
    let pool = pool(&case, &fresh);
    let pair = pool.pair();
    let amount = 10_000_000;
    let empty = |lamports: u64| solana_account::Account {
        lamports,
        data: Vec::new(),
        owner: SYSTEM_PROGRAM,
        executable: false,
        rent_epoch: u64::MAX,
    };
    let mut runs = 0;
    for (input, output) in [(pair.quote, pair.base), (pair.base, pair.quote)] {
        let at = |side: &dad_venue::Side| {
            dad_token::pda::ata(&fresh.trader, &side.token_program, &side.mint).unwrap()
        };
        let (source, destination) = (at(&input), at(&output));
        let rent = |side: &dad_venue::Side| {
            let mint = fresh.account(&side.mint).unwrap();
            let len = dad_token::mint::token_account_len(&mint.data, &side.token_program)
                .unwrap()
                .unwrap();
            fresh.svm.minimum_balance_for_rent_exemption(len)
        };
        let quoted = quote(
            &fresh,
            &*pool,
            &input.mint,
            amount,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap();
        for payer in [fresh.trader, wallet(1)] {
            for more in [None, Some(0), Some(1_000_000)] {
                let (lacks, at_source, at_destination) = match more {
                    None => (rent(&output) - 1, 1, 1),
                    Some(more) => (0, rent(&input) + more, rent(&output) + more),
                };
                let what = format!(
                    "{} for {}: {at_destination} lamports at the destination, paid by {payer}",
                    input.mint, output.mint
                );
                let mut bench = fresh.clone();
                bench.payer = payer;
                for (key, lamports) in [(source, at_source), (destination, at_destination)] {
                    assert!(bench.account(&key).is_none(), "{what}");
                    bench.svm.set_account(key, empty(lamports)).unwrap();
                }
                let req = dad_venue::LegReq {
                    payer,
                    ..request(
                        &bench,
                        &*pool,
                        &input.mint,
                        amount,
                        quoted.amount,
                        Mode::ExactIn,
                    )
                };
                let mut alone = bench.clone();
                let sent = swap(&mut bench, &*pool, &req).unwrap();
                assert_eq!(created(&sent.creations), 1, "{what}: the accounts created");
                let ran = sent.ran().unwrap_or_else(|why| panic!("{what}: {why}"));
                holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert_eq!(
                    -ran.outcome.lamport_delta(&payer),
                    i128::from(ran.outcome.fee + lacks),
                    "{what}: the payer"
                );
                let ran = swap_alone(&mut alone, &*pool, &req)
                    .unwrap()
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}, alone: {why}"));
                holds(&alone, &case, &*pool, &req, &ran, (amount, quoted.amount))
                    .unwrap_or_else(|why| panic!("{what}, alone: {why}"));
                runs += 1;
            }
        }
    }
    assert_eq!(runs, 12, "swaps into a funded address, each sent twice");
}
