//! The contract, met by a module small enough to read in one sitting.
//!
//! `Example` is not a protocol: it is a constant-product pool over two
//! balances, written to show that the contract can be met from outside the
//! crate. What these tests hold is the crate's own: how an account is
//! opened and refused, the one check that ties a descriptor to what a pool
//! does ([`dad_venue::check::descriptor`]), and what a registry accepts.

use std::collections::HashMap;
use std::sync::Arc;

use dad_venue::row::{CAP_EXACT_OUT_PINNED, MODE_NONE};
use dad_venue::{
    check, Account, AccountMeta, Accounts, Address, Candidate, Clock, Decline, FloorRule, Held,
    Image, Info, Instruction, Inverse, Kind, Leg, LegReq, Mode, Named, Pair, PinsOutput, Pool,
    Query, Quoted, Refusal, Registry, RegistryError, Role, Row, RowError, Scan, Side, SignerBound,
    TokenAccount, Venue, VenueId, Walk, Watch, Worked,
};

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const TOKEN_PROGRAM: Address = key(200);
/// A fee program two venues of the toy both read a config of.
const FEE_PROGRAM: Address = key(201);
const POOL_TAG: u8 = 1;
const POOL_LEN: usize = 130;
/// The bits of the pool's last byte: its quote is native SOL; its
/// account stops it.
const NATIVE_QUOTE: u8 = 1;
const STOPPED: u8 = 2;
/// Where a token account keeps its mint and its amount.
const TOKEN_ACCOUNT_LEN: usize = 165;
const AMOUNT_AT: usize = 64;
const SWAP_EXACT_IN: u8 = 0;
const SWAP_EXACT_OUT: u8 = 1;

/// The token account of `owner` for `mint`, as this toy derives it.
fn token_account(owner: &Address, mint: &Address) -> Address {
    let mut out = [0u8; 32];
    for (o, (a, b)) in out
        .iter_mut()
        .zip(owner.to_bytes().iter().zip(mint.to_bytes().iter()))
    {
        *o = a ^ b.rotate_left(3);
    }
    Address::new_from_array(out)
}

const BUY_ONLY: PinsOutput = PinsOutput {
    buy: true,
    sell: false,
};

/// A descriptor of the toy: everything a test does not vary.
const fn info(id: u16, name: &'static str, program: Address) -> Info {
    Info {
        id: VenueId(id),
        name,
        label: name,
        aliases: &[],
        program,
        image: Image::Account(4_096),
        also_loads: &[],
        kind: Kind::Vaults,
        inverse: Inverse::Closed,
        pins_output: BUY_ONLY,
        signer_bound_output: SignerBound::NEITHER,
        watch: &[],
        proved: &[],
        words: dad_venue::Words::OF_ITS_KIND,
    }
}

static EXAMPLE_WATCH: [Watch; 2] = [
    Watch {
        owner: key(9),
        role: Role::Pool,
        prefix: &[POOL_TAG],
        len: Some(POOL_LEN),
    },
    Watch {
        owner: FEE_PROGRAM,
        role: Role::Config,
        prefix: &[7],
        len: None,
    },
];
static BOUND_WATCH: [Watch; 2] = [
    Watch {
        owner: key(10),
        role: Role::Pool,
        prefix: &[POOL_TAG],
        len: Some(POOL_LEN),
    },
    Watch {
        owner: FEE_PROGRAM,
        role: Role::Config,
        prefix: &[7],
        len: None,
    },
];
static SELLER_BOUND_WATCH: [Watch; 1] = [Watch {
    owner: key(11),
    role: Role::Pool,
    prefix: &[POOL_TAG],
    len: Some(POOL_LEN),
}];

/// The module: pins its output on the buy alone, pays any wallet.
static EXAMPLE_INFO: Info = Info {
    aliases: &["ex-amm"],
    also_loads: &[(FEE_PROGRAM, Image::Upgradeable(50_000))],
    watch: &EXAMPLE_WATCH,
    ..info(128, "Example", key(9))
};
static EXAMPLE: Example = Example(&EXAMPLE_INFO);

/// The same module on a program that pays only the wallet that signs.
static BOUND_INFO: Info = Info {
    signer_bound_output: SignerBound::BOTH,
    also_loads: &[(FEE_PROGRAM, Image::Upgradeable(50_000))],
    watch: &BOUND_WATCH,
    ..info(129, "Bound", key(10))
};
static BOUND: Example = Example(&BOUND_INFO);

/// The same module on a program that pays a buy's tokens to anyone and a
/// sale's proceeds only to the wallet that signs.
static SELLER_BOUND_INFO: Info = Info {
    signer_bound_output: SignerBound {
        buy: false,
        sell: true,
    },
    watch: &SELLER_BOUND_WATCH,
    ..info(130, "SellerBound", key(11))
};
static SELLER_BOUND: Example = Example(&SELLER_BOUND_INFO);

/// Where the minimum output of the exact-in instruction is a real minimum.
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 1,
    disc: [SWAP_EXACT_IN, 0, 0, 0, 0, 0, 0, 0],
    data_len: 17,
    mode_off: MODE_NONE,
    mode_val: 0,
    zero_off: 0,
    zero_len: 0,
    min_off: 9,
}];

struct Example(&'static Info);

/// The address at field `n` of a pool's bytes, if they are a pool's.
fn pool_field(d: &[u8], n: usize) -> Option<Address> {
    if d.len() != POOL_LEN || d.first() != Some(&POOL_TAG) {
        return None;
    }
    d.get(1 + 32 * n..33 + 32 * n)
        .and_then(|b| Address::try_from(b).ok())
}

impl Venue for Example {
    fn info(&self) -> &'static Info {
        self.0
    }

    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let field = |n| pool_field(data, n).filter(|_| role == Role::Pool);
        Some(Named {
            mints: [field(0)?, field(1)?],
            vaults: [field(2), field(3)],
        })
    }

    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        pool_field(data, 0).filter(|_| role == Role::Pool)?;
        data.get(129).map(|flags| flags & STOPPED == 0)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [1, 33]
            .map(|at| Scan {
                program: self.0.program,
                len: Some(POOL_LEN as u32),
                at: (at, mint.to_bytes()),
            })
            .to_vec()
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        let account = accounts.owned(&at.pool, &self.0.program)?;
        let d = &account.data;
        if d.len() != POOL_LEN || d.first() != Some(&POOL_TAG) {
            return Err(Refusal::Degenerate("the account is not a pool"));
        }
        let field = |n: usize| {
            d.get(1 + 32 * n..33 + 32 * n)
                .and_then(|b| Address::try_from(b).ok())
                .ok_or(Refusal::Degenerate("the account is not a pool"))
        };
        let side = |mint, native| Side {
            mint,
            token_program: TOKEN_PROGRAM,
            native,
        };
        Ok(Arc::new(Opened {
            info: self.0,
            key: at.pool,
            pair: Pair {
                base: side(field(0)?, false),
                quote: side(field(1)?, d.get(129).is_some_and(|f| f & NATIVE_QUOTE != 0)),
            },
            base_vault: field(2)?,
            quote_vault: field(3)?,
            stopped: d.get(129).is_some_and(|f| f & STOPPED != 0),
        }))
    }

    fn row(&self) -> Row {
        Row {
            max_slack_bps: 10_000,
            max_impact_bps: 0,
            caps: CAP_EXACT_OUT_PINNED,
            rules: &RULES,
        }
    }
}

struct Opened {
    info: &'static Info,
    key: Address,
    pair: Pair,
    base_vault: Address,
    quote_vault: Address,
    stopped: bool,
}

impl Opened {
    /// The balances a swap of `input` trades between: (in, out).
    fn reserves(&self, input: &Address, accounts: &dyn Accounts) -> Result<(u64, u64), Refusal> {
        if self.stopped {
            return Err(Refusal::Inactive("the pool is stopped"));
        }
        let balance = |vault: &Address| {
            let a = accounts.owned(vault, &TOKEN_PROGRAM)?;
            a.data
                .get(AMOUNT_AT..AMOUNT_AT + 8)
                .filter(|_| a.data.len() == TOKEN_ACCOUNT_LEN)
                .and_then(|b| <[u8; 8]>::try_from(b).ok())
                .map(u64::from_le_bytes)
                .ok_or(Refusal::Degenerate("the vault is not a token account"))
        };
        let (base, quote) = (balance(&self.base_vault)?, balance(&self.quote_vault)?);
        if *input == self.pair.quote.mint {
            Ok((quote, base))
        } else if *input == self.pair.base.mint {
            Ok((base, quote))
        } else {
            Err(Refusal::NotThePool)
        }
    }
}

impl Pool for Opened {
    fn info(&self) -> &'static Info {
        self.info
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        self.pair
    }

    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        vec![self.base_vault, self.quote_vault]
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        // No swap: before anything else, the mode included.
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        // From the descriptor, before anything is read.
        if q.mode == Mode::ExactOut && !self.info.quotes_exact_out(&self.pair, &q.input) {
            return Err(Refusal::Unsupported("no instruction pins this side"));
        }
        let (x, y) = self.reserves(&q.input, q.accounts)?;
        // A side with nothing is no pool to swap on: the product would pay
        // the whole of the other for an atom.
        if x == 0 || y == 0 {
            return Err(Refusal::NoDepth);
        }
        let (x, y, a) = (u128::from(x), u128::from(y), u128::from(q.amount));
        let amount = match q.mode {
            // What the pool pays, rounded down.
            Mode::ExactIn => y.checked_mul(a).map(|n| n / (x + a)),
            // What the pool asks, rounded up.
            Mode::ExactOut if a >= y => return Err(Refusal::NoDepth),
            Mode::ExactOut => x.checked_mul(a).map(|n| n.div_ceil(y - a)),
        };
        match amount.and_then(|n| u64::try_from(n).ok()) {
            Some(0) | None => Err(Refusal::NoDepth),
            Some(amount) => Ok(Quoted {
                amount,
                fee_amount: 0,
                fee_mint: q.input,
                walk_steps: None,
            }),
        }
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        // As the quote: zero first, the mode included.
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let (x, y) = self.reserves(&q.input, q.accounts)?;
        // A side with nothing: nothing to trade, at any amount.
        if x == 0 || y == 0 {
            return Err(Refusal::NoDepth);
        }
        let (x, y, a) = (u128::from(x), u128::from(y), u128::from(q.amount));
        // The rate is `y / x`: the product is under 2¹²⁸.
        let amount = match q.mode {
            Mode::ExactIn => (a * y).div_ceil(x),
            Mode::ExactOut => a * x / y,
        };
        Ok(u64::try_from(amount).unwrap_or(u64::MAX))
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let (Some(input), Some(output)) = (self.pair.side(&req.input), self.pair.side(&req.output))
        else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
        if input.mint == output.mint {
            return Err(Decline::Layout("the mints are not the pool's"));
        }
        // The two answers a module gives from its descriptor.
        if req.pays_another_wallet() && !self.info.pays_another_wallet(&self.pair, &req.input) {
            return Err(Decline::Recipient("the venue pays only the signer"));
        }
        if req.mode == Mode::ExactOut && !self.info.pins(&self.pair, &req.input) {
            return Err(Decline::ExactOutShape("no instruction pins this side"));
        }
        // The limit is the contract's arithmetic, not the module's.
        let (op, amount, limit, amount_in_at) = match req.mode {
            Mode::ExactIn => (SWAP_EXACT_IN, req.amount_in, req.min_out(), Some(1)),
            Mode::ExactOut => (SWAP_EXACT_OUT, req.amount_out, req.max_in(), None),
        };
        let mut token_accounts = Vec::new();
        let mut account = |owner: &Address, side: &Side| {
            if side.native {
                return req.trader;
            }
            let address = token_account(owner, &side.mint);
            token_accounts.push(TokenAccount {
                address,
                owner: *owner,
                mint: side.mint,
                token_program: side.token_program,
            });
            address
        };
        let source = account(&req.trader, &input);
        let destination = account(&req.recipient, &output);
        let mut data = vec![op];
        data.extend_from_slice(&amount.to_le_bytes());
        data.extend_from_slice(&limit.to_le_bytes());
        Ok(Leg {
            swap: Instruction {
                program_id: self.info.program,
                accounts: vec![
                    AccountMeta::new(self.key, false),
                    AccountMeta::new(self.base_vault, false),
                    AccountMeta::new(self.quote_vault, false),
                    AccountMeta::new(source, source == req.trader),
                    AccountMeta::new(destination, destination == req.trader),
                    AccountMeta::new_readonly(req.trader, true),
                ],
                data,
            },
            amount_in_at,
            amount_in_mask: None,
            source,
            destination,
            input_token_program: input.token_program,
            output_token_program: output.token_program,
            before: Vec::new(),
            token_accounts,
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: 20_000,
        })
    }
}

// --- the chain of the tests ------------------------------------------------

const BASE: Address = key(1);
const QUOTE: Address = key(2);
const BASE_VAULT: Address = key(3);
const QUOTE_VAULT: Address = key(4);
const POOL: Address = key(5);
const TRADER: Address = key(50);
const OTHER_WALLET: Address = key(51);
const CLOCK: Clock = Clock {
    slot: 400_000_000,
    unix_timestamp: 1_780_000_000,
    epoch: 925,
};

fn pool_account(program: Address, flags: u8) -> Account {
    let mut d = vec![POOL_TAG];
    for k in [BASE, QUOTE, BASE_VAULT, QUOTE_VAULT] {
        d.extend_from_slice(&k.to_bytes());
    }
    d.push(flags);
    Account {
        data: Arc::from(d),
        owner: program,
        lamports: 1,
    }
}

