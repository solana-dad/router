//! **`/swap-instructions` on the wire**: a request read in today's order
//! into what is to be built, a client's plan checked as a chain before a
//! step of it is read, a client's spliced plans built as they are sent,
//! the fee and the slippage they are built with, every decline in today's
//! words, and a route built written byte for byte as clients have always
//! read it.
//!
//! The venues are the testkit's made-up three, in this order: Kit Vaults,
//! Kit Walk, Kit Curve.

use std::path::PathBuf;

use serde_json::{json, Value};

use dad_api::build::{self, BuildAsk, BuildStamp, Context, NoTickets, Tickets, Verified};
use dad_api::codes::Code;
use dad_api::labels::Venues;
use dad_api::parse::Refused;
use dad_api::plan;
use dad_api::priority::Source;
use dad_api::shapes::{BuildRequest, BuildResponse, InstructionJson, QuoteResponse, UserAccount};
use dad_api::{English, PinnedRoute, PinnedRoutes, PinnedStep, Plan, PricedFee, Ticket};
use dad_assembler::{BuildShape, Built, Declined, Fee, Form, Tip};
use dad_search::route::{Fixed, Flags};
use dad_venue::{AccountMeta, Address, Decline, Info, Instruction, Mode, Venue};

const SOL: &str = "So11111111111111111111111111111111111111112";
const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
const COIN: &str = "FVHSU2zLjLTF9qq9MHhV1FWiZpvQPtZiv9Yx3UyTKi78";
const WALLET: &str = "49djg8MbPrLZB3aTCEGuGF1PhmKGWuwc4UpoaYSH2X1t";
const RECIPIENT: &str = "7aPtZCC2MufBH3gGTFuAk2EarZRAuHd1FsTji6Bs2qKR";
const FEE_WALLET: &str = "8Z9MqLGcZ4j8xev7ingRsNqP71GhLByc5xttdpKBGMG6";
const CURVE_POOL: &str = "FP2qzPDohbTw6UgywCBuGfaZN7n8c9rBDUr1DfUh6Sy2";
const VAULTS_POOL: &str = "BunSyvrsdKsEegk8j166e5Fa54gYpuNtpHm7ouc84xPC";
const TIP_ACCOUNT: Address = Address::new_from_array([7; 32]);

fn key(text: &str) -> Address {
    text.parse().unwrap()
}

fn infos() -> [&'static Info; 3] {
    [
        dad_testkit::KIT_VAULTS.info(),
        dad_testkit::KIT_WALK.info(),
        dad_testkit::KIT_CURVE.info(),
    ]
}

fn golden(path: &str) -> String {
    let at = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(path);
    std::fs::read_to_string(&at).unwrap_or_else(|e| panic!("{}: {e}", at.display()))
}

/// A build request read with `tickets`.
fn read_with(body: Value, tickets: &dyn Tickets) -> Result<BuildAsk, Refused> {
    let infos = infos();
    let ctx = Context {
        venues: Venues::new(&infos, &English),
        tickets,
        tip_account: TIP_ACCOUNT,
        work: 1_024,
        limits: dad_search::guard::Limits::DEFAULT,
    };
    let req: BuildRequest = serde_json::from_value(body).unwrap();
    build::read(&req, &ctx)
}

fn read(body: Value) -> Result<BuildAsk, Refused> {
    read_with(body, &NoTickets)
}

fn pinned(plan: &Plan) -> &PinnedRoutes {
    match plan {
        Plan::Pinned(routes) => routes,
        other => panic!("not pinned: {other:?}"),
    }
}

/// A plan step as a client writes it.
fn step(
    pool: &str,
    label: &str,
    (input, output): (&str, &str),
    (amount_in, amount_out): (u64, u64),
) -> Value {
    json!({
        "swapInfo": {
            "ammKey": pool, "label": label, "inputMint": input, "outputMint": output,
            "inAmount": amount_in.to_string(), "outAmount": amount_out.to_string()
        },
        "percent": 100, "bps": 10000
    })
}

fn quote_of(input: &str, output: &str, plan: Vec<Value>) -> Value {
    json!({
        "inputMint": input, "inAmount": "1000", "outputMint": output, "outAmount": "900",
        "otherAmountThreshold": "891", "swapMode": "ExactIn", "slippageBps": 100,
        "priceImpactPct": "0", "routePlan": plan
    })
}

/// What a quote sent back is refused with, or the routes it is.
fn plan_of(quote: Value) -> Result<PinnedRoutes, String> {
    let infos = infos();
    let quote: QuoteResponse = serde_json::from_value(quote).unwrap();
    plan::pinned(&quote, &Venues::new(&infos, &English)).map_err(|refused| {
        assert_eq!(refused.code, Code::BadRequest);
        refused.detail
    })
}

/// **A plan of hundreds of steps is refused on its count, before a step
/// of it is read**: the steps here name no venue this build has and no
/// pool that reads, and the refusal is the count's, with today's
/// sentence. Read step by step it would be refused for the first step's
/// venue instead, after reading it; and nothing else of the request
/// would have been looked at first.
#[test]
fn a_plan_of_hundreds_of_steps_is_refused_before_a_step_is_read() {
    let unread = |n: usize| {
        let plan = (0..n)
            .map(|_| step("not a pool", "Elsewhere", (SOL, SOL), (1, 1)))
            .collect();
        quote_of(SOL, USDC, plan)
    };
    assert_eq!(
        plan_of(unread(200)).unwrap_err(),
        "routePlan: 200 steps, at most 4 per route and 8 in all"
    );
    assert_eq!(
        plan_of(unread(9)).unwrap_err(),
        "routePlan: 9 steps, at most 4 per route and 8 in all"
    );
    // At the count one transaction carries, the steps are read.
    assert_eq!(plan_of(unread(8)).unwrap_err(), "unknown dex Elsewhere");
    // Through the whole request: the count is the first word said.
    let refused = read(json!({"userPublicKey": WALLET, "quoteResponse": unread(200)})).unwrap_err();
    assert_eq!(
        refused.detail,
        "routePlan: 200 steps, at most 4 per route and 8 in all"
    );
    // Five steps in one route are read up to the fifth.
    let five = (0..5)
        .map(|_| step(VAULTS_POOL, "Kit Vaults", (SOL, SOL), (1, 1)))
        .collect();
    assert_eq!(
        plan_of(quote_of(SOL, USDC, five)).unwrap_err(),
        "routePlan[4]: a route has at most 4 steps"
    );
}

