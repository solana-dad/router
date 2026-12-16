//! **`/quote` on the wire**: a request read into the search's ask, a route
//! served written byte for byte as clients have always read it, and every
//! answer that is no route written with today's words and its new code.
//!
//! The venues are the testkit's made-up three, in this order: Kit Vaults,
//! Kit Walk, Kit Curve. The answers are made by hand, as the search would
//! give them, with the amounts of the goldens.

use std::path::PathBuf;

use dad_api::codes::Code;
use dad_api::labels::{self, Venues};
use dad_api::parse::{Refused, Reply};
use dad_api::quote::{self, QuoteAsk, Stamp};
use dad_api::shapes::{QuoteRequest, QuoteResponse};
use dad_api::{English, Said};
use dad_search::guard::{self, Against, Impact, Measured};
use dad_search::market::{Looked, PoolId, VenueIx};
use dad_search::route::{
    Answer, DeclinedRoute, Dust, Fetching, Fixed, Flags, NoAnswer, PoolRefusal, Route, Spent, Step,
    Unpriced,
};
use dad_venue::{Address, Info, Mode, Refusal, Venue, Walk};

const SOL: &str = "So11111111111111111111111111111111111111112";
const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
const COIN: &str = "FVHSU2zLjLTF9qq9MHhV1FWiZpvQPtZiv9Yx3UyTKi78";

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

const VAULTS: VenueIx = VenueIx(0);
const WALK: VenueIx = VenueIx(1);
const CURVE: VenueIx = VenueIx(2);

fn golden(path: &str) -> String {
    let at = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(path);
    std::fs::read_to_string(&at).unwrap_or_else(|e| panic!("{}: {e}", at.display()))
}

/// A query string read as `/quote` over GET reads it.
fn get(query: &str) -> QuoteRequest {
    QuoteRequest::from_query(query.split('&').map(|pair| pair.split_once('=').unwrap())).unwrap()
}

fn read(query: &str) -> Result<QuoteAsk, Refused> {
    let infos = infos();
    quote::read(&get(query), &Venues::new(&infos, &English), 1_024)
}

/// A step, as the search prices it.
fn step(
    pool: &str,
    venue: VenueIx,
    (input, output): (&str, &str),
    (amount_in, amount_out): (u64, u64),
) -> Step {
    Step {
        pool: key(pool),
        pool_id: PoolId(0),
        venue,
        input: key(input),
        output: key(output),
        amount_in,
        amount_out,
        fee_amount: amount_in / 400,
        fee_mint: key(input),
        walk: Walk::default(),
        walk_steps: None,
        state_slot: 412_000_100,
        unverified: false,
    }
}

fn route(steps: &[Step], share_bps: u16) -> Route {
    let mut route = Route {
        steps: Fixed::new(),
        share_bps,
    };
    for step in steps {
        route.steps.push(*step).unwrap();
    }
    route
}

/// A served answer of `routes`, its amounts at their ends.
fn served(routes: &[Route], context_slot: u64) -> Answer {
    let mut list = dad_search::route::Routes::new();
    for route in routes {
        list.push(*route).unwrap();
    }
    let amount_in = routes.iter().map(|r| r.steps[0].amount_in).sum();
    let amount_out = routes
        .iter()
        .map(|r| r.steps[r.steps.len() - 1].amount_out)
        .sum();
    Answer {
        routes: list,
        amount_in,
        amount_out,
        threshold: 0,
        measured: Measured {
            fee_bps: 30,
            impact: Some(Impact {
                bps: 12,
                against: Against::Own,
            }),
        },
        flags: Flags::NONE,
        spends_threshold: false,
        partial: None,
        refusals: Fixed::new(),
        declined: Fixed::new(),
        looked: Looked::Complete,
        migrating: false,
        context_slot,
        spent: Spent::default(),
        deep_sample: None,
    }
}

/// The answer with every field this router added left out, and the
/// impact's text as `golden` has it: what today's clients read, byte for
/// byte. The impact's value changes on purpose (an integer of basis
/// points, measured against a price).
fn old(mut answer: QuoteResponse, golden: &str) -> String {
    let was: QuoteResponse = serde_json::from_str(golden).unwrap();
    answer.price_impact_pct = was.price_impact_pct;
    answer.fee_bps = None;
    answer.price_impact = None;
    answer.flags = None;
    answer.migrating = None;
    answer.refusals = None;
    answer.declined_routes = None;
    answer.fetching = None;
    for step in &mut answer.route_plan {
        step.swap_info.fee_amount = None;
        step.swap_info.fee_mint = None;
        step.swap_info.state_slot = None;
        step.swap_info.unverified = None;
    }
    serde_json::to_string(&answer).unwrap()
}

fn ticket_of(golden: &str) -> Option<String> {
    serde_json::from_str::<QuoteResponse>(golden)
        .unwrap()
        .route_ticket
}

