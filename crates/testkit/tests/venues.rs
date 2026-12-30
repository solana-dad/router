//! Each kit venue meets the whole contract, held by the contract's own
//! checks: what its descriptor says and its legs do (`check::descriptor`),
//! what its pools' bytes say (`check::bytes`), and its spot answer
//! (`check::spot`, and `check::spot_net` across mints that withhold). The
//! curve completes and its successor derives from its coin; the walk names
//! the arrays its price is at.

use dad_testkit::accounts::{address, frozen, token_account, Chain, Mint};
use dad_testkit::curve::{self, CurveSpec, CurveState};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::walk::{self, WalkSpec, BINS};
use dad_testkit::{
    exact_in, standing, CLOCK, JUDGED_BY_NONE, KIT_CURVE, KIT_JUDGES, KIT_VAULTS, KIT_WALK,
};
use dad_token::address::{TOKEN_2022_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::pda::count;
use dad_venue::{
    check, Accounts, Address, Candidate, Clock, Decline, Direction, Held, Info, Leg, LegReq, Mode,
    Pair, Pool, Query, Quoted, Refusal, Registry, Role, Venue, Walk,
};

const TRADER: Address = address("a trader");
const OTHER: Address = address("another wallet");
const COIN: Address = address("a coin");
const DOLLAR: Address = address("a dollar");
const POOL: Address = address("a pool");
const SOL: Address = WRAPPED_SOL_MINT;

/// Amounts of every size: an atom, amounts a pool fills, amounts small
/// against its depth, whose quotes point to its price, and more than it
/// holds.
const LADDER: [u64; 10] = [
    1,
    7,
    999,
    123_457,
    10_000_000,
    100_000_000,
    2_000_000_000,
    100_000_000_000,
    100_000_000_000_000,
    6_000_000_000_000_000_000,
];

/// A curve that has sold a fifth of what it sells.
const MID: CurveState = CurveState {
    virtual_base: 800_000_000_000_000,
    virtual_quote: 31_250_000_000,
    real_base: 600_000_000_000_000,
    real_quote: 6_250_000_000,
    fee_bps: 100,
    complete: false,
};

fn query(accounts: &dyn Accounts, input: Address, amount: u64, mode: Mode) -> Query<'_> {
    Query {
        accounts,
        clock: &CLOCK,
        input,
        amount,
        mode,
        walk: Walk::WIDEST,
    }
}

/// `pool` keeps to its descriptor on a swap of `amount` of `input`.
fn keeps(venue: &dyn Venue, pool: &dyn Pool, chain: &Chain, input: Address, amount: u64) {
    let name = venue.info().name;
    let req = exact_in(pool, chain, &CLOCK, input, amount, TRADER)
        .unwrap_or_else(|r| panic!("{name}: {amount} of {input}: {r}"));
    check::descriptor(venue, pool, &req, &OTHER, chain, &CLOCK)
        .unwrap_or_else(|e| panic!("{amount} of {input}: {e}"));
}

/// `pool`'s spot answers of `input` are one rate, never beaten, and the
/// one its quotes point to.
fn spots(pool: &dyn Pool, chain: &Chain, input: Address) -> check::SpotHeld {
    let held = check::spot(pool, &input, &LADDER, Walk::WIDEST, chain, &CLOCK)
        .unwrap_or_else(|e| panic!("{input}: {e}"));
    assert_eq!(held.answered, LADDER.len() as u32, "{input}: {held:?}");
    assert!(
        held.pointed > 0,
        "{input}: no amount told the rate: {held:?}"
    );
    held
}

fn curve(state: CurveState) -> (Chain, CurveSpec) {
    let spec = CurveSpec { coin: COIN, state };
    let mut chain = Chain::new();
    spec.put(&mut chain);
    (chain, spec)
}

fn vaults(spec: VaultsSpec) -> Chain {
    let mut chain = Chain::new();
    spec.put(&mut chain);
    chain
}

fn opened(venue: &dyn Venue, at: &Candidate, chain: &Chain) -> std::sync::Arc<dyn Pool> {
    venue
        .open(at, chain)
        .unwrap_or_else(|r| panic!("{}: {r}", venue.info().name))
}

/// A pool of a coin against a dollar, each mint of Token-2022 with a fee
/// that withholds: 1.5% up to 5,000 of the coin, 0.5% of the dollar.
fn taxed() -> (Chain, VaultsSpec, [Mint; 2]) {
    let mints = [
        Mint::spl(6).with_fee(150, 5_000_000_000),
        Mint::spl(6).with_fee(50, u64::MAX),
    ];
    let spec = VaultsSpec::new(POOL, COIN, DOLLAR, [1_000_000_000_000, 4_000_000_000_000])
        .programs(TOKEN_2022_PROGRAM, TOKEN_2022_PROGRAM);
    let mut chain = Chain::new();
    chain
        .put(COIN, mints[0].account())
        .put(DOLLAR, mints[1].account());
    spec.put(&mut chain);
    (chain, spec, mints)
}