/// **Each check of a plan, in today's words.**
#[test]
fn a_plan_is_held_to_a_chain_in_todays_words() {
    let one = |s: Value| quote_of(SOL, USDC, vec![s]);
    let good = step(VAULTS_POOL, "Kit Vaults", (SOL, USDC), (1000, 900));
    assert!(plan_of(one(good.clone())).is_ok());
    let mut q = one(good.clone());
    q["routePlan"] = json!([]);
    assert_eq!(plan_of(q).unwrap_err(), "quoteResponse.routePlan is empty");
    let mut q = one(good.clone());
    q["swapMode"] = json!("Sideways");
    assert_eq!(
        plan_of(q).unwrap_err(),
        r#"swapMode "Sideways": ExactIn | ExactOut"#
    );
    let mut q = one(good.clone());
    q["slippageBps"] = json!(10_001);
    assert_eq!(
        plan_of(q).unwrap_err(),
        "quoteResponse.slippageBps above 10000"
    );
    let mut s = good.clone();
    s["swapInfo"]["label"] = json!("");
    assert_eq!(
        plan_of(one(s)).unwrap_err(),
        "routePlan[0].swapInfo.label missing"
    );
    let mut s = good.clone();
    s["swapInfo"]["label"] = json!("\u{dc}ber");
    assert_eq!(plan_of(one(s)).unwrap_err(), "unknown dex \\u{dc}ber");
    let mut s = good.clone();
    s["swapInfo"]["inputMint"] = json!(COIN);
    assert_eq!(
        plan_of(one(s)).unwrap_err(),
        format!("routePlan[0].swapInfo.inputMint: a route is a chain, {SOL} expected")
    );
    let mut s = good.clone();
    s["swapInfo"]["ammKey"] = json!("x");
    assert_eq!(plan_of(one(s)).unwrap_err(), "routePlan[0].swapInfo.ammKey");
    let mut s = good.clone();
    s["swapInfo"]["outAmount"] = json!("9x");
    assert_eq!(plan_of(one(s)).unwrap_err(), "not a u64: 9x");
    let mut s = good.clone();
    s["swapInfo"]["outputMint"] = json!(COIN);
    assert_eq!(
        plan_of(one(s)).unwrap_err(),
        "routePlan: a route ends on outputMint"
    );
    let mut s = good.clone();
    s["bps"] = json!(6000);
    assert_eq!(
        plan_of(one(s)).unwrap_err(),
        "routePlan: a single route is not a split: its percent is 100"
    );
    let second = |percent: u8| {
        let mut s = step(
            "Bpw6BYX6DRo8PQpGXifR37xiPdFviVP61shaoY61Fy2C",
            "Kit Walk",
            (USDC, COIN),
            (900, 5),
        );
        s["percent"] = json!(percent);
        s.as_object_mut().unwrap().remove("bps");
        s
    };
    let mut q = quote_of(SOL, COIN, vec![good.clone(), second(50)]);
    assert_eq!(
        plan_of(q.clone()).unwrap_err(),
        "routePlan[1].percent: only the first step of a route carries its share"
    );
    q["routePlan"][1] = second(100);
    assert!(plan_of(q).is_ok());
    // Two routes: a split this router serves, or not.
    let half = |pool: &str, amount_in: u64, amount_out: u64, bps: u16| {
        let mut s = step(pool, "Kit Vaults", (SOL, USDC), (amount_in, amount_out));
        s["bps"] = json!(bps);
        s
    };
    let mut q = quote_of(
        SOL,
        USDC,
        vec![
            half(VAULTS_POOL, 600, 540, 6000),
            half(CURVE_POOL, 400, 360, 4000),
        ],
    );
    let split = plan_of(q.clone()).unwrap();
    assert_eq!(
        split.routes.iter().map(|r| r.share_bps).collect::<Vec<_>>(),
        [6_000, 4_000]
    );
    q["inAmount"] = json!("999");
    assert_eq!(
        plan_of(q).unwrap_err(),
        "routePlan: not a split this router serves"
    );
    // With a fee on the input, each route's deposit is the least that
    // leaves its first step its input: 606 and 404 at 1 %.
    let mut fee = quote_of(
        SOL,
        USDC,
        vec![
            half(VAULTS_POOL, 600, 540, 6000),
            half(CURVE_POOL, 400, 360, 4000),
        ],
    );
    fee["platformFee"] = json!({"amount": "10", "feeBps": 100, "feeMint": SOL});
    fee["inAmount"] = json!("1010");
    let priced = plan_of(fee.clone()).unwrap();
    assert_eq!((priced.amount_in, priced.amount_out), (1_010, 900));
    fee["inAmount"] = json!("1000");
    assert_eq!(
        plan_of(fee).unwrap_err(),
        "routePlan: not a split this router serves"
    );
    // Up to four routes, and never five.
    let three = quote_of(
        SOL,
        USDC,
        vec![
            half(VAULTS_POOL, 300, 270, 3000),
            half(CURVE_POOL, 300, 270, 3000),
            half(VAULTS_POOL, 400, 360, 4000),
        ],
    );
    let split = plan_of(three).unwrap();
    assert_eq!(
        split.routes.iter().map(|r| r.share_bps).collect::<Vec<_>>(),
        [3_000, 3_000, 4_000]
    );
    let five = quote_of(
        SOL,
        USDC,
        (0..5).map(|_| half(VAULTS_POOL, 200, 180, 2000)).collect(),
    );
    assert_eq!(
        plan_of(five).unwrap_err(),
        "routePlan: at most 4 routes are served"
    );
    // A fee priced: on one of the two mints, at a measure charged.
    let mut q = one(good);
    q["platformFee"] = json!({"amount": "10", "feeBps": 100, "feeMint": COIN});
    assert_eq!(
        plan_of(q.clone()).unwrap_err(),
        "quoteResponse.platformFee.feeMint is neither inputMint nor outputMint"
    );
    q["platformFee"]["feeMint"] = json!(SOL);
    q["platformFee"]["feeBps"] = json!(1_500);
    assert_eq!(
        plan_of(q.clone()).unwrap_err(),
        "quoteResponse.platformFee.feeBps is not a fee the program charges"
    );
    q["platformFee"]["feeBps"] = json!(100);
    let priced = plan_of(q.clone()).unwrap();
    assert_eq!(
        (priced.fee, priced.amount_in, priced.amount_out),
        (
            Some(PricedFee {
                bps: 100,
                on_input: true
            }),
            1_000,
            900
        )
    );
    // No `feeMint`: a quote that did not price it.
    q["platformFee"] = json!({"amount": "10", "feeBps": 100});
    assert_eq!(plan_of(q).unwrap().fee, None);
}