/// **The four quote goldens, written again from the search's answers**:
/// exact-in with a fee on the input and a ticket, exact-out on its cap, a
/// split, a curve bought to its end. Today's fields are the bytes clients
/// have always read; what is new is only added.
#[test]
fn a_route_served_is_written_as_it_always_was() {
    let infos = infos();
    let venues = Venues::new(&infos, &English);

    // Exact-in, 50 bps on the SOL it gives: the search is asked what is
    // left of the deposit, and the answer gives the deposit back.
    let golden_in = golden("answers/quote-exact-in.json");
    let asked = read(&format!(
        "inputMint={SOL}&outputMint={COIN}&amount=1000000000&slippageBps=50&platformFeeBps=50"
    ))
    .unwrap();
    assert_eq!(asked.ask.amount, 995_000_000);
    let mut walk = step(
        "Bpw6BYX6DRo8PQpGXifR37xiPdFviVP61shaoY61Fy2C",
        WALK,
        (USDC, COIN),
        (164_312_778, 9_874_512_337_221),
    );
    walk.walk_steps = Some(3);
    let found = served(
        &[route(
            &[
                step(
                    "BunSyvrsdKsEegk8j166e5Fa54gYpuNtpHm7ouc84xPC",
                    VAULTS,
                    (SOL, USDC),
                    (995_000_000, 164_312_778),
                ),
                walk,
            ],
            10_000,
        )],
        412_000_123,
    );
    let stamp = Stamp {
        quote_id: 0x5f3c_2a10_0000_0007,
        ticket: ticket_of(&golden_in),
        time_taken: 0.000_412,
    };
    let written = quote::answer(&found, &asked, &venues, &stamp).unwrap();
    assert_eq!(old(written.clone(), &golden_in), golden_in);
    assert_eq!(written.price_impact_pct, "0.0012");

    // Exact-out, served spending its threshold.
    let golden_out = golden("answers/quote-exact-out.json");
    let asked = read(&format!(
        "inputMint={SOL}&outputMint={USDC}&amount=100000000&swapMode=ExactOut&slippageBps=100"
    ))
    .unwrap();
    let mut found = served(
        &[route(
            &[step(
                "BunSyvrsdKsEegk8j166e5Fa54gYpuNtpHm7ouc84xPC",
                VAULTS,
                (SOL, USDC),
                (608_581_331, 100_000_000),
            )],
            10_000,
        )],
        412_000_200,
    );
    found.spends_threshold = true;
    let stamp = Stamp {
        quote_id: 0x5f3c_2a10_0000_0008,
        ticket: None,
        time_taken: 0.000_233,
    };
    let written = quote::answer(&found, &asked, &venues, &stamp).unwrap();
    assert_eq!(old(written, &golden_out), golden_out);

    // A split: each route's first step carries its share.
    let golden_split = golden("answers/quote-split.json");
    let asked = read(&format!(
        "inputMint={USDC}&outputMint={SOL}&amount=5000000000&allowSplit=true"
    ))
    .unwrap();
    assert!(asked.ask.split);
    let mut second = step(
        "8QqvWRaWKB4vxn3UPzu2SNKTpnt5Bgnf3JYdZXFSm9ia",
        WALK,
        (USDC, SOL),
        (2_000_000_000, 12_150_998_877),
    );
    second.walk_steps = Some(7);
    let found = served(
        &[
            route(
                &[step(
                    "BunSyvrsdKsEegk8j166e5Fa54gYpuNtpHm7ouc84xPC",
                    VAULTS,
                    (USDC, SOL),
                    (3_000_000_000, 18_240_112_345),
                )],
                6_000,
            ),
            route(&[second], 4_000),
        ],
        412_000_321,
    );
    let stamp = Stamp {
        quote_id: 0x5f3c_2a10_0000_0009,
        ticket: ticket_of(&golden_split),
        time_taken: 0.000_951,
    };
    let written = quote::answer(&found, &asked, &venues, &stamp).unwrap();
    assert_eq!(old(written, &golden_split), golden_split);

    // A curve bought to its end: what it takes, and what was asked.
    let golden_partial = golden("answers/quote-partial-fill.json");
    let asked = read(&format!(
        "inputMint={SOL}&outputMint={COIN}&amount=5000000000&slippageBps=100"
    ))
    .unwrap();
    let mut found = served(
        &[route(
            &[step(
                "FP2qzPDohbTw6UgywCBuGfaZN7n8c9rBDUr1DfUh6Sy2",
                CURVE,
                (SOL, COIN),
                (3_141_592_653, 206_900_000_000_000),
            )],
            10_000,
        )],
        412_000_400,
    );
    found.partial = Some(5_000_000_000);
    let stamp = Stamp {
        quote_id: 0x5f3c_2a10_0000_000a,
        ticket: None,
        time_taken: 0.000_187,
    };
    let written = quote::answer(&found, &asked, &venues, &stamp).unwrap();
    assert_eq!(old(written, &golden_partial), golden_partial);
}