/// A token account of `mint` that holds `amount`.
fn balance(mint: Address, amount: u64) -> Account {
    let mut d = vec![0u8; TOKEN_ACCOUNT_LEN];
    d[..32].copy_from_slice(&mint.to_bytes());
    d[AMOUNT_AT..AMOUNT_AT + 8].copy_from_slice(&amount.to_le_bytes());
    Account {
        data: Arc::from(d),
        owner: TOKEN_PROGRAM,
        lamports: 1,
    }
}

/// A pool of `program` with 1,000,000 base and 4,000,000 quote.
fn chain(program: Address, flags: u8) -> HashMap<Address, Account> {
    [
        (POOL, pool_account(program, flags)),
        (BASE_VAULT, balance(BASE, 1_000_000)),
        (QUOTE_VAULT, balance(QUOTE, 4_000_000)),
    ]
    .into()
}

fn open(venue: &'static Example, chain: &HashMap<Address, Account>) -> Arc<dyn Pool> {
    venue
        .open(&Candidate::account(POOL), chain)
        .unwrap_or_else(|r| panic!("{r}"))
}

fn query(chain: &HashMap<Address, Account>, input: Address, amount: u64, mode: Mode) -> Query<'_> {
    Query {
        accounts: chain,
        clock: &CLOCK,
        input,
        amount,
        mode,
        walk: Walk::WIDEST,
    }
}

/// An exact-in request for the trader, with the amounts of a quote of
/// 40,000 of `input` on `pool`.
fn request(pool: &Arc<dyn Pool>, chain: &HashMap<Address, Account>, input: Address) -> LegReq {
    let quoted = pool
        .quote(&query(chain, input, 40_000, Mode::ExactIn))
        .unwrap_or_else(|r| panic!("{r}"));
    LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: TRADER,
        input,
        output: pool.pair().other(&input).unwrap().mint,
        amount_in: 40_000,
        amount_out: quoted.amount,
        slippage_bps: 100,
        mode: Mode::ExactIn,
        walk_steps: None,
        walk: Walk::WIDEST,
    }
}

// --- open and quote -----------------------------------------------------------

#[test]
fn a_pool_opens_only_from_an_account_of_its_program() {
    let good = chain(EXAMPLE_INFO.program, 0);
    let pool = open(&EXAMPLE, &good);
    assert_eq!(pool.key(), POOL);
    assert_eq!(pool.pair().base.mint, BASE);
    assert_eq!(pool.pair().quote.mint, QUOTE);
    assert!(std::ptr::eq(pool.info(), &EXAMPLE_INFO));

    // The same bytes under another owner are not a pool.
    let foreign = chain(key(77), 0);
    assert!(matches!(
        EXAMPLE.open(&Candidate::account(POOL), &foreign).err(),
        Some(Refusal::Degenerate(_))
    ));
    // An account nobody holds is named, not guessed.
    assert_eq!(
        EXAMPLE.open(&Candidate::account(POOL), &()).err(),
        Some(Refusal::NotHeld(POOL))
    );
    // The right owner and the wrong bytes.
    let mut wrong = good.clone();
    wrong.insert(
        POOL,
        Account {
            owner: EXAMPLE_INFO.program,
            ..balance(BASE, 1)
        },
    );
    assert!(matches!(
        EXAMPLE.open(&Candidate::account(POOL), &wrong).err(),
        Some(Refusal::Degenerate(_))
    ));
}

#[test]
fn what_a_module_does_not_say_has_an_answer() {
    assert!(EXAMPLE.derive(&BASE).is_empty());
    assert_eq!(EXAMPLE.pool_of(Role::Array, &[1, 2, 3]), None);
    let good = chain(EXAMPLE_INFO.program, 0);
    let pool = open(&EXAMPLE, &good);
    assert!(pool
        .quote_after(&query(&good, QUOTE, 1_000, Mode::ExactIn))
        .is_none());
}

#[test]
fn a_quote_names_the_account_it_does_not_hold() {
    let good = chain(EXAMPLE_INFO.program, 0);
    let pool = open(&EXAMPLE, &good);
    assert_eq!(
        pool.reads(&QUOTE, Walk::WIDEST, &good),
        vec![BASE_VAULT, QUOTE_VAULT]
    );

    let mut partial = good.clone();
    partial.remove(&QUOTE_VAULT);
    assert_eq!(
        pool.quote(&query(&partial, QUOTE, 40_000, Mode::ExactIn)),
        Err(Refusal::NotHeld(QUOTE_VAULT))
    );
    // Held again, the same pool answers: it was opened once.
    assert_eq!(
        pool.quote(&query(&good, QUOTE, 40_000, Mode::ExactIn))
            .map(|q| q.amount),
        Ok(9_900)
    );
    assert_eq!(
        pool.quote(&query(&good, key(99), 40_000, Mode::ExactIn)),
        Err(Refusal::NotThePool)
    );
}

// --- the descriptor and what a pool does --------------------------------------

/// The module keeps to its descriptor on every pool and side the toy has:
/// a side that pins and one that does not, a venue that pays anyone, one
/// bound to its signer and one bound on its sales alone, a token output and
/// a native one.
#[test]
fn a_module_that_keeps_to_its_descriptor_passes_the_check() {
    for (venue, flags) in [
        (&EXAMPLE, 0),
        (&EXAMPLE, NATIVE_QUOTE),
        (&BOUND, 0),
        (&BOUND, NATIVE_QUOTE),
        (&SELLER_BOUND, 0),
        (&SELLER_BOUND, NATIVE_QUOTE),
    ] {
        let chain = chain(venue.0.program, flags);
        let pool = open(venue, &chain);
        for input in [QUOTE, BASE] {
            let req = request(&pool, &chain, input);
            assert_eq!(
                check::descriptor(venue, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK),
                Ok(()),
                "{} flags {flags}",
                venue.0.name
            );
        }
    }
}

/// **An amount of zero is no swap**, and is answered first: `degenerate`
/// in both modes, on a side the module prices an exact-out on and on one it
/// does not. The check is held to a swap: a request with an amount of zero,
/// or one the pool does not quote, is the error of whoever calls it, and
/// is not read as the module's.
#[test]
fn zero_is_no_swap_and_the_check_wants_one() {
    let good = chain(EXAMPLE_INFO.program, 0);
    let pool = open(&EXAMPLE, &good);
    assert!(pool.quotes_exact_out(&QUOTE) && !pool.quotes_exact_out(&BASE));
    let mut asked_with_the_input = 0;
    for input in [QUOTE, BASE] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            assert_eq!(
                pool.quote(&query(&good, input, 0, mode)),
                Err(Refusal::Degenerate("zero amount")),
                "{input} {mode:?}"
            );
        }
        let req = request(&pool, &good, input);
        assert_eq!(
            check::descriptor(&EXAMPLE, &*pool, &req, &OTHER_WALLET, &good, &CLOCK),
            Ok(())
        );
        for zeroed in [
            LegReq {
                amount_in: 0,
                ..req
            },
            LegReq {
                amount_out: 0,
                ..req
            },
        ] {
            let err = check::descriptor(&EXAMPLE, &*pool, &zeroed, &OTHER_WALLET, &good, &CLOCK)
                .unwrap_err();
            assert!(err.contains("one of the request's is zero"), "{err}");
        }
        // The swap asked is the request's input. Where one atom of it
        // pays nothing, an output of one atom is a swap all the same.
        if pool.quote(&query(&good, input, 1, Mode::ExactIn)) == Err(Refusal::NoDepth) {
            let one_out = LegReq {
                amount_out: 1,
                ..req
            };
            assert_eq!(
                check::descriptor(&EXAMPLE, &*pool, &one_out, &OTHER_WALLET, &good, &CLOCK),
                Ok(())
            );
            asked_with_the_input += 1;
        }
        // The leg is built without the vaults; the quote is not made.
        let mut bare = good.clone();
        bare.remove(&BASE_VAULT);
        assert!(pool.leg(&req, &bare, &CLOCK).is_ok());
        let err =
            check::descriptor(&EXAMPLE, &*pool, &req, &OTHER_WALLET, &bare, &CLOCK).unwrap_err();
        assert!(
            err.contains("not a swap the pool quotes: not_held"),
            "{err}"
        );
    }
    assert_eq!(asked_with_the_input, 1);
}

/// A pool that answers with another module's descriptor: everything it does
/// is the toy's, and only what it says of itself is changed.
struct Says {
    inner: Arc<dyn Pool>,
    info: &'static Info,
}

impl Pool for Says {
    fn info(&self) -> &'static Info {
        self.info
    }
    fn key(&self) -> Address {
        self.inner.key()
    }
    fn pair(&self) -> Pair {
        self.inner.pair()
    }
    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        self.inner.reads(input, walk, accounts)
    }
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        self.inner.quote(q)
    }
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.inner.at_spot(q)
    }
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        self.inner.leg(req, accounts, clock)
    }
}

static SAYS_PINS_BOTH: Info = Info {
    pins_output: PinsOutput {
        buy: true,
        sell: true,
    },
    ..info(128, "Example", key(9))
};
static SAYS_PINS_NEITHER: Info = Info {
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    ..info(128, "Example", key(9))
};
static SAYS_NUMERIC: Info = Info {
    inverse: Inverse::Numeric,
    ..info(128, "Example", key(9))
};
static SAYS_BOUND: Info = Info {
    signer_bound_output: SignerBound::BOTH,
    ..info(128, "Example", key(9))
};
/// The descriptor of the module bound on its sales, saying it pays anyone.
static SAYS_FREE_ON_SELLER: Info = Info {
    signer_bound_output: SignerBound::NEITHER,
    ..info(130, "SellerBound", key(11))
};
static SAYS_BOUND_ON_SALES: Info = Info {
    signer_bound_output: SignerBound {
        buy: false,
        sell: true,
    },
    ..info(128, "Example", key(9))
};

/// Each lie a descriptor can tell is caught, on the side where it is a lie
/// and by the check it belongs to. The toy pins the buy alone, inverts its
/// formula and pays anyone its tokens.
#[test]
fn a_descriptor_that_says_otherwise_fails_the_check() {
    let good = chain(EXAMPLE_INFO.program, 0);
    let honest = open(&EXAMPLE, &good);
    let verdict = |says: &'static Info, input: Address| {
        let pool = Says {
            inner: Arc::clone(&honest),
            info: says,
        };
        let req = request(&honest, &good, input);
        check::descriptor(&EXAMPLE, &pool, &req, &OTHER_WALLET, &good, &CLOCK)
    };
    let failed_on = |says: &'static Info, input: Address, words: &str| {
        let err = verdict(says, input).expect_err("the lie passed");
        assert!(err.contains(words), "{err}");
    };
    // Says it pins the sale: the leg is declined there.
    failed_on(&SAYS_PINS_BOTH, BASE, "exact-out leg is declined");
    assert_eq!(verdict(&SAYS_PINS_BOTH, QUOTE), Ok(()));
    // Says it does not pin the buy: the leg is built there.
    failed_on(
        &SAYS_PINS_NEITHER,
        QUOTE,
        "built where the venue does not pin",
    );
    assert_eq!(verdict(&SAYS_PINS_NEITHER, BASE), Ok(()));
    // Says it does not invert: the query has a number.
    failed_on(&SAYS_NUMERIC, QUOTE, "an exact-out query is unsupported");
    // Says its program pays only the signer: the leg for another is built.
    failed_on(&SAYS_BOUND, QUOTE, "built where the descriptor says");
    failed_on(&SAYS_BOUND, BASE, "built where the descriptor says");
    // Says so of its sales alone: a lie there, and the truth of its buys.
    failed_on(
        &SAYS_BOUND_ON_SALES,
        BASE,
        "built where the descriptor says",
    );
    assert_eq!(verdict(&SAYS_BOUND_ON_SALES, QUOTE), Ok(()));
    // A module bound on its sales alone that says it pays anyone.
    let seller_chain = chain(SELLER_BOUND_INFO.program, 0);
    let seller = open(&SELLER_BOUND, &seller_chain);
    let free: &'static Info = &SAYS_FREE_ON_SELLER;
    let pool = Says {
        inner: Arc::clone(&seller),
        info: free,
    };
    let sale = request(&seller, &seller_chain, BASE);
    let err = check::descriptor(
        &SELLER_BOUND,
        &pool,
        &sale,
        &OTHER_WALLET,
        &seller_chain,
        &CLOCK,
    )
    .expect_err("the lie passed");
    assert!(
        err.contains("another wallet is paid, and the leg is declined"),
        "{err}"
    );
    let buy = request(&seller, &seller_chain, QUOTE);
    assert_eq!(
        check::descriptor(
            &SELLER_BOUND,
            &pool,
            &buy,
            &OTHER_WALLET,
            &seller_chain,
            &CLOCK
        ),
        Ok(())
    );
    // The check wants what it says it wants.
    let mut req = request(&honest, &good, QUOTE);
    req.mode = Mode::ExactOut;
    assert!(check::descriptor(&EXAMPLE, &*honest, &req, &OTHER_WALLET, &good, &CLOCK).is_err());
    req.mode = Mode::ExactIn;
    assert!(check::descriptor(&EXAMPLE, &*honest, &req, &TRADER, &good, &CLOCK).is_err());
}