#[test]
fn each_venue_keeps_to_its_descriptor() {
    // The curve pins a buy and pays it to anyone; a sale is pinned
    // nowhere and pays its signer's own SOL.
    let (chain, spec) = curve(MID);
    let pool = opened(&KIT_CURVE, &spec.candidate(), &chain);
    keeps(&KIT_CURVE, &*pool, &chain, SOL, 1_000_000_000);
    keeps(&KIT_CURVE, &*pool, &chain, COIN, 100_000_000_000);

    // The pool of two vaults, at any fee, and across two mints that
    // withhold.
    for fee in [0, 30, 2_500, 9_999] {
        let spec =
            VaultsSpec::new(POOL, COIN, DOLLAR, [1_000_000_000_000, 4_000_000_000_000]).fee(fee);
        let chain = vaults(spec);
        let pool = opened(&KIT_VAULTS, &spec.candidate(), &chain);
        keeps(&KIT_VAULTS, &*pool, &chain, COIN, 1_000_000);
        keeps(&KIT_VAULTS, &*pool, &chain, DOLLAR, 1_000_000);
    }
    let (chain, spec, _) = taxed();
    let pool = opened(&KIT_VAULTS, &spec.candidate(), &chain);
    keeps(&KIT_VAULTS, &*pool, &chain, COIN, 1_000_000);
    keeps(&KIT_VAULTS, &*pool, &chain, DOLLAR, 1_000_000);

    // The walk, in its active bin and across arrays.
    let spec = WalkSpec::new(POOL, COIN, DOLLAR);
    let mut chain = Chain::new();
    spec.put(&mut chain);
    let pool = opened(&KIT_WALK, &spec.candidate(), &chain);
    for amount in [1_000_000, 5 * WalkSpec::DEPTH] {
        keeps(&KIT_WALK, &*pool, &chain, COIN, amount);
        keeps(&KIT_WALK, &*pool, &chain, DOLLAR, amount);
    }
}

#[test]
fn what_a_pools_bytes_say_is_the_pool_that_opens() {
    let bytes = |venue: &dyn Venue, pool: &dyn Pool, chain: &Chain| {
        check::bytes(venue, pool, chain, &CLOCK).unwrap_or_else(|e| panic!("{e}"));
    };
    let inactive = |pool: &dyn Pool, chain: &Chain| {
        let [base, quote] = [pool.pair().base.mint, pool.pair().quote.mint];
        for input in [base, quote] {
            let quoted = pool.quote(&query(chain, input, 1_000, Mode::ExactIn));
            assert!(matches!(quoted, Err(Refusal::Inactive(_))), "{quoted:?}");
        }
    };

    for state in [
        MID,
        CurveState {
            complete: true,
            real_base: 0,
            ..MID
        },
    ] {
        let (chain, spec) = curve(state);
        let pool = opened(&KIT_CURVE, &spec.candidate(), &chain);
        bytes(&KIT_CURVE, &*pool, &chain);
        assert_eq!(
            KIT_CURVE.trading(Role::Pool, &state.bytes()),
            Some(!state.complete)
        );
        assert_eq!(KIT_CURVE.names(Role::Pool, &state.bytes()), None);
        if state.complete {
            inactive(&*pool, &chain);
        }
    }

    let spec = VaultsSpec::new(POOL, COIN, DOLLAR, [1_000_000, 1_000_000]);
    for stopped in [false, true] {
        let spec = spec.stopped(stopped);
        let chain = vaults(spec);
        let pool = opened(&KIT_VAULTS, &spec.candidate(), &chain);
        bytes(&KIT_VAULTS, &*pool, &chain);
        let named = KIT_VAULTS.names(Role::Pool, &spec.state.bytes()).unwrap();
        assert_eq!(named.mints, [COIN, DOLLAR]);
        assert_eq!(
            named.vaults,
            [Some(spec.state.base_vault), Some(spec.state.quote_vault)]
        );
        assert_eq!(
            KIT_VAULTS.trading(Role::Pool, &spec.state.bytes()),
            Some(!stopped)
        );
        if stopped {
            inactive(&*pool, &chain);
        }
    }
    // Under Token-2022, the pool reads its mints too, and none of them is
    // taken for a vault.
    let (chain, spec, _) = taxed();
    bytes(
        &KIT_VAULTS,
        &*opened(&KIT_VAULTS, &spec.candidate(), &chain),
        &chain,
    );

    let spec = WalkSpec::new(POOL, COIN, DOLLAR);
    for stopped in [false, true] {
        let spec = spec.clone().stopped(stopped);
        let mut chain = Chain::new();
        spec.put(&mut chain);
        let pool = opened(&KIT_WALK, &spec.candidate(), &chain);
        bytes(&KIT_WALK, &*pool, &chain);
        assert_eq!(
            KIT_WALK.trading(Role::Pool, &spec.state.bytes()),
            Some(!stopped)
        );
        if stopped {
            inactive(&*pool, &chain);
        }
    }
}

/// What another account says stops a pool its bytes let trade: the check
/// of its bytes holds it all the same.
#[test]
fn a_mint_paused_or_a_vault_frozen_stops_a_pool_its_bytes_let_trade() {
    let (mut chain, spec, mints) = taxed();
    let pool = opened(&KIT_VAULTS, &spec.candidate(), &chain);
    let stopped = |chain: &Chain| {
        for input in [COIN, DOLLAR] {
            for answer in [
                pool.quote(&query(chain, input, 1_000, Mode::ExactIn)).err(),
                pool.at_spot(&query(chain, input, 1_000, Mode::ExactIn))
                    .err(),
            ] {
                assert!(matches!(answer, Some(Refusal::Inactive(_))), "{answer:?}");
            }
        }
        check::bytes(&KIT_VAULTS, &*pool, chain, &CLOCK).unwrap();
    };
    chain.put(COIN, mints[0].pausable(true).account());
    stopped(&chain);
    chain.put(COIN, mints[0].pausable(false).account());
    assert!(pool
        .quote(&query(&chain, COIN, 1_000_000, Mode::ExactIn))
        .is_ok());
    let vault = token_account(&DOLLAR, &POOL, 4_000_000_000_000, &TOKEN_2022_PROGRAM);
    chain.put(spec.state.quote_vault, frozen(vault));
    stopped(&chain);
}