/// **The answer carries the fee of each step and of the trade, and the
/// impact with what it was measured against**;
/// the limits are the request's; what was declined or did not price is
/// said, after today's fields.
#[test]
fn an_answer_says_what_the_venues_kept_and_against_what_it_measured() {
    let infos = infos();
    let venues = Venues::new(&infos, &English);
    let asked = read(&format!(
        "inputMint={SOL}&outputMint={USDC}&amount=1000000&maxFeeBps=2000&maxImpactBps=700&acceptUnknownImpact=yes"
    ))
    .unwrap();
    assert_eq!(
        asked.ask.limits,
        guard::Limits {
            fee_bps: 2_000,
            impact_bps: 700,
            unknown_impact: true,
        }
    );
    assert_eq!(
        read(&format!("inputMint={SOL}&outputMint={USDC}&amount=1"))
            .unwrap()
            .ask
            .limits,
        guard::Limits::DEFAULT
    );
    let pool = "BunSyvrsdKsEegk8j166e5Fa54gYpuNtpHm7ouc84xPC";
    let mut only = step(pool, VAULTS, (SOL, USDC), (1_000_000, 900));
    only.fee_amount = 2_500;
    only.unverified = true;
    let mut found = served(&[route(&[only], 10_000)], 7);
    found.measured = Measured {
        fee_bps: 1_500,
        impact: Some(Impact {
            bps: 640,
            against: Against::Pair,
        }),
    };
    found.flags = Flags::FEE_OVER_LIMIT.with(Flags::MIGRATING);
    found.migrating = true;
    found
        .refusals
        .push(PoolRefusal {
            pool: key("DBVuKHGGbjUsGDwD5SQ8HiFdXnSRLQ2TapFjTdddUrBi"),
            venue: CURVE,
            why: Unpriced::Refused(Refusal::Inactive("the curve is complete")),
        })
        .unwrap();
    let mut declined_route = Fixed::new();
    declined_route
        .push(route(
            &[step(pool, WALK, (SOL, USDC), (1_000_000, 300))],
            10_000,
        ))
        .unwrap();
    found
        .declined
        .push(DeclinedRoute {
            routes: declined_route,
            amount_in: 1_000_000,
            amount_out: 300,
            fee_bps: 7_000,
            why: guard::Declined::Fee {
                bps: 7_000,
                limit: 2_000,
                route: 0,
                step: 0,
                step_bps: 7_000,
            },
        })
        .unwrap();
    let stamp = Stamp {
        quote_id: 1,
        ticket: None,
        time_taken: 0.0,
    };
    let written = quote::answer(&found, &asked, &venues, &stamp).unwrap();
    let text = serde_json::to_string(&written).unwrap();
    let info = &written.route_plan[0].swap_info;
    assert_eq!(
        (
            info.fee_amount.as_deref(),
            info.fee_mint.as_deref(),
            info.state_slot,
            info.unverified
        ),
        (Some("2500"), Some(SOL), Some(412_000_100), Some(true))
    );
    assert_eq!(written.fee_bps, Some(1_500));
    assert_eq!(written.price_impact_pct, "0.064");
    assert!(text.contains(r#""feeBps":1500,"priceImpact":{"bps":640,"against":"pair"},"flags":["fee_over_limit","migrating"],"migrating":true,"refusals":[{"ammKey":"DBVuKHGGbjUsGDwD5SQ8HiFdXnSRLQ2TapFjTdddUrBi","label":"Kit Curve","code":"inactive","detail":"the curve is complete"}],"declinedRoutes":[{"routePlan":[{"swapInfo":{"ammKey":"BunSyvrsdKsEegk8j166e5Fa54gYpuNtpHm7ouc84xPC","label":"Kit Walk""#), "{text}");
    assert!(text.ends_with(r#""inAmount":"1000000","outAmount":"300","feeBps":7000,"code":"fee_over_limit","measure":7000,"limit":2000}]}"#), "{text}");
}

/// The words a reply says: status, `error`, `reason` and `code`, and the
/// rest of its body.
fn said(reply: &Reply) -> (u16, String) {
    (reply.status, String::from_utf8(reply.to_vec()).unwrap())
}

fn no(answer: NoAnswer) -> (u16, String) {
    let infos = infos();
    let venues = Venues::new(&infos, &English);
    said(&quote::refused(&answer, &venues).reply(&English, Some("00000000000000aa")))
}

/// A row of the table: what was said, and what is to be said.
type Row<'a> = ((u16, String), (u16, &'a str));

fn alone(refused: Refused) -> (u16, String) {
    said(&refused.reply(&English, Some("00000000000000aa")))
}

/// **The table of the words clients branch on, row by row, for what
/// `/quote` answers**: each
/// cause the search gives, and what is said around the search (a request
/// that does not read, a router not ready, a deadline), written with its
/// status, today's `error` and `reason`, and the code after them. A word
/// that changes for a cause is a client that stops matching.
#[test]
fn every_answer_that_is_no_route_says_todays_words_and_its_code() {
    let held = key("DBVuKHGGbjUsGDwD5SQ8HiFdXnSRLQ2TapFjTdddUrBi");
    let mut fetching = Fetching::default();
    fetching.accounts.push(held).unwrap();
    let refused = |why| {
        NoAnswer::Refused(PoolRefusal {
            pool: held,
            venue: VAULTS,
            why,
        })
    };
    let declined = |why| NoAnswer::Declined(why, DeclinedRoute::default());
    let rows: Vec<Row> = vec![
        // 400
        (
            alone(
                read(&format!(
                    "inputMint={SOL}&outputMint={USDC}&amount=1&slippageBps=10001"
                ))
                .unwrap_err(),
            ),
            (
                400,
                r#"{"error":"bad_request","reason":"slippageBps above 10000","quoteId":"00000000000000aa"}"#,
            ),
        ),
        (
            no(NoAnswer::ZeroAmount),
            (
                400,
                r#"{"error":"declined","reason":"zero_amount","quoteId":"00000000000000aa","code":"zero_amount"}"#,
            ),
        ),
        // 404
        (
            no(NoAnswer::NoRoute),
            (
                404,
                r#"{"error":"declined","reason":"no_route","quoteId":"00000000000000aa","code":"no_pool"}"#,
            ),
        ),
        (
            no(NoAnswer::NothingToSell {
                pools_of_pair: false,
            }),
            (
                404,
                r#"{"error":"declined","reason":"no_route","quoteId":"00000000000000aa","code":"nothing_to_sell"}"#,
            ),
        ),
        (
            no(NoAnswer::NoCycle),
            (
                404,
                r#"{"error":"declined","reason":"no_cycle","quoteId":"00000000000000aa","code":"no_cycle"}"#,
            ),
        ),
        (
            alone(Refused::new(Code::NotFound, "")),
            (
                404,
                r#"{"error":"not_found","reason":"no such route","quoteId":"00000000000000aa"}"#,
            ),
        ),
        // 413
        (
            alone(Refused::new(Code::BodyTooLarge, "")),
            (
                413,
                "Failed to buffer the request body: length limit exceeded",
            ),
        ),
        // 422
        (
            no(NoAnswer::Fetching(fetching)),
            (
                422,
                r#"{"error":"declined","reason":"cold_unresolved","quoteId":"00000000000000aa","code":"fetching","accounts":["DBVuKHGGbjUsGDwD5SQ8HiFdXnSRLQ2TapFjTdddUrBi"]}"#,
            ),
        ),
        (
            no(NoAnswer::Fetching(Fetching {
                discovering: true,
                ..Fetching::default()
            })),
            (
                422,
                r#"{"error":"declined","reason":"cold_unresolved","quoteId":"00000000000000aa","code":"discovering"}"#,
            ),
        ),
        (
            no(NoAnswer::Gated),
            (
                422,
                r#"{"error":"declined","reason":"stale","quoteId":"00000000000000aa","code":"reread_gate"}"#,
            ),
        ),
        (
            no(refused(Unpriced::Gated)),
            (
                422,
                r#"{"error":"declined","reason":"stale","quoteId":"00000000000000aa","code":"reread_gate"}"#,
            ),
        ),
        (
            no(NoAnswer::GatedPast {
                behind: 6,
                read: 64,
            }),
            (
                422,
                r#"{"error":"declined","reason":"stale","quoteId":"00000000000000aa","code":"reread_limit","measure":6,"limit":64}"#,
            ),
        ),
        (
            no(refused(Unpriced::Refused(Refusal::NotHeld(held)))),
            (
                422,
                r#"{"error":"declined","reason":"missing_account","quoteId":"00000000000000aa","code":"not_held","account":"DBVuKHGGbjUsGDwD5SQ8HiFdXnSRLQ2TapFjTdddUrBi"}"#,
            ),
        ),
        (
            no(refused(Unpriced::Refused(Refusal::Absent(held)))),
            (
                422,
                r#"{"error":"declined","reason":"missing_account","quoteId":"00000000000000aa","code":"absent","account":"DBVuKHGGbjUsGDwD5SQ8HiFdXnSRLQ2TapFjTdddUrBi"}"#,
            ),
        ),
        (
            no(NoAnswer::NoDepth),
            (
                422,
                r#"{"error":"declined","reason":"no_depth","quoteId":"00000000000000aa","code":"no_depth"}"#,
            ),
        ),
        (
            no(NoAnswer::NothingToSell {
                pools_of_pair: true,
            }),
            (
                422,
                r#"{"error":"declined","reason":"no_depth","quoteId":"00000000000000aa","code":"nothing_to_sell"}"#,
            ),
        ),
        (
            no(refused(Unpriced::Refused(Refusal::Inactive(
                "the curve is complete",
            )))),
            (
                422,
                r#"{"error":"declined","reason":"inactive","quoteId":"00000000000000aa","code":"inactive"}"#,
            ),
        ),
        (
            no(refused(Unpriced::Refused(Refusal::Unsupported(
                "exact-out",
            )))),
            (
                422,
                r#"{"error":"declined","reason":"unsupported","quoteId":"00000000000000aa","code":"unsupported"}"#,
            ),
        ),
        (
            no(refused(Unpriced::Refused(Refusal::Degenerate(
                "a zero reserve",
            )))),
            (
                422,
                r#"{"error":"declined","reason":"degenerate","quoteId":"00000000000000aa","code":"degenerate"}"#,
            ),
        ),
        (
            no(refused(Unpriced::Refused(Refusal::NoDepth))),
            (
                422,
                r#"{"error":"declined","reason":"no_depth","quoteId":"00000000000000aa","code":"no_depth"}"#,
            ),
        ),
        (
            no(NoAnswer::Unbuildable("wire_limit")),
            (
                422,
                r#"{"error":"declined","reason":"unbuildable","quoteId":"00000000000000aa","code":"unbuildable"}"#,
            ),
        ),
        (
            no(NoAnswer::FilteredOut),
            (
                422,
                r#"{"error":"declined","reason":"filtered_out","quoteId":"00000000000000aa","code":"filtered_out"}"#,
            ),
        ),
        (
            no(NoAnswer::TransferGuard(held)),
            (
                422,
                r#"{"error":"declined","reason":"transfer_guard","quoteId":"00000000000000aa","code":"transfer_guard"}"#,
            ),
        ),
        (
            no(NoAnswer::LowLiquidity(Dust {
                pool: held,
                venue: VAULTS,
                hub_mint: key(SOL),
                hub_amount: 4_271_853,
            })),
            (
                422,
                r#"{"error":"declined","reason":"low_liquidity","liquidity":{"venue":"Kit Vaults","hubMint":"So11111111111111111111111111111111111111112","hubAmount":"4271853"},"quoteId":"00000000000000aa","code":"low_liquidity"}"#,
            ),
        ),
        (
            no(declined(guard::Declined::Fee {
                bps: 7_000,
                limit: 1_000,
                route: 0,
                step: 0,
                step_bps: 7_000,
            })),
            (
                422,
                r#"{"error":"declined","reason":"fee_over_limit","quoteId":"00000000000000aa","code":"fee_over_limit","measure":7000,"limit":1000}"#,
            ),
        ),
        (
            no(declined(guard::Declined::Impact {
                bps: 9_502,
                limit: 5_000,
                against: Against::Own,
            })),
            (
                422,
                r#"{"error":"declined","reason":"impact_over_limit","quoteId":"00000000000000aa","code":"impact_over_limit","measure":9502,"limit":5000,"against":"own"}"#,
            ),
        ),
        (
            no(declined(guard::Declined::ImpactUnknown)),
            (
                422,
                r#"{"error":"declined","reason":"impact_unknown","quoteId":"00000000000000aa","code":"impact_unknown"}"#,
            ),
        ),
        (
            alone(Refused::new(Code::Migrating, "")),
            (
                422,
                r#"{"error":"declined","reason":"migrating","quoteId":"00000000000000aa","code":"migrating"}"#,
            ),
        ),
        (
            no(NoAnswer::WorkSpent),
            (
                422,
                r#"{"error":"declined","reason":"work_spent","quoteId":"00000000000000aa","code":"work_spent"}"#,
            ),
        ),
        // 503
        (
            alone(Refused::not_ready(vec![
                Said {
                    code: Code::StoreCold,
                    name: None,
                    detail: String::new(),
                },
                Said {
                    code: Code::CannotAdmit,
                    name: Some("store".into()),
                    detail: String::new(),
                },
            ])),
            (
                503,
                r#"{"error":"not_ready","quoteId":"00000000000000aa","reasons":["store cold: no account frame from the stream yet","a part of the memory refused to admit"],"codes":["store_cold","cannot_admit:store"]}"#,
            ),
        ),
        (
            alone(Refused::new(Code::Overloaded, "")),
            (
                503,
                r#"{"error":"not_ready","quoteId":"00000000000000aa","reasons":["overloaded"],"codes":["overloaded"]}"#,
            ),
        ),
        (
            alone(Refused::new(Code::RequestDeadline, "")),
            (
                503,
                r#"{"error":"not_ready","quoteId":"00000000000000aa","reasons":["request deadline"],"codes":["request_deadline"]}"#,
            ),
        ),
        (
            alone(Refused::new(Code::LogBehind, "")),
            (
                503,
                r#"{"error":"not_ready","quoteId":"00000000000000aa","reasons":["log behind"],"codes":["log_behind"]}"#,
            ),
        ),
        (
            alone(Refused::new(Code::ColdPathBusy, "")),
            (
                503,
                r#"{"error":"not_ready","quoteId":"00000000000000aa","reasons":["miss gate busy"],"codes":["cold_path_busy"]}"#,
            ),
        ),
        (
            alone(Refused::new(Code::StreamCapacity, "")),
            (
                503,
                r#"{"error":"stream_capacity","reason":"the router is at its stream capacity","quoteId":"00000000000000aa"}"#,
            ),
        ),
        // 500
        (
            alone(Refused::new(
                Code::Internal,
                "quote response failed to serialize",
            )),
            (
                500,
                r#"{"error":"internal","reason":"quote response failed to serialize","quoteId":"00000000000000aa"}"#,
            ),
        ),
    ];
    for (at, (got, (status, body))) in rows.iter().enumerate() {
        assert_eq!((got.0, got.1.as_str()), (*status, *body), "row {at}");
    }
    // The dust body is today's, with its code after `quoteId`.
    let dust = golden("answers/error-low-liquidity.json");
    let (_, written) = no(NoAnswer::LowLiquidity(Dust {
        pool: held,
        venue: VAULTS,
        hub_mint: key(SOL),
        hub_amount: 4_271_853,
    }));
    assert!(written
        .starts_with(&dust[..dust.len() - 1].replace("5f3c2a100000000d", "00000000000000aa")));
}

/// **An amount that buys nothing keeps today's reason**, `no_depth` where
/// the pair has a pool and `no_route` where it has none, and says why in
/// `code`: `nothing_to_sell`.
#[test]
fn an_amount_that_buys_nothing_keeps_its_reason_and_says_why_in_code() {
    let (status, body) = no(NoAnswer::NothingToSell {
        pools_of_pair: true,
    });
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        (status, &value["reason"], &value["code"]),
        (422, &"no_depth".into(), &"nothing_to_sell".into())
    );
    let (status, body) = no(NoAnswer::NothingToSell {
        pools_of_pair: false,
    });
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        (status, &value["reason"], &value["code"]),
        (404, &"no_route".into(), &"nothing_to_sell".into())
    );
}

