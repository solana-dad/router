//! **Route tickets on the wire**: a version 2 and a version 3 ticket
//! signed apart from this crate verify here, and this router writes the
//! same ones, byte for byte, for the same routes; a flagged route's ticket is
//! a version 4, which a router that knows only 2 and 3 refuses, and which
//! is built here only with every flag acknowledged.
//!
//! The two tickets were signed with the made-up secret [`SECRET`] by an
//! implementation of HMAC-SHA256 that is not this crate's (Python's `hmac`
//! module) over the bodies of the version 2 and version 3 goldens. The venues are
//! the testkit's made-up three.

use std::path::PathBuf;

use serde_json::{json, Value};

use dad_api::build::{self, BuildAsk, Context, Tickets};
use dad_api::codes::Code;
use dad_api::labels::Venues;
use dad_api::parse::Refused;
use dad_api::quote::{self, QuoteAsk};
use dad_api::shapes::{BuildRequest, QuoteRequest, TicketBody};
use dad_api::ticket::{self, Secret, Verifier};
use dad_api::{flags, English, Plan, PricedFee, Ticket};
use dad_search::guard::{Against, Impact, Measured};
use dad_search::market::{Looked, PoolId, VenueIx};
use dad_search::route::{Answer, Fixed, Flags, Route, Spent, Step};
use dad_venue::{Address, Info, Mode, Venue, Walk};

const SOL: &str = "So11111111111111111111111111111111111111112";
const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
const COIN: &str = "FVHSU2zLjLTF9qq9MHhV1FWiZpvQPtZiv9Yx3UyTKi78";
const WALLET: &str = "49djg8MbPrLZB3aTCEGuGF1PhmKGWuwc4UpoaYSH2X1t";
const TIP_ACCOUNT: Address = Address::new_from_array([0x71; 32]);

/// The made-up secret the two golden tickets were signed with.
const SECRET: &[u8] = b"made-up ticket secret, for tests only";

/// The version 2 golden's body, signed under [`SECRET`].
const GOLDEN_V2: &str = "eyJ2IjoyLCJxdW90ZUlkIjoiNWYzYzJhMTAwMDAwMDAwNyIsImlucHV0TWludCI6IlNvMTExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTIiLCJvdXRwdXRNaW50IjoiRlZIU1UyekxqTFRGOXFxOU1IaFYxRldpWnB2UVB0Wml2OVl4M1V5VEtpNzgiLCJzd2FwTW9kZSI6ImV4YWN0SW4iLCJhbW91bnRJbiI6MTAwMDAwMDAwMCwiYW1vdW50T3V0Ijo5ODc0NTEyMzM3MjIxLCJzbGlwcGFnZUJwcyI6NTAsImV4cGlyZXNBdFVuaXgiOjE3OTAwMDAwNjAsInBsYW4iOlt7ImRleCI6IktpdCBWYXVsdHMiLCJwb29sIjoiQnVuU3l2cnNkS3NFZWdrOGoxNjZlNUZhNTRnWXB1TnRwSG03b3VjODR4UEMiLCJpbnB1dE1pbnQiOiJTbzExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTEyIiwib3V0cHV0TWludCI6IkVQakZXZGQ1QXVmcVNTcWVNMnFOMXh6eWJhcEM4RzR3RUdHa1p3eVREdDF2IiwiaW5wdXRBbW91bnQiOjk5NTAwMDAwMCwib3V0cHV0QW1vdW50IjoxNjQzMTI3Nzh9LHsiZGV4IjoiS2l0IFdhbGsiLCJwb29sIjoiQnB3NkJZWDZEUm84UFFwR1hpZlIzN3hpUGRGdmlWUDYxc2hhb1k2MUZ5MkMiLCJpbnB1dE1pbnQiOiJFUGpGV2RkNUF1ZnFTU3FlTTJxTjF4enliYXBDOEc0d0VHR2tad3lURHQxdiIsIm91dHB1dE1pbnQiOiJGVkhTVTJ6TGpMVEY5cXE5TUhoVjFGV2lacHZRUHRaaXY5WXgzVXlUS2k3OCIsImlucHV0QW1vdW50IjoxNjQzMTI3NzgsIm91dHB1dEFtb3VudCI6OTg3NDUxMjMzNzIyMSwic3RlcHMiOjN9XSwicGxhdGZvcm1GZWUiOnsiZmVlQnBzIjo1MCwiZmVlT25JbnB1dCI6dHJ1ZX19.Q0oLwvveNbNjU-F4iGmGp7rJ8l8_xsQjJxHnIo06pAs";

