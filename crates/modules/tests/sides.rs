//! **Each module that states its swaps' sides is judged on them**: for
//! every swap a module lists as pinning its input or its output, a
//! transaction calling it says that side, and a pool whose quote is wrong
//! on that side alone, by 10 bps, breaches on a fill of it; the same fill
//! with no side said is judged on the side that matches, and passes. So a
//! defect of one side of such a module goes red.

use std::sync::Arc;

use dad_selfcheck::accuracy::{judge, stated, Fill, Judged, Source};
use dad_selfcheck::bars::{model_breach, Bars};
use dad_source::{IxSeen, TxSeen};
use dad_testkit::accounts::{address, Chain};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{CLOCK, KIT_VAULTS};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Venue, Walk,
};

const BASE: Address = Address::new_from_array([0xB1; 32]);
const QUOTE: Address = Address::new_from_array([0xB2; 32]);

/// A pool of the kit's vaults whose quote of the side `bent` is 10 bps in
/// the trader's favour: more out for an input pinned, less in for an
/// output pinned.
struct Bent {
    inner: Arc<dyn Pool>,
    bent: Mode,
}

impl Pool for Bent {
    fn info(&self) -> &'static Info {
        self.inner.info()
    }

    fn key(&self) -> Address {
        self.inner.key()
    }

    fn pair(&self) -> Pair {
        self.inner.pair()
    }

    fn quotes_exact_out(&self, input: &Address) -> bool {
        self.inner.quotes_exact_out(input)
    }

    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        self.inner.reads(input, walk, accounts)
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let mut quoted = self.inner.quote(q)?;
        if q.mode == self.bent {
            quoted.amount = match q.mode {
                Mode::ExactIn => quoted.amount + quoted.amount / 1_000,
                Mode::ExactOut => quoted.amount - quoted.amount / 1_000,
            };
        }
        Ok(quoted)
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.inner.at_spot(q)
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        self.inner.leg(req, accounts, clock)
    }
}

/// A fill the kit's pool quotes to the atom on `side`, of the input
/// `amount` or of the output `amount`.
fn fill(pool: &dyn Pool, chain: &Chain, side: Mode, amount: u64) -> Fill {
    let quoted = pool
        .quote(&Query {
            accounts: chain,
            clock: &CLOCK,
            input: BASE,
            amount,
            mode: side,
            walk: Walk::WIDEST,
        })
        .expect("quoted")
        .amount;
    let (amount_in, amount_out) = match side {
        Mode::ExactIn => (amount, quoted),
        Mode::ExactOut => (quoted, amount),
    };
    Fill {
        source: Source::Decoder,
        pool: pool.key(),
        input: BASE,
        amount_in,
        output: QUOTE,
        amount_out,
        side: None,
        unquoted: None,
        may_stop: false,
    }
}

fn breaches(pool: &dyn Pool, j: &Judged) -> bool {
    let (quoted, truth) = j.compared();
    model_breach(&Bars::of(pool.info().kind), quoted, truth).is_some()
}

/// A transaction whose one instruction is a call of `program` with `data`.
fn calling(program: Address, data: &[u8]) -> TxSeen {
    let mut data = data.to_vec();
    data.extend([0u8; 24]);
    TxSeen {
        signature: [7; 64],
        slot: 10,
        index: 0,
        ok: true,
        keys: vec![address("sides payer"), program],
        writable: vec![true, false],
        signers: None,
        instructions: vec![IxSeen {
            program: 1,
            accounts: vec![],
            data,
            outer: 0,
            inner: None,
            stack_height: Some(1),
        }],
        balances: vec![],
    }
}