/// **A request is read as the router has always read it**: the four
/// spellings of a side, a switch in any spelling (`onlyDirectRoutes=1`
/// is a direct route, as `true` is), `maxHops` that only
/// tightens, venues by any of their spellings, a fee priced in, a list
/// that is a switch no filter; and each refusal in today's words.
#[test]
fn a_quote_request_is_read_as_it_always_was() {
    let pair = format!("inputMint={SOL}&outputMint={USDC}&amount=1000");
    for direct in ["1", "true", "TRUE", "yes"] {
        let asked = read(&format!("{pair}&onlyDirectRoutes={direct}")).unwrap();
        assert_eq!(asked.ask.max_steps, 1, "{direct}");
    }
    for spread in ["0", "false", "no"] {
        let asked = read(&format!("{pair}&onlyDirectRoutes={spread}&maxHops=3")).unwrap();
        assert_eq!(asked.ask.max_steps, 3, "{spread}");
    }
    assert_eq!(read(&pair).unwrap().ask.max_steps, 4);
    assert_eq!(read(&format!("{pair}&maxHops=9")).unwrap().ask.max_steps, 4);
    assert_eq!(read(&format!("{pair}&maxHops=0")).unwrap().ask.max_steps, 1);
    for (mode, want) in [
        ("ExactIn", Mode::ExactIn),
        ("exactIn", Mode::ExactIn),
        ("ExactOut", Mode::ExactOut),
        ("exactOut", Mode::ExactOut),
    ] {
        assert_eq!(
            read(&format!("{pair}&swapMode={mode}")).unwrap().ask.mode,
            want
        );
    }
    // Venues by any spelling; a list of switches is no filter.
    let only = read(&format!(
        "{pair}&dexes=kit-walk&dexes=KitVaults&excludeDexes=Elsewhere"
    ));
    let set = only.unwrap().ask.venues;
    assert!(set.has(WALK) && set.has(VAULTS) && !set.has(CURVE));
    let set = read(&format!(
        "{pair}&includeDex=Kit Walk&excludeDex=kit_walk,KitCurve,Elsewhere"
    ))
    .unwrap()
    .ask
    .venues;
    assert!(set.is_empty());
    let all = read(&format!("{pair}&includeDex=true&excludeDex=false")).unwrap();
    assert!((0..3).all(|v| all.ask.venues.has(VenueIx(v))));
    // A cycle is a request like another.
    let cycle = read(&format!("inputMint={SOL}&outputMint={SOL}&amount=5")).unwrap();
    assert_eq!(cycle.ask.input, cycle.ask.output);
    // The fee: on the input of SOL by default, priced in, the deposit
    // told the search for a split; exact-out on the input; on the output
    // of a coin. A split is asked for unless the request says `false`.
    let fee = read(&format!("{pair}&platformFeeBps=100")).unwrap();
    assert_eq!(
        (fee.ask.amount, fee.requested, fee.ask.split),
        (990, 1_000, true)
    );
    assert_eq!(
        fee.ask.deposit,
        Some(dad_search::route::Deposit {
            amount: 1_000,
            fee_bps: 100
        })
    );
    assert!(!read(&format!("{pair}&allowSplit=false")).unwrap().ask.split);
    let fee = read(&format!(
        "inputMint={COIN}&outputMint={SOL}&amount=1000&platformFeeBps=100"
    ))
    .unwrap();
    assert_eq!(
        (fee.ask.amount, fee.fee.map(|f| f.on_input)),
        (1_000, Some(false))
    );
    let tip = read(&format!("{pair}&forJitoBundle=true&reserveKeys=3")).unwrap();
    assert_eq!((tip.tip, tip.ask.reserve_keys), (true, 3));
    // Each refusal, in today's words.
    let refused = |query: &str| read(query).unwrap_err().detail;
    assert_eq!(
        refused(&format!("inputMint=x&outputMint={USDC}&amount=1")),
        "inputMint is not a base58 address"
    );
    assert_eq!(
        refused(&format!("inputMint={SOL}&outputMint=y&amount=1")),
        "outputMint is not a base58 address"
    );
    assert_eq!(
        refused(&format!("{pair}&swapMode=exactin")),
        r#"swapMode "exactin": ExactIn | ExactOut"#
    );
    assert_eq!(
        refused(&format!("{pair}&asLegacyTransaction=true")),
        "asLegacyTransaction is not served: this router emits v1"
    );
    assert_eq!(
        refused(&format!(
            "{pair}&swapMode=ExactOut&platformFeeBps=10&feeOnInput=false"
        )),
        "an exact-out platform fee is charged on the input"
    );
    assert_eq!(
        refused(&format!("{pair}&dexes=Elsewhere,Nowhere")),
        "includeDex names no venue this router serves: Elsewhere, Nowhere"
    );
    // The first refusal in today's order wins.
    assert_eq!(
        refused(&format!(
            "inputMint={SOL}&outputMint={USDC}&amount=1&slippageBps=20000&asLegacyTransaction=true&dexes=Elsewhere"
        )),
        "slippageBps above 10000"
    );
}