/// A pool that keeps the toy's descriptor and answers for itself whether
/// its exact-out is quoted, and what an exact-out query gets.
struct Narrows {
    inner: Arc<dyn Pool>,
    info: &'static Info,
    quotes: bool,
    refuses: bool,
}

impl Pool for Narrows {
    fn info(&self) -> &'static Info {
        self.info
    }
    fn key(&self) -> Address {
        self.inner.key()
    }
    fn pair(&self) -> Pair {
        self.inner.pair()
    }
    fn quotes_exact_out(&self, _input: &Address) -> bool {
        self.quotes
    }
    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        self.inner.reads(input, walk, accounts)
    }
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        if q.mode == Mode::ExactOut && self.refuses {
            return Err(Refusal::Unsupported(
                "a kind of pool this module does not invert",
            ));
        }
        self.inner.quote(q)
    }
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.inner.at_spot(q)
    }
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        self.inner.leg(req, accounts, clock)
    }
}

/// **A pool can narrow what its venue's descriptor says of exact-out
/// quotes, and never widen it.** On the side the toy pins and inverts:
/// a pool that says it does not quote and refuses passes, and still builds
/// its pinned leg; one that says so and answers a number, or says it
/// quotes and refuses, does not. A pool that says it quotes where its
/// descriptor says the module does not invert does not pass either.
#[test]
fn a_pool_narrows_its_exact_out_quotes_and_never_widens_them() {
    let good = chain(EXAMPLE_INFO.program, 0);
    let honest = open(&EXAMPLE, &good);
    let req = request(&honest, &good, QUOTE);
    let verdict = |info: &'static Info, quotes: bool, refuses: bool| {
        let pool = Narrows {
            inner: Arc::clone(&honest),
            info,
            quotes,
            refuses,
        };
        check::descriptor(&EXAMPLE, &pool, &req, &OTHER_WALLET, &good, &CLOCK)
    };
    assert_eq!(verdict(&EXAMPLE_INFO, true, false), Ok(()));
    assert_eq!(verdict(&EXAMPLE_INFO, false, true), Ok(()));
    let err = verdict(&EXAMPLE_INFO, false, false).unwrap_err();
    assert!(err.contains("an exact-out query is unsupported"), "{err}");
    let err = verdict(&EXAMPLE_INFO, true, true).unwrap_err();
    assert!(
        err.contains("the pool says exact-out is quoted here"),
        "{err}"
    );
    // The descriptor says the module searches: a pool cannot say more.
    let err = verdict(&SAYS_NUMERIC, true, false).unwrap_err();
    assert!(
        err.contains("the pool says it quotes an exact-out"),
        "{err}"
    );
    // Without a word of its own a pool says what its descriptor says.
    assert!(honest.quotes_exact_out(&QUOTE));
    assert!(!honest.quotes_exact_out(&BASE));
    assert!(!honest.quotes_exact_out(&key(99)));
}

/// How a pool builds a leg, given the honest pool to build on.
type BuildLeg = fn(&dyn Pool, &LegReq, &dyn Accounts, &Clock) -> Result<Leg, Decline>;

/// A pool that keeps the toy's descriptor and builds its legs another way.
struct Builds {
    inner: Arc<dyn Pool>,
    leg: BuildLeg,
}

impl Pool for Builds {
    fn info(&self) -> &'static Info {
        self.inner.info()
    }
    fn key(&self) -> Address {
        self.inner.key()
    }
    fn pair(&self) -> Pair {
        self.inner.pair()
    }
    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        self.inner.reads(input, walk, accounts)
    }
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        self.inner.quote(q)
    }
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.inner.at_spot(q)
    }
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        (self.leg)(&*self.inner, req, accounts, clock)
    }
}

/// Each way a leg can betray its descriptor is caught: paying the trader
/// when another wallet was named, a signer nobody asked for, an exact-out
/// leg that is not verbatim, a decline under the wrong label, which a
/// caller that counts labels would file under another cause, and rent
/// said paid ahead of the swap that the leg's `before` does not pay.
#[test]
fn a_leg_that_betrays_its_descriptor_fails_the_check() {
    let good = chain(EXAMPLE_INFO.program, 0);
    let honest = open(&EXAMPLE, &good);
    let failed_on = |leg: BuildLeg, input: Address, words: &str| {
        let pool = Builds {
            inner: Arc::clone(&honest),
            leg,
        };
        let req = request(&honest, &good, input);
        let err = check::descriptor(&EXAMPLE, &pool, &req, &OTHER_WALLET, &good, &CLOCK)
            .expect_err("the betrayal passed");
        assert!(err.contains(words), "{err}");
    };
    // Builds for the trader whoever the recipient is.
    failed_on(
        |pool, req, accounts, clock| {
            let own = LegReq {
                recipient: req.trader,
                ..*req
            };
            pool.leg(&own, accounts, clock)
        },
        QUOTE,
        "pays into the trader's own account",
    );
    // Makes the recipient sign.
    failed_on(
        |pool, req, accounts, clock| {
            let mut leg = pool.leg(req, accounts, clock)?;
            if req.pays_another_wallet() {
                leg.swap
                    .accounts
                    .push(AccountMeta::new_readonly(req.recipient, true));
            }
            Ok(leg)
        },
        QUOTE,
        "as a signer",
    );
    // Says where the input of a pinned-output instruction is.
    failed_on(
        |pool, req, accounts, clock| {
            let mut leg = pool.leg(req, accounts, clock)?;
            leg.amount_in_at = Some(1);
            Ok(leg)
        },
        QUOTE,
        "sent verbatim",
    );
    // Names a mask for the input of a pinned-output instruction.
    failed_on(
        |pool, req, accounts, clock| {
            let mut leg = pool.leg(req, accounts, clock)?;
            if req.mode == Mode::ExactOut {
                leg.amount_in_mask = Some(1);
            }
            Ok(leg)
        },
        QUOTE,
        "sent verbatim",
    );
    // Writes the same minimum whatever is asked.
    failed_on(
        |pool, req, accounts, clock| {
            let least = LegReq {
                amount_out: 1,
                slippage_bps: 0,
                ..*req
            };
            pool.leg(&least, accounts, clock)
        },
        QUOTE,
        "carries no minimum",
    );
    // Names a mask for its input amount, and no place for it.
    failed_on(
        |pool, req, accounts, clock| {
            let mut leg = pool.leg(req, accounts, clock)?;
            leg.amount_in_at = None;
            leg.amount_in_mask = Some(1);
            Ok(leg)
        },
        QUOTE,
        "no place for it",
    );
    // Declines under another label, on the side that does not pin.
    failed_on(
        |pool, req, accounts, clock| match pool.leg(req, accounts, clock) {
            Err(Decline::ExactOutShape(why)) => Err(Decline::Layout(why)),
            other => other,
        },
        BASE,
        "not as layout",
    );
    // Declines the exact-out leg its venue pins.
    failed_on(
        |pool, req, accounts, clock| match req.mode {
            Mode::ExactOut => Err(Decline::Config("no fee tier")),
            Mode::ExactIn => pool.leg(req, accounts, clock),
        },
        QUOTE,
        "its exact-out leg is declined",
    );
    // Declines another wallet its venue pays, and under another label one
    // it does not pay.
    failed_on(
        |pool, req, accounts, clock| {
            if req.pays_another_wallet() {
                return Err(Decline::Recipient("never"));
            }
            pool.leg(req, accounts, clock)
        },
        QUOTE,
        "another wallet is paid, and the leg is declined",
    );
    // Says it pays rent ahead of its swap, and runs nothing ahead of it.
    failed_on(
        |pool, req, accounts, clock| {
            let mut leg = pool.leg(req, accounts, clock)?;
            leg.payer_rent += 1_000;
            leg.rent_ahead = 1_000;
            Ok(leg)
        },
        QUOTE,
        "runs nothing ahead of it",
    );
    // Says it pays ahead more rent than it declares.
    failed_on(
        |pool, req, accounts, clock| {
            let mut leg = pool.leg(req, accounts, clock)?;
            leg.before.push(leg.swap.clone());
            leg.rent_ahead = leg.payer_rent + 1;
            Ok(leg)
        },
        QUOTE,
        "more than the",
    );
    let native = chain(EXAMPLE_INFO.program, NATIVE_QUOTE);
    let pays_sol = open(&EXAMPLE, &native);
    let pool = Builds {
        inner: Arc::clone(&pays_sol),
        leg: |pool, req, accounts, clock| match pool.leg(req, accounts, clock) {
            Err(Decline::Recipient(why)) => Err(Decline::Layout(why)),
            other => other,
        },
    };
    let req = request(&pays_sol, &native, BASE);
    let err = check::descriptor(&EXAMPLE, &pool, &req, &OTHER_WALLET, &native, &CLOCK).unwrap_err();
    assert!(err.contains("recipient, not as layout"), "{err}");
}

// --- an account a swap creates ------------------------------------------------

/// Where a twin of the toy has its program create an account inside a
/// swap, at what rent, and at what compute: three calls of the System
/// program over lamports (a transfer, an allocation, an assignment)
/// where one creates it over nothing.
const CREATED: Address = key(60);
const CREATED_RENT: u64 = 1_000_000;
const CREATION_UNITS: u32 = 5_000;
const OVER_LAMPORTS_UNITS: u32 = 2_000;

/// What a twin that creates an account does over an address that holds
/// lamports alone: the truth, four wrongs, and a leg declined over any
/// lamports, which a program that creates the account itself with the
/// System program's `create_account` refuses there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverLamports {
    Nothing,
    /// Takes any lamports there for the account.
    TakesThemForAnAccount,
    /// Declares the rent they lack, and no creation's compute.
    DropsTheCompute,
    /// Once they cover the rent, takes the account for one already
    /// there: its rent of nothing is right, and its compute is short of
    /// the creation.
    TakesItForThereOnceCovered,
    /// Once they cover the rent, declines a creation it declares under
    /// it.
    DeclinesOnceCovered,
    /// Declines over any lamports: no creation is declared there.
    Refused,
}

/// The toy's leg, with the creation of [`CREATED`] by its swap.
fn creating(
    pool: &dyn Pool,
    req: &LegReq,
    accounts: &dyn Accounts,
    clock: &Clock,
    how: OverLamports,
) -> Result<Leg, Decline> {
    let mut leg = pool.leg(req, accounts, clock)?;
    leg.swap.accounts.push(AccountMeta::new(CREATED, false));
    let lamports = match accounts.get(&CREATED) {
        Held::Absent => Some(0),
        Held::Present(account) if account.owner == SYSTEM && account.data.is_empty() => {
            let covered = account.lamports >= CREATED_RENT;
            match how {
                OverLamports::TakesThemForAnAccount => None,
                OverLamports::TakesItForThereOnceCovered if covered => None,
                OverLamports::DeclinesOnceCovered if covered => {
                    return Err(Decline::Layout("lamports that cover the rent"))
                }
                OverLamports::Refused => return Err(Decline::Layout("lamports at the address")),
                _ => Some(account.lamports),
            }
        }
        Held::Present(_) => None,
        Held::NotHeld => return Err(Decline::NotHeld(CREATED)),
    };
    if let Some(lamports) = lamports {
        leg.payer_rent += CREATED_RENT.saturating_sub(lamports);
        leg.compute_units += match (lamports, how) {
            (0, _) => CREATION_UNITS,
            (_, OverLamports::DropsTheCompute) => 0,
            _ => CREATION_UNITS + OVER_LAMPORTS_UNITS,
        };
    }
    Ok(leg)
}

/// The System program, owner of an address that holds lamports alone.
const SYSTEM: Address = Address::new_from_array([0; 32]);

/// A chain that says one address holds nothing.
struct Emptied<'a>(&'a HashMap<Address, Account>, Address);

impl Accounts for Emptied<'_> {
    fn get(&self, key: &Address) -> Held {
        if *key == self.1 {
            Held::Absent
        } else {
            Accounts::get(self.0, key)
        }
    }
}