/// The version 3 golden's body, signed under [`SECRET`].
const GOLDEN_V3: &str = "eyJ2IjozLCJxdW90ZUlkIjoiNWYzYzJhMTAwMDAwMDAwOSIsImlucHV0TWludCI6IkVQakZXZGQ1QXVmcVNTcWVNMnFOMXh6eWJhcEM4RzR3RUdHa1p3eVREdDF2Iiwib3V0cHV0TWludCI6IlNvMTExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTIiLCJzd2FwTW9kZSI6ImV4YWN0SW4iLCJhbW91bnRJbiI6NTAwMDAwMDAwMCwiYW1vdW50T3V0IjozMDM5MTExMTIyMiwic2xpcHBhZ2VCcHMiOjUwLCJleHBpcmVzQXRVbml4IjoxNzkwMDAwMTIwLCJwbGFuIjpbXSwiYnJhbmNoZXMiOltbeyJkZXgiOiJLaXQgVmF1bHRzIiwicG9vbCI6IkJ1blN5dnJzZEtzRWVnazhqMTY2ZTVGYTU0Z1lwdU50cEhtN291Yzg0eFBDIiwiaW5wdXRNaW50IjoiRVBqRldkZDVBdWZxU1NxZU0ycU4xeHp5YmFwQzhHNHdFR0drWnd5VER0MXYiLCJvdXRwdXRNaW50IjoiU28xMTExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTExMiIsImlucHV0QW1vdW50IjozMDAwMDAwMDAwLCJvdXRwdXRBbW91bnQiOjE4MjQwMTEyMzQ1fV0sW3siZGV4IjoiS2l0IFdhbGsiLCJwb29sIjoiOFFxdldSYVdLQjR2eG4zVVB6dTJTTktUcG50NUJnbmYzSllkWlhGU205aWEiLCJpbnB1dE1pbnQiOiJFUGpGV2RkNUF1ZnFTU3FlTTJxTjF4enliYXBDOEc0d0VHR2tad3lURHQxdiIsIm91dHB1dE1pbnQiOiJTbzExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTEyIiwiaW5wdXRBbW91bnQiOjIwMDAwMDAwMDAsIm91dHB1dEFtb3VudCI6MTIxNTA5OTg4NzcsInN0ZXBzIjo3fV1dfQ.Kvp0ddd8zwaFhd6pcOZvbYtqqUrDCmwbRb33JAuhvJU";

/// A time both tickets are alive at.
const NOW: u64 = 1_790_000_000;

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

fn golden(path: &str) -> Vec<u8> {
    let at = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(path);
    std::fs::read(&at).unwrap_or_else(|e| panic!("{}: {e}", at.display()))
}

fn secret() -> Secret {
    Secret::new(SECRET).unwrap()
}

/// A quote request, read as `/quote` reads its query.
fn asked(query: &str) -> QuoteAsk {
    let infos = infos();
    let req = QuoteRequest::from_query(query.split('&').map(|pair| pair.split_once('=').unwrap()))
        .unwrap();
    quote::read(&req, &Venues::new(&infos, &English), 1_024).unwrap()
}

fn step(
    pool: &str,
    venue: VenueIx,
    (input, output): (&str, &str),
    (amount_in, amount_out): (u64, u64),
    walk_steps: Option<u16>,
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
        walk_steps,
        state_slot: 412_000_100,
        unverified: false,
    }
}