#[test]
fn each_venue_answers_its_spot_rate() {
    let (chain, spec) = curve(MID);
    let pool = opened(&KIT_CURVE, &spec.candidate(), &chain);
    spots(&*pool, &chain, SOL);
    spots(&*pool, &chain, COIN);

    for fee in [0, 30, 2_500] {
        let spec =
            VaultsSpec::new(POOL, COIN, DOLLAR, [1_000_000_000_000, 4_000_000_000_000]).fee(fee);
        let chain = vaults(spec);
        let pool = opened(&KIT_VAULTS, &spec.candidate(), &chain);
        spots(&*pool, &chain, COIN);
        spots(&*pool, &chain, DOLLAR);
    }

    let spec = WalkSpec::new(POOL, COIN, DOLLAR);
    let mut chain = Chain::new();
    spec.put(&mut chain);
    let pool = opened(&KIT_WALK, &spec.candidate(), &chain);
    spots(&*pool, &chain, COIN);
    spots(&*pool, &chain, DOLLAR);
}

/// **Each spot answer is its venue's rate, rounded the contract's way**:
/// up as an input, down as an output, worked here from the pool's own
/// numbers. `check::spot` cannot hold the rounding: a rate an atom under
/// at every amount is the exact rounding of another rate a hair under it.
#[test]
fn each_spot_answer_is_its_rate_rounded_the_contracts_way() {
    /// `(n, d)`: the rate of `input`, out over in, the fee taken.
    fn holds(pool: &dyn Pool, chain: &Chain, input: Address, (n, d): (u128, u128)) {
        for amount in [1, 7, 999, 123_457, 10_000_000, 2_000_000_000u64] {
            let a = u128::from(amount);
            let worth = pool.at_spot(&query(chain, input, amount, Mode::ExactIn));
            let cost = pool.at_spot(&query(chain, input, amount, Mode::ExactOut));
            assert_eq!(
                worth,
                Ok((a * n).div_ceil(d) as u64),
                "{input}: {amount} in"
            );
            assert_eq!(cost, Ok((a * d / n) as u64), "{input}: {amount} out");
        }
    }
    let kept = |bps: u16| u128::from(10_000 - bps);
    let whole = 10_000u128;

    // MID's buy is priced at a whole number of atoms a lamport, where up
    // and down are one: ODD's rates are no whole number.
    for state in [MID, ODD] {
        let (chain, spec) = curve(state);
        let pool = opened(&KIT_CURVE, &spec.candidate(), &chain);
        let (vb, vq) = (
            u128::from(state.virtual_base),
            u128::from(state.virtual_quote),
        );
        holds(&*pool, &chain, SOL, (vb * kept(state.fee_bps), vq * whole));
        holds(&*pool, &chain, COIN, (vq * kept(state.fee_bps), vb * whole));
    }

    let [x, y] = [1_000_000_000_000u64, 4_000_000_000_000];
    let spec = VaultsSpec::new(POOL, COIN, DOLLAR, [x, y]).fee(30);
    let chain = vaults(spec);
    let pool = opened(&KIT_VAULTS, &spec.candidate(), &chain);
    let (x, y) = (u128::from(x), u128::from(y));
    holds(&*pool, &chain, COIN, (y * kept(30), x * whole));
    holds(&*pool, &chain, DOLLAR, (x * kept(30), y * whole));

    let spec = WalkSpec::new(POOL, COIN, DOLLAR);
    let mut chain = Chain::new();
    spec.put(&mut chain);
    let pool = opened(&KIT_WALK, &spec.candidate(), &chain);
    // The active bin holds both: a buy and a sale are priced at it.
    let price = u128::from(spec.state.price_of(WalkSpec::ACTIVE).unwrap());
    let (one, fee) = (u128::from(walk::ONE), spec.state.fee_bps);
    holds(&*pool, &chain, DOLLAR, (one * kept(fee), price * whole));
    holds(&*pool, &chain, COIN, (price * kept(fee), one * whole));
}

