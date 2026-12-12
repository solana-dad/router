//! **Made-up decoders, registered and run**: what the registry refuses,
//! which calls a decoder is handed, and what is kept of what it writes.
//!
//! The programs are made up; their layouts are this file's.

use dad_decode::walk::TOKEN_PROGRAM;
use dad_decode::{
    Address, Agent, CallAt, CallBuf, Create, Cx, Decode, Decoders, FeeList, Header, Identity, Kind,
    Launch, Leg, Needs, Records, RegistryError, Scratch, Side, Span, TokenBalance, TxBuf,
    Undecoded, EVENT_TAG,
};

const fn made_up(n: u8) -> Address {
    Address::new_from_array([0x50 ^ n; 32])
}

const SWAP_PROGRAM: Address = made_up(1);
const EVENT_PROGRAM: Address = made_up(2);
const MINT_IN: Address = made_up(3);
const MINT_OUT: Address = made_up(4);

/// **A venue whose swap says its amounts in its data**: `1`, the amount
/// in, the amount out, each a `u64`. Any other first byte is no swap.
struct Swap;

static SWAP: Identity = Identity {
    name: "MadeUpSwap",
    label: "Made-up swap",
    aliases: &[],
    programs: &[SWAP_PROGRAM],
    kind: Kind::Venue,
    never_traders: &[],
};

fn word(d: &[u8], at: usize) -> Result<u64, Undecoded> {
    d.get(at..at + 8)
        .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
        .ok_or(Undecoded::Layout)
}

fn side(mint: Address, atoms: u64) -> Side {
    Side {
        mint,
        atoms,
        decimals: None,
        account: None,
    }
}

impl Decode for Swap {
    fn identity(&self) -> &'static Identity {
        &SWAP
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        let data = cx.data(call).ok_or(Undecoded::Layout)?;
        if data.first() != Some(&1) {
            return Ok(());
        }
        // What it writes before it reads all it needs is taken back
        // where it fails.
        out.launch(Launch::Create(Create {
            at: call,
            program: SWAP_PROGRAM,
            mint: MINT_OUT,
            curve: None,
            creator: None,
            quote: None,
            name: None,
            symbol: None,
            uri: None,
            decimals: None,
            supply: None,
            reserves: None,
        }));
        out.agent(Agent {
            at: call,
            agent: MINT_IN,
            owner: MINT_OUT,
        });
        let (amount_in, amount_out) = (word(data, 1)?, word(data, 9)?);
        let trader = *cx.account(call, 0).ok_or(Undecoded::Layout)?;
        out.leg(Leg {
            at: call,
            program: SWAP_PROGRAM,
            pool: cx.account(call, 1).copied(),
            trader,
            input: side(MINT_IN, amount_in),
            output: side(MINT_OUT, amount_out),
            fees: FeeList::new(),
            reserves_after: None,
            base: None,
        });
        Ok(())
    }
}

/// **A launchpad that says what it did in events**: by calling itself
/// (`1`, a `u64`), and in a `Program data:` line (`2`, then a name). It
/// needs the logs.
struct Events;

static EVENTS: Identity = Identity {
    name: "MadeUpEvents",
    label: "Made-up events",
    aliases: &["made up launchpad"],
    programs: &[EVENT_PROGRAM],
    kind: Kind::Launch,
    never_traders: &[],
};

impl Decode for Events {
    fn identity(&self) -> &'static Identity {
        &EVENTS
    }

    fn needs(&self) -> Needs {
        Needs::LOGS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        // An event is never handed over as a call: one would not read.
        if cx.data(call).is_none_or(|d| d.starts_with(&EVENT_TAG)) {
            return Err(Undecoded::Layout);
        }
        let trader = *cx.account(call, 0).ok_or(Undecoded::Layout)?;
        for (_, event) in cx.events(call) {
            if event.first() != Some(&1) {
                return Err(Undecoded::Layout);
            }
            let atoms = word(event, 8)?;
            out.leg(Leg {
                at: call,
                program: EVENT_PROGRAM,
                pool: None,
                trader,
                input: side(MINT_IN, atoms),
                output: side(MINT_OUT, atoms),
                fees: FeeList::new(),
                reserves_after: None,
                base: None,
            });
        }
        for payload in cx.log_data(call).ok_or(Undecoded::Needs(Needs::LOGS))? {
            if payload.bytes.first() != Some(&2) {
                continue;
            }
            out.launch(Launch::Create(Create {
                at: call,
                program: EVENT_PROGRAM,
                mint: MINT_OUT,
                curve: None,
                creator: Some(trader),
                quote: None,
                name: Some(Span::Log {
                    payload: payload.index,
                    start: 1,
                    end: payload.bytes.len() as u32,
                }),
                symbol: Some(Span::Data {
                    call,
                    start: 1,
                    end: 4,
                }),
                uri: None,
                decimals: None,
                supply: None,
                reserves: None,
            }));
        }
        Ok(())
    }
}