/// **A creation over an address of lamports alone is declared as over
/// nothing**, its rent less what the lamports pay of it. A twin of the
/// toy whose swap creates an account passes, the address holding
/// nothing or seven lamports, each way, for the trader and for another
/// payer, and so does the descriptor's check of it; and each twin that
/// gets the lamports wrong fails, in the check's words: one that takes
/// them for an account, one that drops the creation's compute over them,
/// one that takes the account for one already there once they cover the
/// rent, which only the amounts at the rent and past it show, and one
/// that declines then. A twin declined over any lamports declares no
/// creation there, and passes.
#[test]
fn a_creation_over_lamports_is_declared_as_over_nothing() {
    let good = chain(EXAMPLE_INFO.program, 0);
    let honest = open(&EXAMPLE, &good);
    let mut funded = good.clone();
    funded.insert(
        CREATED,
        Account {
            data: Arc::from(&[][..]),
            owner: SYSTEM,
            lamports: 7,
        },
    );
    let absent = Emptied(&good, CREATED);
    let twins: [(BuildLeg, OverLamports, &str); 6] = [
        (
            |p, r, a, c| creating(p, r, a, c, OverLamports::Nothing),
            OverLamports::Nothing,
            "",
        ),
        (
            |p, r, a, c| creating(p, r, a, c, OverLamports::TakesThemForAnAccount),
            OverLamports::TakesThemForAnAccount,
            "the lamports pay 1 of the 1000000 it declares there, and the rent is 999999",
        ),
        (
            |p, r, a, c| creating(p, r, a, c, OverLamports::DropsTheCompute),
            OverLamports::DropsTheCompute,
            "holds 1 lamports, 25000 where it holds nothing: the creation is no cheaper",
        ),
        (
            |p, r, a, c| creating(p, r, a, c, OverLamports::TakesItForThereOnceCovered),
            OverLamports::TakesItForThereOnceCovered,
            "holds 1000000 lamports, 25000 where it holds nothing: the creation is no cheaper",
        ),
        (
            |p, r, a, c| creating(p, r, a, c, OverLamports::DeclinesOnceCovered),
            OverLamports::DeclinesOnceCovered,
            "lamports and nothing a program made: layout: lamports that cover the rent",
        ),
        (
            |p, r, a, c| creating(p, r, a, c, OverLamports::Refused),
            OverLamports::Refused,
            "",
        ),
    ];
    let (mut held, mut refused) = (0, 0);
    for input in [QUOTE, BASE] {
        let req = request(&honest, &good, input);
        for (leg, how, words) in twins {
            let pool = Builds {
                inner: Arc::clone(&honest),
                leg,
            };
            for (accounts, lamports) in [(&absent as &dyn Accounts, 0), (&funded, 7)] {
                let what = format!("{how:?}, {input}, {lamports} lamports");
                let checked = check::funded(&pool, &req, &OTHER_WALLET, accounts, &CLOCK);
                let described =
                    check::descriptor(&EXAMPLE, &pool, &req, &OTHER_WALLET, accounts, &CLOCK);
                match how {
                    OverLamports::Nothing => {
                        // The one address, for each payer, and a
                        // creation at it for each.
                        let counted = check::FundedHeld {
                            addresses: 2,
                            created: 2,
                        };
                        assert_eq!(checked, Ok(counted), "{what}");
                        assert_eq!(described, Ok(()), "{what}");
                        held += 1;
                    }
                    // Over nothing: the address for each payer, and no
                    // creation the lamports pay.
                    OverLamports::Refused if lamports == 0 => {
                        let counted = check::FundedHeld {
                            addresses: 2,
                            created: 0,
                        };
                        assert_eq!(checked, Ok(counted), "{what}");
                        assert_eq!(described, Ok(()), "{what}");
                        refused += 1;
                    }
                    // Declined on the state itself: no leg names the
                    // address, and the descriptor's check says so first.
                    OverLamports::Refused => {
                        assert_eq!(checked, Ok(check::FundedHeld::default()), "{what}");
                        let err = described.expect_err(&what);
                        assert!(
                            err.contains("the request itself is declined"),
                            "{what}: {err}"
                        );
                        refused += 1;
                    }
                    _ => {
                        for err in [checked.map(|_| ()), described] {
                            let err = err.expect_err(&what);
                            assert!(err.contains(words), "{what}: {err}");
                        }
                    }
                }
            }
        }
    }
    assert_eq!((held, refused), (4, 4));
    // A swap that creates nothing has nothing held there: the toy itself.
    let req = request(&honest, &good, QUOTE);
    assert_eq!(
        check::funded(&*honest, &req, &OTHER_WALLET, &absent, &CLOCK),
        Ok(check::FundedHeld::default())
    );
}

// --- what a venue reads of a pool's own bytes -----------------------------------

/// What a module can get wrong of a pool's account, read before the pool is
/// opened: each a twin of the toy that tells one thing otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lie {
    Nothing,
    SwapsTheMints,
    NamesNoPair,
    SwapsTheVaults,
    LeavesAVaultOut,
    NamesAVaultNoLegNames,
    /// Names a fee vault of the quote its vault: a token account of that
    /// mint the pool reads, held by another owner than its base's vault.
    NamesAFeeVault,
    SaysStopped,
    SaysNothingOfTrading,
    ScansElsewhere,
    ScansNothing,
    /// Derives the pool from its base, and scans nothing: the truth.
    DerivesAndScansNothing,
}

struct Twin(Lie);

impl Venue for Twin {
    fn info(&self) -> &'static Info {
        &EXAMPLE_INFO
    }

    fn derive(&self, mint: &Address) -> Vec<Candidate> {
        (self.0 == Lie::DerivesAndScansNothing && *mint == BASE)
            .then_some(Candidate::of_mint(POOL, BASE))
            .into_iter()
            .collect()
    }

    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let named = EXAMPLE.names(role, data)?;
        let [base, quote] = named.vaults;
        Some(match self.0 {
            Lie::SwapsTheMints => Named {
                mints: [named.mints[1], named.mints[0]],
                ..named
            },
            Lie::NamesNoPair => return None,
            Lie::SwapsTheVaults => Named {
                vaults: [quote, base],
                ..named
            },
            Lie::LeavesAVaultOut => Named {
                vaults: [None, quote],
                ..named
            },
            Lie::NamesAVaultNoLegNames => Named {
                vaults: [base, Some(key(77))],
                ..named
            },
            Lie::NamesAFeeVault => Named {
                vaults: [base, Some(FEE_VAULTS[0])],
                ..named
            },
            _ => named,
        })
    }

    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        match self.0 {
            Lie::SaysStopped => Some(false),
            Lie::SaysNothingOfTrading => None,
            _ => EXAMPLE.trading(role, data),
        }
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        match self.0 {
            Lie::ScansElsewhere => EXAMPLE
                .scan(mint)
                .into_iter()
                .map(|scan| Scan {
                    at: (scan.at.0 + 32, scan.at.1),
                    ..scan
                })
                .collect(),
            Lie::ScansNothing | Lie::DerivesAndScansNothing => Vec::new(),
            _ => EXAMPLE.scan(mint),
        }
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        EXAMPLE.open(at, accounts)
    }

    fn row(&self) -> Row {
        EXAMPLE.row()
    }
}

/// The toy's pool, reading the vault of its base alone.
struct ReadsBase(Arc<dyn Pool>);

impl Pool for ReadsBase {
    fn info(&self) -> &'static Info {
        self.0.info()
    }
    fn key(&self) -> Address {
        self.0.key()
    }
    fn pair(&self) -> Pair {
        self.0.pair()
    }
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        vec![BASE_VAULT]
    }
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        self.0.quote(q)
    }
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.0.at_spot(q)
    }
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        self.0.leg(req, accounts, clock)
    }
}

/// The toy's pool, reading the vault of its base and two token accounts
/// of its quote that are not its vault: the fee vaults a leg reads to
/// know whether the swap creates them.
struct ReadsFeeVaults(Arc<dyn Pool>);

const FEE_VAULTS: [Address; 2] = [key(6), key(7)];

impl Pool for ReadsFeeVaults {
    fn info(&self) -> &'static Info {
        self.0.info()
    }
    fn key(&self) -> Address {
        self.0.key()
    }
    fn pair(&self) -> Pair {
        self.0.pair()
    }
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        vec![BASE_VAULT, FEE_VAULTS[0], FEE_VAULTS[1]]
    }
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        self.0.quote(q)
    }
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.0.at_spot(q)
    }
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        self.0.leg(req, accounts, clock)
    }
}

/// **What a module reads of a pool's account before it opens it is the
/// pool it opens**: its pair in its order, the vaults its quotes read and
/// its leg names, whether it trades, and the scans that find it from each
/// mint it carries. Each twin that tells one of them otherwise fails, by
/// the check it belongs to; a pool derived from its mint needs no scan.
#[test]
fn what_a_pools_bytes_say_is_the_pool_that_opens() {
    let good = chain(EXAMPLE_INFO.program, 0);
    let pool = open(&EXAMPLE, &good);
    let account = good[&POOL].clone();
    assert_eq!(
        EXAMPLE.names(Role::Pool, &account.data),
        Some(Named {
            mints: [BASE, QUOTE],
            vaults: [Some(BASE_VAULT), Some(QUOTE_VAULT)],
        })
    );
    assert_eq!(EXAMPLE.trading(Role::Pool, &account.data), Some(true));
    // Another role, other bytes: nothing.
    assert_eq!(EXAMPLE.names(Role::Config, &account.data), None);
    assert_eq!(EXAMPLE.trading(Role::Pool, &account.data[1..]), None);
    let found = |mint: &Address| {
        EXAMPLE
            .scan(mint)
            .iter()
            .filter(|scan| scan.matches(&account.owner, &account.data))
            .count()
    };
    assert_eq!((found(&BASE), found(&QUOTE), found(&BASE_VAULT)), (1, 1, 0));

    let verdict = |lie: Lie, input: Address| {
        let req = request(&pool, &good, input);
        let bytes = check::bytes(&Twin(lie), &*pool, &good, &CLOCK);
        let descriptor = check::descriptor(&Twin(lie), &*pool, &req, &OTHER_WALLET, &good, &CLOCK);
        (bytes, descriptor)
    };
    for input in [QUOTE, BASE] {
        for lie in [Lie::Nothing, Lie::DerivesAndScansNothing] {
            assert_eq!(verdict(lie, input), (Ok(()), Ok(())), "{lie:?}");
        }
        for (lie, words) in [
            (Lie::SwapsTheMints, "and the pool opens as a market of"),
            (
                Lie::NamesNoPair,
                "carries both its mints, and the venue names no pair",
            ),
            (Lie::SwapsTheVaults, "a token account of"),
            (Lie::LeavesAVaultOut, "names none its vault"),
            (Lie::SaysStopped, "says it does not trade, and a quote of"),
            (
                Lie::SaysNothingOfTrading,
                "does not say from its account whether",
            ),
            (Lie::ScansElsewhere, "no scan of that mint finds it"),
            (Lie::ScansNothing, "no scan of that mint finds it"),
        ] {
            let (bytes, descriptor) = verdict(lie, input);
            let err = bytes.expect_err("the lie passed");
            assert!(err.contains(words), "{lie:?}: {err}");
            assert_eq!(
                descriptor.map_err(|e| e.contains(words)),
                Err(true),
                "{lie:?}"
            );
        }
    }

    // A pool whose quotes read the vault of its base alone: the other is
    // named all the same, and held to the leg, which names it.
    let reads_less = ReadsBase(Arc::clone(&pool));
    for input in [QUOTE, BASE] {
        let req = request(&pool, &good, input);
        let verdict = |lie: Lie| {
            let bytes = check::bytes(&Twin(lie), &reads_less, &good, &CLOCK);
            let descriptor =
                check::descriptor(&Twin(lie), &reads_less, &req, &OTHER_WALLET, &good, &CLOCK);
            (bytes, descriptor)
        };
        assert_eq!(verdict(Lie::Nothing), (Ok(()), Ok(())));
        let (bytes, descriptor) = verdict(Lie::NamesAVaultNoLegNames);
        assert_eq!(bytes, Ok(()));
        let err = descriptor.expect_err("the lie passed");
        assert!(err.contains("its leg does not name it"), "{err}");
        // Named a vault of the other mint: a token account the check sees.
        let (bytes, _) = verdict(Lie::SwapsTheVaults);
        assert!(bytes.is_err());
    }

    // A pool that reads two token accounts of its quote, neither its
    // vault: none is told apart as the vault by its address, and the one
    // named is held by the owner of its base's vault, as a token account
    // of the mint its leg names. Its base, of which it reads one, is held
    // to that one. The fee vaults are another owner's.
    let mut fees = good.clone();
    for vault in FEE_VAULTS {
        let mut account = balance(QUOTE, 1);
        let mut data = account.data.to_vec();
        data[32..64].copy_from_slice(&key(8).to_bytes());
        account.data = Arc::from(data);
        fees.insert(vault, account);
    }
    let reads_fees = ReadsFeeVaults(Arc::clone(&pool));
    for input in [QUOTE, BASE] {
        let req = request(&pool, &fees, input);
        let verdict = |lie: Lie| {
            let bytes = check::bytes(&Twin(lie), &reads_fees, &fees, &CLOCK);
            let descriptor =
                check::descriptor(&Twin(lie), &reads_fees, &req, &OTHER_WALLET, &fees, &CLOCK);
            (bytes, descriptor)
        };
        assert_eq!(verdict(Lie::Nothing), (Ok(()), Ok(())));
        let (bytes, descriptor) = verdict(Lie::NamesAVaultNoLegNames);
        assert_eq!(bytes, Ok(()));
        let err = descriptor.expect_err("the lie passed");
        assert!(err.contains("its leg does not name it"), "{err}");
        let (bytes, _) = verdict(Lie::SwapsTheVaults);
        assert!(bytes.is_err());
        let (bytes, _) = verdict(Lie::LeavesAVaultOut);
        assert!(bytes.unwrap_err().contains("names none its vault"));
        let (bytes, descriptor) = verdict(Lie::NamesAFeeVault);
        for err in [bytes, descriptor] {
            let err = err.expect_err("the lie passed");
            assert!(
                err.contains("is not held by the owner of its other vault"),
                "{err}"
            );
        }
    }

    // A pool its bytes stop: every quote is `inactive`, and the check
    // holds; the same twin on a pool that trades does not.
    let stopped = chain(EXAMPLE_INFO.program, STOPPED);
    let halted = open(&EXAMPLE, &stopped);
    assert_eq!(
        EXAMPLE.trading(Role::Pool, &stopped[&POOL].data),
        Some(false)
    );
    assert_eq!(
        halted.quote(&query(&stopped, QUOTE, 1_000, Mode::ExactIn)),
        Err(Refusal::Inactive("the pool is stopped"))
    );
    assert_eq!(check::bytes(&EXAMPLE, &*halted, &stopped, &CLOCK), Ok(()));
    assert_eq!(
        check::bytes(&Twin(Lie::SaysStopped), &*halted, &stopped, &CLOCK),
        Ok(())
    );

    // What the check reads is held: the pool's own account.
    let mut bare = good.clone();
    bare.remove(&POOL);
    let err = check::bytes(&EXAMPLE, &*pool, &bare, &CLOCK).unwrap_err();
    assert!(err.contains("own account"), "{err}");
    // And the venue is the pool's.
    let err = check::bytes(&BOUND, &*pool, &good, &CLOCK).unwrap_err();
    assert!(err.contains("not of this venue"), "{err}");
}

