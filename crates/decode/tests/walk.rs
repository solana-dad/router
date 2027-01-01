//! **What the walk reads of a transaction no decoder claims**: who
//! called whom, what each call logged, what moved and for which call,
//! and what each account and owner ended with.
//!
//! Every program here but the chain's own is made up.

use dad_decode::walk::{
    ASSOCIATED_TOKEN_PROGRAM, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM,
};
use dad_decode::{
    Address, CallAt, CallBuf, Decoded, Decoders, Header, Heights, Move, Scratch, TokenBalance,
    TxBuf, Undecoded, EVENT_TAG,
};

// The keys of every transaction here, by place.
const WALLET: u8 = 0;
const SYSTEM: u8 = 1;
const TOKEN: u8 = 2;
const TOKEN_2022: u8 = 3;
const ATA: u8 = 4;
const ROUTE: u8 = 5;
const VENUE_A: u8 = 6;
const VENUE_B: u8 = 7;
const PRECOMPILE: u8 = 8;
const WALLET_TOKENS: u8 = 9;
const VAULT_A: u8 = 10;
const VAULT_B: u8 = 11;
const MINT: u8 = 12;
const OTHER_MINT: u8 = 13;
const OWNER: u8 = 14;
const KEYS: usize = 15;

fn made_up(n: u8) -> Address {
    Address::new_from_array([0xA0 ^ n; 32])
}

fn keys() -> Vec<Address> {
    (0..KEYS as u8)
        .map(|i| match i {
            SYSTEM => SYSTEM_PROGRAM,
            TOKEN => TOKEN_PROGRAM,
            TOKEN_2022 => TOKEN_2022_PROGRAM,
            ATA => ASSOCIATED_TOKEN_PROGRAM,
            _ => made_up(i),
        })
        .collect()
}

fn tx(calls: Vec<CallBuf>) -> TxBuf {
    TxBuf {
        signature: [7; 64],
        slot: 1,
        index: 0,
        block_time: None,
        ok: true,
        fee: 5_000,
        compute_units: None,
        keys: keys(),
        header: Header {
            signers: 1,
            ..Header::default()
        },
        calls,
        logs: None,
        lamports: None,
        tokens: None,
    }
}

fn call(at: CallAt, height: Option<u8>, program: u8, accounts: &[u8], data: &[u8]) -> CallBuf {
    CallBuf {
        program,
        accounts: accounts.to_vec(),
        data: data.to_vec(),
        outer: at.outer,
        inner: at.inner,
        height,
    }
}

fn top(outer: u16, program: u8) -> CallBuf {
    call(CallAt::top(outer), Some(1), program, &[WALLET], &[1])
}

/// A token program's instruction of an amount alone.
fn amount(tag: u8, amount: u64) -> Vec<u8> {
    let mut d = vec![tag];
    d.extend_from_slice(&amount.to_le_bytes());
    d
}

fn token_transfer(n: u64) -> Vec<u8> {
    amount(3, n)
}

fn checked(tag: u8, amount: u64, decimals: u8) -> Vec<u8> {
    let mut d = vec![tag];
    d.extend_from_slice(&amount.to_le_bytes());
    d.push(decimals);
    d
}

fn lamports(amount: u64) -> Vec<u8> {
    let mut d = 2u32.to_le_bytes().to_vec();
    d.extend_from_slice(&amount.to_le_bytes());
    d
}

fn event(discriminator: u8) -> Vec<u8> {
    let mut d = EVENT_TAG.to_vec();
    d.extend_from_slice(&[discriminator; 8]);
    d
}

fn read(buf: &TxBuf, f: impl FnOnce(&Decoded)) {
    let decoders = Decoders::new([]).unwrap();
    let view = buf.view();
    let tx = view.tx();
    let mut scratch = Scratch::default();
    let decoded = decoders.decode(&tx, &mut scratch);
    assert_eq!(decoded.malformed(), None);
    f(decoded);
}

fn by(decoded: &Decoded) -> Vec<Option<CallAt>> {
    decoded.transfers().iter().map(|t| t.by).collect()
}

/// A route that calls two venues, each moving tokens: the shape of
/// every aggregator's swap.
fn route(heights: [Option<u8>; 4]) -> TxBuf {
    tx(vec![
        top(0, ROUTE),
        call(CallAt::inner(0, 0), heights[0], VENUE_A, &[VAULT_A], &[9]),
        call(
            CallAt::inner(0, 1),
            heights[1],
            TOKEN,
            &[VAULT_A, WALLET_TOKENS, VENUE_A],
            &token_transfer(10),
        ),
        call(CallAt::inner(0, 2), heights[2], VENUE_B, &[VAULT_B], &[9]),
        call(
            CallAt::inner(0, 3),
            heights[3],
            TOKEN,
            &[WALLET_TOKENS, VAULT_B, WALLET],
            &token_transfer(20),
        ),
    ])
}

/// **Without heights, a transfer is the last program's before it**: each
/// venue's own, not the route's that called them both.
#[test]
fn without_heights_a_transfer_is_the_last_programs_before_it() {
    read(&route([None; 4]), |d| {
        assert_eq!(
            by(d),
            [Some(CallAt::inner(0, 0)), Some(CallAt::inner(0, 2))]
        );
        // Each venue is the route's: the depth is not in the transaction.
        assert_eq!(d.caller(CallAt::inner(0, 0)), Some(CallAt::top(0)));
        assert_eq!(d.caller(CallAt::inner(0, 2)), Some(CallAt::top(0)));
        assert_eq!(d.caller(CallAt::inner(0, 3)), Some(CallAt::inner(0, 2)));
        assert_eq!(d.height(CallAt::inner(0, 3)), Some(3));
        // And it says the tree is a guess.
        assert_eq!(d.heights(0), Some(Heights::Guessed));
    });
}