/// Across two mints that withhold, the answer is one rate between the
/// amounts the pool itself moves: what each mint leaves of a transfer.
#[test]
fn across_mints_that_withhold_the_spot_answer_is_one_rate_between_what_the_pool_moves() {
    let (chain, spec, mints) = taxed();
    let pool = opened(&KIT_VAULTS, &spec.candidate(), &chain);
    for (input, [gives, receives]) in [(COIN, mints), (DOLLAR, [mints[1], mints[0]])] {
        let left_in = |sent: u64| gives.kept(sent, CLOCK.epoch);
        let left_out = |sent: u64| receives.kept(sent, CLOCK.epoch);
        let kept = check::Kept {
            input: &left_in,
            output: &left_out,
        };
        let held = check::spot_net(
            &*pool,
            &input,
            &LADDER,
            Walk::WIDEST,
            &chain,
            &CLOCK,
            Some(&kept),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(held.answered, LADDER.len() as u32, "{held:?}");
        assert!(held.pointed > 0, "{held:?}");
    }
}

#[test]
fn the_curve_completes_and_its_successor_derives_from_its_coin() {
    let near = CurveState {
        real_base: 1_000_000,
        ..MID
    };
    let (mut chain, spec) = curve(near);
    // Found from its coin, and from its coin only: its account does not
    // name it.
    assert_eq!(KIT_CURVE.derive(&COIN), vec![spec.candidate()]);
    assert!(matches!(
        KIT_CURVE.open(&Candidate::account(spec.key()), &chain),
        Err(Refusal::Unsupported(_))
    ));
    let pool = opened(&KIT_CURVE, &spec.candidate(), &chain);

    // No buy takes more than it has left; the one that takes all of it
    // completes it.
    for (amount, mode) in [
        (1_000_001, Mode::ExactOut),
        (100_000_000_000, Mode::ExactIn),
    ] {
        let asked = query(&chain, SOL, amount, mode);
        assert_eq!(pool.quote(&asked), Err(Refusal::NoDepth), "{amount}");
    }
    let last = query(&chain, SOL, 1_000_000, Mode::ExactOut);
    let (quoted, after) = pool.quote_after(&last).unwrap().unwrap();
    let swapped = near
        .swap(Direction::Buy, 1_000_000, Mode::ExactOut)
        .unwrap();
    assert_eq!(quoted.amount, swapped.amount);
    assert_eq!(pool.quote(&last), Ok(quoted));
    assert!(swapped.after.complete && swapped.after.real_base == 0);
    for input in [SOL, COIN] {
        let asked = query(&chain, input, 1_000, Mode::ExactIn);
        assert!(matches!(after.quote(&asked), Err(Refusal::Inactive(_))));
        assert!(matches!(after.at_spot(&asked), Err(Refusal::Inactive(_))));
    }

    // Its account at that state says it stopped, and the curve opened
    // again from it is the curve the swap left.
    let complete = CurveSpec {
        state: swapped.after,
        ..spec
    };
    complete.put(&mut chain);
    assert_eq!(
        KIT_CURVE.trading(Role::Pool, &swapped.after.bytes()),
        Some(false)
    );
    let reopened = pool.reopen(&chain).unwrap().unwrap();
    check::bytes(&KIT_CURVE, &*reopened, &chain, &CLOCK).unwrap();
    let asked = query(&chain, SOL, 1_000, Mode::ExactIn);
    assert_eq!(reopened.quote(&asked), after.quote(&asked));

    // Its successor is the coin's pool against SOL, which the venue it
    // moves to derives from the same coin.
    let successor = curve::successor_of(&COIN).unwrap();
    assert!(KIT_VAULTS
        .derive(&COIN)
        .contains(&Candidate::of_mint(successor, COIN)));
    let next = VaultsSpec::canonical(COIN, [200_000_000_000_000, swapped.after.real_quote]);
    assert_eq!(next.key, successor);
    next.put(&mut chain);
    let pool = opened(&KIT_VAULTS, &Candidate::of_mint(successor, COIN), &chain);
    assert_eq!(pool.pair().base.mint, COIN);
    assert_eq!(pool.pair().quote.mint, SOL);
    check::bytes(&KIT_VAULTS, &*pool, &chain, &CLOCK).unwrap();
    keeps(&KIT_VAULTS, &*pool, &chain, SOL, 1_000_000_000);
    keeps(&KIT_VAULTS, &*pool, &chain, COIN, 1_000_000_000);
}

#[test]
fn a_walk_names_the_arrays_its_price_is_at() {
    let spec = WalkSpec::new(POOL, COIN, DOLLAR);
    let mut chain = Chain::new();
    spec.put(&mut chain);
    let pool = opened(&KIT_WALK, &spec.candidate(), &chain);
    let array = |index| walk::array_of(&POOL, index).unwrap();
    assert_eq!(WalkSpec::ACTIVE / BINS, 2);

    // A buy walks up from the active array, a sale down, as far as the
    // caller's walk lets it.
    assert_eq!(
        pool.reads(&DOLLAR, Walk::WIDEST, &chain),
        [array(2), array(3), array(4)]
    );
    assert_eq!(
        pool.reads(&COIN, Walk::WIDEST, &chain),
        [array(2), array(1), array(0)]
    );
    assert_eq!(pool.reads(&DOLLAR, Walk(1), &chain), [array(2)]);
    assert_eq!(pool.reads(&DOLLAR, Walk(0), &chain), []);

    // Every array names its pool; the pool's account is no array.
    for index in 0..5 {
        let Held::Present(account) = chain.get(&array(index)) else {
            panic!("array {index} is not held");
        };
        assert_eq!(KIT_WALK.pool_of(Role::Array, &account.data), Some(POOL));
        assert_eq!(KIT_WALK.pool_of(Role::Pool, &account.data), None);
    }
    assert_eq!(KIT_WALK.pool_of(Role::Array, &spec.state.bytes()), None);

    // A buy past the active array is priced only where the walk names the
    // next one, and says how many bins it stepped through.
    fn asked(chain: &Chain, walk: Walk) -> Query<'_> {
        Query {
            walk,
            ..query(chain, DOLLAR, 5 * WalkSpec::DEPTH, Mode::ExactIn)
        }
    }
    assert_eq!(pool.quote(&asked(&chain, Walk(1))), Err(Refusal::NoDepth));
    let quoted = pool.quote(&asked(&chain, Walk::WIDEST)).unwrap();
    let turns = quoted.walk_steps.unwrap();
    assert!(turns > (BINS - WalkSpec::ACTIVE % BINS) as u16, "{turns}");

    // An array the caller does not hold is named; one not on chain ends
    // the walk. The spot rate is the active bin's either way.
    let spot = pool.at_spot(&query(&chain, DOLLAR, 1_000, Mode::ExactIn));
    let mut without = chain.clone();
    without.forget(&array(3));
    assert_eq!(
        pool.quote(&asked(&without, Walk::WIDEST)),
        Err(Refusal::NotHeld(array(3)))
    );
    assert_eq!(
        pool.at_spot(&query(&without, DOLLAR, 1_000, Mode::ExactIn)),
        spot
    );
    without.gone(array(3));
    assert_eq!(
        pool.quote(&asked(&without, Walk::WIDEST)),
        Err(Refusal::NoDepth)
    );

    // Opened again at a price in the same array, the pool derives nothing
    // and names the same arrays; in another array, the arrays it names
    // move with it.
    spec.clone().active(22).put(&mut chain);
    let before = count::derived();
    let moved = pool.reopen(&chain).unwrap().unwrap();
    assert_eq!(count::derived(), before);
    assert_eq!(
        moved.reads(&DOLLAR, Walk::WIDEST, &chain),
        pool.reads(&DOLLAR, Walk::WIDEST, &chain)
    );
    spec.clone().active(28).put(&mut chain);
    let far = pool.reopen(&chain).unwrap().unwrap();
    assert_eq!(
        far.reads(&DOLLAR, Walk::WIDEST, &chain),
        [array(3), array(4), array(5)]
    );
}