fn served(routes: &[&[Step]], shares: &[u16]) -> Answer {
    let mut list = dad_search::route::Routes::new();
    for (steps, share_bps) in routes.iter().zip(shares) {
        let mut route = Route {
            steps: Fixed::new(),
            share_bps: *share_bps,
        };
        for step in *steps {
            route.steps.push(*step).unwrap();
        }
        list.push(route).unwrap();
    }
    Answer {
        routes: list,
        amount_in: routes.iter().map(|r| r[0].amount_in).sum(),
        amount_out: routes.iter().map(|r| r[r.len() - 1].amount_out).sum(),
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
        context_slot: 412_000_123,
        spent: Spent::default(),
        deep_sample: None,
    }
}

/// The route of the version 2 golden, and the request it was served for:
/// 1 SOL, 50 bps on the input, through USDC.
fn one_route() -> (Answer, QuoteAsk) {
    let found = served(
        &[&[
            step(
                "BunSyvrsdKsEegk8j166e5Fa54gYpuNtpHm7ouc84xPC",
                VAULTS,
                (SOL, USDC),
                (995_000_000, 164_312_778),
                None,
            ),
            step(
                "Bpw6BYX6DRo8PQpGXifR37xiPdFviVP61shaoY61Fy2C",
                WALK,
                (USDC, COIN),
                (164_312_778, 9_874_512_337_221),
                Some(3),
            ),
        ]],
        &[10_000],
    );
    let ask = asked(&format!(
        "inputMint={SOL}&outputMint={COIN}&amount=1000000000&slippageBps=50&platformFeeBps=50"
    ));
    (found, ask)
}

/// The split of the version 3 golden: 5,000 USDC into SOL, 60 % and 40 %.
fn split() -> (Answer, QuoteAsk) {
    let found = served(
        &[
            &[step(
                "BunSyvrsdKsEegk8j166e5Fa54gYpuNtpHm7ouc84xPC",
                VAULTS,
                (USDC, SOL),
                (3_000_000_000, 18_240_112_345),
                None,
            )],
            &[step(
                "8QqvWRaWKB4vxn3UPzu2SNKTpnt5Bgnf3JYdZXFSm9ia",
                WALK,
                (USDC, SOL),
                (2_000_000_000, 12_150_998_877),
                Some(7),
            )],
        ],
        &[6_000, 4_000],
    );
    let ask = asked(&format!(
        "inputMint={USDC}&outputMint={SOL}&amount=5000000000&allowSplit=true"
    ));
    (found, ask)
}

fn issue(found: &Answer, ask: &QuoteAsk, quote_id: u64, expires: u64) -> (TicketBody, String) {
    let infos = infos();
    let venues = Venues::new(&infos, &English);
    let body = ticket::body(found, ask, &venues, quote_id, expires).unwrap();
    let text = secret().issue(&body).unwrap();
    (body, text)
}

fn verify(text: &str, now: u64) -> Result<Ticket, Refused> {
    let infos = infos();
    ticket::verify(text, &secret(), &Venues::new(&infos, &English), now)
}

fn said(refused: &Refused) -> (u16, String) {
    let reply = refused.reply(&English, Some("00000000000000bb"));
    (reply.status, String::from_utf8(reply.to_vec()).unwrap())
}