/// A route through two venues that moves its own fee after the second
/// returned: an aggregator's platform fee.
fn route_with_fee(heights: [Option<u8>; 5]) -> TxBuf {
    let mut buf = route([heights[0], heights[1], heights[2], heights[3]]);
    buf.calls.push(call(
        CallAt::inner(0, 4),
        heights[4],
        TOKEN,
        &[WALLET_TOKENS, OWNER, WALLET],
        &token_transfer(1),
    ));
    buf
}

/// The route's lines as the runtime writes them: each call's depth.
fn route_lines() -> Vec<String> {
    vec![
        invoke(ROUTE, 1),
        invoke(VENUE_A, 2),
        invoke(TOKEN, 3),
        success(TOKEN),
        success(VENUE_A),
        invoke(VENUE_B, 2),
        invoke(TOKEN, 3),
        success(TOKEN),
        success(VENUE_B),
        invoke(TOKEN, 2),
        success(TOKEN),
        success(ROUTE),
    ]
}

/// **A route's fee after its last venue is the route's**: by the
/// heights, and, where the transaction has none, by the depths its logs
/// say. With neither, the last program before it reads it as the venue's
/// and the instruction is marked as guessed.
#[test]
fn a_route_fee_after_its_last_venue_is_the_routes() {
    let routes = [
        Some(CallAt::inner(0, 0)),
        Some(CallAt::inner(0, 2)),
        Some(CallAt::top(0)),
    ];
    let given = route_with_fee([Some(2), Some(3), Some(2), Some(3), Some(2)]);
    read(&given, |d| {
        assert_eq!(by(d), routes);
        assert_eq!(d.heights(0), Some(Heights::Given));
    });
    let mut logged = route_with_fee([None; 5]);
    logged.logs = Some(route_lines());
    read(&logged, |d| {
        assert_eq!(by(d), routes);
        assert_eq!(d.heights(0), Some(Heights::Logged));
        assert_eq!(d.caller(CallAt::inner(0, 4)), Some(CallAt::top(0)));
        assert_eq!(d.height(CallAt::inner(0, 3)), Some(3));
    });
    let guessed = route_with_fee([None; 5]);
    read(&guessed, |d| {
        assert_eq!(by(d)[2], Some(CallAt::inner(0, 2)));
        assert_eq!(d.heights(0), Some(Heights::Guessed));
    });
    // Logs cut before the fee's line give no depth for it: a guess.
    let mut cut = route_with_fee([None; 5]);
    cut.logs = Some(route_lines()[..9].to_vec());
    read(&cut, |d| assert_eq!(d.heights(0), Some(Heights::Guessed)));
}

/// **A venue's move after it called a program that is not the chain's
/// own is the venue's**, by the heights or the logs; guessed, it is that
/// program's, and marked.
#[test]
fn a_venues_move_after_another_programs_call_is_the_venues() {
    let venue = |heights: Option<u8>| {
        tx(vec![
            top(0, VENUE_A),
            call(
                CallAt::inner(0, 0),
                heights,
                TOKEN,
                &[WALLET_TOKENS, VAULT_A, WALLET],
                &token_transfer(10),
            ),
            call(CallAt::inner(0, 1), heights, VENUE_B, &[], b"memo"),
            call(
                CallAt::inner(0, 2),
                heights,
                TOKEN,
                &[VAULT_A, WALLET_TOKENS, VENUE_A],
                &token_transfer(20),
            ),
        ])
    };
    let mine = [Some(CallAt::top(0)), Some(CallAt::top(0))];
    read(&venue(Some(2)), |d| {
        assert_eq!(by(d), mine);
        assert_eq!(d.heights(0), Some(Heights::Given));
    });
    let mut logged = venue(None);
    logged.logs = Some(vec![
        invoke(VENUE_A, 1),
        invoke(TOKEN, 2),
        success(TOKEN),
        invoke(VENUE_B, 2),
        success(VENUE_B),
        invoke(TOKEN, 2),
        success(TOKEN),
        success(VENUE_A),
    ]);
    read(&logged, |d| {
        assert_eq!(by(d), mine);
        assert_eq!(d.heights(0), Some(Heights::Logged));
    });
    read(&venue(None), |d| {
        assert_eq!(by(d), [Some(CallAt::top(0)), Some(CallAt::inner(0, 1))]);
        assert_eq!(d.heights(0), Some(Heights::Guessed));
    });
}

/// **Heights and logs that disagree stop the walk of the logs, and leave
/// the tree a guess**: the lines are not given to calls the transaction
/// places elsewhere, and the instruction is marked guessed, its tree read
/// by the last program before each call, not by heights a line
/// contradicts. Seen red on the heights kept as given.
#[test]
fn heights_and_log_depths_that_disagree_stop_the_logs() {
    // The heights put the second venue under the first; the logs, under
    // the route.
    let mut buf = route_with_fee([Some(2), Some(3), Some(3), Some(4), Some(2)]);
    buf.logs = Some(route_lines());
    read(&buf, |d| {
        let view = buf.view();
        let tx = view.tx();
        let cx = d.cx(&tx).unwrap();
        assert!(cx.logs(CallAt::top(0)).is_none());
        assert!(cx.logs(CallAt::inner(0, 2)).is_none());
        // What the walk reached before is the calls' own.
        assert!(cx.logs(CallAt::inner(0, 0)).is_some());
        assert_eq!(d.heights(0), Some(Heights::Guessed));
        // The second venue is the route's, as the guess reads it, not the
        // first venue's, as the contradicted heights had it.
        assert_eq!(d.caller(CallAt::inner(0, 2)), Some(CallAt::top(0)));
    });
    // The same heights where the lines agree with them stay given.
    let mut agreeing = route_with_fee([Some(2), Some(3), Some(2), Some(3), Some(2)]);
    agreeing.logs = Some(route_lines());
    read(&agreeing, |d| {
        assert_eq!(d.heights(0), Some(Heights::Given))
    });
}