/// A decoder of any identity, which reads nothing.
struct Named(&'static Identity);

impl Decode for Named {
    fn identity(&self) -> &'static Identity {
        self.0
    }

    fn decode(&self, _: CallAt, _: &Cx<'_>, _: &mut Records) -> Result<(), Undecoded> {
        Ok(())
    }
}

fn identity(
    name: &'static str,
    aliases: &'static [&'static str],
    programs: &'static [Address],
) -> &'static Identity {
    Box::leak(Box::new(Identity {
        name,
        label: name,
        aliases,
        programs,
        kind: Kind::Venue,
        never_traders: &[],
    }))
}

fn named(id: &'static Identity) -> &'static dyn Decode {
    Box::leak(Box::new(Named(id)))
}

/// **The registry refuses what would make a call or a name two
/// decoders'**, and what cannot be compared.
#[test]
fn the_registry_refuses_two_decoders_of_one_program_or_one_name() {
    let ok = Decoders::new([&Swap as &dyn Decode, &Events]).unwrap();
    assert_eq!(ok.len(), 2);
    assert_eq!(
        ok.by_program(&EVENT_PROGRAM).unwrap().identity().name,
        "MadeUpEvents"
    );
    assert_eq!(
        ok.by_name("made-up-launchpad").unwrap().identity().name,
        "MadeUpEvents"
    );
    assert!(ok.by_program(&MINT_IN).is_none());
    assert!(ok.by_name("--").is_none());

    let twice = named(identity("Other", &[], &[SWAP_PROGRAM]));
    assert_eq!(
        Decoders::new([&Swap as &dyn Decode, twice]).unwrap_err(),
        RegistryError::Program(SWAP_PROGRAM, "MadeUpSwap", "Other")
    );
    let itself = named(identity("Itself", &[], &[MINT_IN, MINT_IN]));
    assert!(matches!(
        Decoders::new([itself]).unwrap_err(),
        RegistryError::Program(..)
    ));
    let same_name = named(identity("Other", &["made up swap"], &[MINT_IN]));
    assert_eq!(
        Decoders::new([&Swap as &dyn Decode, same_name]).unwrap_err(),
        RegistryError::Name("madeupswap".to_string(), "MadeUpSwap", "Other")
    );
    let blank = named(identity("Blank", &["--"], &[MINT_IN]));
    assert_eq!(
        Decoders::new([blank]).unwrap_err(),
        RegistryError::Spelling("Blank", "--")
    );
    let two_words = named(identity("Two Words", &[], &[MINT_IN]));
    assert!(matches!(
        Decoders::new([two_words]).unwrap_err(),
        RegistryError::Spelling(..)
    ));
    let nothing = named(identity("Nothing", &[], &[]));
    assert_eq!(
        Decoders::new([nothing]).unwrap_err(),
        RegistryError::NoProgram("Nothing")
    );
}

const WALLET: u8 = 0;
const SWAP_KEY: u8 = 1;
const EVENT_KEY: u8 = 2;
const POOL: u8 = 3;
const TOKEN: u8 = 4;

fn keys() -> Vec<Address> {
    vec![
        made_up(0),
        SWAP_PROGRAM,
        EVENT_PROGRAM,
        made_up(9),
        TOKEN_PROGRAM,
    ]
}

fn tx(calls: Vec<CallBuf>) -> TxBuf {
    TxBuf {
        signature: [1; 64],
        slot: 2,
        index: 3,
        block_time: Some(4),
        ok: true,
        fee: 5_000,
        compute_units: Some(6),
        keys: keys(),
        header: Header {
            signers: 1,
            ..Header::default()
        },
        calls,
        logs: Some(Vec::new()),
        lamports: None,
        tokens: None,
    }
}

fn call(at: CallAt, program: u8, accounts: &[u8], data: &[u8]) -> CallBuf {
    CallBuf {
        program,
        accounts: accounts.to_vec(),
        data: data.to_vec(),
        outer: at.outer,
        inner: at.inner,
        height: Some(if at.inner.is_some() { 2 } else { 1 }),
    }
}

fn swap(amount_in: u64, amount_out: u64) -> Vec<u8> {
    let mut d = vec![1];
    d.extend_from_slice(&amount_in.to_le_bytes());
    d.extend_from_slice(&amount_out.to_le_bytes());
    d
}

fn run(buf: &TxBuf, check: impl FnOnce(&dad_decode::Decoded)) {
    let decoders = Decoders::new([&Swap as &dyn Decode, &Events]).unwrap();
    let view = buf.view();
    let tx = view.tx();
    let mut scratch = Scratch::default();
    check(decoders.decode(&tx, &mut scratch));
}

/// **Every call of a registered program is its decoder's**, top level or
/// inner, in the order they ran.
#[test]
fn each_call_of_a_program_is_its_decoders() {
    let buf = tx(vec![
        call(CallAt::top(0), SWAP_KEY, &[WALLET, POOL], &swap(10, 20)),
        call(CallAt::top(1), TOKEN, &[], &[17]),
        call(CallAt::inner(1, 0), SWAP_KEY, &[WALLET], &swap(30, 40)),
        // An instruction that is no swap gives nothing, and is no error.
        call(CallAt::top(2), SWAP_KEY, &[WALLET], &[7]),
    ]);
    run(&buf, |d| {
        let legs: Vec<_> = d
            .legs()
            .iter()
            .map(|l| (l.at, l.pool, l.input.atoms, l.output.atoms))
            .collect();
        assert_eq!(
            legs,
            [
                (CallAt::top(0), Some(made_up(9)), 10, 20),
                (CallAt::inner(1, 0), None, 30, 40)
            ]
        );
        assert_eq!(d.launches().len(), 2);
        assert!(d.undecoded().is_empty());
    });
}

/// **Bytes that do not read give `layout` and no record**: what the
/// decoder wrote of the call before it failed is taken back, and nothing
/// is read as 0.
#[test]
fn bytes_that_do_not_read_give_layout_and_no_record() {
    let buf = tx(vec![
        call(CallAt::top(0), SWAP_KEY, &[WALLET], &swap(10, 20)[..12]),
        call(CallAt::top(1), SWAP_KEY, &[], &swap(10, 20)),
        call(CallAt::top(2), SWAP_KEY, &[WALLET], &swap(50, 60)),
    ]);
    run(&buf, |d| {
        assert_eq!(
            d.undecoded(),
            [
                (CallAt::top(0), Undecoded::Layout),
                (CallAt::top(1), Undecoded::Layout)
            ]
        );
        assert_eq!(d.legs().len(), 1);
        assert_eq!(d.legs()[0].input.atoms, 50);
        // The launch and the agent each wrote first: only the one that
        // read is kept.
        assert_eq!(d.launches().len(), 1);
        assert_eq!(d.agents().len(), 1);
    });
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
            out.push(if k <= chunk.len() {
                A[(n >> (18 - 6 * k) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

fn event_call(atoms: u64) -> Vec<u8> {
    let mut d = EVENT_TAG.to_vec();
    d.push(1);
    d.extend_from_slice(&[0; 7]);
    d.extend_from_slice(&atoms.to_le_bytes());
    d
}

/// A launchpad's call with an event it logs by calling itself, and a
/// line of data.
fn launch(lines: bool) -> TxBuf {
    let mut buf = tx(vec![
        call(CallAt::top(0), EVENT_KEY, &[WALLET], b"\x05SYMxx"),
        call(
            CallAt::inner(0, 0),
            EVENT_KEY,
            &[EVENT_KEY],
            &event_call(77),
        ),
    ]);
    if lines {
        let event = format!("{}", keys()[EVENT_KEY as usize]);
        buf.logs = Some(vec![
            format!("Program {event} invoke [1]"),
            format!("Program data: {}", base64(b"\x02Made-up coin")),
            format!("Program {event} invoke [2]"),
            format!("Program {event} success"),
            format!("Program {event} success"),
        ]);
    }
    buf
}

/// **A decoder reads its events and its lines**, and is never handed an
/// event as a call of its own; what it points at reads back.
#[test]
fn a_decoder_reads_its_events_and_lines_and_is_not_handed_them_as_calls() {
    let buf = launch(true);
    run(&buf, |d| {
        assert!(d.undecoded().is_empty(), "{:?}", d.undecoded());
        assert_eq!(d.legs().len(), 1);
        assert_eq!(d.legs()[0].input.atoms, 77);
        let Launch::Create(create) = d.launches()[0] else {
            panic!("a create");
        };
        let view = buf.view();
        let tx = view.tx();
        assert_eq!(d.text(&tx, create.name.unwrap()), Some("Made-up coin"));
        assert_eq!(d.text(&tx, create.symbol.unwrap()), Some("SYM"));
        // A span past its bytes reads nothing.
        let past = Span::Data {
            call: CallAt::top(0),
            start: 4,
            end: 99,
        };
        assert_eq!(d.bytes(&tx, past), None);
    });
}

/// **A decoder that needs what the transaction does not carry is not
/// handed its calls**: each says what was missing.
#[test]
fn a_decoder_is_not_handed_a_transaction_without_what_it_needs() {
    let mut buf = launch(false);
    buf.logs = None;
    buf.calls
        .push(call(CallAt::top(1), SWAP_KEY, &[WALLET], &swap(1, 2)));
    run(&buf, |d| {
        assert_eq!(
            d.undecoded(),
            [(CallAt::top(0), Undecoded::Needs(Needs::LOGS))]
        );
        // The swap, which needs nothing more, is read.
        assert_eq!(d.legs().len(), 1);
        assert_eq!(d.legs()[0].program, SWAP_PROGRAM);
    });
    // Logs that are there but not this call's: it says so itself.
    let buf = launch(false);
    run(&buf, |d| {
        assert_eq!(
            d.undecoded(),
            [(CallAt::top(0), Undecoded::Needs(Needs::LOGS))]
        );
        assert!(d.legs().is_empty());
    });
}

/// **No decoder is handed a call of a failed transaction.**
#[test]
fn no_decoder_reads_a_failed_transaction() {
    let mut buf = tx(vec![call(CallAt::top(0), SWAP_KEY, &[WALLET], &swap(1, 2))]);
    buf.ok = false;
    run(&buf, |d| {
        assert!(d.legs().is_empty() && d.launches().is_empty() && d.undecoded().is_empty());
    });
}

/// **A warm scratch is reused**: a second transaction leaves nothing of
/// the first.
#[test]
fn a_scratch_keeps_nothing_of_the_last_transaction() {
    let decoders = Decoders::new([&Swap as &dyn Decode, &Events]).unwrap();
    let mut scratch = Scratch::default();
    let first = launch(true);
    let mut second = tx(vec![call(CallAt::top(0), SWAP_KEY, &[WALLET], &swap(1, 2))]);
    second.tokens = Some(vec![TokenBalance {
        account: POOL,
        mint: MINT_IN,
        owner: None,
        program: None,
        decimals: 0,
        before: Some(1),
        after: Some(2),
    }]);
    for buf in [&first, &second, &first] {
        let view = buf.view();
        let tx = view.tx();
        let d = decoders.decode(&tx, &mut scratch);
        let launches = d.launches().len();
        let tokens = d.tokens().len();
        if std::ptr::eq(buf, &second) {
            assert_eq!((d.legs().len(), launches, tokens), (1, 1, 1));
        } else {
            assert_eq!((d.legs().len(), launches, tokens), (1, 1, 0));
        }
    }
}