/// **A golden version 2 and version 3 verify here, and back**: each reads
/// as the plan it signs, and this router, for the same routes served,
/// issues the same ticket, byte for byte, which a router that knows only
/// versions 2 and 3 verifies as its own.
#[test]
fn golden_tickets_verify_here_and_back() {
    let infos = infos();
    let (vaults, walk) = (infos[0].id, infos[1].id);

    let ticket = verify(GOLDEN_V2, NOW).unwrap();
    assert_eq!(ticket.version, 2);
    assert_eq!(ticket.flags, Flags::NONE);
    assert_eq!(ticket.measured, None);
    assert_eq!(ticket.expires_at_unix, 1_790_000_060);
    let routes = &ticket.routes;
    assert_eq!((routes.input, routes.output), (key(SOL), key(COIN)));
    assert_eq!(routes.mode, Mode::ExactIn);
    assert_eq!(
        (routes.amount_in, routes.amount_out, routes.slippage_bps),
        (1_000_000_000, 9_874_512_337_221, 50)
    );
    assert_eq!(
        routes.fee,
        Some(PricedFee {
            bps: 50,
            on_input: true
        })
    );
    assert_eq!(routes.quote_id.as_deref(), Some("5f3c2a1000000007"));
    assert_eq!(routes.requested, None);
    assert_eq!(routes.routes.len(), 1);
    let steps = &routes.routes[0].steps;
    assert_eq!(routes.routes[0].share_bps, 10_000);
    assert_eq!(
        steps
            .iter()
            .map(|s| (
                s.venue,
                s.input,
                s.output,
                s.amount_in,
                s.amount_out,
                s.walk_steps
            ))
            .collect::<Vec<_>>(),
        [
            (vaults, key(SOL), key(USDC), 995_000_000, 164_312_778, None),
            (
                walk,
                key(USDC),
                key(COIN),
                164_312_778,
                9_874_512_337_221,
                Some(3)
            ),
        ]
    );
    assert_eq!(
        steps[1].pool,
        key("Bpw6BYX6DRo8PQpGXifR37xiPdFviVP61shaoY61Fy2C")
    );

    let ticket = verify(GOLDEN_V3, NOW).unwrap();
    assert_eq!(ticket.version, 3);
    let routes = &ticket.routes;
    assert_eq!(routes.routes.len(), 2);
    assert_eq!(
        routes
            .routes
            .iter()
            .map(|r| r.share_bps)
            .collect::<Vec<_>>(),
        [6_000, 4_000]
    );
    assert_eq!(routes.fee, None);
    assert_eq!(routes.routes[1].steps[0].walk_steps, Some(7));

    // And back: the same routes served issue the same tickets.
    let (found, ask) = one_route();
    let (body, text) = issue(&found, &ask, 0x5f3c_2a10_0000_0007, 1_790_000_060);
    assert_eq!(
        serde_json::to_vec(&body).unwrap(),
        golden("answers/ticket-v2.json")
    );
    assert_eq!(text, GOLDEN_V2);
    let (found, ask) = split();
    let (body, text) = issue(&found, &ask, 0x5f3c_2a10_0000_0009, 1_790_000_120);
    assert_eq!(
        serde_json::to_vec(&body).unwrap(),
        golden("answers/ticket-v3.json")
    );
    assert_eq!(text, GOLDEN_V3);
    // Both are what a router that knows only 2 and 3 reads as its own.
    assert_eq!(knows_2_and_3(GOLDEN_V2, NOW), Ok(2));
    assert_eq!(knows_2_and_3(GOLDEN_V3, NOW), Ok(3));
}