/// **The module of `program` says each swap's side, and a defect of that
/// side alone breaches**: each of `exact_in` and of `exact_out`, as the
/// venue's instructions are named, and no other swap stated.
fn holds(program: Address, exact_in: &[&[u8]], exact_out: &[&[u8]]) {
    let modules = dad_modules::public();
    let module = modules
        .iter()
        .find(|m| m.venue().info().program == program)
        .expect("a public module");
    let calls = module.swap_calls_of();
    assert_eq!(
        (calls.exact_in.len(), calls.exact_out.len()),
        (exact_in.len(), exact_out.len()),
        "the sides listed"
    );
    let spec = VaultsSpec::new(address("sides pool"), BASE, QUOTE, [1 << 40, 1 << 41]).fee(25);
    let mut chain = Chain::new();
    spec.put(&mut chain);
    let kit = KIT_VAULTS.open(&spec.candidate(), &chain).expect("opens");
    for (side, swaps) in [(Mode::ExactIn, exact_in), (Mode::ExactOut, exact_out)] {
        for swap in swaps {
            let tx = calling(program, swap);
            assert_eq!(
                stated(&tx, 0, None, &program, &calls),
                (Some(side), None),
                "{swap:?}"
            );
            let bent = Bent {
                inner: kit.clone(),
                bent: side,
            };
            let unsaid = fill(&*kit, &chain, side, 1_000_000_000);
            let said = Fill {
                side: Some(side),
                ..unsaid
            };
            let j = judge(&bent, &chain, &CLOCK, &said).expect("judged");
            assert!(breaches(&bent, &j), "{swap:?}: {j:?}");
            let j = judge(&bent, &chain, &CLOCK, &unsaid).expect("judged");
            assert!(!breaches(&bent, &j), "{swap:?}, no side: {j:?}");
        }
    }
}

#[test]
fn the_bins_pools_sides_are_judged() {
    use dad_venue_meteora_dlmm::program::instruction as i;
    holds(
        dad_venue_meteora_dlmm::MODULE.info().program,
        &[&i::SWAP, &i::SWAP2],
        &[&i::SWAP_EXACT_OUT, &i::SWAP_EXACT_OUT2],
    );
}

#[test]
fn the_one_byte_pools_sides_are_judged() {
    use dad_venue_raydium_v4::program::instruction as i;
    holds(
        dad_venue_raydium_v4::MODULE.info().program,
        &[&[i::SWAP_BASE_IN], &[i::SWAP_BASE_IN_V2]],
        &[&[i::SWAP_BASE_OUT], &[i::SWAP_BASE_OUT_V2]],
    );
}

#[test]
fn the_curves_buys_and_sales_sides_are_judged() {
    use dad_venue_raydium_launchlab::program::instruction as i;
    holds(
        dad_venue_raydium_launchlab::MODULE.info().program,
        &[&i::BUY_EXACT_IN, &i::SELL_EXACT_IN],
        &[&i::BUY_EXACT_OUT, &i::SELL_EXACT_OUT],
    );
}

#[test]
fn the_first_pools_one_swap_is_judged_on_its_input() {
    holds(
        dad_venue_meteora_damm_v1::MODULE.info().program,
        &[&dad_venue_meteora_damm_v1::program::instruction::SWAP],
        &[],
    );
}

/// The decoded modules' sides, held the same way.
#[test]
fn the_decoded_modules_sides_are_judged() {
    holds(
        dad_venue_meteora_damm_v2::MODULE.info().program,
        &[&dad_venue_meteora_damm_v2::program::instruction::SWAP],
        &[],
    );
    holds(
        dad_venue_meteora_dbc::MODULE.info().program,
        &[&dad_venue_meteora_dbc::program::instruction::SWAP],
        &[],
    );
    {
        use dad_venue_pumpfun::decode::discriminator as d;
        use dad_venue_pumpfun::program::instruction as i;
        holds(
            dad_venue_pumpfun::MODULE.info().program,
            &[
                &d::BUY_EXACT_SOL_IN,
                &d::SELL,
                &i::BUY_EXACT_QUOTE_IN_V2,
                &i::SELL_V2,
                &i::BUY_EXACT_QUOTE_IN_V3,
                &i::SELL_V3,
            ],
            &[&d::BUY, &i::BUY_V2, &i::BUY_V3],
        );
    }
    {
        use dad_venue_pumpswap::program::instruction as i;
        holds(
            dad_venue_pumpswap::MODULE.info().program,
            &[
                &i::BUY_EXACT_QUOTE_IN,
                &i::SELL,
                &i::BUY_EXACT_QUOTE_IN_V2,
                &i::SELL_V2,
            ],
            &[&i::BUY, &i::BUY_V2],
        );
    }
    {
        use dad_venue_raydium_cpmm::program::instruction as i;
        holds(
            dad_venue_raydium_cpmm::MODULE.info().program,
            &[&i::SWAP_BASE_INPUT],
            &[&i::SWAP_BASE_OUTPUT],
        );
    }
}