/// **A client's two spliced plans are planned as today**: a cycle
/// from a buy and a sell, on one pool twice, which may lose unless it
/// names a `minProfit`, and a chain through a pair with the fee of its first leg. Both bodies are written
/// as the client writes them: no `quoteId`, no `timeTaken`, a
/// `priceImpactPct` of its own arithmetic, the floor on the last step.
#[test]
fn a_clients_two_spliced_bodies_are_planned_as_they_are_sent() {
    // The cycle: out of SOL into the coin and back, on one curve, the
    // last step written down to the floor; a fee only the build asks for.
    let cycle = json!({
        "userPublicKey": WALLET,
        "wrapAndUnwrapSol": true,
        "serialize": false,
        "quoteResponse": {
            "inputMint": SOL, "outputMint": SOL,
            "inAmount": "100000000", "outAmount": "97040000",
            "otherAmountThreshold": "96069600", "swapMode": "ExactIn", "slippageBps": 100,
            "priceImpactPct": "0.0296",
            "routePlan": [
                step(CURVE_POOL, "Kit Curve", (SOL, COIN), (100_000_000, 3_400_000_000_000)),
                step(CURVE_POOL, "Kit Curve", (COIN, SOL), (3_400_000_000_000, 97_040_000)),
            ],
            "contextSlot": 412000777
        },
        "feeAccount": FEE_WALLET,
        "feeBps": 100,
        "tipWallet": RECIPIENT,
        "tipLamports": 50_000
    });
    // Asked with a profit, even zero, the same loss is no cycle; a cycle
    // that pays it is planned with its profit.
    let mut protected = cycle.clone();
    protected["quoteResponse"]["minProfit"] = json!("0");
    assert_eq!(read(protected.clone()).unwrap_err().code, Code::NoCycle);
    let quote = &mut protected["quoteResponse"];
    quote["outAmount"] = json!("100000100");
    quote["otherAmountThreshold"] = json!("100000100");
    quote["minProfit"] = json!("100");
    quote["routePlan"][1]["swapInfo"]["outAmount"] = json!("100000100");
    let paid = read(protected).unwrap();
    let paid = pinned(&paid.plan);
    assert_eq!(
        (paid.amount_in, paid.amount_out, paid.min_profit),
        (100_000_000, 100_000_100, Some(100))
    );
    let ask = read(cycle).unwrap();
    let routes = pinned(&ask.plan);
    assert_eq!(routes.input, routes.output);
    assert_eq!(routes.routes.len(), 1);
    let steps = &routes.routes[0].steps;
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0].pool, steps[1].pool);
    assert_eq!((steps[0].output, steps[1].input), (key(COIN), key(COIN)));
    // It loses, and is built: the floor is the client's.
    assert_eq!(
        (routes.amount_in, routes.amount_out, routes.min_profit),
        (100_000_000, 97_040_000, None)
    );
    assert_eq!((routes.fee, routes.quote_id.as_deref()), (None, None));
    assert_eq!(
        ask.fee(routes),
        Some(Fee {
            wallet: key(FEE_WALLET),
            bps: 100,
            on_input: true,
            priced: None
        })
    );
    assert_eq!(
        ask.tip,
        Some(Tip {
            to: key(RECIPIENT),
            lamports: 50_000
        })
    );
    assert_eq!(ask.slippage_bps(routes), 100);

    // Through a pair: SOL to USDC to the coin, the fee priced into the
    // first leg on the input.
    let through = json!({
        "userPublicKey": WALLET,
        "wrapAndUnwrapSol": true,
        "serialize": false,
        "quoteResponse": {
            "inputMint": SOL, "outputMint": COIN,
            "inAmount": "1000000000", "outAmount": "70123456789",
            "otherAmountThreshold": "69422222221", "swapMode": "ExactIn", "slippageBps": 100,
            "priceImpactPct": "0.0024000000000000002",
            "routePlan": [
                step(VAULTS_POOL, "Kit Vaults", (SOL, USDC), (990_000_000, 164_000_000)),
                step(CURVE_POOL, "Kit Curve", (USDC, COIN), (164_000_000, 70_123_456_789)),
            ],
            "platformFee": {"amount": "10000000", "feeBps": 100, "feeMint": SOL},
            "contextSlot": 412000700
        },
        "feeAccount": FEE_WALLET,
        "feeBps": 100
    });
    let ask = read(through.clone()).unwrap();
    let routes = pinned(&ask.plan);
    assert_eq!((routes.input, routes.output), (key(SOL), key(COIN)));
    assert_eq!(routes.routes[0].steps.len(), 2);
    assert_eq!(
        routes.fee,
        Some(PricedFee {
            bps: 100,
            on_input: true
        })
    );
    assert_eq!(
        (routes.amount_in, routes.amount_out),
        (1_000_000_000, 70_123_456_789)
    );
    assert_eq!(
        ask.fee(routes),
        Some(Fee {
            wallet: key(FEE_WALLET),
            bps: 100,
            on_input: true,
            priced: Some(1_000_000_000)
        })
    );
    // Its fee was priced: the build must be sent its wallet.
    let mut no_wallet = through;
    no_wallet.as_object_mut().unwrap().remove("feeAccount");
    let refused = read(no_wallet).unwrap_err();
    assert_eq!(
        (refused.code, refused.detail.as_str()),
        (
            Code::QuoteMismatch,
            "feeAccount is required: the quote priced a platform fee"
        )
    );
}

/// A ticket verifier that answers one ticket, or the refusal it is given.
struct Signed(Result<Ticket, Refused>);

impl Tickets for Signed {
    fn verify(&self, _ticket: &str) -> Result<Verified, Refused> {
        self.0.clone().map(|ticket| Verified {
            input_mint: ticket.routes.input.to_string(),
            output_mint: ticket.routes.output.to_string(),
            ticket: Ok(ticket),
        })
    }
}

fn ticket(fee: Option<PricedFee>) -> Ticket {
    Ticket {
        version: 2,
        routes: PinnedRoutes {
            input: key(SOL),
            output: key(USDC),
            mode: Mode::ExactIn,
            amount_in: 1_000,
            amount_out: 900,
            slippage_bps: 50,
            min_profit: None,
            routes: vec![PinnedRoute {
                steps: vec![PinnedStep {
                    pool: key(VAULTS_POOL),
                    venue: dad_testkit::VAULTS_ID,
                    input: key(SOL),
                    output: key(USDC),
                    amount_in: 1_000,
                    amount_out: 900,
                    walk_steps: None,
                }],
                share_bps: 10_000,
            }],
            fee,
            requested: None,
            quote_id: Some("5f3c2a1000000007".into()),
        },
        flags: Flags::NONE,
        measured: None,
        expires_at_unix: 1_790_000_060,
    }
}