/// What the check stands on, read off one leg each way: a leg for another
/// wallet pays that wallet's account and names it, and an exact-out leg
/// carries the limits the contract computes.
#[test]
fn a_leg_pays_who_the_request_says_within_the_contracts_limits() {
    let good = chain(EXAMPLE_INFO.program, 0);
    let pool = open(&EXAMPLE, &good);
    let own = request(&pool, &good, QUOTE);
    assert_eq!(
        (own.amount_out, own.min_out(), own.max_in()),
        (9_900, 9_801, 40_400)
    );

    let leg = pool.leg(&own, &good, &CLOCK).unwrap();
    let at = usize::from(leg.amount_in_at.unwrap());
    assert_eq!(leg.swap.data[at..at + 8], 40_000u64.to_le_bytes());
    assert_eq!(leg.swap.data[9..17], own.min_out().to_le_bytes());

    let theirs = LegReq {
        recipient: OTHER_WALLET,
        ..own
    };
    let leg = pool.leg(&theirs, &good, &CLOCK).unwrap();
    let account = token_account(&OTHER_WALLET, &BASE);
    assert_eq!(leg.destination, account);
    assert_eq!(leg.source, token_account(&TRADER, &QUOTE));
    assert!(leg
        .swap
        .accounts
        .iter()
        .all(|m| m.pubkey != token_account(&TRADER, &BASE)));
    assert!(leg.token_accounts.contains(&TokenAccount {
        address: account,
        owner: OTHER_WALLET,
        mint: BASE,
        token_program: TOKEN_PROGRAM,
    }));

    let pinned = LegReq {
        mode: Mode::ExactOut,
        ..own
    };
    let leg = pool.leg(&pinned, &good, &CLOCK).unwrap();
    assert_eq!(leg.amount_in_at, None);
    assert_eq!(leg.swap.data[1..9], 9_900u64.to_le_bytes());
    assert_eq!(leg.swap.data[9..17], pinned.max_in().to_le_bytes());
}

// --- the spot price -----------------------------------------------------------

/// The amounts the toy is asked for: from an atom to more than it holds.
const SPOT_LADDER: [u64; 9] = [
    1,
    3,
    7,
    1_000,
    40_000,
    999_999,
    1_000_000,
    4_000_001,
    u64::MAX / 2 + 1,
];

/// How a pool answers at its spot rate, and how it quotes, given the
/// honest pool.
type Spot = fn(&dyn Pool, &Query<'_>) -> Result<u64, Refusal>;
type Quote = fn(&dyn Pool, &Query<'_>) -> Result<Quoted, Refusal>;

/// A pool that keeps the toy's descriptor and answers its spot price, or
/// its quotes, another way.
struct Spots {
    inner: Arc<dyn Pool>,
    at_spot: Spot,
    quote: Quote,
}

impl Pool for Spots {
    fn info(&self) -> &'static Info {
        self.inner.info()
    }
    fn key(&self) -> Address {
        self.inner.key()
    }
    fn pair(&self) -> Pair {
        self.inner.pair()
    }
    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        self.inner.reads(input, walk, accounts)
    }
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        (self.quote)(&*self.inner, q)
    }
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        (self.at_spot)(&*self.inner, q)
    }
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        self.inner.leg(req, accounts, clock)
    }
}

/// **The toy's spot answer is the ratio of its two balances, rounded
/// toward the trader**, and passes the check each way: 4 for 1 buying
/// with the quote, 1 for 4 selling the base.
#[test]
fn a_spot_answer_is_the_rate_before_the_swap() {
    let good = chain(EXAMPLE_INFO.program, 0);
    let pool = open(&EXAMPLE, &good);
    let at =
        |input: Address, amount: u64, mode: Mode| pool.at_spot(&query(&good, input, amount, mode));
    // A million base against four million quote.
    assert_eq!(at(BASE, 1_000, Mode::ExactIn), Ok(4_000));
    assert_eq!(at(BASE, 1_000, Mode::ExactOut), Ok(250));
    assert_eq!(at(QUOTE, 1_000, Mode::ExactIn), Ok(250));
    assert_eq!(at(QUOTE, 1_001, Mode::ExactIn), Ok(251), "rounded up");
    assert_eq!(at(BASE, 1_001, Mode::ExactOut), Ok(250), "rounded down");
    assert_eq!(at(BASE, 3, Mode::ExactOut), Ok(0), "under an atom");
    assert_eq!(at(QUOTE, 1, Mode::ExactIn), Ok(1), "an atom at least");
    // The quote of the same amounts pays less, and takes more.
    assert_eq!(
        pool.quote(&query(&good, QUOTE, 40_000, Mode::ExactIn))
            .map(|q| q.amount),
        Ok(9_900)
    );
    assert_eq!(at(QUOTE, 40_000, Mode::ExactIn), Ok(10_000));
    assert_eq!(
        pool.quote(&query(&good, QUOTE, 10_000, Mode::ExactOut))
            .map(|q| q.amount),
        Ok(40_405)
    );
    assert_eq!(at(QUOTE, 10_000, Mode::ExactOut), Ok(40_000));
    // Past a u64 it saturates; an amount no pool fills has a rate all the
    // same.
    assert_eq!(at(BASE, u64::MAX, Mode::ExactIn), Ok(u64::MAX));
    assert_eq!(
        pool.quote(&query(&good, BASE, u64::MAX, Mode::ExactOut)),
        Err(Refusal::Unsupported("no instruction pins this side"))
    );
    assert_eq!(at(BASE, u64::MAX, Mode::ExactOut), Ok(u64::MAX / 4));
    // Refused as a quote is, for the mint and for what is held.
    assert_eq!(at(key(99), 1_000, Mode::ExactIn), Err(Refusal::NotThePool));
    let mut partial = good.clone();
    partial.remove(&QUOTE_VAULT);
    assert_eq!(
        pool.at_spot(&query(&partial, BASE, 1_000, Mode::ExactIn)),
        Err(Refusal::NotHeld(QUOTE_VAULT))
    );

    for (input, quoted, pinned, nearest) in [(QUOTE, 7, 6, 4_000), (BASE, 9, 0, 1_000)] {
        assert_eq!(
            check::spot(&*pool, &input, &SPOT_LADDER, Walk::WIDEST, &good, &CLOCK),
            Ok(check::SpotHeld {
                answered: 9,
                quoted,
                pinned,
                beaten: 0,
                refused: 0,
                nearest_ppm: Some(nearest),
                // A pool of a million atoms: no amount is worth enough
                // of them for its quotes to tell the rate.
                pointed: 0,
            }),
            "{input}"
        );
    }
    // A side with nothing has nothing to trade either way, and no quote:
    // every amount is refused for that.
    let mut empty = good.clone();
    empty.insert(BASE_VAULT, balance(BASE, 0));
    for input in [QUOTE, BASE] {
        assert_eq!(
            pool.at_spot(&query(&empty, input, 1_000, Mode::ExactIn)),
            Err(Refusal::NoDepth)
        );
        assert_eq!(
            check::spot(&*pool, &input, &SPOT_LADDER, Walk::WIDEST, &empty, &CLOCK),
            Ok(check::SpotHeld {
                refused: 9,
                ..check::SpotHeld::default()
            }),
            "{input}"
        );
    }
    // The check wants amounts.
    for amounts in [&[][..], &[5, 0][..]] {
        let err = check::spot(&*pool, &QUOTE, amounts, Walk::WIDEST, &good, &CLOCK).unwrap_err();
        assert!(err.contains("the check wants amounts"), "{err}");
    }
}