/// **A ticket is refused as the router has always refused it**: each
/// cause its status and its reason, expiry at the second after its last.
#[test]
fn a_ticket_is_refused_with_todays_words() {
    assert!(verify(GOLDEN_V2, 1_790_000_060).is_ok());
    let expired = verify(GOLDEN_V2, 1_790_000_061).unwrap_err();
    assert_eq!(
        said(&expired),
        (
            409,
            r#"{"error":"route_expired","reason":"Expired","quoteId":"00000000000000bb"}"#.into()
        )
    );
    let invalid = |reason: &str| {
        (
            400,
            format!(
                r#"{{"error":"invalid_route_ticket","reason":"{reason}","quoteId":"00000000000000bb"}}"#
            ),
        )
    };
    let infos = infos();
    let venues = Venues::new(&infos, &English);
    let other = Secret::new(b"another secret").unwrap();
    assert_eq!(
        said(&ticket::verify(GOLDEN_V2, &other, &venues, NOW).unwrap_err()),
        invalid("BadSignature")
    );
    let (body, signature) = GOLDEN_V2.split_once('.').unwrap();
    let mut forged = ticket::from_base64url(body).unwrap();
    // 1,000,000,000 in, made 9,000,000,000.
    let at = forged.windows(10).position(|w| w == b"1000000000").unwrap();
    forged[at] = b'9';
    let forged = format!("{}.{signature}", ticket::base64url(&forged));
    assert_eq!(
        said(&verify(&forged, NOW).unwrap_err()),
        invalid("BadSignature")
    );
    for text in ["nodot", "a.b.c", "a+b.cd", "abcde.ab", ""] {
        assert_eq!(
            said(&verify(text, NOW).unwrap_err()),
            invalid("Malformed"),
            "{text}"
        );
    }
    // A body anyone can write, its signature empty or cut short: the
    // signature is held to its whole length.
    let anyone = format!(
        r#"{{"v":2,"quoteId":"0000000000000001","inputMint":"{SOL}","outputMint":"{USDC}","swapMode":"exactIn","amountIn":1,"amountOut":999999999999,"slippageBps":10000,"expiresAtUnix":1790000060,"plan":[{{"dex":"Kit Vaults","pool":"BunSyvrsdKsEegk8j166e5Fa54gYpuNtpHm7ouc84xPC","inputMint":"{SOL}","outputMint":"{USDC}","inputAmount":1,"outputAmount":999999999999}}]}}"#
    );
    let right = secret().sign(anyone.as_bytes());
    for cut in [0, 3, 31] {
        let text = format!(
            "{}.{}",
            ticket::base64url(anyone.as_bytes()),
            ticket::base64url(&right[..cut])
        );
        assert_eq!(
            said(&verify(&text, NOW).unwrap_err()),
            invalid("BadSignature"),
            "{cut}"
        );
    }
    let whole = format!(
        "{}.{}",
        ticket::base64url(anyone.as_bytes()),
        ticket::base64url(&right)
    );
    assert_eq!(
        verify(&whole, NOW).unwrap().routes.amount_out,
        999_999_999_999
    );
    // Signed, but of a shape no version is issued with: a split with an
    // empty route, with one route, with a plan beside its routes; a
    // version 3 that is one route.
    let three: TicketBody = serde_json::from_slice(&golden("answers/ticket-v3.json")).unwrap();
    let one: TicketBody = serde_json::from_slice(&golden("answers/ticket-v2.json")).unwrap();
    let mut empty_branch = three.clone();
    empty_branch.branches[1].clear();
    let mut one_branch = three.clone();
    one_branch.branches.pop();
    let mut with_plan = three.clone();
    with_plan.plan = one.plan.clone();
    let three_of_one = TicketBody {
        v: 3,
        ..one.clone()
    };
    let two_of_a_split = TicketBody {
        v: 2,
        ..three.clone()
    };
    for body in [
        empty_branch,
        one_branch,
        with_plan,
        three_of_one,
        two_of_a_split,
    ] {
        let text = secret().issue(&body).unwrap();
        assert_eq!(
            said(&verify(&text, NOW).unwrap_err()),
            invalid("Malformed"),
            "{body:?}"
        );
    }
    // Signed, but its routes do not read here: the field is named.
    let mut body: TicketBody = serde_json::from_slice(&golden("answers/ticket-v2.json")).unwrap();
    type Change = fn(&mut TicketBody);
    let cases: [(Change, &str); 4] = [
        (|b| b.swap_mode = "ExactIn".into(), "ticket swapMode"),
        (|b| b.plan[1].dex = "Elsewhere".into(), "ticket dex"),
        (|b| b.plan[0].pool = "not a pool".into(), "ticket pool"),
        (|b| b.plan[0].output_mint = "x".into(), "ticket outputMint"),
    ];
    for (change, reason) in cases {
        let mut changed = body.clone();
        change(&mut changed);
        let text = secret().issue(&changed).unwrap();
        assert_eq!(said(&verify(&text, NOW).unwrap_err()), invalid(reason));
    }
    // With no secret, none is issued and every one is refused.
    let none = Verifier {
        secret: None,
        venues,
        now_unix: NOW,
    };
    assert_eq!(
        said(&none.verify(GOLDEN_V2).unwrap_err()),
        invalid("tickets are disabled on this host")
    );
    body.v = 1;
    let text = secret().issue(&body).unwrap();
    assert_eq!(said(&verify(&text, NOW).unwrap_err()), invalid("Malformed"));
}