/// **A build request is read in today's order, each refusal in today's
/// words**: the first wrong thing a request says is the one answered.
#[test]
fn a_build_request_is_read_in_todays_order() {
    let words = |body: Value| {
        let refused = read(body).unwrap_err();
        (refused.code, refused.detail)
    };
    let bad = |text: &str| (Code::BadRequest, text.to_string());
    assert_eq!(
        words(json!({"asLegacyTransaction": true})),
        bad("asLegacyTransaction is not served: this router emits v1")
    );
    assert_eq!(
        words(json!({"userPublicKey": ""})),
        bad("userPublicKey is required")
    );
    assert_eq!(words(json!({})), bad("userPublicKey is required"));
    assert_eq!(
        words(json!({"wallet": "x"})),
        bad("userPublicKey is not a base58 address")
    );
    assert_eq!(
        words(json!({"wallet": WALLET, "recipient": "x"})),
        bad("destinationTokenAccount is not a base58 address")
    );
    assert_eq!(
        words(json!({"wallet": WALLET, "txVersion": 0})),
        bad("txVersion 0 is not served: this router emits v1")
    );
    assert_eq!(
        words(json!({"wallet": WALLET, "txVersion": 2})),
        bad("txVersion 2 does not exist: use 1")
    );
    // The pair: what it needs, in order.
    assert_eq!(
        words(json!({"wallet": WALLET})),
        bad("inputMint is required without quoteResponse")
    );
    assert_eq!(
        words(json!({"wallet": WALLET, "inputMint": SOL})),
        bad("outputMint is required without quoteResponse")
    );
    assert_eq!(
        words(json!({"wallet": WALLET, "inputMint": SOL, "outputMint": USDC})),
        bad("amount is required without quoteResponse")
    );
    let pair = json!({"wallet": WALLET, "inputMint": SOL, "outputMint": USDC, "amount": "1000"});
    let with = |more: Value| {
        let mut body = pair.clone();
        for (k, v) in more.as_object().unwrap() {
            body[k] = v.clone();
        }
        body
    };
    assert_eq!(
        words(with(json!({"dexes": "Elsewhere"}))),
        bad("includeDex names no venue this router serves: Elsewhere")
    );
    assert_eq!(
        words(with(
            json!({"swapMode": "ExactOut", "feeAccount": FEE_WALLET, "feeBps": 5, "feeOnInput": false})
        )),
        bad("an exact-out platform fee is charged on the input")
    );
    // Without `feeAccount` no fee is read, and none is taken.
    assert!(read(with(
        json!({"swapMode": "ExactOut", "feeBps": 5, "feeOnInput": false})
    ))
    .is_ok());
    assert_eq!(
        words(with(json!({"feeAccount": "x"}))),
        bad("feeAccount is not a base58 address")
    );
    assert_eq!(
        words(with(json!({"tipWallet": "x", "tipLamports": 1}))),
        bad("tipWallet is not a base58 address")
    );
    assert_eq!(
        words(with(json!({"userAccounts": {"x": "absent"}}))),
        bad("userAccounts: x is not a base58 address")
    );
    // Before the fee and the tip, the plan.
    assert_eq!(
        words(with(json!({"feeAccount": "x", "dexes": "Elsewhere"}))),
        bad("includeDex names no venue this router serves: Elsewhere")
    );
    // A quote sent back, against the request's mints.
    let quote = serde_json::from_str::<Value>(&golden("answers/quote-exact-in.json")).unwrap();
    assert_eq!(
        words(json!({"wallet": WALLET, "quoteResponse": quote, "inputMint": USDC})),
        (
            Code::QuoteMismatch,
            "quoteResponse.inputMint differs from the request".into()
        )
    );
    assert_eq!(
        words(json!({"wallet": WALLET, "quoteResponse": quote, "outputMint": SOL})),
        (
            Code::QuoteMismatch,
            "quoteResponse.outputMint differs from the request".into()
        )
    );
    // Its fee, as it priced it.
    let priced = json!({"wallet": WALLET, "quoteResponse": quote, "feeAccount": FEE_WALLET});
    assert!(read(priced.clone()).is_ok());
    let mut other = priced.clone();
    other["feeBps"] = json!(20);
    assert_eq!(
        words(other),
        (
            Code::QuoteMismatch,
            "feeBps differs from the platform fee the quote priced".into()
        )
    );
    let mut other = priced;
    other["feeOnInput"] = json!(false);
    assert_eq!(
        words(other),
        (
            Code::QuoteMismatch,
            "feeOnInput differs from the side the quote priced the fee on".into()
        )
    );
    // A ticket: verified, then held to the request.
    assert_eq!(
        words(json!({"wallet": WALLET, "routeTicket": "a.b"})),
        (
            Code::InvalidRouteTicket,
            "tickets are disabled on this host".into()
        )
    );
    let signed = Signed(Ok(ticket(None)));
    let by_ticket = |more: Value| {
        let mut body = json!({"wallet": WALLET, "routeTicket": "a.b"});
        for (k, v) in more.as_object().unwrap() {
            body[k] = v.clone();
        }
        read_with(body, &signed)
    };
    assert!(matches!(
        by_ticket(json!({})).unwrap().plan,
        Plan::Ticket(_)
    ));
    let mismatch = |more| {
        let refused = by_ticket(more).unwrap_err();
        (refused.code, refused.detail)
    };
    assert_eq!(
        mismatch(json!({"inputMint": USDC})),
        (
            Code::RouteTicketMismatch,
            "ticket mints differ from the request".into()
        )
    );
    assert_eq!(
        mismatch(json!({"amount": 999})),
        (
            Code::RouteTicketMismatch,
            "ticket amount differs from the request".into()
        )
    );
    assert!(by_ticket(json!({"amount": 1_000, "inputMint": SOL})).is_ok());
    let expired = Signed(Err(Refused::new(Code::RouteExpired, "Expired")));
    let refused = read_with(json!({"wallet": WALLET, "routeTicket": "a.b"}), &expired).unwrap_err();
    assert_eq!(refused.reply(&English, None).status, 409);
    // A ticket's fee is as priced as a quote's.
    let priced = Signed(Ok(ticket(Some(PricedFee {
        bps: 50,
        on_input: true,
    }))));
    let refused = read_with(json!({"wallet": WALLET, "routeTicket": "a.b"}), &priced).unwrap_err();
    assert_eq!(refused.code, Code::QuoteMismatch);
    // A quote sent back wins over a ticket, which wins over the pair.
    let both = read_with(
        json!({"wallet": WALLET, "routeTicket": "a.b", "quoteResponse": quote, "feeAccount": FEE_WALLET, "inputMint": SOL, "outputMint": COIN, "amount": 1}),
        &signed,
    )
    .unwrap();
    assert!(matches!(both.plan, Plan::Pinned(_)));
}

/// **What a build request asks, beside its plan**: the wallets, the wrap,
/// the slippage that replaces a plan's, the priority and the tip, the
/// flags acknowledged, the client's own accounts, the limits; a pair
/// quoted for the build as `/quote` reads it.
#[test]
fn a_build_request_says_how_to_build() {
    let pair = read(serde_json::from_str(&golden("requests/build-pair.json")).unwrap()).unwrap();
    let Plan::Pair(ask) = pair.plan else {
        panic!("{:?}", pair.plan)
    };
    assert_eq!(
        (ask.input, ask.output, ask.mode),
        (key(SOL), key(USDC), Mode::ExactOut)
    );
    // Exact-out, 20 bps on the input: the search is asked the output.
    assert_eq!(
        (ask.amount, ask.slippage_bps, ask.max_steps),
        (100_000_000, 30, 1)
    );
    assert!(
        ask.venues.has(dad_search::market::VenueIx(0))
            && !ask.venues.has(dad_search::market::VenueIx(1))
    );
    assert_eq!(ask.reserve_keys, 1);
    assert_eq!(
        pair.pair_fee,
        Some(PricedFee {
            bps: 20,
            on_input: true
        })
    );
    assert_eq!((pair.trader, pair.recipient), (key(WALLET), key(RECIPIENT)));
    assert!(!pair.wrap_sol && !pair.serialize);
    let quoted = pair.pair().unwrap();
    assert_eq!(
        (quoted.requested, quoted.fee, quoted.tip),
        (100_000_000, pair.pair_fee, false)
    );

    let hints = read(json!({
        "userPublicKey": WALLET,
        "quoteResponse": serde_json::from_str::<Value>(&golden("answers/quote-exact-out.json")).unwrap(),
        "slippageBps": 20_000,
        "acknowledge": ["fee_over_limit", "migrating", "nonsense"],
        "userAccounts": {RECIPIENT: "absent", WALLET: "systemFunded"},
        "maxFeeBps": "1500",
        "prioritizationFeeLamports": {"jitoTipLamports": 10_000}
    }))
    .unwrap();
    let routes = pinned(&hints.plan);
    assert_eq!(routes.slippage_bps, 100);
    assert_eq!(hints.slippage_bps(routes), 10_000);
    assert_eq!(
        hints.acknowledged,
        Flags::FEE_OVER_LIMIT.with(Flags::MIGRATING)
    );
    assert_eq!(
        hints.user_accounts,
        [
            (key(WALLET), UserAccount::SystemFunded),
            (key(RECIPIENT), UserAccount::Absent)
        ]
    );
    assert_eq!(hints.limits.fee_bps, 1_500);
    assert_eq!(
        hints.tip,
        Some(Tip {
            to: TIP_ACCOUNT,
            lamports: 10_000
        })
    );
    assert!(hints.wrap_sol && hints.recipient == hints.trader);
    // An unpriced fee: the request's, or the quote's; exact-out on the
    // input; exact-in on a coin's output.
    let mut unpriced =
        serde_json::from_str::<Value>(&golden("answers/quote-exact-out.json")).unwrap();
    unpriced["platformFee"] = json!({"amount": "0", "feeBps": 30});
    let ask = read(json!({"wallet": WALLET, "quoteResponse": unpriced, "feeAccount": FEE_WALLET}))
        .unwrap();
    assert_eq!(
        ask.fee(pinned(&ask.plan)),
        Some(Fee {
            wallet: key(FEE_WALLET),
            bps: 30,
            on_input: true,
            priced: None
        })
    );
    let sell = quote_of(
        COIN,
        SOL,
        vec![step(CURVE_POOL, "Kit Curve", (COIN, SOL), (1000, 900))],
    );
    let ask = read(
        json!({"wallet": WALLET, "quoteResponse": sell, "feeAccount": FEE_WALLET, "feeBps": 40}),
    )
    .unwrap();
    assert_eq!(ask.fee(pinned(&ask.plan)).map(|f| f.on_input), Some(false));
    let ask = read(json!({"wallet": WALLET, "quoteResponse": sell, "feeBps": 40})).unwrap();
    assert_eq!(ask.fee(pinned(&ask.plan)), None);
}