/// **Each way a spot answer can be something else than the page says is
/// caught**, by the clause it breaks: a price after the swap, a rounding
/// the other way, the other reserve, an answer that depends on the amount
/// or on the mode, a number for no swap, a number where the pool does not
/// trade, and none where it does.
#[test]
fn a_spot_answer_that_is_not_the_rate_fails_the_check() {
    let good = chain(EXAMPLE_INFO.program, 0);
    let honest = open(&EXAMPLE, &good);
    let verdict = |at_spot: Spot, quote: Quote, input: Address| {
        let pool = Spots {
            inner: Arc::clone(&honest),
            at_spot,
            quote,
        };
        check::spot(&pool, &input, &SPOT_LADDER, Walk::WIDEST, &good, &CLOCK)
    };
    let quotes: Quote = |pool, q| pool.quote(q);
    let failed_on = |at_spot: Spot, input: Address, words: &str| {
        let err = verdict(at_spot, quotes, input).expect_err("the lie passed");
        assert!(err.contains(words), "{err}");
    };
    // The honest answer through the same wrapper passes.
    assert!(verdict(|pool, q| pool.at_spot(q), quotes, QUOTE).is_ok());

    // The price after the swap: what the amount is quoted, not what it is
    // worth before. No quote beats it, and it is not linear.
    failed_on(
        |pool, q| match q.mode {
            Mode::ExactIn => pool.quote(q).map(|quoted| quoted.amount),
            Mode::ExactOut => pool.at_spot(q),
        },
        BASE,
        "not twice the answer",
    );
    // Rounded down as an input: twice an amount is worth an atom more
    // than twice the answer, or what it is worth costs less than it.
    failed_on(
        |pool, q| {
            let up = pool.at_spot(q)?;
            let exact = pool.at_spot(&Query {
                amount: q.amount.saturating_mul(4),
                ..*q
            })? == up.saturating_mul(4);
            Ok(if q.mode == Mode::ExactIn && !exact {
                up - 1
            } else {
                up
            })
        },
        QUOTE,
        "is worth",
    );
    // Rounded up as an output: what an amount costs is worth more than it.
    failed_on(
        |pool, q| {
            let down = pool.at_spot(q)?;
            Ok(if q.mode == Mode::ExactOut {
                down.saturating_add(1)
            } else {
                down
            })
        },
        QUOTE,
        "costs",
    );
    // The other reserve: the rate upside down. Where that is the lower
    // one, a quote pays more than it.
    failed_on(
        |pool, q| {
            let other = pool.pair().other(&q.input).ok_or(Refusal::NotThePool)?;
            pool.at_spot(&Query {
                input: other.mint,
                ..*q
            })
        },
        BASE,
        "more than the",
    );
    // An answer for no swap.
    failed_on(
        |pool, q| {
            if q.amount == 0 {
                Ok(0)
            } else {
                pool.at_spot(q)
            }
        },
        QUOTE,
        "an amount of zero",
    );
    // A stranger's mint refused as something else than the quote says.
    failed_on(
        |pool, q| {
            pool.at_spot(q).map_err(|refusal| match refusal {
                Refusal::NotThePool => Refusal::Degenerate("not a mint of the pool"),
                other => other,
            })
        },
        QUOTE,
        "a mint that is not the pool's",
    );
    // No depth for an amount the pool cannot fill: the answer depends on
    // the amount.
    failed_on(
        |pool, q| {
            if q.amount > 4_000_000 {
                Err(Refusal::NoDepth)
            } else {
                pool.at_spot(q)
            }
        },
        QUOTE,
        "depends on the pool's state alone",
    );
    // No answer where the venue does not pin: it depends on the mode.
    failed_on(
        |pool, q| {
            if q.mode == Mode::ExactOut && q.amount != 0 {
                Err(Refusal::Unsupported("no instruction pins this side"))
            } else {
                pool.at_spot(q)
            }
        },
        BASE,
        "depends on the pool's state alone",
    );
    // No answer at all, on a pool that quotes.
    failed_on(
        |_, q| {
            if q.amount == 0 {
                Err(Refusal::Degenerate("zero amount"))
            } else if q.input != BASE && q.input != QUOTE {
                Err(Refusal::NotThePool)
            } else {
                Err(Refusal::NoDepth)
            }
        },
        QUOTE,
        "has no spot answer",
    );
    // A smaller cost for a larger amount, at the one amount whose double
    // is past a u64: nothing else looks at it.
    failed_on(
        |pool, q| {
            let honest = pool.at_spot(q)?;
            Ok(
                if q.amount == u64::MAX / 2 + 1 && q.mode == Mode::ExactOut {
                    1
                } else {
                    honest
                },
            )
        },
        BASE,
        "and costs 1, less than",
    );
    // An answer of nothing for an amount of the input.
    failed_on(
        |pool, q| {
            let honest = pool.at_spot(q)?;
            Ok(if q.amount <= 3 && q.mode == Mode::ExactIn {
                0
            } else {
                honest
            })
        },
        QUOTE,
        "is worth nothing",
    );

    // A cost at half the rate the worth is at, on the side whose rate is
    // a whole number (four of quote for one of base): linear, never
    // falling, and what an amount is worth costs less than the amount.
    failed_on(
        |pool, q| {
            let honest = pool.at_spot(q)?;
            Ok(if q.mode == Mode::ExactOut {
                honest / 2
            } else {
                honest
            })
        },
        BASE,
        "and 4 of the output costs 0: less than 1",
    );
    // A worth at twice the rate the cost is at, on the same side: linear,
    // no quote beats it, and what an amount costs is worth more than the
    // amount.
    failed_on(
        |pool, q| {
            let honest = pool.at_spot(q)?;
            Ok(if q.mode == Mode::ExactIn {
                honest.saturating_mul(2)
            } else {
                honest
            })
        },
        BASE,
        "and 1 of the input is worth 8: more than 7",
    );
    // A cost that is not twice the cost of half the amount, at an amount
    // nothing else looks at: 2,000 of quote cost 500 of base, and 1,000
    // cost 250.
    failed_on(
        |pool, q| {
            let honest = pool.at_spot(q)?;
            Ok(if q.amount == 2_000 && q.mode == Mode::ExactOut {
                400
            } else {
                honest
            })
        },
        BASE,
        "1000 of the output costs 250 and twice as much 400: not twice the answer",
    );
    // Each bound of those clauses, to the atom. Twice the cost and two
    // atoms: one atom of rounding is allowed, not two.
    failed_on(
        |pool, q| {
            let honest = pool.at_spot(q)?;
            Ok(if q.amount == 2_000 && q.mode == Mode::ExactOut {
                502
            } else {
                honest
            })
        },
        BASE,
        "1000 of the output costs 250 and twice as much 502: not twice the answer",
    );
    // Twice the worth less two atoms.
    failed_on(
        |pool, q| {
            let honest = pool.at_spot(q)?;
            Ok(if q.amount == 2_000 && q.mode == Mode::ExactIn {
                7_998
            } else {
                honest
            })
        },
        BASE,
        "1000 of the input is worth 4000 and twice as much 7998: not twice the answer",
    );
    // What an amount is worth costs an atom less than the amount.
    failed_on(
        |pool, q| {
            let honest = pool.at_spot(q)?;
            Ok(if q.amount == 4_000 && q.mode == Mode::ExactOut {
                999
            } else {
                honest
            })
        },
        BASE,
        "1000 of the input is worth 4000, and 4000 of the output costs 999: less than 1000",
    );
    // What an amount costs is worth an atom more than the amount.
    failed_on(
        |pool, q| {
            let honest = pool.at_spot(q)?;
            Ok(if q.amount == 250 && q.mode == Mode::ExactIn {
                1_001
            } else {
                honest
            })
        },
        BASE,
        "1000 of the output costs 250, and 250 of the input is worth 1001: more than 1000",
    );
    // One atom more for an amount no ladder has, nor the double of one,
    // nor what one is worth or costs: the amount next to one. The check
    // asks it, and no one rate rounds to all the answers.
    failed_on(
        |pool, q| {
            let honest = pool.at_spot(q)?;
            Ok(if q.amount == 39_999 && q.mode == Mode::ExactIn {
                honest + 1
            } else {
                honest
            })
        },
        QUOTE,
        "no one rate gives both answers: 39999 of the input is worth 10001",
    );
    // The same where the rate is a whole number, four of quote for one
    // of base: the answer an atom over says the rate is over four, and
    // every other says four at most. Over is not at most.
    failed_on(
        |pool, q| {
            let honest = pool.at_spot(q)?;
            Ok(if q.amount == 39_999 && q.mode == Mode::ExactIn {
                honest + 1
            } else {
                honest
            })
        },
        BASE,
        "no one rate gives both answers: 39999 of the input is worth 159997",
    );
    // A quote that pays an atom more than its amount is worth.
    let dear: Quote = |pool, q| {
        let quoted = pool.quote(q)?;
        Ok(if q.amount == 1_000 && q.mode == Mode::ExactIn {
            Quoted {
                amount: pool.at_spot(q)? + 1,
                ..quoted
            }
        } else {
            quoted
        })
    };
    let err = verdict(|pool, q| pool.at_spot(q), dear, QUOTE).expect_err("the lie passed");
    assert!(
        err.contains("a quote of 1000 pays 251, more than the 250 it is worth"),
        "{err}"
    );
    // A pinned quote that takes less than its output costs at the spot
    // rate: a price before the swap is never dearer than the swap.
    let cheap: Quote = |pool, q| {
        let quoted = pool.quote(q)?;
        Ok(match q.mode {
            Mode::ExactOut => Quoted {
                amount: pool.at_spot(q)?.saturating_sub(1),
                ..quoted
            },
            Mode::ExactIn => quoted,
        })
    };
    let err = verdict(|pool, q| pool.at_spot(q), cheap, QUOTE).expect_err("the lie passed");
    assert!(err.contains("it costs at the spot rate"), "{err}");

    // An answer where the pool does not trade: the quote says so, of every
    // amount, and the spot answers a number.
    let closed: Quote = |pool, q| {
        pool.quote(q)
            .and(Err(Refusal::Inactive("the pool is closed")))
    };
    let err = verdict(|pool, q| pool.at_spot(q), closed, QUOTE).expect_err("the lie passed");
    assert!(err.contains("refused for the pool's state"), "{err}");
    // A side whose program pins only its output: no input is quoted, and
    // the outputs are held. Where one input is quoted all the same, whether
    // an input is depends on the amount.
    let pinned: Quote = |pool, q| match q.mode {
        Mode::ExactIn => pool
            .quote(q)
            .and(Err(Refusal::Unsupported("the program pins the output"))),
        Mode::ExactOut => pool.quote(q),
    };
    let held = verdict(|pool, q| pool.at_spot(q), pinned, QUOTE).unwrap();
    assert!(held.quoted == 0 && held.pinned > 0, "{held:?}");
    let some: Quote = |pool, q| match (q.mode, q.amount) {
        (Mode::ExactIn, 1_001..) => pool
            .quote(q)
            .and(Err(Refusal::Unsupported("the program pins the output"))),
        _ => pool.quote(q),
    };
    let err = verdict(|pool, q| pool.at_spot(q), some, QUOTE).expect_err("the lie passed");
    assert!(err.contains("depends on the side alone"), "{err}");
    // The side it does not pin has no such excuse.
    let err = verdict(|pool, q| pool.at_spot(q), pinned, BASE).expect_err("the lie passed");
    assert!(err.contains("refused for the pool's state"), "{err}");
    // Refused the same way, it passes, and holds nothing.
    let refuses: Spot = |pool, q| {
        pool.at_spot(q)
            .and(Err(Refusal::Inactive("the pool is closed")))
    };
    assert_eq!(
        verdict(refuses, closed, QUOTE),
        Ok(check::SpotHeld {
            refused: 9,
            ..check::SpotHeld::default()
        })
    );
}

/// The amounts at which the twins of the next test beat their answer: an
/// atom to a thousand, four of the ladder's on each side.
const SMALL: u64 = 1_000;

/// **The toy, beaten at small amounts**: in each of `modes`, its quotes
/// of [`SMALL`] or less pay `beats` atoms over the answer (exact-in) or
/// take `beats` under it (pinned), and it declares `declares` for an
/// amount of `declared_to` or less ([`Pool::small_trade_bound`]), nothing
/// past it. A twin that is `closed` has no spot answer, and quotes
/// nothing.
struct Beaten {
    inner: Arc<dyn Pool>,
    modes: &'static [Mode],
    beats: u64,
    declares: u64,
    declared_to: u64,
    closed: bool,
}

impl Pool for Beaten {
    fn info(&self) -> &'static Info {
        self.inner.info()
    }
    fn key(&self) -> Address {
        self.inner.key()
    }
    fn pair(&self) -> Pair {
        self.inner.pair()
    }
    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        self.inner.reads(input, walk, accounts)
    }
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let quoted = self.inner.quote(q)?;
        if self.closed {
            return Err(Refusal::Inactive("the pool is closed"));
        }
        if q.amount > SMALL || !self.modes.contains(&q.mode) {
            return Ok(quoted);
        }
        let answer = self.inner.at_spot(q)?;
        Ok(Quoted {
            amount: match q.mode {
                Mode::ExactIn => answer + self.beats,
                Mode::ExactOut => answer.saturating_sub(self.beats),
            },
            ..quoted
        })
    }
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let answer = self.inner.at_spot(q)?;
        if self.closed {
            return Err(Refusal::Inactive("the pool is closed"));
        }
        Ok(answer)
    }
    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        if q.amount <= self.declared_to {
            self.declares
        } else {
            0
        }
    }
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        self.inner.leg(req, accounts, clock)
    }
}

/// **A pool that beats its answer is held to the bound it declares**, at
/// each amount and each way: within it the check passes and counts the
/// quotes that beat it; an atom past it, or at an amount it declares
/// nothing for, it fails; a pinned quote the same; and a pool with no
/// spot answer declares no bound of it.
#[test]
fn a_swap_that_beats_its_answer_is_held_to_the_bound_its_pool_declares() {
    const BOTH: &[Mode] = &[Mode::ExactIn, Mode::ExactOut];
    let good = chain(EXAMPLE_INFO.program, 0);
    let honest = open(&EXAMPLE, &good);
    let verdict = |modes: &'static [Mode], beats: u64, declares: u64, declared_to: u64| {
        let pool = Beaten {
            inner: Arc::clone(&honest),
            modes,
            beats,
            declares,
            declared_to,
            closed: false,
        };
        check::spot(&pool, &QUOTE, &SPOT_LADDER, Walk::WIDEST, &good, &CLOCK)
    };
    let caught = |verdict: Result<check::SpotHeld, String>, words: &str| {
        let err = verdict.expect_err("the twin passed");
        assert!(err.contains(words), "{err}");
    };
    // The toy itself declares nothing.
    assert_eq!(
        honest.small_trade_bound(&query(&good, QUOTE, 7, Mode::ExactIn)),
        0
    );
    // Within the bound: three atoms over and under, three declared. The
    // two quotes and four pinned ones of the ladder's small amounts that
    // the toy prices beat their answer, and are held.
    let within = verdict(BOTH, 3, 3, SMALL).unwrap();
    assert_eq!(
        (within.quoted, within.pinned, within.beaten),
        (7, 6, 6),
        "{within:?}"
    );
    // Declared and not used: nothing beats.
    assert_eq!(verdict(BOTH, 0, 3, SMALL).map(|held| held.beaten), Ok(0));
    // An atom past it, each way.
    caught(
        verdict(&[Mode::ExactIn], 4, 3, SMALL),
        "a quote of 7 pays 6, more than the 2 it is worth at the spot rate, and the 3 the pool \
         declares a swap beats it by",
    );
    caught(
        verdict(&[Mode::ExactOut], 4, 3, SMALL),
        "a quote that pins 1 of the output takes 0, less than the 4 it costs at the spot rate, \
         and the 3 the pool declares a swap beats it by",
    );
    // Declared for fewer amounts than it beats at: the bound is the
    // amount's.
    caught(
        verdict(BOTH, 3, 3, SMALL - 1),
        "a quote of 1000 pays 253, more than the 250 it is worth at the spot rate",
    );
    // Beaten where nothing is declared: as any pool, it fails.
    caught(
        verdict(&[Mode::ExactIn], 1, 0, SMALL),
        "a quote of 7 pays 3, more than the 2 it is worth at the spot rate",
    );
    // No answer, and a bound declared: a bound of nothing is no bound.
    let closed = |declares: u64| {
        let pool = Beaten {
            inner: Arc::clone(&honest),
            modes: BOTH,
            beats: 0,
            declares,
            declared_to: SMALL,
            closed: true,
        };
        check::spot(&pool, &QUOTE, &SPOT_LADDER, Walk::WIDEST, &good, &CLOCK)
    };
    caught(
        closed(3),
        "has no spot answer (inactive: the pool is closed) and declares that a swap of 1, \
         ExactIn, beats it by 3",
    );
    // The same with nothing declared is held as any pool that is closed.
    assert_eq!(closed(0).map(|held| held.refused), Ok(9));
}

/// The fee the venue of the next test takes, of what it pays: one part in
/// 400, rounded up.
fn charged(paid: u64) -> u64 {
    paid - paid.div_ceil(400)
}

