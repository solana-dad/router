//! **A transaction of the bench's own run, as the trade decoder reads
//! it**: the venue's program executed, and every part of a
//! [`dad_decode::Tx`] taken from what the runtime did, not written by
//! hand.
//!
//! - the keys and the header of the message `dad-tx` compiles, and its
//!   instructions;
//! - the calls each one made, with the height the runtime gives each;
//! - the lines the programs logged;
//! - the lamports of every key, before and after;
//! - every token account among the keys, before and after, with its mint,
//!   owner, program and the decimals its mint says.
//!
//! A transaction the runtime refuses is a transaction too: it comes back
//! with `ok` false and what the runtime logged of it. A module's decode
//! face is held here to what its program ran (`tests/decode_<venue>.rs`):
//! what it reads of a swap is what the quote said, to the atom.

use dad_decode::{CallBuf, Header, TokenBalance, TxBuf};
use dad_token::account;
use dad_tx::budget::COMPUTE_UNITS_MOST;
use dad_tx::{ix, message::Message, wire};
use dad_venue::Leg;
use solana_address::Address;
use solana_instruction::Instruction;
use solana_transaction::versioned::VersionedTransaction;

use crate::bench::Bench;

/// What a key was at one time: its lamports, and as a token account its
/// mint, owner, amount and program.
type Seen = (u64, Option<(Address, Address, u64, Address)>);

fn seen(bench: &Bench, keys: &[Address]) -> Vec<Seen> {
    keys.iter()
        .map(|key| match bench.svm.get_account(key) {
            None => (0, None),
            Some(stored) => (
                stored.lamports,
                account::decode(&stored.data, &stored.owner)
                    .map(|t| (t.mint, t.owner, t.amount, stored.owner)),
            ),
        })
        .collect()
}

/// The decimals of `mint`, as its account on the bench says.
fn decimals(bench: &Bench, mint: &Address) -> Result<u8, String> {
    let stored = bench
        .svm
        .get_account(mint)
        .ok_or_else(|| format!("the mint {mint} is not on the bench"))?;
    dad_token::mint::decimals(&stored.data).map_err(|e| format!("the mint {mint}: {e:?}"))
}

/// **Runs a leg as [`Bench::run`] does** (the compute limit, its token
/// accounts created, what the venue wants first, the venue's
/// instruction), and reads the transaction back.
pub fn run(bench: &mut Bench, leg: &Leg) -> Result<TxBuf, String> {
    let mut instructions = vec![ix::compute_unit_limit(COMPUTE_UNITS_MOST)];
    for account in &leg.token_accounts {
        let (create, _) = ix::create_associated_account(
            &bench.payer,
            &account.owner,
            &account.mint,
            &account.token_program,
            &bench.chain(),
        )
        .ok_or("a token account of the leg has no address")?;
        instructions.push(create);
    }
    instructions.extend(leg.before.iter().cloned());
    instructions.push(leg.swap.clone());
    send(bench, &instructions)
}