/// A quote and a spot answer of a pool that is followed derive no
/// address, on every venue.
#[test]
fn a_quote_derives_no_address() {
    let (curve_chain, spec) = curve(MID);
    let curve_pool = opened(&KIT_CURVE, &spec.candidate(), &curve_chain);
    let vaults_spec = VaultsSpec::new(POOL, COIN, DOLLAR, [1_000_000_000, 1_000_000_000]);
    let vaults_chain = vaults(vaults_spec);
    let vaults_pool = opened(&KIT_VAULTS, &vaults_spec.candidate(), &vaults_chain);
    let walk_spec = WalkSpec::new(POOL, COIN, DOLLAR);
    let mut walk_chain = Chain::new();
    walk_spec.put(&mut walk_chain);
    let walk_pool = opened(&KIT_WALK, &walk_spec.candidate(), &walk_chain);
    for (pool, chain) in [
        (&curve_pool, &curve_chain),
        (&vaults_pool, &vaults_chain),
        (&walk_pool, &walk_chain),
    ] {
        let [base, quote] = [pool.pair().base.mint, pool.pair().quote.mint];
        let before = count::derived();
        for input in [base, quote] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let asked = query(chain, input, 1_000_000, mode);
                let _ = pool.quote(&asked);
                pool.at_spot(&asked).unwrap();
                pool.reads(&input, Walk::WIDEST, chain);
            }
        }
        assert_eq!(count::derived(), before, "{}", pool.info().name);
    }
}

/// A pool that wraps one of [`KIT_JUDGES`]'.
struct Wraps {
    pool: std::sync::Arc<dyn Pool>,
    shape: Passed,
}

/// What a wrapper says of the leg a search measures.
#[derive(Clone, Copy, PartialEq)]
enum Passed {
    /// The inner pool's.
    On,
    /// Nothing: the default.
    Forgotten,
    /// The inner pool's, less compute than it burns.
    Short,
}

impl Pool for Wraps {
    fn info(&self) -> &'static Info {
        self.pool.info()
    }
    fn key(&self) -> Address {
        self.pool.key()
    }
    fn pair(&self) -> Pair {
        self.pool.pair()
    }
    fn quotes_exact_out(&self, input: &Address) -> bool {
        self.pool.quotes_exact_out(input)
    }
    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        self.pool.reads(input, walk, accounts)
    }
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        self.pool.quote(q)
    }
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.pool.at_spot(q)
    }
    fn trader_needs(&self, trader: &Address) -> Vec<Address> {
        self.pool.trader_needs(trader)
    }
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        self.pool.leg(req, accounts, clock)
    }
    fn leg_shape(
        &self,
        req: &LegReq,
        accounts: &dyn Accounts,
        clock: &Clock,
    ) -> Result<Leg, Decline> {
        if self.shape == Passed::Forgotten {
            return self.leg(req, accounts, clock);
        }
        let mut leg = self.pool.leg_shape(req, accounts, clock)?;
        if self.shape == Passed::Short {
            leg.compute_units -= 1;
        }
        Ok(leg)
    }
}