/// **A rate with a fee left out fails the check, where the pool is deep
/// enough for its quotes to tell.** The example venue takes no fee. Here
/// its quotes are charged one, a part in 400 of what they pay, on a pool
/// of a trillion atoms against four. The rate with the fee taken, 3.99 of
/// quote for one of base, passes, and the check says at how many amounts
/// the quotes pointed to it. The example's own rate, 4, is the rate with
/// the fee left out: every clause but the last passes it, since no quote
/// beats it and it is as linear as the right one. So is the rate with
/// half the fee. The quotes point to neither.
#[test]
fn a_rate_with_a_fee_left_out_fails_the_check() {
    let mut deep = chain(EXAMPLE_INFO.program, 0);
    deep.insert(BASE_VAULT, balance(BASE, 1_000_000_000_000));
    deep.insert(QUOTE_VAULT, balance(QUOTE, 4_000_000_000_000));
    let inner = open(&EXAMPLE, &deep);
    let charges: Quote = |pool, q| {
        let quoted = pool.quote(q)?;
        Ok(Quoted {
            amount: charged(quoted.amount),
            ..quoted
        })
    };
    // `amount` at `n / d` of quote for one of base, as an answer rounds.
    fn at(pool: &dyn Pool, q: &Query<'_>, n: u128, d: u128) -> Result<u64, Refusal> {
        pool.at_spot(q)?;
        let amount = u128::from(q.amount);
        let answer = match q.mode {
            Mode::ExactIn => (amount * n).div_ceil(d),
            Mode::ExactOut => amount * d / n,
        };
        Ok(u64::try_from(answer).unwrap_or(u64::MAX))
    }
    let ladder = [
        1,
        7,
        1_000,
        1_000_000,
        50_000_000,
        2_000_000_000,
        60_000_000_000,
        u64::MAX / 2 + 1,
    ];
    let verdict = |at_spot: Spot| {
        let pool = Spots {
            inner: Arc::clone(&inner),
            at_spot,
            quote: charges,
        };
        check::spot(&pool, &BASE, &ladder, Walk::WIDEST, &deep, &CLOCK)
    };
    // The fee taken: 4 · 399 / 400.
    assert_eq!(
        verdict(|pool, q| at(pool, q, 399, 100)),
        Ok(check::SpotHeld {
            answered: 8,
            quoted: 8,
            pinned: 0,
            beaten: 0,
            refused: 0,
            nearest_ppm: Some(2),
            pointed: 3,
        })
    );
    // The fee left out, and half of it: 4, and 4 · 799 / 800.
    for (n, d) in [(4, 1), (799, 200)] {
        let err = match n {
            4 => verdict(|pool, q| at(pool, q, 4, 1)),
            _ => verdict(|pool, q| at(pool, q, 799, 200)),
        }
        .expect_err("the lie passed");
        assert!(
            err.contains("point to") && err.contains("more than a part in 16384 apart"),
            "{n}/{d}: {err}"
        );
    }
    // Without the fee in its quotes the example's own rate is the right
    // one, and the quotes point to it.
    let plain = check::spot(&*inner, &BASE, &ladder, Walk::WIDEST, &deep, &CLOCK).unwrap();
    assert_eq!((plain.pointed, plain.nearest_ppm), (3, Some(1)));

    // Quotes on two curves point to no price, and the check holds nothing
    // by them: past 3.9 billion atoms this pool pays half for each atom
    // more, as a pool whose liquidity halves there. The one amount of the
    // ladder deep enough is quoted on the first curve, and its double and
    // its quadruple on the second: the two pairs disagree, the amount
    // does not tell, and the right answer is not failed for it.
    let kinked: Quote = |pool, q| {
        let quoted = pool.quote(q)?;
        let edge = 3_900_000_000;
        if q.mode == Mode::ExactOut || q.amount <= edge {
            return Ok(quoted);
        }
        let at_the_edge = pool.quote(&Query { amount: edge, ..*q })?.amount;
        Ok(Quoted {
            amount: at_the_edge + (quoted.amount - at_the_edge) / 2,
            ..quoted
        })
    };
    let pool = Spots {
        inner: Arc::clone(&inner),
        at_spot: |pool, q| pool.at_spot(q),
        quote: kinked,
    };
    let across = [1, 7, 1_000, 2_000_000_000, u64::MAX / 2 + 1];
    let held = check::spot(&pool, &BASE, &across, Walk::WIDEST, &deep, &CLOCK).unwrap();
    assert_eq!((held.quoted, held.pointed), (5, 0));
}

/// A mint that withholds a hundredth of a transfer, fifty atoms at most.
fn left_of_the_input(sent: u64) -> u64 {
    sent - sent.div_ceil(100).min(50)
}

/// A mint that withholds three hundredths of a transfer.
fn left_of_the_output(sent: u64) -> u64 {
    sent - (u128::from(sent) * 3).div_ceil(100) as u64
}

/// The least amount sent of which `left` leaves `wanted`, if any does.
fn sent_for(left: fn(u64) -> u64, wanted: u64) -> Option<u64> {
    let (mut under, mut reaches) = (0u64, u64::MAX);
    if left(under) >= wanted {
        return Some(under);
    }
    if left(reaches) < wanted {
        return None;
    }
    while reaches - under > 1 {
        let middle = under + (reaches - under) / 2;
        if left(middle) >= wanted {
            reaches = middle;
        } else {
            under = middle;
        }
    }
    Some(reaches)
}

/// **Where a mint withholds a part of a transfer, the answer takes it as
/// it is charged at the amount, and is one rate between the amounts the
/// pool itself moves** ([`check::spot_net`]). The example pool is put
/// between two such mints: the input's withholds a hundredth and fifty
/// atoms at most, the output's three hundredths. What an amount is worth
/// is what is left of what the pool sends for what arrives of it, and
/// what an amount costs is the least that leaves the pool enough.
///
/// - Given what the mints leave, the check passes it: one rate, four of
///   quote for one of base, gives every answer between those amounts.
/// - Without them it does not: between the trader's amounts the answers
///   are of no one rate, and an atom of which nothing arrives is worth
///   nothing.
/// - A fee that falls with size taken at no size, the hundredth past its
///   fifty atoms, is under what a swap is paid, and of no one rate
///   between the amounts the pool moves.
#[test]
fn an_answer_across_a_mint_that_withholds_is_one_rate_between_what_the_pool_moves() {
    let good = chain(EXAMPLE_INFO.program, 0);
    let inner = open(&EXAMPLE, &good);
    let quotes: Quote = |pool, q| {
        let taken = left_of_the_input(q.amount);
        if taken == 0 || q.mode == Mode::ExactOut {
            return pool.quote(q).and(Err(Refusal::NoDepth));
        }
        let quoted = pool.quote(&Query {
            amount: taken,
            ..*q
        })?;
        Ok(Quoted {
            amount: left_of_the_output(quoted.amount),
            ..quoted
        })
    };
    fn across(pool: &dyn Pool, q: &Query<'_>) -> Result<u64, Refusal> {
        // Refused as the pool refuses, for the mint and for nothing.
        pool.at_spot(q)?;
        match q.mode {
            Mode::ExactIn => {
                let taken = left_of_the_input(q.amount);
                if taken == 0 {
                    return Ok(0);
                }
                let sent = pool.at_spot(&Query {
                    amount: taken,
                    ..*q
                })?;
                Ok(if sent == u64::MAX {
                    sent
                } else {
                    left_of_the_output(sent)
                })
            }
            Mode::ExactOut => {
                let Some(sent) = sent_for(left_of_the_output, q.amount) else {
                    return Ok(u64::MAX);
                };
                let takes = pool.at_spot(&Query { amount: sent, ..*q })?;
                Ok(sent_for(left_of_the_input, takes).unwrap_or(u64::MAX))
            }
        }
    }
    let kept = check::Kept {
        input: &left_of_the_input,
        output: &left_of_the_output,
    };
    let held = |at_spot: Spot, kept: Option<&check::Kept<'_>>| {
        let pool = Spots {
            inner: Arc::clone(&inner),
            at_spot,
            quote: quotes,
        };
        check::spot_net(
            &pool,
            &BASE,
            &SPOT_LADDER,
            Walk::WIDEST,
            &good,
            &CLOCK,
            kept,
        )
    };
    // By hand: of 1,000 sent 990 arrive, the pool sends 3,960, and 3,841
    // are left; of 40,000 sent 39,950 arrive, past the fifty atoms.
    let pool = Spots {
        inner: Arc::clone(&inner),
        at_spot: across,
        quote: quotes,
    };
    let at = |amount: u64, mode: Mode| pool.at_spot(&query(&good, BASE, amount, mode));
    assert_eq!(at(1_000, Mode::ExactIn), Ok(3_841));
    assert_eq!(at(40_000, Mode::ExactIn), Ok(155_006));
    assert_eq!(at(1, Mode::ExactIn), Ok(0), "nothing arrives of one atom");
    // 3,841 left want 3,960 sent, which cost the pool 990, which 1,000
    // sent leave.
    assert_eq!(at(3_841, Mode::ExactOut), Ok(1_000));
    assert_eq!(
        held(across, Some(&kept)),
        Ok(check::SpotHeld {
            answered: 9,
            quoted: 8,
            pinned: 0,
            beaten: 0,
            refused: 0,
            nearest_ppm: Some(1_042),
            pointed: 0,
        })
    );
    // An atom either way of an answer is of no one rate with the others.
    // 1,000 sent are worth 3,841: 3,842 says the rate is over four.
    let an_atom_more: Spot = |pool, q| {
        let honest = across(pool, q)?;
        Ok(if q.amount == 1_000 && q.mode == Mode::ExactIn {
            honest + 1
        } else {
            honest
        })
    };
    // 3,841 left cost 1,000: 999 says the rate is over four, and 1,001
    // that it is under what the other answers say.
    let costs_less: Spot = |pool, q| {
        let honest = across(pool, q)?;
        Ok(if q.amount == 3_841 && q.mode == Mode::ExactOut {
            honest - 1
        } else {
            honest
        })
    };
    let costs_more: Spot = |pool, q| {
        let honest = across(pool, q)?;
        Ok(if q.amount == 3_841 && q.mode == Mode::ExactOut {
            honest + 1
        } else {
            honest
        })
    };
    for (lie, says) in [
        (an_atom_more, "1000 of the input is worth 3842"),
        (costs_less, "3841 of the output costs 999"),
        (costs_more, "3841 of the output costs 1001"),
    ] {
        let err = held(lie, Some(&kept)).expect_err("the lie passed");
        assert!(
            err.contains("no one rate gives both answers") && err.contains(says),
            "{err}"
        );
    }
    // Something for an amount of which nothing arrives.
    let for_nothing: Spot = |pool, q| {
        let honest = across(pool, q)?;
        Ok(if q.amount == 1 && q.mode == Mode::ExactIn {
            3
        } else {
            honest
        })
    };
    let err = held(for_nothing, Some(&kept)).expect_err("the lie passed");
    assert!(
        err.contains("1 of the input is worth 3, and its mint leaves nothing of the amount"),
        "{err}"
    );
    // Without what the mints leave, the same answers are held between
    // the trader's amounts, and fail.
    let err = held(across, None).expect_err("held with no mint");
    assert!(err.contains("is worth nothing at the spot rate"), "{err}");
    // The hundredth taken at no size: 99 parts in 100 of an amount past
    // the fifty atoms too, then the rate, then the output's mint.
    let at_no_size: Spot = |pool, q| {
        // Under the fifty atoms the two are one.
        if q.mode == Mode::ExactOut || q.amount <= 5_000 {
            return across(pool, q);
        }
        let taken = (u128::from(q.amount) * 99).div_ceil(100) as u64;
        let sent = pool.at_spot(&Query {
            amount: taken,
            ..*q
        })?;
        Ok(if sent == u64::MAX {
            sent
        } else {
            left_of_the_output(sent)
        })
    };
    let err = held(at_no_size, Some(&kept)).expect_err("the lie passed");
    assert!(err.contains("no one rate gives both answers"), "{err}");
}

// --- registry -----------------------------------------------------------------

static SAME_ID_INFO: Info = info(128, "Second", key(11));
static SAME_ID: Example = Example(&SAME_ID_INFO);
static SAME_PROGRAM_INFO: Info = info(130, "Third", key(9));
static SAME_PROGRAM: Example = Example(&SAME_PROGRAM_INFO);
/// "EX AMM" and the first module's "ex-amm" are one spelling.
static SAME_NAME_INFO: Info = Info {
    aliases: &["EX AMM"],
    ..info(131, "Fourth", key(12))
};
static SAME_NAME: Example = Example(&SAME_NAME_INFO);
/// The zero key is the System program: never a venue.
static NO_ROW_INFO: Info = info(132, "Fifth", Address::new_from_array([0; 32]));
static NO_ROW: Example = Example(&NO_ROW_INFO);
static TWO_WORDS_INFO: Info = info(133, "Two Words", key(13));
static TWO_WORDS: Example = Example(&TWO_WORDS_INFO);
static NO_NAME_INFO: Info = info(134, "", key(14));
static NO_NAME: Example = Example(&NO_NAME_INFO);
/// An alias with no letter or digit folds to nothing.
static BLANK_ALIAS_INFO: Info = Info {
    aliases: &["-- --"],
    ..info(135, "Sixth", key(15))
};
static BLANK_ALIAS: Example = Example(&BLANK_ALIAS_INFO);
/// The fee program the first module loads at 50,000 bytes, at another size.
static OTHER_IMAGE_INFO: Info = Info {
    also_loads: &[(FEE_PROGRAM, Image::Upgradeable(60_000))],
    ..info(136, "Seventh", key(16))
};
static OTHER_IMAGE: Example = Example(&OTHER_IMAGE_INFO);
/// The first module's own program, as a program this one also loads, at
/// another size.
static OTHER_IMAGE_OF_A_VENUE_INFO: Info = Info {
    also_loads: &[(key(9), Image::Account(1))],
    ..info(137, "Eighth", key(17))
};
static OTHER_IMAGE_OF_A_VENUE: Example = Example(&OTHER_IMAGE_OF_A_VENUE_INFO);
static LOADS_TWICE_INFO: Info = Info {
    also_loads: &[
        (FEE_PROGRAM, Image::Upgradeable(50_000)),
        (FEE_PROGRAM, Image::Upgradeable(50_000)),
    ],
    ..info(138, "Ninth", key(18))
};
static LOADS_TWICE: Example = Example(&LOADS_TWICE_INFO);
/// A venue whose instruction names two other programs.
static LOADS_TWO_INFO: Info = Info {
    also_loads: &[
        (FEE_PROGRAM, Image::Upgradeable(50_000)),
        (key(30), Image::Account(777)),
    ],
    ..info(140, "Eleventh", key(20))
};
static LOADS_TWO: Example = Example(&LOADS_TWO_INFO);
static LOADS_ITSELF_INFO: Info = Info {
    also_loads: &[(key(19), Image::Account(4_096))],
    ..info(139, "Tenth", key(19))
};
static LOADS_ITSELF: Example = Example(&LOADS_ITSELF_INFO);