/// **A bundle crosses only the venues safe in one.**
/// **The swaps that follow a quote** (`next`): read as a list of amounts
/// from a query, repeated or with commas, and from a body's array of
/// numbers and texts; a bundle's swaps take one route. Refused 400 where
/// they are more than its most, a zero, exact out, or after a cycle; a
/// list item that is no amount is the amount's sentence.
#[test]
fn the_swaps_that_follow_a_quote_are_read_and_held_to_one_route() {
    let base = format!("inputMint={SOL}&outputMint={COIN}&amount=1000");
    let req = get(&format!("{base}&next=2000,3000&next=4000"));
    assert_eq!(req.next, [2_000, 3_000, 4_000]);
    assert_eq!(quote::next(&req).unwrap(), [2_000, 3_000, 4_000]);
    assert!(!read(&format!("{base}&next=2000")).unwrap().ask.split);
    assert!(read(&base).unwrap().ask.split);
    let body: QuoteRequest = serde_json::from_value(serde_json::json!({
        "inputMint": SOL, "outputMint": COIN, "amount": "1000", "next": [2000, "3000"],
    }))
    .unwrap();
    assert_eq!(body.next, [2_000, 3_000]);
    assert!(quote::next(&get(&base)).unwrap().is_empty());
    let bad = |query: &str| {
        quote::next(&get(&format!("{base}&{query}")))
            .unwrap_err()
            .detail
    };
    let most = vec!["1"; quote::NEXT_MOST + 1].join(",");
    assert_eq!(
        bad(&format!("next={most}")),
        "next: at most 31 swaps follow a quote"
    );
    assert_eq!(bad("next=5,0"), "next: an amount of zero");
    assert_eq!(
        bad("next=5&swapMode=ExactOut"),
        "next: the swaps that follow are exact in"
    );
    let cycle = get(&format!(
        "inputMint={SOL}&outputMint={SOL}&amount=1000&next=5"
    ));
    assert_eq!(
        quote::next(&cycle).unwrap_err().detail,
        "next: a cycle is quoted alone"
    );
    let text: Result<QuoteRequest, _> = serde_json::from_value(serde_json::json!({
        "inputMint": SOL, "outputMint": COIN, "amount": "1000", "next": ["2000", "x"],
    }));
    assert_eq!(text.unwrap_err().to_string(), "not a u64: x");
}