fn base64(text: &str) -> Vec<u8> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => panic!("not base64: {}", c as char),
    };
    let mut out = Vec::new();
    for chunk in text.trim_end_matches('=').as_bytes().chunks(4) {
        let mut group = 0u32;
        for (at, c) in chunk.iter().enumerate() {
            group |= u32::from(value(*c)) << (18 - 6 * at);
        }
        out.extend(&group.to_be_bytes()[1..chunk.len()]);
    }
    out
}

fn instruction(written: &InstructionJson) -> Instruction {
    Instruction {
        program_id: key(&written.program_id),
        accounts: written
            .accounts
            .iter()
            .map(|a| AccountMeta {
                pubkey: key(&a.pubkey),
                is_signer: a.is_signer,
                is_writable: a.is_writable,
            })
            .collect(),
        data: base64(&written.data),
    }
}

/// The build a golden answer was written from: its instructions in the
/// order they run, its budgets and its costs.
fn built_of(answer: &BuildResponse, shape: BuildShape) -> Built {
    let mut instructions: Vec<Instruction> =
        answer.setup_instructions.iter().map(instruction).collect();
    let mut swaps = Fixed::new();
    for swap in &answer.swap_instructions {
        swaps.push(instructions.len() as u16).unwrap();
        instructions.push(instruction(swap));
    }
    instructions.extend(answer.cleanup_instruction.iter().map(instruction));
    instructions.extend(answer.other_instructions.iter().map(instruction));
    let config = answer.transaction_config.unwrap();
    let costs = &answer.costs;
    let lamports = |text: &str| text.parse::<u64>().unwrap();
    Built {
        instructions,
        swaps,
        form: Form::Route,
        shape,
        amount_in: 0,
        amount_out: 0,
        min_return: answer.min_return,
        max_amount_in: answer.max_amount_in,
        spends_threshold: answer.spends_threshold == Some(true),
        compute_units: answer.compute_units,
        compute_source: dad_tx::budget::Source::Model,
        loaded_bytes: answer.loaded_accounts_data_size,
        config: dad_tx::wire::Config {
            priority_fee: config.priority_fee_lamports,
            compute_unit_limit: config.compute_unit_limit,
            loaded_accounts_data_size_limit: config.loaded_accounts_data_size_limit,
            heap_size: config.heap_size,
        },
        priority_lamports: lamports(&costs.priority_fee_lamports),
        priority_micro_lamports: lamports(&costs.priority_fee_micro_lamports_per_cu),
        tip_lamports: lamports(&costs.tip_lamports),
        base_fee: lamports(&costs.base_fee_lamports),
        rent: dad_tx::cost::RentCost {
            deposited: lamports(&costs.rent_lamports),
            refunded: lamports(&costs.rent_refunded_lamports),
            exact: costs.rent_exact,
        },
        transaction: answer.swap_transaction.as_deref().map(base64),
    }
}

/// The id the router gives each golden build: the SHA-256 of
/// `dad-build-id/v1` and each instruction the build wrote (program,
/// accounts as 2 bytes, data's length as 4, data), cut to 16 bytes,
/// computed apart from this crate. The goldens' own `buildId` were made
/// up when they were written, and an answer writes the real one.
const BUILD_IDS: [(&str, &str); 3] = [
    (
        "answers/build-one-route.json",
        "1fca39b41f62a0f1d73216b1e47451ab",
    ),
    (
        "answers/build-split.json",
        "d996717b7cd032e2e7ef2faf0bb2967a",
    ),
    (
        "answers/build-exact-out-serialized.json",
        "b8967ba245407f2c85fa71af41a2c7ea",
    ),
];