/// **A venue that judges a wallet is measured without judging it**: the
/// leg a search measures is the leg of a wallet the venue serves, its
/// account held or not; and the contract's check says so of a pool that
/// builds unjudged, of a wrapper that does not pass that leg on, and of one
/// that measures it short.
#[test]
fn a_wallet_not_judged_is_measured_and_not_built_for() {
    let spec = VaultsSpec::new(POOL, COIN, DOLLAR, [1_000_000_000_007, 4_000_000_000_003]);
    let blind = vaults(spec);
    let mut read = blind.clone();
    for wallet in [TRADER, JUDGED_BY_NONE] {
        read.gone(standing(&wallet));
    }
    let pool = opened(&KIT_JUDGES, &spec.candidate(), &read);
    let held = |pool: &dyn Pool, trader| {
        let req = exact_in(pool, &read, &CLOCK, COIN, 1_000_000, trader).unwrap();
        check::descriptor(&KIT_JUDGES, pool, &req, &OTHER, &read, &CLOCK)
    };
    for input in [COIN, DOLLAR] {
        keeps(&KIT_JUDGES, &*pool, &read, input, 1_000_000);
        let req = exact_in(&*pool, &read, &CLOCK, input, 1_000_000, TRADER).unwrap();
        let own = pool.leg(&req, &read, &CLOCK).unwrap();
        for chain in [&read, &blind] {
            assert_eq!(pool.leg_shape(&req, chain, &CLOCK).unwrap(), own);
        }
        let unread = pool.leg(&req, &blind, &CLOCK).unwrap_err();
        assert_eq!(unread, Decline::NotHeld(standing(&TRADER)));
    }
    let wraps = |shape| Wraps {
        pool: pool.clone(),
        shape,
    };
    held(&wraps(Passed::On), TRADER).unwrap();
    for (shape, says) in [
        (Passed::Forgotten, "no route through the pool can be quoted"),
        (Passed::Short, "compute units"),
    ] {
        let said = held(&wraps(shape), TRADER).unwrap_err();
        assert!(said.contains(says), "{said}");
    }
    let honest = opened(&KIT_VAULTS, &spec.candidate(), &read);
    let said = held(&*honest, JUDGED_BY_NONE).unwrap_err();
    assert!(said.contains("this one is built"), "{said}");
}