#[test]
fn a_bundle_leaves_out_what_is_not_safe_in_one() {
    let infos = infos();
    let safe = dad_search::route::VenueSet::NONE.with(VAULTS).with(CURVE);
    let venues = Venues::new(&infos, &English).bundle_safe(safe);
    let request = get(&format!(
        "inputMint={SOL}&outputMint={USDC}&amount=1&forJitoBundle=true"
    ));
    let set = quote::read(&request, &venues, 1).unwrap().ask.venues;
    assert!(set.has(VAULTS) && !set.has(WALK) && set.has(CURVE));
    let request = get(&format!("inputMint={SOL}&outputMint={USDC}&amount=1"));
    let set = quote::read(&request, &venues, 1).unwrap().ask.venues;
    assert!(set.has(WALK));
}

/// **A limit the request does not name is the router's**: the defaults
/// `read_with` is given (the `guard` settings) where the request names
/// none, the request's own where it does, and the built-in ones by `read`.
#[test]
fn a_limit_the_request_does_not_name_is_the_routers() {
    use dad_search::guard::Limits;
    let infos = infos();
    let venues = Venues::new(&infos, &English);
    let routers = Limits {
        fee_bps: 300,
        impact_bps: 500,
        unknown_impact: true,
    };
    let plain = get(&format!("inputMint={SOL}&outputMint={USDC}&amount=1"));
    let limits = |req: &QuoteRequest, defaults| {
        quote::read_with(req, &venues, 1, defaults)
            .unwrap()
            .ask
            .limits
    };
    assert_eq!(limits(&plain, routers), routers);
    assert_eq!(limits(&plain, Limits::DEFAULT), Limits::DEFAULT);
    assert_eq!(
        quote::read(&plain, &venues, 1).unwrap().ask.limits,
        Limits::DEFAULT
    );
    let named = get(&format!(
        "inputMint={SOL}&outputMint={USDC}&amount=1&maxImpactBps=2000&acceptUnknownImpact=false"
    ));
    assert_eq!(
        limits(&named, routers),
        Limits {
            fee_bps: 300,
            impact_bps: 2_000,
            unknown_impact: false,
        }
    );
}

/// **A cycle that pays on the net and loses on the gross is no cycle**:
/// with a fee, what comes back must be more than what was given.
#[test]
fn a_cycle_that_loses_on_the_gross_is_no_cycle() {
    let infos = infos();
    let venues = Venues::new(&infos, &English);
    let asked = read(&format!(
        "inputMint={SOL}&outputMint={SOL}&amount=1000000&platformFeeBps=100"
    ))
    .unwrap();
    assert_eq!(asked.ask.amount, 990_000);
    let stamp = Stamp {
        quote_id: 1,
        ticket: None,
        time_taken: 0.0,
    };
    let cycle = |back: u64| {
        served(
            &[route(
                &[
                    step(
                        "BunSyvrsdKsEegk8j166e5Fa54gYpuNtpHm7ouc84xPC",
                        VAULTS,
                        (SOL, USDC),
                        (990_000, 5_000),
                    ),
                    step(
                        "Bpw6BYX6DRo8PQpGXifR37xiPdFviVP61shaoY61Fy2C",
                        WALK,
                        (USDC, SOL),
                        (5_000, back),
                    ),
                ],
                10_000,
            )],
            1,
        )
    };
    let lost = quote::answer(&cycle(1_000_000), &asked, &venues, &stamp).unwrap_err();
    assert_eq!(lost.code, Code::NoCycle);
    let paid = quote::answer(&cycle(1_000_001), &asked, &venues, &stamp).unwrap();
    assert_eq!(paid.out_amount, "1000001");
    assert_eq!(
        paid.other_amount_threshold,
        dad_tx::quote::threshold(Mode::ExactIn, 1_000_000, 1_000_001, asked.ask.slippage_bps)
            .to_string(),
        "without minProfit the threshold is the slippage's alone"
    );
    let even = read(&format!(
        "inputMint={SOL}&outputMint={SOL}&amount=1000000&platformFeeBps=100&minProfit=0"
    ))
    .unwrap();
    let even = quote::answer(&cycle(1_000_001), &even, &venues, &stamp).unwrap();
    assert_eq!(even.other_amount_threshold, "1000000");

    let protected = read(&format!(
        "inputMint={SOL}&outputMint={SOL}&amount=1000000&platformFeeBps=100&minProfit=200"
    ))
    .unwrap();
    let below = quote::answer(&cycle(1_000_199), &protected, &venues, &stamp).unwrap_err();
    assert_eq!(below.code, Code::NoCycle);
    let at = quote::answer(&cycle(1_000_200), &protected, &venues, &stamp).unwrap();
    assert_eq!(at.other_amount_threshold, "1000200");
    assert_eq!(at.min_profit.as_deref(), Some("200"));
    let above = quote::answer(&cycle(1_020_000), &protected, &venues, &stamp).unwrap();
    assert_eq!(
        above.other_amount_threshold, "1014900",
        "slippage is tighter"
    );
    let overflow = QuoteAsk {
        min_profit: Some(u64::MAX),
        ..protected
    };
    assert_eq!(
        quote::answer(&cycle(u64::MAX), &overflow, &venues, &stamp)
            .unwrap_err()
            .code,
        Code::NoCycle
    );
    for query in [
        format!("inputMint={SOL}&outputMint={USDC}&amount=1&minProfit=1"),
        format!("inputMint={SOL}&outputMint={SOL}&amount=1&swapMode=ExactOut&minProfit=1"),
    ] {
        assert_eq!(read(&query).unwrap_err().code, Code::BadRequest);
    }
}