/// A golden answer with the id its build has.
fn with_its_id(golden_answer: &str, path: &str) -> String {
    let made_up: BuildResponse = serde_json::from_str(golden_answer).unwrap();
    let (_, id) = BUILD_IDS.iter().find(|(p, _)| *p == path).unwrap();
    golden_answer.replace(
        &format!(r#""buildId":"{}""#, made_up.build_id),
        &format!(r#""buildId":"{id}""#),
    )
}

/// **A build's id is today's**: the plumbing around the build (a
/// priority fee, an account created, a tip) leaves it as it is, the
/// build's own instructions make it, and a build with none has none.
#[test]
fn a_build_is_named_by_the_id_it_has_always_had() {
    for (path, id) in BUILD_IDS {
        let answer: BuildResponse = serde_json::from_str(&golden(path)).unwrap();
        let built = built_of(&answer, BuildShape::TokenExactIn);
        assert_eq!(
            dad_api::buckets::build_id(&built.instructions).as_deref(),
            Some(id),
            "{path}"
        );
    }
    let answer: BuildResponse =
        serde_json::from_str(&golden("answers/build-one-route.json")).unwrap();
    let mut built = built_of(&answer, BuildShape::TokenExactIn);
    let plumbing: Vec<Instruction> = built
        .instructions
        .iter()
        .filter(|ix| ix.program_id != key(&answer.swap_instruction.program_id))
        .cloned()
        .collect();
    assert_eq!(dad_api::buckets::build_id(&plumbing), None);
    built.instructions.insert(0, plumbing[1].clone());
    assert_eq!(
        dad_api::buckets::build_id(&built.instructions).as_deref(),
        Some(BUILD_IDS[0].1)
    );
    let swap = built
        .instructions
        .iter_mut()
        .find(|ix| ix.program_id == key(&answer.swap_instruction.program_id))
        .unwrap();
    swap.data[1] ^= 1;
    assert_ne!(
        dad_api::buckets::build_id(&built.instructions).as_deref(),
        Some(BUILD_IDS[0].1)
    );
}

/// **The three build goldens, written again from their builds**: one
/// route with a fee the quote priced, a split, an exact-out serialized
/// with a tip. Each plan is the golden quote sent back; the answer is
/// today's, byte for byte, with the id its build has.
#[test]
fn a_route_built_is_written_as_it_always_was() {
    let infos = infos();
    let venues = Venues::new(&infos, &English);
    let cases = [
        (
            "answers/build-one-route.json",
            "answers/quote-exact-in.json",
            BuildShape::TokenExactIn,
            json!({"feeAccount": FEE_WALLET}),
            Source::Client,
        ),
        (
            "answers/build-split.json",
            "answers/quote-split.json",
            BuildShape::TokenExactInSplit,
            json!({}),
            Source::None,
        ),
        (
            "answers/build-exact-out-serialized.json",
            "answers/quote-exact-out.json",
            BuildShape::TokenExactIn,
            json!({"serialize": true}),
            Source::Chain,
        ),
    ];
    for (answer_path, quote_path, shape, more, source) in cases {
        let golden_answer = golden(answer_path);
        let answer: BuildResponse = serde_json::from_str(&golden_answer).unwrap();
        let mut body = json!({
            "userPublicKey": WALLET,
            "quoteResponse": serde_json::from_str::<Value>(&golden(quote_path)).unwrap()
        });
        for (k, v) in more.as_object().unwrap() {
            body[k] = v.clone();
        }
        let ask = read(body).unwrap();
        let routes = pinned(&ask.plan);
        let stamp = BuildStamp {
            quote_id: 1,
            last_valid_block_height: answer.last_valid_block_height,
            priority_source: source,
            flags: Flags::NONE,
        };
        let built = built_of(&answer, shape);
        let written = build::answer(&built, &ask, routes, &venues, &stamp).unwrap();
        assert_eq!(
            serde_json::to_string(&written).unwrap(),
            with_its_id(&golden_answer, answer_path),
            "{answer_path}"
        );
    }
}

/// The flags a route was built with close the answer.
#[test]
fn a_flagged_build_says_its_flags_after_todays_fields() {
    let infos = infos();
    let venues = Venues::new(&infos, &English);
    let golden_answer = golden("answers/build-one-route.json");
    let answer: BuildResponse = serde_json::from_str(&golden_answer).unwrap();
    let ask = read(json!({
        "userPublicKey": WALLET,
        "quoteResponse": serde_json::from_str::<Value>(&golden("answers/quote-exact-in.json")).unwrap(),
        "feeAccount": FEE_WALLET
    }))
    .unwrap();
    let stamp = BuildStamp {
        quote_id: 1,
        last_valid_block_height: None,
        priority_source: Source::Client,
        flags: Flags::MIGRATING,
    };
    let built = built_of(&answer, BuildShape::TokenExactIn);
    let written = build::answer(&built, &ask, pinned(&ask.plan), &venues, &stamp).unwrap();
    let text = serde_json::to_string(&written).unwrap();
    let golden_answer = with_its_id(&golden_answer, "answers/build-one-route.json");
    assert_eq!(
        text,
        format!(
            r#"{},"flags":["migrating"]}}"#,
            &golden_answer[..golden_answer.len() - 1]
        )
    );
}

/// A row of the table: what was said, and what is to be said.
type Row = ((u16, String), (u16, String));

/// **The table of the words clients branch on, row by row, for what a
/// build answers**: each
/// decline of the assembler and each refusal of a build request with its
/// status, today's `error` and `reason`, and its code.
#[test]
fn every_decline_of_a_build_says_todays_words_and_its_code() {
    let infos = infos();
    let venues = Venues::new(&infos, &English);
    let account = key(COIN);
    let said = |refused: Refused| {
        let reply = refused.reply(&English, Some("00000000000000bb"));
        (reply.status, String::from_utf8(reply.to_vec()).unwrap())
    };
    let declined = |d: Declined| said(build::declined(&d, &venues));
    let leg = |why| Declined::Leg {
        route: 0,
        step: 1,
        why,
    };
    let rows: Vec<Row> = vec![
        (
            said(Refused::new(Code::QuoteMismatch, "quoteResponse.inputMint differs from the request")),
            (400, r#"{"error":"quote_mismatch","reason":"quoteResponse.inputMint differs from the request","quoteId":"00000000000000bb"}"#.into()),
        ),
        (
            said(Refused::new(Code::InvalidRouteTicket, "BadSignature")),
            (400, r#"{"error":"invalid_route_ticket","reason":"BadSignature","quoteId":"00000000000000bb"}"#.into()),
        ),
        (
            said(Refused::new(Code::RouteTicketMismatch, "ticket mints differ from the request")),
            (400, r#"{"error":"route_ticket_mismatch","reason":"ticket mints differ from the request","quoteId":"00000000000000bb"}"#.into()),
        ),
        (
            said(build::bad_recipient()),
            (400, r#"{"error":"bad_recipient","reason":"destinationTokenAccount is the WALLET that receives the output (the route delivers to its associated token account), not a token account","quoteId":"00000000000000bb"}"#.into()),
        ),
        (
            declined(Declined::PlatformFee("the deposit less the fee is not the first step's input")),
            (400, r#"{"error":"declined","reason":"platform_fee","quoteId":"00000000000000bb","code":"platform_fee"}"#.into()),
        ),
        (
            said(Refused::new(Code::RouteExpired, "Expired")),
            (409, r#"{"error":"route_expired","reason":"Expired","quoteId":"00000000000000bb"}"#.into()),
        ),
        (
            said(build::venue_red("model 41 bps over a 25 bps bar")),
            (409, r#"{"error":"venue_red","reason":"the route uses a venue the price oracle holds out (model 41 bps over a 25 bps bar): re-quote","quoteId":"00000000000000bb"}"#.into()),
        ),
        (
            said(Refused::new(Code::VenueUnverified, "Kit Walk")),
            (409, r#"{"error":"venue_unverified","reason":"Kit Walk","quoteId":"00000000000000bb"}"#.into()),
        ),
        (
            declined(Declined::PoolMissing(account)),
            (409, r#"{"error":"declined","reason":"pool_missing","quoteId":"00000000000000bb","code":"pool_missing"}"#.into()),
        ),
        (
            declined(leg(Decline::Config("the config does not carry the fee"))),
            (409, r#"{"error":"declined","reason":"satellite","quoteId":"00000000000000bb","code":"satellite"}"#.into()),
        ),
        (
            declined(leg(Decline::Layout("a mint not the pool's"))),
            (409, r#"{"error":"declined","reason":"layout","quoteId":"00000000000000bb","code":"layout"}"#.into()),
        ),
        (
            declined(Declined::TokenProgram(account)),
            (409, r#"{"error":"declined","reason":"token_program","quoteId":"00000000000000bb","code":"token_program"}"#.into()),
        ),
        (
            declined(Declined::SharedAccount(account)),
            (409, r#"{"error":"declined","reason":"shared_account","quoteId":"00000000000000bb","code":"shared_account"}"#.into()),
        ),
        (
            declined(leg(Decline::NotHeld(account))),
            (422, format!(r#"{{"error":"declined","reason":"missing_account","quoteId":"00000000000000bb","code":"not_held","account":"{COIN}"}}"#)),
        ),
        (
            declined(leg(Decline::ExactOutShape("no pinned output this way"))),
            (422, r#"{"error":"declined","reason":"exact_out_shape","quoteId":"00000000000000bb","code":"exact_out_shape"}"#.into()),
        ),
        (
            declined(leg(Decline::Recipient("pays only the signer"))),
            (422, r#"{"error":"declined","reason":"wire","quoteId":"00000000000000bb","code":"recipient"}"#.into()),
        ),
        (
            declined(Declined::WireLimit),
            (422, r#"{"error":"declined","reason":"wire_limit","quoteId":"00000000000000bb","code":"wire_limit"}"#.into()),
        ),
        (
            declined(Declined::Wire("an offset the venue does not have")),
            (422, r#"{"error":"declined","reason":"wire","quoteId":"00000000000000bb","code":"wire"}"#.into()),
        ),
        (
            declined(Declined::ProgramHopLimit),
            (422, r#"{"error":"declined","reason":"program_hop_limit","quoteId":"00000000000000bb","code":"program_hop_limit"}"#.into()),
        ),
        (
            declined(Declined::TransferGuard(account)),
            (422, r#"{"error":"declined","reason":"transfer_guard","quoteId":"00000000000000bb","code":"transfer_guard"}"#.into()),
        ),
        (
            declined(Declined::ComputeBudget),
            (422, r#"{"error":"declined","reason":"compute_budget","quoteId":"00000000000000bb","code":"compute_budget"}"#.into()),
        ),
        (
            declined(Declined::VenueNotAllowed(dad_testkit::WALK_ID)),
            (422, r#"{"error":"declined","reason":"Kit Walk has no live row in the swap on-chain config","quoteId":"00000000000000bb","code":"venue_not_allowed"}"#.into()),
        ),
        (
            declined(Declined::Unbuildable("a cycle through native SOL")),
            (422, r#"{"error":"declined","reason":"unbuildable","quoteId":"00000000000000bb","code":"unbuildable"}"#.into()),
        ),
        (
            said(Refused::new(Code::NotAcknowledged, "fee_over_limit")),
            (422, r#"{"error":"declined","reason":"fee_over_limit","quoteId":"00000000000000bb","code":"not_acknowledged"}"#.into()),
        ),
        (
            declined(Declined::RouterConfig("not read yet")),
            (503, r#"{"error":"declined","reason":"router_config","quoteId":"00000000000000bb","code":"router_config"}"#.into()),
        ),
        (
            said(Refused::new(Code::Rpc, "")),
            (503, r#"{"error":"rpc","reason":"destinationTokenAccount could not be read from the node","quoteId":"00000000000000bb"}"#.into()),
        ),
        (
            said(Refused::new(Code::SwapPaused, "")),
            (503, r#"{"error":"not_ready","quoteId":"00000000000000bb","reasons":["swap is paused on chain"],"codes":["swap_paused"]}"#.into()),
        ),
        (
            said(Refused::new(Code::Internal, "build task failed")),
            (500, r#"{"error":"internal","reason":"build task failed","quoteId":"00000000000000bb"}"#.into()),
        ),
    ];
    for (at, (got, want)) in rows.iter().enumerate() {
        assert_eq!(got, want, "row {at}");
    }
}

/// **A build body that does not read is refused in ASCII**: its number or
/// switch written in another script comes back escaped.
#[test]
fn a_build_body_that_does_not_read_is_refused_in_ascii() {
    let bodies = [
        format!("{{\"userPublicKey\":\"{WALLET}\",\"amount\":\"\u{e9}\"}}"),
        format!("{{\"userPublicKey\":\"{WALLET}\",\"wrapAndUnwrapSol\":\"\u{e9}t\u{e9}\"}}"),
        format!("{{\"userPublicKey\":\"{WALLET}\",\"userAccounts\":{{\"{WALLET}\":\"\u{e9}\"}}}}"),
    ];
    for body in &bodies {
        let refused = dad_api::parse::from_body::<BuildRequest>(body.as_bytes()).unwrap_err();
        assert_eq!(refused.code, Code::BadRequest);
        let bytes = refused.reply(&English, None).to_vec();
        assert!(bytes.is_ascii(), "{}", String::from_utf8_lossy(&bytes));
        assert!(refused.detail.contains("\\u{e9}"), "{}", refused.detail);
    }
}

/// A build's dialect that writes Kit Walk with a label of its own.
struct Relabelled;

impl dad_api::Dialect for Relabelled {
    fn venue_label(&self, info: &Info) -> &'static str {
        if info.id == dad_testkit::WALK_ID {
            "Walk Of Old"
        } else {
            info.label
        }
    }
}

/// **A venue is read by the label the build writes it with**: a quote
/// whose step the dialect labelled is sent back and read as that venue;
/// `includeDex` and `excludeDex` take the label too. A module's own
/// spelling still names its module.
#[test]
fn a_venue_is_read_by_the_label_the_dialect_writes() {
    let infos = infos();
    let venues = Venues::new(&infos, &Relabelled);
    let request: dad_api::shapes::QuoteRequest = serde_json::from_value(json!({
        "inputMint": USDC, "outputMint": COIN, "amount": "900"
    }))
    .unwrap();
    let asked = dad_api::quote::read(&request, &venues, 1).unwrap();
    let mut route = dad_search::route::Route {
        steps: Fixed::new(),
        share_bps: 10_000,
    };
    route
        .steps
        .push(dad_search::route::Step {
            pool: key(VAULTS_POOL),
            pool_id: dad_search::market::PoolId(0),
            venue: dad_search::market::VenueIx(1),
            input: key(USDC),
            output: key(COIN),
            amount_in: 900,
            amount_out: 5,
            fee_amount: 0,
            fee_mint: key(USDC),
            walk: dad_venue::Walk::default(),
            walk_steps: None,
            state_slot: 1,
            unverified: false,
        })
        .unwrap();
    let mut routes = dad_search::route::Routes::new();
    routes.push(route).unwrap();
    let found = dad_search::route::Answer {
        routes,
        amount_in: 900,
        amount_out: 5,
        threshold: 0,
        measured: dad_search::guard::Measured {
            fee_bps: 0,
            impact: None,
        },
        flags: Flags::NONE,
        spends_threshold: false,
        partial: None,
        refusals: Fixed::new(),
        declined: Fixed::new(),
        looked: dad_search::market::Looked::Complete,
        migrating: false,
        context_slot: 1,
        spent: dad_search::route::Spent::default(),
        deep_sample: None,
    };
    let stamp = dad_api::quote::Stamp {
        quote_id: 1,
        ticket: None,
        time_taken: 0.0,
    };
    let answered = dad_api::quote::answer(&found, &asked, &venues, &stamp).unwrap();
    assert_eq!(
        answered.route_plan[0].swap_info.label.as_deref(),
        Some("Walk Of Old")
    );
    let routes = plan::pinned(&answered, &venues).unwrap();
    assert_eq!(routes.routes[0].steps[0].venue, dad_testkit::WALK_ID);
    let walk = dad_search::market::VenueIx(1);
    assert_eq!(
        venues.include(&["walk of old".into()]).unwrap(),
        dad_search::route::VenueSet::NONE.with(walk)
    );
    assert!(!venues
        .exclude(dad_search::route::VenueSet::ALL, &["Walk-Of-Old".into()])
        .has(walk));
    assert_eq!(venues.named("kit walk").map(|(at, _)| at), Some(walk));
    assert!(venues.named("!?").is_none());
}

/// **What else a build answer and a build request hold to today's
/// reading**: `partialFill` only on one route of one step, an amount
/// asked read as its digits alone; a quote's id read back as the router
/// writes ids; the chain checked before a route's length; a pair's
/// slippage at most the whole amount, and its tip told to the search's
/// shape.
#[test]
fn a_build_reads_the_rest_as_it_always_did() {
    let infos = infos();
    let venues = Venues::new(&infos, &English);
    let golden_answer: BuildResponse =
        serde_json::from_str(&golden("answers/build-one-route.json")).unwrap();
    let built = built_of(&golden_answer, BuildShape::TokenExactIn);
    let stamp = BuildStamp {
        quote_id: 1,
        last_valid_block_height: None,
        priority_source: Source::None,
        flags: Flags::NONE,
    };
    let answered = |quote: Value| {
        let ask = read(json!({"userPublicKey": WALLET, "quoteResponse": quote})).unwrap();
        build::answer(&built, &ask, pinned(&ask.plan), &venues, &stamp).unwrap()
    };
    // One step, less taken than asked: a partial fill.
    let partial: Value = serde_json::from_str(&golden("answers/quote-partial-fill.json")).unwrap();
    let written = answered(partial.clone());
    assert_eq!(
        (written.partial_fill, written.requested_amount.as_deref()),
        (Some(true), Some("5000000000"))
    );
    // The amount asked with a space: no amount, as before.
    let mut spaced = partial;
    spaced["requestedAmount"] = json!(" 5000000000");
    assert_eq!(answered(spaced).partial_fill, None);
    // Two steps, less taken than asked: no partial fill.
    let mut two: Value = serde_json::from_str(&golden("answers/quote-exact-in.json")).unwrap();
    two.as_object_mut().unwrap().remove("platformFee");
    two["requestedAmount"] = json!("2000000000");
    let written = answered(two);
    assert_eq!(
        (written.partial_fill, written.requested_amount),
        (None, None)
    );

    // A quote's id, read back as the router writes ids.
    let mut q = quote_of(
        SOL,
        USDC,
        vec![step(VAULTS_POOL, "Kit Vaults", (SOL, USDC), (1000, 900))],
    );
    q["quoteId"] = json!("ABC");
    assert_eq!(
        plan_of(q.clone()).unwrap().quote_id.as_deref(),
        Some("0000000000000abc")
    );
    q["quoteId"] = json!("not hex");
    assert_eq!(plan_of(q).unwrap().quote_id, None);

    // A fifth step that does not chain is refused for the chain, first.
    let mut five: Vec<Value> = (0..4)
        .map(|_| step(VAULTS_POOL, "Kit Vaults", (SOL, SOL), (1, 1)))
        .collect();
    five.push(step(VAULTS_POOL, "Kit Vaults", (COIN, SOL), (1, 1)));
    assert_eq!(
        plan_of(quote_of(SOL, USDC, five)).unwrap_err(),
        format!("routePlan[4].swapInfo.inputMint: a route is a chain, {SOL} expected")
    );

    // A pair: its slippage at most the whole amount; its tip, of either
    // form, told to the search's shape.
    let pair = json!({"wallet": WALLET, "inputMint": SOL, "outputMint": USDC, "amount": "1000", "slippageBps": 20_000});
    let ask = read(pair.clone()).unwrap();
    let quoted = ask.pair().unwrap();
    assert_eq!((quoted.ask.slippage_bps, quoted.tip), (10_000, false));
    for tip in [
        json!({"tipWallet": RECIPIENT, "tipLamports": 1}),
        json!({"prioritizationFeeLamports": {"jitoTipLamports": 1}}),
    ] {
        let mut body = pair.clone();
        for (k, v) in tip.as_object().unwrap() {
            body[k] = v.clone();
        }
        assert!(read(body).unwrap().pair().unwrap().tip, "{tip}");
    }
}

/// **A pair's `minProfit`**, read as `/quote` reads it: kept for the
/// pair's quote of an exact-in cycle; on a pair that is no cycle, or
/// beside a plan that carries its own, a 400. `/quote` that names its
/// wallet is read as the build of its pair: a ticket in it is not read,
/// and its platform fee needs the wallet it is paid to.
#[test]
fn a_pairs_min_profit_and_a_quote_with_its_wallet_are_read() {
    let pair = |output: &str, extra: Value| {
        let mut body = json!({
            "userPublicKey": WALLET, "inputMint": SOL, "outputMint": output,
            "amount": "1000000000", "minProfit": "5",
        });
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        body
    };
    let ask = read(pair(SOL, json!({}))).expect("a cycle's pair");
    assert_eq!(ask.pair().map(|q| q.min_profit), Some(Some(5)));
    for (body, why) in [
        (pair(COIN, json!({})), "an ExactIn cycle"),
        (
            pair(SOL, json!({"swapMode": "ExactOut"})),
            "an ExactIn cycle",
        ),
        (pair(SOL, json!({"routeTicket": "x"})), "carries its own"),
    ] {
        let refused = read(body).unwrap_err();
        assert_eq!(refused.code, Code::BadRequest);
        assert!(refused.detail.contains(why), "{}", refused.detail);
    }
    let infos = infos();
    let ctx = Context {
        venues: Venues::new(&infos, &English),
        tickets: &NoTickets,
        tip_account: TIP_ACCOUNT,
        work: 1_024,
        limits: dad_search::guard::Limits::DEFAULT,
    };
    let quote_and_build = |body: Value| {
        let quote: dad_api::shapes::QuoteRequest = serde_json::from_value(body.clone()).unwrap();
        let req: BuildRequest = serde_json::from_value(body).unwrap();
        build::read_quote(&quote, req, &ctx)
    };
    let ask = quote_and_build(pair(SOL, json!({"routeTicket": "x"}))).expect("read");
    assert!(matches!(ask.plan, Plan::Pair(_)), "{:?}", ask.plan);
    assert_eq!(ask.pair().map(|q| q.min_profit), Some(Some(5)));
    let mut fee = pair(COIN, json!({"platformFeeBps": 50}));
    fee.as_object_mut().unwrap().remove("minProfit");
    assert_eq!(
        quote_and_build(fee.clone()).unwrap_err().code,
        Code::BadRequest
    );
    let mut paid = fee;
    paid["feeAccount"] = json!(FEE_WALLET);
    let ask = quote_and_build(paid).expect("a fee paid to its wallet");
    assert_eq!(ask.pair().and_then(|q| q.fee).map(|f| f.bps), Some(50));
}

/// **A pair's fee on the output, paid to another wallet, is refused as the
/// request is read**: no route takes it, whatever a search finds. On the
/// input, or for the wallet that signs, the pair is read; and so is the
/// recipient of a pair that takes no fee.
#[test]
fn a_fee_on_another_wallets_output_is_refused_before_a_search() {
    let pair = |fee: Value| {
        let mut body = json!({
            "userPublicKey": WALLET, "inputMint": COIN, "outputMint": SOL,
            "amount": "1000000000", "feeAccount": FEE_WALLET,
            "destinationTokenAccount": FEE_WALLET,
        });
        (body.as_object_mut().unwrap()).extend(fee.as_object().unwrap().clone());
        body
    };
    for fee in [
        json!({"feeBps": 50, "feeOnInput": false}),
        // On the output by default: the input is a coin.
        json!({"feeBps": 50}),
    ] {
        let refused = read(pair(fee.clone())).unwrap_err();
        assert_eq!(refused.code, Code::PlatformFee, "{fee}");
        assert!(
            refused.detail.contains("another wallet"),
            "{}",
            refused.detail
        );
    }
    for read_as_ever in [
        json!({"feeBps": 50, "feeOnInput": true}),
        json!({"feeBps": 50, "destinationTokenAccount": WALLET}),
        json!({"feeBps": 0}),
    ] {
        read(pair(read_as_ever.clone())).unwrap_or_else(|why| panic!("{read_as_ever}: {why:?}"));
    }
}