/// **A split's shares are rounded as the router has always rounded them**:
/// each route's first input of the whole, to the nearest basis point,
/// the two adding up to the whole.
#[test]
fn a_splits_shares_are_rounded() {
    let (mut found, ask) = split();
    // Two thirds and one third of 3,000 USDC.
    found.routes[0].steps[0].amount_in = 2_000_000_000;
    found.routes[1].steps[0].amount_in = 1_000_000_000;
    found.amount_in = 3_000_000_000;
    let (_, text) = issue(&found, &ask, 0x5f3c_2a10_0000_0013, 1_790_000_120);
    let ticket = verify(&text, NOW).unwrap();
    assert_eq!(
        ticket
            .routes
            .routes
            .iter()
            .map(|r| r.share_bps)
            .collect::<Vec<_>>(),
        [6_667, 3_333]
    );
}

/// **A ticket of other mints than the request's is refused for them**,
/// before its routes are read, as the router has always refused it: a
/// ticket another router issued for a venue this build lacks is
/// `route_ticket_mismatch` when the request's mints differ, and `ticket
/// dex` when they are its own, before the amount is held.
#[test]
fn a_ticket_is_held_to_the_requests_mints_before_its_routes_are_read() {
    let mut body: TicketBody = serde_json::from_slice(&golden("answers/ticket-v2.json")).unwrap();
    body.plan[1].dex = "Elsewhere".into();
    let text = secret().issue(&body).unwrap();
    let refused = |more: Value| {
        let mut asked = json!({"routeTicket": text});
        for (field, value) in more.as_object().unwrap() {
            asked[field] = value.clone();
        }
        let refused = read_build(asked).unwrap_err();
        (refused.code, refused.detail)
    };
    let mismatch = (
        Code::RouteTicketMismatch,
        "ticket mints differ from the request".to_string(),
    );
    let dex = (Code::InvalidRouteTicket, "ticket dex".to_string());
    assert_eq!(refused(json!({"inputMint": USDC})), mismatch);
    assert_eq!(refused(json!({"outputMint": SOL})), mismatch);
    assert_eq!(refused(json!({"inputMint": SOL, "outputMint": COIN})), dex);
    assert_eq!(refused(json!({})), dex);
    assert_eq!(refused(json!({"amount": 7})), dex);
    // The mints compared as they were signed and asked, as text.
    let mut spaced = body.clone();
    spaced.plan[1].dex = "Kit Walk".into();
    spaced.input_mint = format!(" {SOL}");
    let text = secret().issue(&spaced).unwrap();
    let refused = read_build(json!({"routeTicket": text, "inputMint": SOL})).unwrap_err();
    assert_eq!((refused.code, refused.detail), mismatch);
}