/// **Runs `instructions` in one transaction the payer pays**, as
/// [`Bench::send`] does, and reads it back. The error is the bench's: a
/// transaction it cannot write.
pub fn send(bench: &mut Bench, instructions: &[Instruction]) -> Result<TxBuf, String> {
    let message = Message::compile(&bench.payer, instructions).map_err(|e| e.to_string())?;
    let blockhash = bench.svm.latest_blockhash().to_bytes();
    let mut unsigned =
        wire::v0(&bench.payer, instructions, &blockhash).map_err(|e| e.to_string())?;
    // The bench checks no signature: each is filled so that none is the
    // default one.
    for slot in 0..unsigned.signers().len() {
        unsigned.sign(slot, &[slot as u8 + 1; wire::SIGNATURE_LEN]);
    }
    let transaction: VersionedTransaction = wincode::deserialize(unsigned.bytes())
        .map_err(|e| format!("the runtime does not read the transaction: {e}"))?;
    let keys = message.keys.clone();
    let before = seen(bench, &keys);
    let clock = bench.clock();
    let (ok, meta) = match bench.svm.send_transaction(transaction) {
        Ok(meta) => (true, meta),
        Err(failed) => (false, failed.meta),
    };
    let after = seen(bench, &keys);
    let mut calls = Vec::new();
    for (i, top) in message.instructions.iter().enumerate() {
        let outer = u16::try_from(i).map_err(|_| "more instructions than a call names")?;
        calls.push(CallBuf {
            program: top.program,
            accounts: top.accounts.clone(),
            data: top.data.clone(),
            outer,
            inner: None,
            height: Some(1),
        });
        for (j, called) in meta
            .inner_instructions
            .get(i)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let c = &called.instruction;
            calls.push(CallBuf {
                program: c.program_id_index,
                accounts: c.accounts.clone(),
                data: c.data.clone(),
                outer,
                inner: Some(u16::try_from(j).map_err(|_| "more calls than a call names")?),
                height: Some(called.stack_height),
            });
        }
    }
    let mut tokens = Vec::new();
    for (i, (was, is)) in before.iter().zip(&after).enumerate() {
        let (Some(either), b, a) = (is.1.or(was.1), was.1, is.1) else {
            continue;
        };
        let (mint, owner, _, program) = either;
        tokens.push(TokenBalance {
            account: u8::try_from(i).map_err(|_| "more keys than a place names")?,
            mint,
            owner: Some(owner),
            program: Some(program),
            decimals: decimals(bench, &mint)?,
            before: b.map(|t| t.2),
            after: a.map(|t| t.2),
        });
    }
    let buf = TxBuf {
        // The first signer's, as it was filled.
        signature: [1; 64],
        slot: clock.slot,
        index: 0,
        block_time: Some(clock.unix_timestamp),
        ok,
        fee: meta.fee,
        compute_units: Some(meta.compute_units_consumed),
        keys,
        header: Header {
            signers: message.header.signers,
            readonly_signed: message.header.readonly_signers,
            readonly_unsigned: message.header.readonly_others,
            loaded_writable: 0,
            loaded_readonly: 0,
        },
        calls,
        logs: Some(meta.logs),
        lamports: Some((
            before.iter().map(|s| s.0).collect(),
            after.iter().map(|s| s.0).collect(),
        )),
        tokens: Some(tokens),
    };
    buf.view()
        .tx()
        .check()
        .map_err(|m| format!("the run does not read as a transaction: {m}"))?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use dad_decode::{
        CallAt, Decoders, Direction, Heights, Move, Part, Role as LegRole, Scratch, Source, TxBuf,
    };
    use dad_token::address::WRAPPED_SOL_MINT;
    use dad_tx::budget::COMPUTE_UNITS_MOST;
    use dad_tx::ix;
    use dad_venue::{Candidate, Mode, Pool, Role, Venue, Walk};
    use solana_account::Account as Stored;
    use solana_address::Address;

    use crate::bench::Bench;
    use crate::case::Case;
    use crate::proof::{programs_dir, quote, recorded, request};
    use crate::rpc::unbase64;

    /// **What the walk reads of a swap the venue's program ran is what
    /// the program did**, with no decoder of the venue:
    ///
    /// - every call has its height, and all its lines;
    /// - every call's caller is the one the runtime's own heights say,
    ///   worked out here on their own; and so it is with the heights
    ///   taken away, from the depths the logs say, where the tree is
    ///   marked as read from the logs; with the logs taken away too, it
    ///   is marked as a guess;
    /// - each `Program data:` payload is what the bench's own reader
    ///   reads of the line;
    /// - every move under the swap is for the swap's call;
    /// - every token account's amount after is its amount before, with
    ///   what the transfers moved in and out (but wrapped SOL, which a
    ///   lamport transfer and a sync move, and an account a Token-2022
    ///   fee is withheld in);
    /// - the trader's output account gained what the quote said;
    /// - the events a program logs by calling itself are under its call:
    ///   one of the swap's, three, and none (it writes `Program data:`).
    #[test]
    fn the_walk_reads_a_swap_as_the_program_ran_it() {
        let venues: [(&str, &dyn Venue, usize); 3] = [
            ("pumpswap-sol", &dad_venue_pumpswap::MODULE, 1),
            ("meteora-dlmm-sol-usdc", &dad_venue_meteora_dlmm::MODULE, 3),
            ("raydium-cpmm-sol-usdc", &dad_venue_raydium_cpmm::MODULE, 0),
        ];
        let decoders = Decoders::new([]).unwrap();
        let mut scratch = Scratch::default();
        for (name, venue, events) in venues {
            let (_, case, mut bench) = recorded(name)
                .into_iter()
                .find(|(found, ..)| found == name)
                .unwrap_or_else(|| panic!("no case {name}"));
            let key = case
                .accounts
                .iter()
                .find(|(_, a)| venue.info().role(&a.owner, &a.data) == Some(Role::Pool))
                .map(|(key, _)| *key)
                .unwrap_or_else(|| panic!("{name}: no pool"));
            let pool = venue
                .open(&Candidate::account(key), &bench.chain())
                .unwrap();
            let input = WRAPPED_SOL_MINT;
            let amount = 100_000_000;
            let quoted =
                quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).unwrap();
            let req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
            let side = pool.pair().side(&input).unwrap();
            if !side.native {
                let trader = bench.trader;
                bench
                    .fund(&trader, &side.mint, &side.token_program, req.max_in())
                    .unwrap();
            }
            let leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
            let buf = super::run(&mut bench, &leg).unwrap();
            assert!(buf.ok, "{name}: {:?}", buf.logs);
            // Its file reads back under its name.
            let bytes = buf.to_bytes().unwrap();
            assert_eq!(TxBuf::named(&TxBuf::name(&bytes), &bytes).unwrap(), buf);

            let view = buf.view();
            let tx = view.tx();
            let d = decoders.decode(&tx, &mut scratch);
            assert_eq!(d.malformed(), None, "{name}");
            assert!(d.undecoded().is_empty(), "{name}: {:?}", d.undecoded());
            let cx = d.cx(&tx).unwrap();
            let swap =
                CallAt::top((tx.calls.iter().filter(|c| c.inner.is_none()).count() - 1) as u16);
            assert_eq!(cx.program(swap), Some(&venue.info().program), "{name}");
            for call in tx.calls {
                assert!(call.height.is_some(), "{name}");
                assert!(
                    cx.logs(call.at()).is_some(),
                    "{name}: {:?} has no lines",
                    call.at()
                );
            }
            // The payloads are the lines', as the bench reads them.
            let lines: Vec<Vec<u8>> = buf
                .logs
                .iter()
                .flatten()
                .filter_map(|l| l.strip_prefix("Program data: "))
                .flat_map(|fields| fields.split(' '))
                .map(|field| unbase64(field).unwrap())
                .collect();
            let read: Vec<Vec<u8>> = tx
                .calls
                .iter()
                .flat_map(|c| cx.log_data(c.at()).unwrap().map(|p| p.bytes.to_vec()))
                .collect();
            let (mut lines, mut read) = (lines, read);
            lines.sort();
            read.sort();
            assert_eq!(read, lines, "{name}");
            // Each call's caller, as the runtime's heights say: the last
            // call before it one level up, worked out on its own.
            let mut open: Vec<(u8, CallAt)> = Vec::new();
            let callers: Vec<Option<CallAt>> = tx
                .calls
                .iter()
                .map(|c| {
                    let h = c.height.unwrap();
                    open.retain(|&(height, _)| height < h);
                    let caller = open
                        .iter()
                        .rev()
                        .find(|&&(height, _)| height + 1 == h)
                        .map(|&(_, c)| c);
                    open.push((h, c.at()));
                    caller
                })
                .collect();
            let read: Vec<Option<CallAt>> = tx.calls.iter().map(|c| d.caller(c.at())).collect();
            assert_eq!(read, callers, "{name}");
            // With the heights taken away, the logs' depths give the same
            // tree; with the logs too, it is marked as a guess.
            let instructions = tx.calls.iter().filter(|c| c.inner.is_none()).count() as u16;
            let mut bare = buf.clone();
            bare.calls.iter_mut().for_each(|c| c.height = None);
            for logs in [true, false] {
                if !logs {
                    bare.logs = None;
                }
                let view = bare.view();
                let tx = view.tx();
                let mut scratch = Scratch::default();
                let d = decoders.decode(&tx, &mut scratch);
                let under = |outer: u16| {
                    tx.calls
                        .iter()
                        .any(|c| c.outer == outer && c.inner.is_some())
                };
                for outer in (0..instructions).filter(|&o| under(o)) {
                    let want = if logs {
                        Heights::Logged
                    } else {
                        Heights::Guessed
                    };
                    assert_eq!(d.heights(outer), Some(want), "{name}: {outer}");
                }
                if logs {
                    let read: Vec<_> = tx.calls.iter().map(|c| d.caller(c.at())).collect();
                    assert_eq!(read, callers, "{name}: from the logs");
                }
            }
            // Every move under the swap is for the swap's call.
            let moved: Vec<_> = d
                .transfers()
                .iter()
                .filter(|t| t.at.outer == swap.outer)
                .collect();
            assert!(!moved.is_empty(), "{name}");
            for t in &moved {
                assert_eq!(t.by, Some(swap), "{name}: {:?}", t.at);
            }
            // Every token account's amount is what the transfers moved.
            let mut flow: BTreeMap<u8, i128> = BTreeMap::new();
            for t in d.transfers().iter().filter(|t| t.kind != Move::Lamports) {
                if let Some(to) = t.destination {
                    *flow.entry(to).or_default() += i128::from(t.atoms);
                }
                if let Some(from) = t.source {
                    *flow.entry(from).or_default() -= i128::from(t.atoms);
                }
            }
            let held: Vec<u8> = d.withheld().iter().map(|w| w.account).collect();
            for b in tx.tokens.unwrap() {
                if b.mint == WRAPPED_SOL_MINT || held.contains(&b.account) {
                    continue;
                }
                let gained = i128::from(b.after.unwrap_or(0)) - i128::from(b.before.unwrap_or(0));
                assert_eq!(
                    flow.get(&b.account).copied().unwrap_or(0),
                    gained,
                    "{name}: {}",
                    tx.keys[b.account as usize]
                );
            }
            // The trader's output account gained what the quote said.
            let output = leg.destination;
            let place = tx.keys.iter().position(|k| *k == output).unwrap() as u8;
            let gained = d
                .tokens()
                .iter()
                .find(|t| t.account == place)
                .unwrap()
                .delta();
            assert_eq!(gained, i128::from(quoted.amount), "{name}");
            let into: u64 = moved
                .iter()
                .filter(|t| t.destination == Some(place))
                .map(|t| t.atoms)
                .sum();
            assert_eq!(i128::from(into), gained, "{name}");
            // The program's events, under its call.
            assert_eq!(cx.events(swap).count(), events, "{name}");
            // Each event is a call of its program by itself (one the leg
            // asks for first logs its own).
            for c in tx.calls.iter().filter(|c| d.is_event(c.at())) {
                let caller = d.caller(c.at()).unwrap();
                assert_eq!(cx.program(caller), cx.program(c.at()), "{name}");
            }
        }
    }

    /// The pool of `venue` among `case`'s accounts, opened on `bench`.
    fn pool_of(case: &Case, bench: &Bench, venue: &dyn Venue) -> std::sync::Arc<dyn Pool> {
        let key = case
            .accounts
            .iter()
            .find(|(_, a)| venue.info().role(&a.owner, &a.data) == Some(Role::Pool))
            .map(|(key, _)| *key)
            .expect("a pool");
        venue
            .open(&Candidate::account(key), &bench.chain())
            .unwrap()
    }

    /// **A route through two venues, run on the bench and read back with
    /// no decoder**: SOL to USDC on a Meteora DLMM pool, then those USDC
    /// to a coin on a PumpSwap pool, two instructions of one transaction,
    /// each module's leg. Neither venue has a decoder yet, so each swap is
    /// read from its program's transfers, by a build that prices in SOL
    /// and USDC, and held to what the program did:
    ///
    /// - two legs, one each venue's call, the trader's, each from what
    ///   left the trader to what reached it: the SOL asked, the USDC the
    ///   first quote said, those USDC, the coin the second quote said;
    /// - what the trader's USDC account kept is what the first leg paid
    ///   it less what the second took, and its coin account gained what
    ///   the second leg says;
    /// - one trade, the trader's buy of the coin with the SOL, the venue
    ///   of the coin its program, no route: each instruction is its
    ///   venue's own.
    ///
    /// The second case's programs and accounts are put on the first's
    /// bench, those the first holds left as they are: both pools trade at
    /// the first's clock, which the modules quote at too.
    #[test]
    fn a_route_through_two_venues_reads_back_as_one_trade() {
        let (_, first, mut bench) = recorded("meteora-dlmm-sol-usdc")
            .into_iter()
            .find(|(name, ..)| name == "meteora-dlmm-sol-usdc")
            .unwrap();
        let (_, second, _) = recorded("pumpswap-usdc")
            .into_iter()
            .find(|(name, ..)| name == "pumpswap-usdc")
            .unwrap();
        for (address, program) in &second.programs {
            if !first.programs.contains_key(address) {
                let executable = program.executable(&programs_dir()).unwrap();
                bench
                    .svm
                    .add_program_with_loader(*address, &executable, program.loader)
                    .unwrap();
            }
        }
        for (address, account) in &second.accounts {
            if !first.accounts.contains_key(address) {
                let stored = Stored {
                    lamports: account.lamports,
                    data: account.data.clone(),
                    owner: account.owner,
                    executable: false,
                    rent_epoch: u64::MAX,
                };
                bench.svm.set_account(*address, stored).unwrap();
            }
        }
        let dlmm: &dyn Venue = &dad_venue_meteora_dlmm::MODULE;
        let pumpswap: &dyn Venue = &dad_venue_pumpswap::MODULE;
        let (one, two) = (
            pool_of(&first, &bench, dlmm),
            pool_of(&second, &bench, pumpswap),
        );
        let sol = 100_000_000;
        let usdc = one.pair().other(&WRAPPED_SOL_MINT).unwrap().mint;
        let coin = two.pair().other(&usdc).unwrap().mint;
        let q1 = quote(
            &bench,
            &*one,
            &WRAPPED_SOL_MINT,
            sol,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap();
        let q2 = quote(&bench, &*two, &usdc, q1.amount, Mode::ExactIn, Walk::WIDEST).unwrap();
        let r1 = request(
            &bench,
            &*one,
            &WRAPPED_SOL_MINT,
            sol,
            q1.amount,
            Mode::ExactIn,
        );
        let r2 = request(&bench, &*two, &usdc, q1.amount, q2.amount, Mode::ExactIn);
        // The trader holds the SOL wrapped, as a wrap is the assembler's.
        let side = one.pair().side(&WRAPPED_SOL_MINT).unwrap();
        if !side.native {
            let trader = bench.trader;
            bench
                .fund(&trader, &side.mint, &side.token_program, r1.max_in())
                .unwrap();
        }
        let l1 = one.leg(&r1, &bench.chain(), &bench.clock()).unwrap();
        let l2 = two.leg(&r2, &bench.chain(), &bench.clock()).unwrap();
        let mut instructions = vec![ix::compute_unit_limit(COMPUTE_UNITS_MOST)];
        let mut made = Vec::new();
        for account in l1.token_accounts.iter().chain(&l2.token_accounts) {
            let key = (account.owner, account.mint, account.token_program);
            if !made.contains(&key) {
                made.push(key);
                instructions.push(
                    ix::create_associated_account(
                        &bench.payer,
                        &key.0,
                        &key.1,
                        &key.2,
                        &bench.chain(),
                    )
                    .unwrap()
                    .0,
                );
            }
        }
        for leg in [&l1, &l2] {
            instructions.extend(leg.before.iter().cloned());
            instructions.push(leg.swap.clone());
        }
        let buf = super::send(&mut bench, &instructions).unwrap();
        assert!(buf.ok, "{:?}", buf.logs);
        let view = buf.view();
        let tx = view.tx();
        // A build that prices trades in SOL, then USDC.
        let quotes: &'static [Address] = Box::leak(Box::new([WRAPPED_SOL_MINT, usdc]));
        let decoders = Decoders::new([]).unwrap().with_quotes(quotes);
        let mut scratch = Scratch::default();
        let d = decoders.decode(&tx, &mut scratch);
        // A venue's swap is its program's last top-level call: what it
        // asks for first runs before it.
        let top = |program: &Address| {
            tx.calls
                .iter()
                .rev()
                .find(|c| c.inner.is_none() && tx.key(c.program) == Some(program))
                .map(|c| c.at())
                .unwrap()
        };
        let (dlmm_at, pumpswap_at) = (top(&dlmm.info().program), top(&pumpswap.info().program));
        let legs: Vec<_> = d
            .trade_legs()
            .iter()
            .map(|l| {
                let (i, o) = (l.leg.input, l.leg.output);
                (
                    l.source,
                    l.role,
                    l.leg.at,
                    l.leg.program,
                    l.leg.trader,
                    (i.mint, i.atoms),
                    (o.mint, o.atoms),
                )
            })
            .collect();
        let trader = bench.trader;
        assert_eq!(
            legs,
            [
                (
                    Source::Transfers,
                    LegRole::Trade,
                    dlmm_at,
                    dlmm.info().program,
                    trader,
                    (WRAPPED_SOL_MINT, sol),
                    (usdc, q1.amount)
                ),
                (
                    Source::Transfers,
                    LegRole::Trade,
                    pumpswap_at,
                    pumpswap.info().program,
                    trader,
                    (usdc, q1.amount),
                    (coin, q2.amount)
                ),
            ]
        );
        // The trader's accounts moved as the legs say.
        let account_of = |mint: &Address| {
            d.tokens()
                .iter()
                .find(|t| t.owner == Some(trader) && t.mint == *mint)
                .map_or(0, |t| t.delta())
        };
        assert_eq!(account_of(&usdc), 0);
        assert_eq!(account_of(&coin), i128::from(q2.amount));
        assert_eq!(d.trades().len(), 1, "{:#?}", d.trades());
        let t = d.main().unwrap();
        assert_eq!(
            (t.wallet, t.direction, t.part, t.heights),
            (trader, Direction::Buy, Part::Whole, Heights::Given)
        );
        assert_eq!((t.base.mint, t.base.atoms), (coin, q2.amount));
        assert_eq!((t.quote.mint, t.quote.atoms), (WRAPPED_SOL_MINT, sol));
        assert_eq!(
            (t.program, t.at, t.route),
            (pumpswap.info().program, pumpswap_at, None)
        );
        assert_eq!(t.unread, None);
    }
}