/// **Every decline has its series, from the enum**: the word
/// of each answer of the search and each decline of the assembler is one
/// of the words declines are counted by, and none is there twice.
#[test]
fn every_decline_has_its_series() {
    let words = labels::declines();
    let mut unique = words.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), words.len());
    let key = key(SOL);
    let answers = [
        NoAnswer::ZeroAmount,
        NoAnswer::NothingToSell {
            pools_of_pair: true,
        },
        NoAnswer::NoRoute,
        NoAnswer::NoCycle,
        NoAnswer::NoDepth,
        NoAnswer::Fetching(Fetching::default()),
        NoAnswer::Fetching(Fetching {
            discovering: true,
            ..Fetching::default()
        }),
        NoAnswer::Gated,
        NoAnswer::FilteredOut,
        NoAnswer::TransferGuard(key),
        NoAnswer::Refused(PoolRefusal {
            pool: key,
            venue: VAULTS,
            why: Unpriced::Refused(Refusal::Absent(key)),
        }),
        NoAnswer::Declined(guard::Declined::ImpactUnknown, DeclinedRoute::default()),
        NoAnswer::Unbuildable("x"),
        NoAnswer::WorkSpent,
        NoAnswer::LowLiquidity(Dust {
            pool: key,
            venue: VAULTS,
            hub_mint: key,
            hub_amount: 1,
        }),
    ];
    for answer in &answers {
        let code = Code::of_answer(answer);
        assert!(words.contains(&code.code()), "{answer:?}: {}", code.code());
    }
    let infos = infos();
    let venues = Venues::new(&infos, &English);
    for declined in [
        dad_assembler::Declined::WireLimit,
        dad_assembler::Declined::SharedAccount(key),
        dad_assembler::Declined::VenueNotAllowed(dad_testkit::WALK_ID),
        dad_assembler::Declined::RouterConfig("x"),
        dad_assembler::Declined::Leg {
            route: 0,
            step: 0,
            why: dad_venue::Decline::Config("x"),
        },
    ] {
        let code = dad_api::build::declined(&declined, &venues).code;
        assert!(words.contains(&code.code()), "{declined:?}");
    }
    assert!(words.contains(&"not_acknowledged"));
    // Only declines: a request's error and a red are counted elsewhere.
    assert!(!words.contains(&"bad_request") && !words.contains(&"store_cold"));
}

/// **Every word a refusal of a request is said with is ASCII English**:
/// the readers' sentences, a client's own text repeated in
/// them, and every code's own sentence.
#[test]
fn every_sentence_is_ascii_english() {
    let pair = format!("inputMint={SOL}&outputMint={USDC}&amount=1");
    let queries = [
        format!("inputMint=\u{fc}&outputMint={USDC}&amount=1"),
        format!("inputMint={SOL}&outputMint=ü&amount=1"),
        format!("{pair}&swapMode=\u{dc}ber"),
        format!("{pair}&slippageBps=10001"),
        format!("{pair}&asLegacyTransaction=true"),
        format!("{pair}&swapMode=ExactOut&platformFeeBps=1&feeOnInput=false"),
        format!("{pair}&dexes=Elsewhere,\u{dc}ber\u{2014}all"),
    ];
    for query in &queries {
        let reply = read(query)
            .unwrap_err()
            .reply(&English, Some("00000000000000aa"));
        let bytes = reply.to_vec();
        assert!(
            bytes.is_ascii(),
            "{query}: {}",
            String::from_utf8_lossy(&bytes)
        );
    }
    for code in Code::ALL {
        assert!(English::own(code).is_ascii(), "{code:?}");
        assert!(
            Refused::new(code, "")
                .reply(&English, None)
                .to_vec()
                .is_ascii(),
            "{code:?}"
        );
    }
}