/// **With heights, a transfer is its caller's**, the chain's own stack:
/// one the route makes after a venue's call returned is the route's, not
/// the venue's it came after.
#[test]
fn with_heights_a_transfer_is_its_callers_after_a_call_returns() {
    read(&route([Some(2), Some(3), Some(2), Some(2)]), |d| {
        assert_eq!(by(d), [Some(CallAt::inner(0, 0)), Some(CallAt::top(0))]);
        assert_eq!(d.caller(CallAt::inner(0, 3)), Some(CallAt::top(0)));
        assert_eq!(d.height(CallAt::inner(0, 3)), Some(2));
    });
    // A venue that calls another: three levels.
    read(&route([Some(2), Some(3), Some(3), Some(4)]), |d| {
        assert_eq!(
            by(d),
            [Some(CallAt::inner(0, 0)), Some(CallAt::inner(0, 2))]
        );
        assert_eq!(d.caller(CallAt::inner(0, 2)), Some(CallAt::inner(0, 0)));
    });
}

/// **One call without a height and the instruction has none**: heights
/// are read only where every call under it has one.
#[test]
fn an_instruction_with_a_call_without_a_height_is_read_without_heights() {
    read(&route([Some(2), Some(3), Some(2), None]), |d| {
        assert_eq!(
            by(d),
            [Some(CallAt::inner(0, 0)), Some(CallAt::inner(0, 2))]
        );
    });
}

/// **What the associated token program does under a call is for that
/// call**: the rent it moves is the venue's call's, not the associated
/// token program's.
#[test]
fn a_transfer_is_for_the_nearest_caller_that_is_not_the_chains_own() {
    let buf = tx(vec![
        top(0, VENUE_A),
        call(CallAt::inner(0, 0), Some(2), ATA, &[WALLET], &[1]),
        call(
            CallAt::inner(0, 1),
            Some(3),
            SYSTEM,
            &[WALLET, WALLET_TOKENS],
            &lamports(2_039_280),
        ),
        top(1, ATA),
        call(
            CallAt::inner(1, 0),
            Some(2),
            SYSTEM,
            &[WALLET, VAULT_A],
            &lamports(1),
        ),
    ]);
    read(&buf, |d| {
        assert_eq!(by(d), [Some(CallAt::top(0)), None]);
        assert_eq!(d.caller(CallAt::inner(0, 1)), Some(CallAt::inner(0, 0)));
        assert_eq!(d.transfers()[0].kind, Move::Lamports);
        assert_eq!(d.transfers()[0].atoms, 2_039_280);
    });
}

/// **An event is a program's call of itself with the event's tag**, under
/// its own call: the tag under another program's call is no event, and a
/// call of itself without it is none either.
#[test]
fn an_event_is_a_programs_call_of_itself_with_the_tag() {
    let heights = |h: [u8; 4]| h.map(Some);
    for (h, events) in [
        (heights([2, 3, 2, 2]), [false, true, false, true]),
        ([None; 4], [false, true, false, true]),
    ] {
        let buf = tx(vec![
            top(0, ROUTE),
            call(CallAt::inner(0, 0), h[0], VENUE_A, &[], &[9]),
            call(CallAt::inner(0, 1), h[1], VENUE_A, &[], &event(1)),
            call(CallAt::inner(0, 2), h[2], VENUE_B, &[], &event(2)),
            call(CallAt::inner(0, 3), h[3], ROUTE, &[], &event(3)),
        ]);
        read(&buf, |d| {
            let seen: Vec<bool> = (0..4).map(|i| d.is_event(CallAt::inner(0, i))).collect();
            assert_eq!(seen, events, "{h:?}");
            assert_eq!(d.caller(CallAt::inner(0, 1)), Some(CallAt::inner(0, 0)));
            assert_eq!(d.caller(CallAt::inner(0, 3)), Some(CallAt::top(0)));
            let view = buf.view();
            let tx = view.tx();
            let cx = d.cx(&tx).unwrap();
            let under_a: Vec<_> = cx.events(CallAt::inner(0, 0)).collect();
            assert_eq!(under_a, [(CallAt::inner(0, 1), &[1u8; 8][..])]);
            let under_route: Vec<_> = cx.events(CallAt::top(0)).map(|(at, _)| at).collect();
            assert_eq!(under_route, [CallAt::inner(0, 3)]);
            // The route made two calls that are not events.
            let made: Vec<_> = cx.callees(CallAt::top(0)).collect();
            assert_eq!(made, [CallAt::inner(0, 0), CallAt::inner(0, 2)]);
        });
    }
}

fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = u32::from_be_bytes([0, b[0], b[1], b[2]]);
        for k in 0..4 {
            if k <= chunk.len() {
                out.push(A[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The calls and the lines of a venue's swap: its own lines around a
/// token transfer's, and two payloads in one line.
fn logged(lines: &[&str]) -> TxBuf {
    let mut buf = tx(vec![
        call(CallAt::top(0), Some(1), PRECOMPILE, &[], &[]),
        top(1, VENUE_A),
        call(
            CallAt::inner(1, 0),
            Some(2),
            TOKEN,
            &[WALLET_TOKENS, VAULT_A, WALLET],
            &token_transfer(5),
        ),
    ]);
    buf.logs = Some(lines.iter().map(|l| l.to_string()).collect());
    buf
}

fn invoke(key: u8, depth: u8) -> String {
    format!("Program {} invoke [{depth}]", keys()[key as usize])
}

fn success(key: u8) -> String {
    format!("Program {} success", keys()[key as usize])
}

fn swap_lines() -> Vec<String> {
    vec![
        invoke(VENUE_A, 1),
        "Program log: Instruction: Swap".to_string(),
        invoke(TOKEN, 2),
        "Program log: Instruction: Transfer".to_string(),
        format!("Program {TOKEN_PROGRAM} consumed 4645 of 190000 compute units"),
        success(TOKEN),
        format!("Program data: {} {}", base64(b"first"), base64(b"second!")),
        // A line with no field: no payload.
        "Program data: ".to_string(),
        "Program log: done".to_string(),
        format!(
            "Program {} consumed 30000 of 200000 compute units",
            keys()[VENUE_A as usize]
        ),
        success(VENUE_A),
    ]
}

/// **A call's lines are its own**: between its start and its end, and
/// not its callee's; a precompile's instruction, which the runtime does
/// not log, is passed over.
#[test]
fn a_calls_lines_are_its_own() {
    let lines = swap_lines();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let buf = logged(&refs);
    read(&buf, |d| {
        let view = buf.view();
        let tx = view.tx();
        let cx = d.cx(&tx).unwrap();
        let venue: Vec<&str> = cx.logs(CallAt::top(1)).unwrap().collect();
        assert_eq!(venue, ["Instruction: Swap", "done"]);
        let token: Vec<&str> = cx.logs(CallAt::inner(1, 0)).unwrap().collect();
        assert_eq!(token, ["Instruction: Transfer"]);
        let data: Vec<_> = cx.log_data(CallAt::top(1)).unwrap().collect();
        assert_eq!(data.len(), 2);
        assert_eq!((data[0].index, data[0].bytes), (0, &b"first"[..]));
        assert_eq!((data[1].index, data[1].bytes), (1, &b"second!"[..]));
        assert_eq!(cx.log_data(CallAt::inner(1, 0)).unwrap().count(), 0);
        // The precompile logged nothing, and has no lines to give.
        assert!(cx.logs(CallAt::top(0)).is_none());
        // A span of a payload reads back.
        let span = dad_decode::Span::Log {
            payload: 1,
            start: 0,
            end: 6,
        };
        assert_eq!(d.text(&tx, span), Some("second"));
    });
}

/// **Where the lines and the calls stop agreeing, no call has some of its
/// lines**: a cut log, another program than the call's, a depth that does
/// not follow, a payload that does not read.
#[test]
fn a_call_has_all_its_lines_or_none() {
    let whole = swap_lines();
    let mut cases: Vec<(&str, Vec<String>)> = Vec::new();
    let mut cut = whole[..6].to_vec();
    cut.push("Log truncated".to_string());
    cases.push(("cut", cut));
    let mut other = whole.clone();
    other[2] = invoke(VENUE_B, 2);
    cases.push(("another program", other));
    let mut deeper = whole.clone();
    deeper[2] = invoke(TOKEN, 3);
    cases.push(("a depth that does not follow", deeper));
    let mut unread = whole;
    unread[6] = "Program data: Zm9v Zh==".to_string();
    cases.push(("a payload that does not read", unread));
    for (what, lines) in cases {
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let buf = logged(&refs);
        read(&buf, |d| {
            let view = buf.view();
            let tx = view.tx();
            let cx = d.cx(&tx).unwrap();
            assert!(cx.logs(CallAt::top(1)).is_none(), "{what}");
            assert!(cx.log_data(CallAt::top(1)).is_none(), "{what}");
        });
    }
}

fn balance(
    account: u8,
    mint: u8,
    owner: u8,
    before: Option<u64>,
    after: Option<u64>,
) -> TokenBalance {
    TokenBalance {
        account,
        mint: made_up(mint),
        owner: Some(made_up(owner)),
        program: Some(TOKEN_PROGRAM),
        decimals: 6,
        before,
        after,
    }
}

/// **Each move as its program reads it**, the owners of its sides from
/// the balances, and its mint from the instruction or from the two
/// balances where they agree.
#[test]
fn each_move_is_read_as_its_program_reads_it() {
    let mut fee = vec![26, 1];
    fee.extend_from_slice(&1_000u64.to_le_bytes());
    fee.push(6);
    fee.extend_from_slice(&7u64.to_le_bytes());
    let mut buf = tx(vec![
        top(0, VENUE_A),
        call(
            CallAt::inner(0, 0),
            Some(2),
            SYSTEM,
            &[WALLET, WALLET_TOKENS],
            &lamports(3),
        ),
        call(
            CallAt::inner(0, 1),
            Some(2),
            TOKEN,
            &[WALLET_TOKENS, VAULT_A, WALLET],
            &token_transfer(4),
        ),
        call(
            CallAt::inner(0, 2),
            Some(2),
            TOKEN,
            &[WALLET_TOKENS, MINT, VAULT_A, WALLET],
            &checked(12, 5, 9),
        ),
        call(
            CallAt::inner(0, 3),
            Some(2),
            TOKEN,
            &[MINT, VAULT_A, OWNER],
            &checked(14, 6, 6),
        ),
        call(
            CallAt::inner(0, 4),
            Some(2),
            TOKEN,
            &[VAULT_A, MINT, OWNER],
            &amount(8, 7),
        ),
        call(
            CallAt::inner(0, 5),
            Some(2),
            TOKEN_2022,
            &[VAULT_B, OTHER_MINT, WALLET_TOKENS, OWNER],
            &fee,
        ),
        // Bytes past what the program reads are left alone.
        call(
            CallAt::inner(0, 6),
            Some(2),
            TOKEN,
            &[VAULT_A, WALLET_TOKENS, OWNER, WALLET],
            &[token_transfer(8), vec![0xFF; 3]].concat(),
        ),
    ]);
    buf.tokens = Some(vec![
        balance(WALLET_TOKENS, MINT, WALLET, Some(100), Some(90)),
        balance(VAULT_A, MINT, OWNER, None, Some(1)),
    ]);
    read(&buf, |d| {
        let t = d.transfers();
        let kinds: Vec<Move> = t.iter().map(|t| t.kind).collect();
        assert_eq!(
            kinds,
            [
                Move::Lamports,
                Move::Transfer,
                Move::TransferChecked,
                Move::MintToChecked,
                Move::Burn,
                Move::TransferCheckedWithFee,
                Move::Transfer
            ]
        );
        let atoms: Vec<u64> = t.iter().map(|t| t.atoms).collect();
        assert_eq!(atoms, [3, 4, 5, 6, 7, 1_000, 8]);
        // Lamports into a token account are its owner's.
        assert_eq!(t[0].mint, None);
        assert_eq!(t[0].source_owner, Some(made_up(WALLET)));
        assert_eq!(t[0].destination_owner, Some(made_up(WALLET)));
        // A plain transfer's mint and decimals are the balances'.
        assert_eq!(t[1].mint, Some(made_up(MINT)));
        assert_eq!(t[1].decimals, Some(6));
        assert_eq!(
            (t[1].source_owner, t[1].destination_owner),
            (Some(made_up(WALLET)), Some(made_up(OWNER)))
        );
        // A checked one's are the instruction's.
        assert_eq!((t[2].mint, t[2].decimals), (Some(made_up(MINT)), Some(9)));
        assert_eq!((t[3].source, t[3].destination), (None, Some(VAULT_A)));
        assert_eq!((t[4].source, t[4].destination), (Some(VAULT_A), None));
        assert_eq!(
            (t[5].mint, t[5].fee, t[5].decimals),
            (Some(made_up(OTHER_MINT)), Some(7), Some(6))
        );
        // No balance says the source's owner: none is guessed.
        assert_eq!(t[5].source_owner, None);
        assert_eq!(t[6].authority, Some(OWNER));
        assert!(t.iter().all(|t| t.by == Some(CallAt::top(0))));
        assert!(d.undecoded().is_empty());
    });
}

/// **A plain transfer whose two balances name two mints has none**: the
/// program would not have moved it, and neither is taken.
#[test]
fn a_transfer_between_two_mints_has_no_mint() {
    let mut buf = tx(vec![
        top(0, VENUE_A),
        call(
            CallAt::inner(0, 0),
            Some(2),
            TOKEN,
            &[WALLET_TOKENS, VAULT_A, WALLET],
            &token_transfer(4),
        ),
    ]);
    buf.tokens = Some(vec![
        balance(WALLET_TOKENS, MINT, WALLET, Some(4), Some(0)),
        balance(VAULT_A, OTHER_MINT, OWNER, Some(0), Some(4)),
    ]);
    read(&buf, |d| {
        assert_eq!(d.transfers()[0].mint, None);
        // Nor decimals: no mint's are said.
        assert_eq!(d.transfers()[0].decimals, None);
    });
}

/// **A move whose bytes do not read is no transfer**, and its call says
/// why: nothing is read as 0.
#[test]
fn a_move_that_does_not_read_is_layout() {
    let buf = tx(vec![
        top(0, VENUE_A),
        call(
            CallAt::inner(0, 0),
            Some(2),
            TOKEN,
            &[WALLET_TOKENS, VAULT_A, WALLET],
            &[3, 1, 2],
        ),
        call(
            CallAt::inner(0, 1),
            Some(2),
            TOKEN,
            &[WALLET_TOKENS, MINT, VAULT_A],
            &checked(12, 1, 6),
        ),
        call(
            CallAt::inner(0, 2),
            Some(2),
            SYSTEM,
            &[WALLET, VAULT_A],
            &lamports(1)[..11],
        ),
        call(
            CallAt::inner(0, 3),
            Some(2),
            TOKEN_2022,
            &[VAULT_B, OTHER_MINT, WALLET_TOKENS, OWNER],
            &checked(12, 1, 6)[..9],
        ),
        // Another instruction of the token program is no move at all.
        call(CallAt::inner(0, 4), Some(2), TOKEN, &[WALLET_TOKENS], &[17]),
    ]);
    read(&buf, |d| {
        assert!(d.transfers().is_empty());
        let why: Vec<_> = d
            .undecoded()
            .iter()
            .map(|&(at, why)| (at.inner, why))
            .collect();
        assert_eq!(
            why,
            (0..4)
                .map(|i| (Some(i), Undecoded::Layout))
                .collect::<Vec<_>>()
        );
    });
}

/// A token program's `Batch` of `ixs`: its accounts, each instruction's in
/// turn, and its data, each one's account count, data length and data.
fn batch(ixs: &[(&[u8], Vec<u8>)]) -> (Vec<u8>, Vec<u8>) {
    let (mut accounts, mut data) = (Vec::new(), vec![255u8]);
    for (a, d) in ixs {
        accounts.extend_from_slice(a);
        data.extend_from_slice(&[a.len() as u8, d.len() as u8]);
        data.extend_from_slice(d);
    }
    (accounts, data)
}

/// **A `Batch` moves what the instructions it carries move**, each at the
/// batch's place and for the call the batch was for: under a venue two
/// levels down, and at the top level for the transaction's own. Plain and
/// checked transfers are read side by side, an instruction that moves
/// nothing is passed over, and an account opened in a batch is known by it.
#[test]
fn a_batch_moves_what_it_carries() {
    let open = [&[18u8][..], made_up(OWNER).as_ref()].concat();
    let (first, first_data) = batch(&[
        (&[VAULT_B, OTHER_MINT], open),
        (&[WALLET_TOKENS, VAULT_A, WALLET], token_transfer(4)),
        (&[WALLET_TOKENS], vec![17]),
        (&[VAULT_A, MINT, WALLET_TOKENS, OWNER], checked(12, 5, 6)),
        (&[VAULT_B, WALLET_TOKENS, OWNER], token_transfer(6)),
        (&[VAULT_B, WALLET, OWNER], vec![9]),
    ]);
    let (own, own_data) = batch(&[(&[WALLET_TOKENS, VAULT_A, WALLET], token_transfer(7))]);
    let mut buf = tx(vec![
        top(0, ROUTE),
        call(CallAt::inner(0, 0), Some(2), VENUE_A, &[WALLET], &[1]),
        call(CallAt::inner(0, 1), Some(3), TOKEN, &first, &first_data),
        call(CallAt::top(1), Some(1), TOKEN, &own, &own_data),
    ]);
    buf.tokens = Some(vec![balance(VAULT_A, MINT, OWNER, Some(9), Some(15))]);
    let mut lamports = vec![0u64; KEYS];
    lamports[VAULT_B as usize] = 9;
    buf.lamports = Some((lamports, vec![0; KEYS]));
    read(&buf, |d| {
        assert!(d.undecoded().is_empty());
        let moves: Vec<_> = d
            .transfers()
            .iter()
            .map(|t| (t.at, t.by, t.kind, t.atoms, t.source, t.destination))
            .collect();
        let (at, by) = (CallAt::inner(0, 1), Some(CallAt::inner(0, 0)));
        let (wallet, a, b) = (Some(WALLET_TOKENS), Some(VAULT_A), Some(VAULT_B));
        assert_eq!(
            moves,
            [
                (at, by, Move::Transfer, 4, wallet, a),
                (at, by, Move::TransferChecked, 5, a, wallet),
                (at, by, Move::Transfer, 6, b, wallet),
                (CallAt::top(1), None, Move::Transfer, 7, wallet, a),
            ]
        );
        // The account the batch opened: no balance says its mint or owner.
        assert_eq!(d.transfers()[2].mint, Some(made_up(OTHER_MINT)));
        assert_eq!(d.transfers()[2].source_owner, Some(made_up(OWNER)));
        let closed: Vec<_> = d.closed().iter().map(|c| (c.account, c.to)).collect();
        assert_eq!(closed, [(VAULT_B, Some(WALLET))]);
    });
}

/// **A `Batch` the program would refuse moves nothing**, and its call is
/// `Layout` once: one that carries none, is cut short, wants more accounts
/// than it has, carries an instruction that does not read or another batch.
/// Accounts past those it wants are left alone, as the program leaves them.
#[test]
fn a_batch_that_does_not_read_moves_nothing() {
    let one: (&[u8], Vec<u8>) = (&[WALLET_TOKENS, VAULT_A, WALLET], token_transfer(4));
    let (accounts, data) = batch(std::slice::from_ref(&one));
    let (two, two_data) = batch(&[one.clone(), one.clone()]);
    let short = batch(&[one.clone(), (one.0, vec![3, 1, 2])]);
    let nested = batch(&[one.clone(), (&accounts, data.clone())]);
    let empty = batch(&[one.clone(), (&[], vec![])]);
    let cut = two_data.len() - 1;
    for (name, accounts, data) in [
        ("carries none", &accounts[..], &[255u8][..]),
        ("a header alone", &two, &[&data[..], &[3]].concat()),
        ("cut short", &two, &two_data[..cut]),
        ("too few accounts", &two[..5], &two_data),
        ("a move that does not read", &short.0, &short.1),
        ("a batch in a batch", &nested.0, &nested.1),
        ("an instruction with no data", &empty.0, &empty.1),
    ] {
        let at = CallAt::inner(0, 0);
        let buf = tx(vec![
            top(0, VENUE_A),
            call(at, Some(2), TOKEN, accounts, data),
        ]);
        read(&buf, |d| {
            assert!(d.transfers().is_empty(), "{name}");
            assert_eq!(d.undecoded(), [(at, Undecoded::Layout)], "{name}");
        });
    }
    let buf = tx(vec![call(CallAt::top(0), Some(1), TOKEN, &two, &data)]);
    read(&buf, |d| {
        assert_eq!(d.transfers().len(), 1);
        assert!(d.undecoded().is_empty());
    });
}

/// **A failed transaction's `Batch` moved nothing.**
#[test]
fn a_failed_batch_moved_nothing() {
    let (accounts, data) = batch(&[(&[WALLET_TOKENS, VAULT_A, WALLET], token_transfer(4))]);
    let mut buf = tx(vec![
        top(0, VENUE_A),
        call(CallAt::inner(0, 0), Some(2), TOKEN, &accounts, &data),
    ]);
    buf.ok = false;
    read(&buf, |d| {
        assert!(d.transfers().is_empty());
        assert!(d.undecoded().is_empty());
    });
}

/// **A failed transaction moved nothing but its fee.**
#[test]
fn a_failed_transaction_moved_nothing_but_its_fee() {
    let mut buf = route([Some(2), Some(3), Some(2), Some(2)]);
    buf.ok = false;
    let mut before = vec![0u64; KEYS];
    let mut after = vec![0u64; KEYS];
    before[WALLET as usize] = 1_000_000;
    after[WALLET as usize] = 995_000;
    buf.lamports = Some((before, after));
    read(&buf, |d| {
        assert!(d.transfers().is_empty());
        assert_eq!(d.sol().len(), 1);
        assert_eq!(d.sol()[0].delta(), -5_000);
    });
}

/// **What each account and each owner ended with**: lamports and tokens,
/// folded by owner, and the accounts closed with where a close sent
/// their lamports: an account the transaction opened and closed among
/// them.
#[test]
fn balances_are_read_by_account_and_by_owner() {
    let close = [9];
    let mut buf = tx(vec![
        top(0, VENUE_A),
        call(
            CallAt::inner(0, 0),
            Some(2),
            TOKEN,
            &[VAULT_B, WALLET, OWNER],
            &close,
        ),
        // A wrapped SOL account of the swap's own, opened and closed: no
        // lamports before or after.
        call(
            CallAt::inner(0, 1),
            Some(2),
            TOKEN,
            &[PRECOMPILE, WALLET, WALLET],
            &close,
        ),
    ]);
    let mut before = vec![0u64; KEYS];
    let mut after = vec![0u64; KEYS];
    before[WALLET as usize] = 1_000;
    after[WALLET as usize] = 3_000;
    before[WALLET_TOKENS as usize] = 2_000;
    after[WALLET_TOKENS as usize] = 1_500;
    before[VAULT_B as usize] = 2_039;
    before[VAULT_A as usize] = 7;
    buf.lamports = Some((before, after));
    buf.tokens = Some(vec![
        balance(WALLET_TOKENS, MINT, WALLET, Some(10), Some(4)),
        balance(VAULT_A, MINT, OWNER, Some(5), None),
        balance(VAULT_B, OTHER_MINT, WALLET, Some(0), None),
    ]);
    read(&buf, |d| {
        let sol: Vec<(u8, i128)> = d.sol().iter().map(|s| (s.account, s.delta())).collect();
        assert_eq!(
            sol,
            [
                (WALLET, 2_000),
                (WALLET_TOKENS, -500),
                (VAULT_A, -7),
                (VAULT_B, -2_039)
            ]
        );
        let tokens: Vec<(u8, i128)> = d.tokens().iter().map(|t| (t.account, t.delta())).collect();
        assert_eq!(tokens, [(WALLET_TOKENS, -6), (VAULT_A, -5)]);
        // The wallet's own lamports and its token accounts'.
        let wallet: Vec<_> = d
            .by_owner()
            .iter()
            .filter(|c| c.owner == made_up(WALLET))
            .map(|c| (c.mint, c.delta))
            .collect();
        assert_eq!(
            wallet,
            [(None, 2_000 - 500 - 2_039), (Some(made_up(MINT)), -6)]
        );
        let closed: Vec<_> = d
            .closed()
            .iter()
            .map(|c| (c.account, c.before, c.to, c.to_owner))
            .collect();
        assert_eq!(
            closed,
            [
                (PRECOMPILE, 0, Some(WALLET), Some(made_up(WALLET))),
                (VAULT_A, 7, None, None),
                (VAULT_B, 2_039, Some(WALLET), Some(made_up(WALLET)))
            ]
        );
    });
}

/// **A Token-2022 fee is what came in, less what went out, less what the
/// balance gained**, a mint into an account a flow in: the classic
/// program withholds nothing.
#[test]
fn a_fee_withheld_is_the_flows_less_the_balance() {
    let mut buf = tx(vec![
        top(0, VENUE_A),
        call(
            CallAt::inner(0, 0),
            Some(2),
            TOKEN_2022,
            &[WALLET_TOKENS, MINT, VAULT_A, WALLET],
            &checked(12, 1_000, 6),
        ),
        call(
            CallAt::inner(0, 1),
            Some(2),
            TOKEN_2022,
            &[MINT, VAULT_A, OWNER],
            &checked(14, 50, 6),
        ),
        call(
            CallAt::inner(0, 2),
            Some(2),
            TOKEN,
            &[VAULT_B, WALLET_TOKENS, OWNER],
            &token_transfer(30),
        ),
    ]);
    buf.tokens = Some(vec![
        balance(WALLET_TOKENS, MINT, WALLET, Some(1_000), Some(0)),
        // 1,000 in and 50 minted; 1,040 gained: 10 withheld.
        balance(VAULT_A, MINT, OWNER, Some(0), Some(1_040)),
        // 30 out by the classic program, which is not a fee.
        balance(VAULT_B, OTHER_MINT, OWNER, Some(30), Some(0)),
    ]);
    read(&buf, |d| {
        let held: Vec<_> = d
            .withheld()
            .iter()
            .map(|w| (w.account, w.mint, w.atoms))
            .collect();
        assert_eq!(held, [(VAULT_A, made_up(MINT), 10)]);
    });
    // Without balances, nothing is said of it.
    buf.tokens = None;
    read(&buf, |d| assert!(d.withheld().is_empty()));
}

/// **A transaction whose parts do not agree is read no further.**
#[test]
fn a_transaction_whose_parts_disagree_is_not_read() {
    let decoders = Decoders::new([]).unwrap();
    let mut scratch = Scratch::default();
    let mut cases: Vec<(dad_decode::Malformed, TxBuf)> = Vec::new();
    let mut b = route([None; 4]);
    b.calls.swap(1, 2);
    cases.push((dad_decode::Malformed::Calls, b));
    let mut b = route([None; 4]);
    b.calls[2].accounts.push(KEYS as u8);
    cases.push((dad_decode::Malformed::Calls, b));
    let mut b = route([None; 4]);
    b.calls.remove(0);
    cases.push((dad_decode::Malformed::Calls, b));
    let mut b = route([None; 4]);
    b.lamports = Some((vec![0; KEYS], vec![0; KEYS - 1]));
    cases.push((dad_decode::Malformed::Lamports, b));
    let mut b = route([None; 4]);
    b.tokens = Some(vec![balance(VAULT_A, MINT, OWNER, None, None); 2]);
    cases.push((dad_decode::Malformed::Tokens, b));
    let mut b = route([None; 4]);
    b.header.loaded_readonly = KEYS as u8;
    b.header.signers = 1;
    cases.push((dad_decode::Malformed::Header, b));
    for (want, buf) in cases {
        let view = buf.view();
        let tx = view.tx();
        let d = decoders.decode(&tx, &mut scratch);
        assert_eq!(d.malformed(), Some(want));
        assert!(d.transfers().is_empty() && d.cx(&tx).is_none());
    }
}

/// **A token account no balance lists is owned as its opening says**:
/// the owner and the mint of an account the transaction opened (and
/// closed, so that no balance lists it) are those the instruction that
/// opened it names, by each of the four ways to open one; a lamport's
/// side into it is its owner's; and where a balance lists the account,
/// the balance says them first.
#[test]
fn an_account_no_balance_lists_is_owned_as_its_opening_says() {
    let mut buf = tx(Vec::new());
    let opened: Vec<u8> = (0..4u8).map(|i| (KEYS as u8) + i).collect();
    buf.keys.extend((20..24).map(made_up));
    let (t1, t2, t3, t4) = (opened[0], opened[1], opened[2], opened[3]);
    let with_owner = |tag: u8, owner: u8| {
        let mut d = vec![tag];
        d.extend_from_slice(made_up(owner).as_ref());
        d
    };
    let mut calls = vec![
        call(
            CallAt::top(0),
            Some(1),
            TOKEN,
            &[t1, MINT, OWNER, ROUTE],
            &[1],
        ),
        call(
            CallAt::top(1),
            Some(1),
            TOKEN,
            &[t2, MINT, ROUTE],
            &with_owner(16, OWNER),
        ),
        call(
            CallAt::top(2),
            Some(1),
            TOKEN_2022,
            &[t3, OTHER_MINT],
            &with_owner(18, WALLET),
        ),
        call(
            CallAt::top(3),
            Some(1),
            ATA,
            &[WALLET, t4, OWNER, OTHER_MINT, SYSTEM, TOKEN_2022],
            &[],
        ),
        // A balance lists the vault: it says its owner, not its opening.
        call(
            CallAt::top(4),
            Some(1),
            TOKEN,
            &[VAULT_A, MINT],
            &with_owner(18, OWNER),
        ),
        call(
            CallAt::top(5),
            Some(1),
            TOKEN,
            &[t1, t2, OWNER],
            &token_transfer(10),
        ),
        call(
            CallAt::top(6),
            Some(1),
            TOKEN_2022,
            &[t3, OTHER_MINT, t4, WALLET],
            &checked(12, 20, 6),
        ),
        call(
            CallAt::top(7),
            Some(1),
            TOKEN,
            &[t2, VAULT_A, OWNER],
            &token_transfer(30),
        ),
        call(
            CallAt::top(8),
            Some(1),
            SYSTEM,
            &[WALLET, t3],
            &lamports(40),
        ),
    ];
    buf.calls.append(&mut calls);
    buf.tokens = Some(vec![TokenBalance {
        account: VAULT_A,
        mint: made_up(MINT),
        owner: Some(made_up(ROUTE)),
        program: Some(TOKEN_PROGRAM),
        decimals: 6,
        before: Some(100),
        after: Some(130),
    }]);
    read(&buf, |d| {
        let moved: Vec<_> = d
            .transfers()
            .iter()
            .map(|t| (t.atoms, t.mint, t.source_owner, t.destination_owner))
            .collect();
        let (owner, wallet) = (Some(made_up(OWNER)), Some(made_up(WALLET)));
        assert_eq!(
            moved,
            [
                (10, Some(made_up(MINT)), owner, owner),
                (20, Some(made_up(OTHER_MINT)), wallet, owner),
                (30, Some(made_up(MINT)), owner, Some(made_up(ROUTE))),
                (40, None, wallet, wallet),
            ]
        );
    });
}