#[test]
fn a_registry_takes_the_kit_and_refuses_a_twin_beside_its_venue() {
    static TWIN: dad_testkit::KitVaults = dad_testkit::KitVaults::twin(dad_testkit::Wrong::NoNames);
    let kit: [&'static dyn Venue; 3] = [&KIT_CURVE, &KIT_VAULTS, &KIT_WALK];
    let registry = Registry::new(kit).unwrap();
    assert_eq!(registry.len(), 3);
    for venue in kit {
        let id = venue.info().id;
        assert!(!id.is_private() && id.0 > 12 && id.0 <= 255, "{id}");
    }
    assert!(Registry::new([&KIT_VAULTS as &'static dyn Venue, &TWIN]).is_err());
    // A twin stands where its venue stands: alone, it registers.
    assert!(Registry::new([&TWIN as &'static dyn Venue]).is_ok());
}

/// Every kind of pool the kit has, as these tests open it: the curve
/// whose rates are no whole number, the pool of vaults at two fees and
/// across two mints that withhold, the walk.
fn every_pool() -> Vec<(&'static dyn Venue, Chain, Candidate)> {
    let mut pools: Vec<(&'static dyn Venue, Chain, Candidate)> = Vec::new();
    let (chain, spec) = curve(ODD);
    pools.push((&KIT_CURVE, chain, spec.candidate()));
    for fee in [0, 2_500] {
        let spec =
            VaultsSpec::new(POOL, COIN, DOLLAR, [1_000_000_000_007, 4_000_000_000_003]).fee(fee);
        pools.push((&KIT_VAULTS, vaults(spec), spec.candidate()));
    }
    let (chain, spec, _) = taxed();
    pools.push((&KIT_VAULTS, chain, spec.candidate()));
    let spec = WalkSpec::new(POOL, COIN, DOLLAR);
    let mut chain = Chain::new();
    spec.put(&mut chain);
    pools.push((&KIT_WALK, chain, spec.candidate()));
    pools
}

/// A curve whose rates are no whole number of atoms: rounded up and down,
/// its answers differ.
const ODD: CurveState = CurveState {
    virtual_base: 799_999_999_999_993,
    virtual_quote: 31_250_000_011,
    fee_bps: 37,
    ..MID
};

fn walked(
    accounts: &dyn Accounts,
    input: Address,
    amount: u64,
    mode: Mode,
    walk: Walk,
) -> Query<'_> {
    Query {
        walk,
        ..query(accounts, input, amount, mode)
    }
}

/// **What the kit's pools work out is what they read**
/// ([`check::worked_out`]): the vaults' balances and the taxed mints, the
/// walk's arrays. The curve reads no account.
#[test]
fn a_pool_worked_out_answers_as_read_and_reads_nothing() {
    for (venue, chain, at) in every_pool() {
        let pool = opened(venue, &at, &chain);
        let held =
            check::worked_out(&*pool, &LADDER, &chain, &CLOCK).unwrap_or_else(|e| panic!("{e}"));
        assert!(held.priced > 0, "{}: {held:?}", venue.info().name);
    }
}

/// **What a quote reads is what `reads` names**: on a chain that holds the
/// pool and the accounts its `reads` lists, and nothing else, every quote,
/// spot answer and leg of that input and walk is what it is on the whole
/// chain. The caller that holds what `reads` names holds what a quote
/// needs: a store follows exactly those.
#[test]
fn a_quote_reads_what_reads_names_and_nothing_else() {
    let mut asked = 0;
    for (venue, chain, at) in every_pool() {
        let pool = opened(venue, &at, &chain);
        let name = venue.info().name;
        let pair = pool.pair();
        for input in [pair.base.mint, pair.quote.mint] {
            for walk in [Walk(1), Walk::WIDEST] {
                let mut only = Chain::new();
                for key in std::iter::once(at.pool).chain(pool.reads(&input, walk, &chain)) {
                    match chain.get(&key) {
                        Held::Present(account) => only.put(key, account),
                        Held::Absent => only.gone(key),
                        Held::NotHeld => &mut only,
                    };
                }
                for amount in [1_000, 1_000_000, 5 * WalkSpec::DEPTH] {
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        let (less, all) = (
                            walked(&only, input, amount, mode, walk),
                            walked(&chain, input, amount, mode, walk),
                        );
                        let why = format!("{name}: {amount} of {input}, {mode:?}, {walk:?}");
                        assert_eq!(pool.quote(&less), pool.quote(&all), "{why}");
                        assert_eq!(pool.at_spot(&less), pool.at_spot(&all), "{why}");
                        asked += 1;
                    }
                }
                let req = exact_in(&*pool, &chain, &CLOCK, input, 1_000_000, TRADER).unwrap();
                let req = LegReq { walk, ..req };
                assert_eq!(
                    pool.leg(&req, &only, &CLOCK),
                    pool.leg(&req, &chain, &CLOCK),
                    "{name}: a leg of {input}, {walk:?}"
                );
            }
        }
    }
    assert_eq!(asked, 5 * 2 * 2 * 3 * 2);
}

/// **A pinned swap takes the least an exact-in swap reaches it with**: what
/// a quote pinning an output takes buys that output exact in, and an atom
/// less does not. One program, two instructions, one price.
#[test]
fn a_pinned_swap_is_the_least_exact_in_that_reaches_it() {
    let outs = [
        1,
        2,
        3,
        7,
        999,
        1_000,
        12_345,
        1_000_000,
        123_456_789,
        10_000_000_000,
    ];
    let mut held = 0;
    for (venue, chain, at) in every_pool() {
        let pool = opened(venue, &at, &chain);
        let name = venue.info().name;
        let pair = pool.pair();
        for input in [pair.base.mint, pair.quote.mint] {
            if !pool.quotes_exact_out(&input) {
                continue;
            }
            // A coin atom is worth little of a curve's SOL: its buys are
            // asked in thousands too.
            for out in outs.iter().flat_map(|out| [*out, out * 1_000]) {
                let Ok(pinned) = pool.quote(&query(&chain, input, out, Mode::ExactOut)) else {
                    continue;
                };
                let paid = pinned.amount;
                let pays = |amount| {
                    pool.quote(&query(&chain, input, amount, Mode::ExactIn))
                        .map(|quoted| quoted.amount)
                };
                let why = format!("{name}: {out} pinned for {paid} of {input}");
                assert!(
                    matches!(pays(paid), Ok(got) if got >= out),
                    "{why}: {:?}",
                    pays(paid)
                );
                assert!(
                    !matches!(pays(paid - 1), Ok(got) if got >= out),
                    "{why}, and an atom less pays {:?}",
                    pays(paid - 1)
                );
                held += 1;
            }
        }
    }
    assert!(held >= 60, "{held}");
}

/// **A walk's spot rate is the first bin with liquidity that way**: where
/// the active bin holds nothing of what a swap takes, the next bin that
/// does prices it, and the other way is priced at the active bin still.
#[test]
fn a_walk_whose_active_bin_is_empty_that_way_is_priced_at_the_next() {
    let one = u128::from(walk::ONE);
    let kept = 10_000 - 25u128;
    let a = 10_000_000u64;
    // What `a` of the quote buys at bin `bin`'s price, and what `a` of the
    // base sells for there, the fee taken.
    let buys = |spec: &WalkSpec, bin| {
        let price = u128::from(spec.state.price_of(bin).unwrap());
        (u128::from(a) * one * kept).div_ceil(price * 10_000) as u64
    };
    let sells = |spec: &WalkSpec, bin| {
        let price = u128::from(spec.state.price_of(bin).unwrap());
        (u128::from(a) * price * kept).div_ceil(one * 10_000) as u64
    };
    let empty = |base, quote| {
        WalkSpec::new(POOL, COIN, DOLLAR).bin(WalkSpec::ACTIVE, walk::Bin { base, quote })
    };
    for (spec, bought_at, sold_at) in [
        // No base at the active bin: a buy is priced a bin up.
        (
            empty(0, WalkSpec::DEPTH),
            WalkSpec::ACTIVE + 1,
            WalkSpec::ACTIVE,
        ),
        // No quote there: a sale is priced a bin down.
        (
            empty(WalkSpec::DEPTH, 0),
            WalkSpec::ACTIVE,
            WalkSpec::ACTIVE - 1,
        ),
    ] {
        let mut chain = Chain::new();
        spec.put(&mut chain);
        let pool = opened(&KIT_WALK, &spec.candidate(), &chain);
        spots(&*pool, &chain, DOLLAR);
        spots(&*pool, &chain, COIN);
        let worth = |input| pool.at_spot(&query(&chain, input, a, Mode::ExactIn));
        assert_eq!(worth(DOLLAR), Ok(buys(&spec, bought_at)));
        assert_eq!(worth(COIN), Ok(sells(&spec, sold_at)));
    }
}

/// **A curve that has taken no SOL has no rate for a sale**: every sale's
/// spot answer is `no_depth`, as every sale's quote is, and a buy is
/// priced.
#[test]
fn a_curve_at_launch_has_no_rate_for_a_sale() {
    let spec = CurveSpec::new(COIN);
    assert_eq!(spec.state.real_quote, 0);
    let mut chain = Chain::new();
    spec.put(&mut chain);
    let pool = opened(&KIT_CURVE, &spec.candidate(), &chain);
    let held = check::spot(&*pool, &COIN, &LADDER, Walk::WIDEST, &chain, &CLOCK)
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(held.refused, LADDER.len() as u32, "{held:?}");
    for amount in LADDER {
        let asked = query(&chain, COIN, amount, Mode::ExactIn);
        assert_eq!(pool.at_spot(&asked), Err(Refusal::NoDepth), "{amount}");
        assert_eq!(pool.quote(&asked), Err(Refusal::NoDepth), "{amount}");
    }
    spots(&*pool, &chain, SOL);
}

fn word(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(data.get(at..at + 8)?.try_into().ok()?))
}

/// **A leg writes the request's amounts where its venue's row says**: an
/// exact-in leg is an instruction one rule of the row takes, its minimum
/// at the rule's place and its input where the leg says; a pinned leg is
/// no rule's, its output where the input goes and its ceiling where the
/// minimum goes. A walk's leg names the arrays of its request's walk and
/// no other.
#[test]
fn a_leg_writes_the_requests_amounts_where_its_row_says() {
    let mut legs = 0;
    for (venue, chain, at) in every_pool() {
        let pool = opened(venue, &at, &chain);
        let (name, row) = (venue.info().name, venue.row());
        let pair = pool.pair();
        for input in [pair.base.mint, pair.quote.mint] {
            let req = exact_in(&*pool, &chain, &CLOCK, input, 1_000_000, TRADER).unwrap();
            assert!(req.min_out() < req.amount_out, "{name}: a slippage to see");
            let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
            let data = &leg.swap.data;
            let rule = row
                .rules
                .iter()
                .find(|rule| {
                    let disc = &rule.disc[..usize::from(rule.disc_len)];
                    data.starts_with(disc) && usize::from(rule.data_len) == data.len()
                })
                .unwrap_or_else(|| panic!("{name}: no rule of the row takes the leg"));
            let min_at = usize::from(rule.min_off);
            assert_eq!(
                word(data, min_at),
                Some(req.min_out()),
                "{name}: the minimum"
            );
            let amount_at = usize::from(leg.amount_in_at.unwrap());
            assert_eq!(
                word(data, amount_at),
                Some(req.amount_in),
                "{name}: the input"
            );
            legs += 1;

            if venue.info().pins(&pair, &input) {
                let out = req.amount_out / 2;
                let pinned = pool
                    .quote(&query(&chain, input, out, Mode::ExactOut))
                    .unwrap();
                let req = LegReq {
                    mode: Mode::ExactOut,
                    amount_in: pinned.amount,
                    amount_out: out,
                    ..req
                };
                let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
                let data = &leg.swap.data;
                assert_eq!(leg.amount_in_at, None);
                assert!(
                    !row.rules
                        .iter()
                        .any(|rule| data.starts_with(&rule.disc[..usize::from(rule.disc_len)])),
                    "{name}: a pinned leg's ceiling is no minimum"
                );
                assert_eq!(word(data, amount_at), Some(out), "{name}: the output");
                assert_eq!(
                    word(data, min_at),
                    Some(req.max_in()),
                    "{name}: the ceiling"
                );
                legs += 1;
            }

            if venue.info().kind == dad_venue::Kind::Walk {
                let arrays: Vec<Address> = (0..8)
                    .map(|index| walk::array_of(&at.pool, index).unwrap())
                    .collect();
                for walk in [Walk(0), Walk(1), Walk(2), Walk::WIDEST] {
                    let leg = pool.leg(&LegReq { walk, ..req }, &chain, &CLOCK).unwrap();
                    let named: Vec<Address> = leg
                        .swap
                        .accounts
                        .iter()
                        .map(|meta| meta.pubkey)
                        .filter(|key| arrays.contains(key))
                        .collect();
                    assert_eq!(named, pool.reads(&input, walk, &chain), "{name}: {walk:?}");
                    legs += 1;
                }
            }
        }
    }
    // Five pools, two ways each; the curve pins a buy, the pools of vaults
    // pin both ways; the walk at four walks each way.
    assert_eq!(legs, 10 + 1 + 6 + 8);
}

/// **The curve's model refuses a state it does not price**, as `open`
/// does: a fee of the whole or more, a reserve of nothing. No swap of it
/// panics.
#[test]
fn the_curve_model_refuses_a_state_it_does_not_price() {
    let states = [
        CurveState {
            fee_bps: 10_000,
            ..MID
        },
        CurveState {
            fee_bps: 20_000,
            ..MID
        },
        CurveState {
            fee_bps: u16::MAX,
            ..MID
        },
        CurveState {
            virtual_base: 0,
            ..MID
        },
        CurveState {
            virtual_quote: 0,
            ..MID
        },
    ];
    for state in states {
        for direction in [Direction::Buy, Direction::Sell] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let swapped = state.swap(direction, 1_000, mode);
                assert!(
                    matches!(swapped, Err(Refusal::Degenerate(_))),
                    "{state:?}, {direction:?}, {mode:?}: {swapped:?}"
                );
            }
        }
        let (chain, spec) = curve(state);
        assert!(matches!(
            KIT_CURVE.open(&spec.candidate(), &chain),
            Err(Refusal::Degenerate(_))
        ));
    }
}