fn registry(venues: &[&'static Example]) -> Result<Registry, RegistryError> {
    Registry::new(venues.iter().map(|v| *v as &'static dyn Venue))
}

fn is(found: Option<&'static dyn Venue>, want: &'static Info) -> bool {
    found.is_some_and(|v| std::ptr::eq(v.info(), want))
}

#[test]
fn a_registry_finds_a_venue_by_what_it_declares() {
    let r = registry(&[&EXAMPLE, &BOUND]).unwrap();
    assert_eq!(r.len(), 2);
    assert!(!r.is_empty());
    assert_eq!(format!("{r:?}"), r#"["Example", "Bound"]"#);
    assert!(is(r.by_id(VenueId(128)), &EXAMPLE_INFO));
    assert!(is(r.by_id(VenueId(129)), &BOUND_INFO));
    assert!(r.by_id(VenueId(130)).is_none());
    assert!(is(r.by_program(&key(10)), &BOUND_INFO));
    assert!(r.by_program(&key(11)).is_none());
    assert!(is(r.by_name("example"), &EXAMPLE_INFO));
    assert!(is(r.by_name("Ex.AMM"), &EXAMPLE_INFO));
    assert!(is(r.by_name("BOUND"), &BOUND_INFO));
    assert!(r.by_name("unbound").is_none());
    // A name with nothing to compare is nobody's.
    assert!(r.by_name("").is_none());
    assert!(r.by_name("?? --").is_none());
    // The image of a program a venue's instruction loads: each venue's
    // own, the one both name, and nobody else's.
    assert_eq!(r.image(&key(9)), Some(Image::Account(4_096)));
    assert_eq!(r.image(&key(10)), Some(Image::Account(4_096)));
    assert_eq!(r.image(&FEE_PROGRAM), Some(Image::Upgradeable(50_000)));
    assert_eq!(r.image(&key(11)), None);
    assert_eq!(registry(&[&EXAMPLE]).unwrap().image(&key(10)), None);
    // Every program a venue names, the last one too.
    let two = registry(&[&EXAMPLE, &LOADS_TWO]).unwrap();
    assert_eq!(two.image(&key(20)), Some(Image::Account(4_096)));
    assert_eq!(two.image(&FEE_PROGRAM), Some(Image::Upgradeable(50_000)));
    assert_eq!(two.image(&key(30)), Some(Image::Account(777)));

    let empty = registry(&[]).unwrap();
    assert!(empty.is_empty());
    assert!(empty.by_id(VenueId(128)).is_none());
}

/// An account is routed by its owner and its bytes, to every venue it
/// matters to: a pool to its one venue, a config two modules read to both,
/// in the order they were registered.
#[test]
fn an_account_is_told_to_every_venue_that_watches_it() {
    let r = registry(&[&EXAMPLE, &BOUND]).unwrap();
    let names = |owner: &Address, data: &[u8]| -> Vec<(&'static str, Role)> {
        r.roles(owner, data)
            .map(|(v, role)| (v.info().name, role))
            .collect()
    };
    let pool = pool_account(key(9), 0);
    assert_eq!(names(&pool.owner, &pool.data), [("Example", Role::Pool)]);
    assert_eq!(
        names(&FEE_PROGRAM, &[7, 0, 0]),
        [("Example", Role::Config), ("Bound", Role::Config)]
    );
    // Another venue's program, one byte short, one byte long, another
    // tag.
    assert_eq!(names(&key(10), &pool.data), [("Bound", Role::Pool)]);
    assert!(names(&key(12), &pool.data).is_empty());
    assert!(names(&pool.owner, &pool.data[..POOL_LEN - 1]).is_empty());
    let mut long = pool.data.to_vec();
    long.push(0);
    assert!(names(&pool.owner, &long).is_empty());
    assert!(names(&FEE_PROGRAM, &[8, 0, 0]).is_empty());
    // What a feed subscribes to: every filter of every module.
    assert_eq!(r.watches().count(), 4);

    let swapped = registry(&[&BOUND, &EXAMPLE]).unwrap();
    let first = swapped
        .roles(&FEE_PROGRAM, &[7])
        .next()
        .map(|(v, _)| v.info().name);
    assert_eq!(first, Some("Bound"));
}

#[test]
fn a_registry_refuses_two_modules_that_claim_one_thing() {
    assert_eq!(
        registry(&[&EXAMPLE, &SAME_ID]).err(),
        Some(RegistryError::Id(VenueId(128), "Example", "Second"))
    );
    assert_eq!(
        registry(&[&EXAMPLE, &SAME_PROGRAM]).err(),
        Some(RegistryError::Program(key(9), "Example", "Third"))
    );
    assert_eq!(
        registry(&[&EXAMPLE, &SAME_NAME]).err(),
        Some(RegistryError::Name(
            "examm".to_string(),
            "Example",
            "Fourth"
        ))
    );
    // One program at two sizes, as a program both load, or as one module's
    // venue and a program the other loads.
    assert_eq!(
        registry(&[&EXAMPLE, &OTHER_IMAGE]).err(),
        Some(RegistryError::Image(FEE_PROGRAM, "Example", "Seventh"))
    );
    assert_eq!(
        registry(&[&EXAMPLE, &OTHER_IMAGE_OF_A_VENUE]).err(),
        Some(RegistryError::Image(key(9), "Example", "Eighth"))
    );
    // Each of them is fine without the one it clashes with, and two modules
    // that load one program at one size are fine together.
    for alone in [
        &SAME_ID,
        &SAME_PROGRAM,
        &SAME_NAME,
        &OTHER_IMAGE,
        &OTHER_IMAGE_OF_A_VENUE,
    ] {
        assert!(registry(&[alone]).is_ok(), "{}", alone.0.name);
    }
    assert!(registry(&[&EXAMPLE, &BOUND]).is_ok());
    assert_eq!(
        registry(&[&EXAMPLE, &SAME_ID]).unwrap_err().to_string(),
        "Example and Second both have the number 128"
    );
}

#[test]
fn a_registry_refuses_a_module_no_build_can_hold() {
    assert_eq!(
        registry(&[&NO_ROW]).err(),
        Some(RegistryError::Row(
            "Fifth",
            RowError::Refused("ProgramDenylisted")
        ))
    );
    assert_eq!(
        registry(&[&TWO_WORDS]).err(),
        Some(RegistryError::Spelling("Two Words", "Two Words"))
    );
    assert_eq!(
        registry(&[&NO_NAME]).err(),
        Some(RegistryError::Spelling("", ""))
    );
    assert_eq!(
        registry(&[&BLANK_ALIAS]).err(),
        Some(RegistryError::Spelling("Sixth", "-- --"))
    );
    assert_eq!(
        registry(&[&LOADS_TWICE]).err(),
        Some(RegistryError::Image(FEE_PROGRAM, "Ninth", "Ninth"))
    );
    assert_eq!(
        registry(&[&LOADS_ITSELF]).err(),
        Some(RegistryError::Image(key(19), "Tenth", "Tenth"))
    );
    // It is refused wherever it stands in the list.
    assert!(registry(&[&EXAMPLE, &BLANK_ALIAS]).is_err());
    assert!(registry(&[&BLANK_ALIAS, &EXAMPLE]).is_err());
}

// --- what a pool works out -----------------------------------------------

/// How a pool that works its accounts out is wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flaw {
    None,
    /// It keeps nothing: its quotes read.
    KeepsNothing,
    /// It keeps a vault not held as one that holds nothing.
    Defaults,
    /// It uses what it kept on any accounts.
    AnyMoment,
    /// It works out of an account that is none of its reads.
    Strays,
    /// Its quotes depend on a mint's supply.
    Supply,
    /// They depend on a vault's lamports.
    Lamports,
    /// It refuses a vault not on chain as one not held.
    AbsentNotHeld,
    /// It refuses to open on a vault not on chain as one not held.
    OpensAbsentNotHeld,
}

/// The toy's pool, its two vaults kept as they were held.
struct Working {
    inner: Arc<dyn Pool>,
    flaw: Flaw,
    kept: Worked<[Held; 3]>,
}

/// The vaults and a mint as a pool kept them.
struct Kept<'a>(&'a [Held; 3]);

impl Accounts for Kept<'_> {
    fn get(&self, key: &Address) -> Held {
        match [BASE_VAULT, QUOTE_VAULT, BASE]
            .iter()
            .position(|k| k == key)
        {
            Some(at) => self.0[at].clone(),
            None => Held::NotHeld,
        }
    }
}

impl Working {
    fn ask<T>(
        &self,
        q: &Query<'_>,
        ask: impl Fn(&Query<'_>) -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        let kept = match self.flaw {
            Flaw::AnyMoment => self.kept.value(),
            _ => self.kept.at(q.accounts),
        };
        let read;
        let accounts: &dyn Accounts = match kept {
            Some(kept) => {
                read = Kept(kept);
                &read
            }
            None => q.accounts,
        };
        if self.flaw == Flaw::Supply
            && matches!(accounts.get(&BASE), Held::Present(a) if a.data[36..44] == [0; 8])
        {
            return Err(Refusal::NoDepth);
        }
        if self.flaw == Flaw::Lamports
            && matches!(accounts.get(&QUOTE_VAULT), Held::Present(a) if a.lamports == u64::MAX)
        {
            return Err(Refusal::NoDepth);
        }
        if self.flaw == Flaw::AbsentNotHeld && accounts.get(&BASE_VAULT) == Held::Absent {
            return Err(Refusal::NotHeld(BASE_VAULT));
        }
        ask(&Query { accounts, ..*q })
    }
}

impl Pool for Working {
    fn info(&self) -> &'static Info {
        self.inner.info()
    }
    fn key(&self) -> Address {
        self.inner.key()
    }
    fn pair(&self) -> Pair {
        self.inner.pair()
    }
    fn reads(&self, _: &Address, _: Walk, _: &dyn Accounts) -> Vec<Address> {
        match self.flaw {
            Flaw::Supply => vec![BASE_VAULT, QUOTE_VAULT, BASE],
            _ => vec![BASE_VAULT, QUOTE_VAULT],
        }
    }
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        self.ask(q, |q| self.inner.quote(q))
    }
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.ask(q, |q| self.inner.at_spot(q))
    }
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        self.inner.leg(req, accounts, clock)
    }
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        if self.flaw == Flaw::OpensAbsentNotHeld && accounts.get(&BASE_VAULT) == Held::Absent {
            return Some(Err(Refusal::NotHeld(BASE_VAULT)));
        }
        Some(working(self.flaw, accounts))
    }
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.kept = Worked::out(accounts, |accounts| {
            let vault = |key: &Address, mint: Address| match accounts.get(key) {
                Held::NotHeld if self.flaw == Flaw::Defaults => Held::Present(balance(mint, 0)),
                held => held,
            };
            if self.flaw == Flaw::Strays {
                accounts.get(&OTHER_WALLET);
            }
            let mint = match self.flaw {
                Flaw::Supply => accounts.get(&BASE),
                _ => Held::NotHeld,
            };
            [vault(&BASE_VAULT, BASE), vault(&QUOTE_VAULT, QUOTE), mint]
        });
        if self.flaw == Flaw::KeepsNothing {
            self.kept = Worked::NONE;
        }
    }
}

fn working(flaw: Flaw, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
    Ok(Arc::new(Working {
        inner: EXAMPLE.open(&Candidate::account(POOL), accounts)?,
        flaw,
        kept: Worked::NONE,
    }))
}

/// **What a pool works out is what it reads, and it reads nothing more**
/// ([`check::worked_out`]): a pool that keeps its two vaults is held on
/// its accounts and on each state one of them moves to; and each way to
/// be wrong about it is the check's error.
#[test]
fn what_a_pool_works_out_is_what_it_reads() {
    let mut chain = chain(EXAMPLE.info().program, 0);
    chain.insert(
        BASE,
        Account {
            data: Arc::from(vec![7u8; 82]),
            owner: TOKEN_PROGRAM,
            lamports: 1,
        },
    );
    let held = |flaw| {
        let pool = working(flaw, &chain).unwrap();
        check::worked_out(&*pool, &[1, 40_000, u64::MAX], &chain, &CLOCK)
    };
    let honest = held(Flaw::None).unwrap();
    // The state handed, its two vaults nine ways each, and its own
    // account changed where the pool opens.
    assert!(honest.states > 18, "{honest:?}");
    assert!(honest.priced > 100, "{honest:?}");
    for (flaw, says) in [
        (Flaw::KeepsNothing, "accounts read"),
        (Flaw::Defaults, "worked out"),
        (Flaw::AnyMoment, "worked out"),
        (Flaw::Strays, "which is not of its reads"),
        (Flaw::Supply, "worked out"),
        (Flaw::Lamports, "worked out"),
        (Flaw::AbsentNotHeld, "which is held absent"),
        (Flaw::OpensAbsentNotHeld, "opened again, refused not_held"),
    ] {
        let err = held(flaw).expect_err(&format!("{flaw:?}"));
        assert!(err.contains(says), "{flaw:?}: {err}");
    }
    // A pool that does not open again cannot be held.
    let pool = open(&EXAMPLE, &chain);
    let err = check::worked_out(&*pool, &[1], &chain, &CLOCK).unwrap_err();
    assert!(err.contains("does not open again"), "{err}");
}