/// **A request that does not read at all is refused in ASCII too**: a
/// query or a body whose number or switch is text in another script is
/// a 400 that repeats it escaped, the rest of its sentence as the
/// router has always said it.
#[test]
fn a_request_that_does_not_read_is_refused_in_ascii() {
    let pair = format!("inputMint={SOL}&outputMint={USDC}");
    let queries = [
        (format!("{pair}&amount=\u{fc}"), "not a u64: \\u{fc}"),
        (
            format!("{pair}&amount=1&slippageBps=\u{fc}"),
            "not a u64: \\u{fc}",
        ),
        (
            format!("{pair}&amount=1&maxHops=\u{fc}"),
            "not a u64: \\u{fc}",
        ),
        (
            format!("{pair}&amount=1&onlyDirectRoutes=\u{fc}"),
            r#"invalid type: string "\u{fc}", expected a boolean"#,
        ),
    ];
    for (query, sentence) in &queries {
        let refused =
            dad_api::parse::from_query(query.split('&').map(|pair| pair.split_once('=').unwrap()))
                .unwrap_err();
        assert_eq!(refused.detail, *sentence, "{query}");
        let bytes = refused.reply(&English, Some("00000000000000aa")).to_vec();
        assert!(bytes.is_ascii(), "{}", String::from_utf8_lossy(&bytes));
    }
    let bodies = [
        format!("{{\"inputMint\":\"{SOL}\",\"outputMint\":\"{USDC}\",\"amount\":\"\u{4e00}\"}}"),
        format!(
            "{{\"inputMint\":\"{SOL}\",\"outputMint\":\"{USDC}\",\"amount\":1,\"allowSplit\":\"\u{4e00}\"}}"
        ),
    ];
    for body in &bodies {
        let refused = dad_api::parse::from_body::<QuoteRequest>(body.as_bytes()).unwrap_err();
        let bytes = refused.reply(&English, None).to_vec();
        assert!(bytes.is_ascii(), "{}", String::from_utf8_lossy(&bytes));
        assert!(refused.detail.contains("\\u{4e00}"), "{}", refused.detail);
    }
    // ASCII comes back as it was: today's sentence, byte for byte.
    let refused = dad_api::parse::from_body::<QuoteRequest>(
        format!(r#"{{"inputMint":"{SOL}","outputMint":"{USDC}","amount":"7x"}}"#).as_bytes(),
    )
    .unwrap_err();
    assert_eq!(refused.detail, "not a u64: 7x at line 1 column 132");
}

/// **The integrator's fee is in the amounts an answer gives**: exact-out,
/// the deposit is the least that leaves the first step its input, the
/// fee the difference and the threshold on the deposit; a curve bought
/// to its end with a fee on the input, the fee charged on what the
/// steps take, not on what was asked; and `spendsThreshold` only on an
/// exact-out.
#[test]
fn the_fee_is_in_the_amounts_of_every_answer() {
    let infos = infos();
    let venues = Venues::new(&infos, &English);
    let stamp = Stamp {
        quote_id: 1,
        ticket: None,
        time_taken: 0.0,
    };
    let only = |pool: &str, venue, mints, amounts| {
        served(&[route(&[step(pool, venue, mints, amounts)], 10_000)], 1)
    };

    // Exact-out, 100 bps on the SOL it gives: 608,581,331 to the step.
    let asked = read(&format!(
        "inputMint={SOL}&outputMint={USDC}&amount=100000000&swapMode=ExactOut&slippageBps=100&platformFeeBps=100"
    ))
    .unwrap();
    assert_eq!(asked.ask.amount, 100_000_000);
    let found = only(
        "BunSyvrsdKsEegk8j166e5Fa54gYpuNtpHm7ouc84xPC",
        VAULTS,
        (SOL, USDC),
        (608_581_331, 100_000_000),
    );
    let written = quote::answer(&found, &asked, &venues, &stamp).unwrap();
    let fee = written.platform_fee.as_ref().unwrap();
    assert_eq!(
        (
            written.in_amount.as_str(),
            written.out_amount.as_str(),
            written.other_amount_threshold.as_str(),
            fee.amount.as_str(),
            fee.fee_mint.as_deref()
        ),
        ("614728617", "100000000", "620875903", "6147286", Some(SOL))
    );

    // A curve bought to its end, 50 bps on the SOL it gives: the search
    // is asked what is left of 5,000,000,000; the curve takes
    // 3,141,592,653, and the deposit is what leaves it that.
    let asked = read(&format!(
        "inputMint={SOL}&outputMint={COIN}&amount=5000000000&slippageBps=100&platformFeeBps=50"
    ))
    .unwrap();
    assert_eq!(asked.ask.amount, 4_975_000_000);
    let mut found = only(
        "FP2qzPDohbTw6UgywCBuGfaZN7n8c9rBDUr1DfUh6Sy2",
        CURVE,
        (SOL, COIN),
        (3_141_592_653, 206_900_000_000_000),
    );
    found.partial = Some(4_975_000_000);
    let written = quote::answer(&found, &asked, &venues, &stamp).unwrap();
    assert_eq!(
        (
            written.in_amount.as_str(),
            written.platform_fee.as_ref().unwrap().amount.as_str(),
            written.partial_fill,
            written.requested_amount.as_deref(),
            written.other_amount_threshold.as_str()
        ),
        (
            "3157379550",
            "15786897",
            Some(true),
            Some("5000000000"),
            "204831000000000"
        )
    );

    // An exact-in the search says spends its threshold does not say so.
    let asked = read(&format!("inputMint={SOL}&outputMint={USDC}&amount=1000")).unwrap();
    let mut found = only(
        "BunSyvrsdKsEegk8j166e5Fa54gYpuNtpHm7ouc84xPC",
        VAULTS,
        (SOL, USDC),
        (1_000, 900),
    );
    found.spends_threshold = true;
    let written = quote::answer(&found, &asked, &venues, &stamp).unwrap();
    assert_eq!(written.spends_threshold, None);
}

/// **A cycle's size range** (`maxAmount`, from `amount`): read on an
/// exact-in cycle only and never below `amount`; the golden section
/// finds the top of a concave profit within a ten-thousandth of the size
/// in at most `SIZE_QUOTES` quotes, never asks a size twice or outside
/// the range, takes a size with no answer as the worst, and answers an
/// end where the profit only rises or only falls (red: the lower end
/// answered whatever the profit, a section that loses the top).
#[test]
fn a_cycles_size_is_the_one_that_pays_most() {
    let asked = read(&format!(
        "inputMint={SOL}&outputMint={SOL}&amount=1000&maxAmount=900000"
    ))
    .unwrap();
    assert_eq!((asked.requested, asked.most), (1_000, Some(900_000)));
    let at = asked.sized(5_000);
    assert_eq!((at.requested, at.ask.amount, at.most), (5_000, 5_000, None));
    for query in [
        format!("inputMint={SOL}&outputMint={USDC}&amount=1&maxAmount=9"),
        format!("inputMint={SOL}&outputMint={SOL}&amount=1&swapMode=ExactOut&maxAmount=9"),
        format!("inputMint={SOL}&outputMint={SOL}&amount=10&maxAmount=9"),
    ] {
        assert_eq!(read(&query).unwrap_err().code, Code::BadRequest, "{query}");
    }
    let top = 7_345_678u64;
    let (least, most) = (1_000u64, 100_000_000u64);
    let mut seen = Vec::new();
    let best = quote::most_paying(least, most, |size| {
        seen.push(size);
        // No answer under 5,000; above, a concave profit with its top at `top`.
        (size >= 5_000).then(|| {
            let d = i128::from(size) - i128::from(top);
            1_000_000_000_000 - d * d / 1_000
        })
    });
    assert!(best.abs_diff(top) <= top / 10_000 + 2, "{best} vs {top}");
    assert!(seen.len() <= quote::SIZE_QUOTES as usize, "{}", seen.len());
    assert!(seen.iter().all(|s| (least..=most).contains(s)), "{seen:?}");
    let mut sorted = seen.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), seen.len(), "a size asked twice: {seen:?}");
    let rising = quote::most_paying(least, most, |size| Some(i128::from(size)));
    assert!(rising.abs_diff(most) <= most / 10_000, "{rising}");
    assert_eq!(
        quote::most_paying(least, most, |size| Some(-i128::from(size))),
        least
    );
    assert_eq!(quote::most_paying(least, least, |_| Some(1)), least);
}

/// **A split pays the integrator's fee route by route**, as the program
/// takes it from each `swap` instruction, rounded down. On the input
/// (USDC): each route's deposit is the least that leaves its first step
/// what it takes, 599 and 399 for 594 and 396 at 1 %, so the wallet gives
/// 998 of the 1,000 asked and the fee is 8. On the output (SOL): each
/// route's output pays its own, 100 of 10,050 and 70 of 7,030.
#[test]
fn a_split_pays_its_fee_route_by_route() {
    let pool = |n: &str| match n {
        "a" => "BunSyvrsdKsEegk8j166e5Fa54gYpuNtpHm7ouc84xPC",
        _ => "8QqvWRaWKB4vxn3UPzu2SNKTpnt5Bgnf3JYdZXFSm9ia",
    };
    let asked = read(&format!(
        "inputMint={USDC}&outputMint={SOL}&amount=1000&platformFeeBps=100"
    ))
    .unwrap();
    assert_eq!((asked.ask.amount, asked.ask.split), (990, true));
    let found = served(
        &[
            route(
                &[step(pool("a"), VAULTS, (USDC, SOL), (594, 10_050))],
                6_000,
            ),
            route(&[step(pool("b"), WALK, (USDC, SOL), (396, 7_030))], 4_000),
        ],
        1,
    );
    assert_eq!(
        quote::served(&found, &asked),
        quote::Served {
            amount_in: 998,
            amount_out: 17_080,
            fee: 8,
        }
    );
    let asked = read(&format!(
        "inputMint={COIN}&outputMint={SOL}&amount=990&platformFeeBps=100"
    ))
    .unwrap();
    assert_eq!(asked.ask.deposit, None);
    let found = served(
        &[
            route(
                &[step(pool("a"), VAULTS, (COIN, SOL), (594, 10_050))],
                6_000,
            ),
            route(&[step(pool("b"), WALK, (COIN, SOL), (396, 7_030))], 4_000),
        ],
        1,
    );
    assert_eq!(
        quote::served(&found, &asked),
        quote::Served {
            amount_in: 990,
            amount_out: 16_910,
            fee: 170,
        }
    );
}