/// **A router that knows versions 2 and 3**, as such a router verifies a
/// ticket: its halves, its signature, then its body with only
/// the fields it knows (any other is not looked at), its shape by its
/// version, and its life. The version it read, or `Malformed`.
fn knows_2_and_3(ticket: &str, now: u64) -> Result<u64, &'static str> {
    let (body, signature) = ticket.split_once('.').ok_or("Malformed")?;
    let body = ticket::from_base64url(body).ok_or("Malformed")?;
    let signature = ticket::from_base64url(signature).ok_or("Malformed")?;
    if ticket::hmac_sha256(SECRET, &body)[..] != signature[..] {
        return Err("BadSignature");
    }
    let body: Value = serde_json::from_slice(&body).map_err(|_| "Malformed")?;
    let list = |field: &str| body.get(field).and_then(Value::as_array).map(Vec::len);
    let plan = list("plan").ok_or("Malformed")?;
    let branches = body
        .get("branches")
        .and_then(Value::as_array)
        .map(|b| {
            b.iter()
                .map(|r| r.as_array().map_or(0, Vec::len))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let v = body.get("v").and_then(Value::as_u64).ok_or("Malformed")?;
    let shaped = match v {
        2 => branches.is_empty(),
        3 => plan == 0 && branches.len() == 2 && branches.iter().all(|n| *n > 0),
        _ => false,
    };
    if !shaped {
        return Err("Malformed");
    }
    let expires = body
        .get("expiresAtUnix")
        .and_then(Value::as_u64)
        .ok_or("Malformed")?;
    if expires < now {
        return Err("Expired");
    }
    Ok(v)
}

/// **A flagged route's ticket is a version 4**, which a router that knows
/// only 2 and 3 refuses as malformed: never built there with its flags
/// dropped. Here it reads with its flags and what the route measured.
/// Written as a version 2, the same flags would pass such a router unread.
#[test]
fn a_flagged_route_is_a_version_4_that_a_2_and_3_router_refuses() {
    let flagged = Flags::FEE_OVER_LIMIT.with(Flags::MIGRATING);
    for (mut found, ask) in [one_route(), split()] {
        found.flags = flagged;
        let (body, text) = issue(&found, &ask, 0x5f3c_2a10_0000_0011, 1_790_000_060);
        assert_eq!(body.v, 4);
        assert_eq!(knows_2_and_3(&text, NOW), Err("Malformed"));
        let ticket = verify(&text, NOW).unwrap();
        assert_eq!(ticket.version, 4);
        assert_eq!(ticket.flags, flagged);
        assert_eq!(ticket.measured, Some(found.measured));
        assert_eq!(ticket.routes.routes.len(), found.routes.len());
        // The flags and the measures close the body, after what a version
        // 2 or 3 has.
        let json = String::from_utf8(serde_json::to_vec(&body).unwrap()).unwrap();
        assert!(
            json.ends_with(
                r#","flags":["fee_over_limit","migrating"],"measured":{"feeBps":30,"impact":{"bps":12,"against":"own"}}}"#
            ),
            "{json}"
        );
        // Unflagged, the same route is a version 2 or 3, which both read.
        found.flags = Flags::NONE;
        let (body, text) = issue(&found, &ask, 0x5f3c_2a10_0000_0011, 1_790_000_060);
        assert!(body.flags.is_none() && body.measured.is_none());
        assert_eq!(knows_2_and_3(&text, NOW), Ok(u64::from(body.v)));
    }
    // Why: the same flags under a version a router of 2 and 3 reads pass
    // it unread, and it would build the route with no word. This router
    // refuses that body, and every half shape of a version 4.
    let (mut found, ask) = one_route();
    found.flags = flagged;
    let (four, _) = issue(&found, &ask, 0x5f3c_2a10_0000_0011, 1_790_000_060);
    let as_two = TicketBody {
        v: 2,
        ..four.clone()
    };
    let text = secret().issue(&as_two).unwrap();
    assert_eq!(knows_2_and_3(&text, NOW), Ok(2));
    assert_eq!(verify(&text, NOW).unwrap_err().detail, "Malformed");
    let mut no_measure = four.clone();
    no_measure.measured = None;
    let mut no_flag = four.clone();
    no_flag.flags = Some(Vec::new());
    let mut unknown_flag = four.clone();
    unknown_flag.flags = Some(vec!["fee_over_limit".into(), "trap".into()]);
    let mut unknown_price = four.clone();
    if let Some(measured) = unknown_price.measured.as_mut() {
        measured.impact.as_mut().unwrap().against = "oracle".into();
    }
    let mut half_split = four.clone();
    half_split.branches = vec![half_split.plan.clone()];
    for body in [no_measure, no_flag, unknown_flag, unknown_price, half_split] {
        let text = secret().issue(&body).unwrap();
        assert_eq!(
            verify(&text, NOW).unwrap_err().detail,
            "Malformed",
            "{body:?}"
        );
    }
}

/// A build request with `more`, read with this router's tickets.
fn read_build(more: Value) -> Result<BuildAsk, Refused> {
    let infos = infos();
    let secret = secret();
    let verifier = Verifier {
        secret: Some(&secret),
        venues: Venues::new(&infos, &English),
        now_unix: NOW,
    };
    let ctx = Context {
        venues: Venues::new(&infos, &English),
        tickets: &verifier,
        tip_account: TIP_ACCOUNT,
        work: 1_024,
    };
    let mut body = json!({"userPublicKey": WALLET, "feeAccount": WALLET});
    for (field, value) in more.as_object().unwrap() {
        body[field] = value.clone();
    }
    let req: BuildRequest = serde_json::from_value(body).unwrap();
    build::read(&req, &ctx)
}

/// **A flagged ticket is built only with every flag acknowledged**:
/// its flags are those it signed, and no
/// word of the request takes one away; without the word, 422 `declined`,
/// `reason` the flag, `code` `not_acknowledged`.
#[test]
fn a_flagged_ticket_is_built_only_with_its_words() {
    let (mut found, ask) = one_route();
    found.flags = Flags::IMPACT_OVER_LIMIT.with(Flags::MIGRATING);
    let (_, text) = issue(&found, &ask, 0x5f3c_2a10_0000_0012, 1_790_000_060);
    let decided = |more: Value| {
        let mut asked = json!({"routeTicket": text});
        for (field, value) in more.as_object().unwrap() {
            asked[field] = value.clone();
        }
        let ask = read_build(asked).unwrap();
        let Plan::Ticket(ticket) = &ask.plan else {
            panic!("not a ticket's plan")
        };
        flags::check(ticket.flags, ask.acknowledged).map_err(|refused| said(&refused))
    };
    let declined = |flag: &str| {
        Err((
            422,
            format!(
                r#"{{"error":"declined","reason":"{flag}","quoteId":"00000000000000bb","code":"not_acknowledged"}}"#
            ),
        ))
    };
    assert_eq!(decided(json!({})), declined("impact_over_limit"));
    // What the client says of the flags is not where they come from.
    assert_eq!(
        decided(json!({"flags": [], "quoteResponse": null, "acknowledge": ["fee_over_limit"]})),
        declined("impact_over_limit")
    );
    assert_eq!(
        decided(json!({"acknowledge": "impact_over_limit"})),
        declined("migrating")
    );
    assert_eq!(
        decided(json!({"acknowledge": ["migrating", "impact_over_limit"]})),
        Ok(())
    );
    assert_eq!(
        decided(json!({"acknowledge": "impact_over_limit,migrating,fee_over_limit"})),
        Ok(())
    );
    // An unflagged ticket needs no word.
    found.flags = Flags::NONE;
    let (_, plain) = issue(&found, &ask, 0x5f3c_2a10_0000_0012, 1_790_000_060);
    let ask = read_build(json!({"routeTicket": plain})).unwrap();
    let Plan::Ticket(ticket) = &ask.plan else {
        panic!("not a ticket's plan")
    };
    assert_eq!(ticket.version, 2);
    assert!(flags::check(ticket.flags, ask.acknowledged).is_ok());
    // A ticket is held to the request as before.
    let refused = read_build(json!({"routeTicket": plain, "amount": 7})).unwrap_err();
    assert_eq!(refused.code, Code::RouteTicketMismatch);
}