/// **The side a swap says in a byte past its first ones**, as each
/// module's own builder writes the call: `swap2` of the two Meteora
/// programs by its mode, the swaps of Whirlpool and of Raydium's
/// concentrated pools by their flag of which amount is the input. Each
/// pins the side it was built on; a partial fill pins neither.
#[test]
fn the_swaps_that_say_their_side_in_a_byte_are_judged_on_it() {
    let said = |program: Address, data: &[u8]| {
        let modules = dad_modules::public();
        let module = modules
            .iter()
            .find(|m| m.venue().info().program == program)
            .expect("a public module");
        stated(
            &calling(program, data),
            0,
            None,
            &program,
            &module.swap_calls_of(),
        )
    };
    let x = address("sides account");
    let (sell, buy) = (Mode::ExactIn, Mode::ExactOut);
    {
        use dad_venue_meteora_damm_v2::trade::{swap2, Accounts, Amounts};
        let a = Accounts {
            pool: x,
            trader: x,
            input_token_account: x,
            output_token_account: x,
            token_a_vault: x,
            token_b_vault: x,
            token_a_mint: x,
            token_b_mint: x,
            token_a_program: x,
            token_b_program: x,
        };
        let program = dad_venue_meteora_damm_v2::MODULE.info().program;
        let ix = |amounts| swap2(&a, amounts).data;
        let exact_in = ix(Amounts::ExactIn {
            amount_in: 7,
            min_out: 5,
        });
        let exact_out = ix(Amounts::ExactOut {
            amount_out: 7,
            max_in: 9,
        });
        assert_eq!(said(program, &exact_in), (Some(sell), None), "damm v2 in");
        assert_eq!(said(program, &exact_out), (Some(buy), None), "damm v2 out");
    }
    {
        use dad_venue_meteora_dbc::trade::{swap2, Accounts, Amounts};
        let a = Accounts {
            config: x,
            pool: x,
            trader: x,
            input_token_account: x,
            output_token_account: x,
            base_vault: x,
            quote_vault: x,
            base_mint: x,
            quote_mint: x,
            base_token_program: x,
            quote_token_program: x,
            referral_token_account: None,
            instructions_sysvar: false,
        };
        let program = dad_venue_meteora_dbc::MODULE.info().program;
        let ix = |amounts| swap2(&a, amounts).data;
        let exact_in = ix(Amounts::ExactIn {
            amount_in: 7,
            min_out: 5,
        });
        let partial = ix(Amounts::PartialFill {
            amount_in: 7,
            min_out: 5,
        });
        let exact_out = ix(Amounts::ExactOut {
            amount_out: 7,
            max_in: 9,
        });
        assert_eq!(said(program, &exact_in), (Some(sell), None), "dbc in");
        assert_eq!(said(program, &partial), (Some(sell), None), "dbc partial");
        assert_eq!(said(program, &exact_out), (Some(buy), None), "dbc out");
    }
    {
        use dad_venue_orca_whirlpool::trade::{Amounts, Form};
        let program = dad_venue_orca_whirlpool::MODULE.info().program;
        for form in [Form::Swap, Form::SwapV2] {
            for a_to_b in [false, true] {
                let exact_in = Amounts::ExactIn {
                    amount_in: 7,
                    min_out: 5,
                }
                .data(form, a_to_b);
                let exact_out = Amounts::ExactOut {
                    amount_out: 7,
                    max_in: 9,
                }
                .data(form, a_to_b);
                let at = format!("whirlpool {form:?} {a_to_b}");
                assert_eq!(said(program, &exact_in), (Some(sell), None), "{at} in");
                assert_eq!(said(program, &exact_out), (Some(buy), None), "{at} out");
            }
        }
    }
    {
        use dad_venue_raydium_clmm::program::instruction as i;
        use dad_venue_raydium_clmm::trade::Amounts;
        let program = dad_venue_raydium_clmm::MODULE.info().program;
        let exact_in = Amounts::ExactIn {
            amount_in: 7,
            min_out: 5,
        }
        .data();
        let exact_out = Amounts::ExactOut {
            amount_out: 7,
            max_in: 9,
        }
        .data();
        // `swap` takes the same arguments as `swap_v2`, which is built.
        let v1 = |data: &[u8]| [&i::SWAP[..], &data[8..]].concat();
        for (data, side) in [(exact_in, sell), (exact_out, buy)] {
            assert_eq!(said(program, &data), (Some(side), None), "clmm v2");
            assert_eq!(said(program, &v1(&data)), (Some(side), None), "clmm");
        }
    }
}
