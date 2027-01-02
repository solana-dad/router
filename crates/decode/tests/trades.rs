//! **The trades of a transaction**, on made-up programs: an aggregator
//! over the venues it calls, a position that compounds, a buy and a sale
//! split over a branch no decoder reads, the swap of a program no decoder
//! claims, a limit order's owner, funding and holder edges, the accounts
//! emptied into a wallet.
//!
//! The programs are made up; their layouts are this file's.

use dad_decode::emptied::{
    LOOKUP_TABLE_PROGRAM, STAKE_PROGRAM, TOKEN_2022_NATIVE_MINT, UPGRADEABLE_LOADER, VOTE_PROGRAM,
};
use dad_decode::walk::{NATIVE_MINT, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_decode::{
    Address, Agent, Attribution, CallAt, CallBuf, Cx, Decode, Decoded, Decoders, Direction,
    Emptying, FeeList, Header, Heights, Identity, Kind, Leg, Move, Needs, Part, PoolReserves,
    Records, Role, Scratch, Side, Source, TokenBalance, TxBuf, Undecoded, Unread, EVENT_TAG,
};

const fn made_up(n: u8) -> Address {
    Address::new_from_array([0x60 ^ n; 32])
}

const VENUE: Address = made_up(1);
const ROUTE: Address = made_up(2);
const OPAQUE: Address = made_up(3);
const ORDERS: Address = made_up(4);
/// Programs no decoder reads.
const POSITIONS: Address = made_up(5);
const DARK: Address = made_up(6);
/// A program read by a decoder that gives every call back for want of its
/// logs.
const LINELESS: Address = made_up(136);

const TOKEN_A: Address = made_up(10);
const TOKEN_B: Address = made_up(11);

fn word(d: &[u8], at: usize) -> Result<u64, Undecoded> {
    d.get(at..at + 8)
        .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
        .ok_or(Undecoded::Layout)
}

fn key32(d: &[u8], at: usize) -> Result<Address, Undecoded> {
    d.get(at..at + 32)
        .map(|b| Address::new_from_array(b.try_into().unwrap()))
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

/// **A venue whose swap says its amounts in its data**: `1`, the amount
/// in, the amount out, and maybe its reserves after, of the mint in and
/// the mint out; its accounts the trader, the pool, the mint in and the
/// mint out.
struct Venue;

static VENUE_ID: Identity = Identity {
    name: "MadeUpVenue",
    label: "Made-up venue",
    aliases: &[],
    programs: &[VENUE],
    kind: Kind::Venue,
    never_traders: &[],
};

impl Decode for Venue {
    fn identity(&self) -> &'static Identity {
        &VENUE_ID
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        let data = cx.data(call).ok_or(Undecoded::Layout)?;
        if data.first() != Some(&1) {
            return Ok(());
        }
        let account = |i| cx.account(call, i).copied().ok_or(Undecoded::Layout);
        // The reserves after, where the data goes on to say them; then
        // which of its two mints the pool prices: 1 the mint out, 2 the
        // mint in.
        let reserves = word(data, 17).and_then(|a| Ok([a, word(data, 25)?])).ok();
        let base = match data.get(33) {
            Some(1) => Some(account(3)?),
            Some(2) => Some(account(2)?),
            _ => None,
        };
        out.leg(Leg {
            at: call,
            program: VENUE,
            pool: Some(account(1)?),
            trader: account(0)?,
            input: side(account(2)?, word(data, 1)?),
            output: side(account(3)?, word(data, 9)?),
            fees: FeeList::new(),
            reserves_after: reserves,
            base,
        });
        Ok(())
    }
}

/// **An aggregator whose hops are in the events it logs by calling
/// itself**: `1`, the venue's program, the mint in, the mint out, the
/// amounts in and out, and the hop's pool where the event goes on to name
/// it. Its trader is its first account.
struct Route;

static ROUTE_ID: Identity = Identity {
    name: "MadeUpRoute",
    label: "Made-up route",
    aliases: &[],
    programs: &[ROUTE],
    kind: Kind::Aggregator,
    never_traders: &[],
};

impl Decode for Route {
    fn identity(&self) -> &'static Identity {
        &ROUTE_ID
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        let trader = *cx.account(call, 0).ok_or(Undecoded::Layout)?;
        for (_, e) in cx.events(call) {
            if e.first() != Some(&1) {
                return Err(Undecoded::Layout);
            }
            out.leg(Leg {
                at: call,
                program: key32(e, 1)?,
                pool: key32(e, 113).ok(),
                trader,
                input: side(key32(e, 33)?, word(e, 97)?),
                output: side(key32(e, 65)?, word(e, 105)?),
                fees: FeeList::new(),
                reserves_after: None,
                base: None,
            });
        }
        Ok(())
    }
}

/// **A venue whose calls never read**: a branch of a swap no leg says.
struct Opaque;

static OPAQUE_ID: Identity = Identity {
    name: "MadeUpOpaque",
    label: "Made-up opaque venue",
    aliases: &[],
    programs: &[OPAQUE],
    kind: Kind::Venue,
    never_traders: &[],
};

impl Decode for Opaque {
    fn identity(&self) -> &'static Identity {
        &OPAQUE_ID
    }

    fn decode(&self, _: CallAt, _: &Cx<'_>, _: &mut Records) -> Result<(), Undecoded> {
        Err(Undecoded::Layout)
    }
}

/// **A limit-order program**: `7` fills the order whose escrow authority
/// is its account 1 and whose owner is its account 2.
struct Orders;

static ORDERS_ID: Identity = Identity {
    name: "MadeUpOrders",
    label: "Made-up orders",
    aliases: &[],
    programs: &[ORDERS],
    kind: Kind::Venue,
    never_traders: &[],
};

impl Decode for Orders {
    fn identity(&self) -> &'static Identity {
        &ORDERS_ID
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        if cx.data(call) != Some(&[7][..]) {
            return Ok(());
        }
        out.agent(Agent {
            at: call,
            agent: *cx.account(call, 1).ok_or(Undecoded::Layout)?,
            owner: *cx.account(call, 2).ok_or(Undecoded::Layout)?,
        });
        Ok(())
    }
}

/// **A venue whose decoder reads nothing without its logs**: every call
/// is given back for want of them.
struct Lineless;

static LINELESS_ID: Identity = Identity {
    name: "MadeUpLineless",
    label: "Made-up lineless venue",
    aliases: &[],
    programs: &[LINELESS],
    kind: Kind::Venue,
    never_traders: &[],
};

impl Decode for Lineless {
    fn identity(&self) -> &'static Identity {
        &LINELESS_ID
    }

    fn decode(&self, _: CallAt, _: &Cx<'_>, _: &mut Records) -> Result<(), Undecoded> {
        Err(Undecoded::Needs(Needs::LOGS))
    }
}

fn decoders() -> Decoders {
    Decoders::new([&Venue as &dyn Decode, &Route, &Opaque, &Orders, &Lineless]).unwrap()
}

/// **A transaction written call by call**, its keys added as they are
/// named.
struct Tx {
    buf: TxBuf,
    inner: u16,
}

impl Tx {
    fn new(payer: Address) -> Tx {
        Tx {
            buf: TxBuf {
                signature: [7; 64],
                slot: 1,
                index: 0,
                block_time: None,
                ok: true,
                fee: 5_000,
                compute_units: None,
                keys: vec![payer],
                header: Header {
                    signers: 1,
                    ..Header::default()
                },
                calls: Vec::new(),
                logs: None,
                lamports: None,
                tokens: Some(Vec::new()),
            },
            inner: 0,
        }
    }

    fn key(&mut self, a: Address) -> u8 {
        match self.buf.keys.iter().position(|k| *k == a) {
            Some(i) => i as u8,
            None => {
                self.buf.keys.push(a);
                (self.buf.keys.len() - 1) as u8
            }
        }
    }

    fn call(
        &mut self,
        top: bool,
        height: u8,
        program: Address,
        accounts: &[Address],
        data: Vec<u8>,
    ) {
        let program = self.key(program);
        let accounts = accounts.iter().map(|a| self.key(*a)).collect();
        let outer = self.buf.calls.iter().filter(|c| c.inner.is_none()).count() as u16;
        let (outer, inner) = if top {
            self.inner = 0;
            (outer, None)
        } else {
            self.inner += 1;
            (outer - 1, Some(self.inner - 1))
        };
        self.buf.calls.push(CallBuf {
            program,
            accounts,
            data,
            outer,
            inner,
            height: Some(height),
        });
    }

    fn top(&mut self, program: Address, accounts: &[Address], data: Vec<u8>) {
        self.call(true, 1, program, accounts, data);
    }

    fn inner(&mut self, height: u8, program: Address, accounts: &[Address], data: Vec<u8>) {
        self.call(false, height, program, accounts, data);
    }

    /// A token account: its mint, owner, and amounts before and after.
    fn account(&mut self, a: Address, mint: Address, owner: Address, before: u64, after: u64) {
        let account = self.key(a);
        let decimals = if mint == NATIVE_MINT { 9 } else { 6 };
        self.buf.tokens.as_mut().unwrap().push(TokenBalance {
            account,
            mint,
            owner: Some(owner),
            program: Some(TOKEN_PROGRAM),
            decimals,
            before: Some(before),
            after: Some(after),
        });
    }

    /// SPL Token's `TransferChecked` of `atoms` from `from` to `to`.
    fn moves(
        &mut self,
        height: u8,
        from: Address,
        mint: Address,
        to: Address,
        authority: Address,
        atoms: u64,
    ) {
        let mut d = vec![12];
        d.extend_from_slice(&atoms.to_le_bytes());
        d.push(if mint == NATIVE_MINT { 9 } else { 6 });
        if height == 1 {
            self.top(TOKEN_PROGRAM, &[from, mint, to, authority], d);
        } else {
            self.inner(height, TOKEN_PROGRAM, &[from, mint, to, authority], d);
        }
    }

    /// Every key's lamports, before and after: `changed` lists those that
    /// move.
    fn lamports(&mut self, changed: &[(Address, u64, u64)]) {
        let n = self.buf.keys.len();
        let (mut before, mut after) = (vec![1_000_000_000; n], vec![1_000_000_000; n]);
        for &(a, b, c) in changed {
            let i = self.key(a) as usize;
            before.resize(self.buf.keys.len(), 1_000_000_000);
            after.resize(self.buf.keys.len(), 1_000_000_000);
            before[i] = b;
            after[i] = c;
        }
        self.buf.lamports = Some((before, after));
    }

    fn read(&self, decoders: &Decoders, check: impl FnOnce(&Decoded)) {
        let view = self.buf.view();
        let tx = view.tx();
        tx.check().unwrap();
        let mut scratch = Scratch::default();
        check(decoders.decode(&tx, &mut scratch));
    }
}

fn swap(amount_in: u64, amount_out: u64) -> Vec<u8> {
    let mut d = vec![1];
    d.extend_from_slice(&amount_in.to_le_bytes());
    d.extend_from_slice(&amount_out.to_le_bytes());
    d
}

fn hop(venue: Address, from: Address, to: Address, amount_in: u64, amount_out: u64) -> Vec<u8> {
    let mut d = EVENT_TAG.to_vec();
    d.push(1);
    for a in [venue, from, to] {
        d.extend_from_slice(a.as_ref());
    }
    d.extend_from_slice(&amount_in.to_le_bytes());
    d.extend_from_slice(&amount_out.to_le_bytes());
    d
}

const W: Address = made_up(20);

/// A route through two venues, SOL to A on one pool and A to B on
/// another, each venue's leg written by its own decoder under the route's
/// call, and each hop in the route's own events.
fn routed() -> Tx {
    let (w_sol, w_a, w_b) = (made_up(21), made_up(22), made_up(23));
    let (p1, p2) = (made_up(30), made_up(31));
    let (v1_sol, v1_a, v2_a, v2_b) = (made_up(32), made_up(33), made_up(34), made_up(35));
    let mut tx = Tx::new(W);
    tx.top(ROUTE, &[W, w_sol, w_b], vec![9]);
    tx.inner(
        2,
        VENUE,
        &[W, p1, NATIVE_MINT, TOKEN_A],
        swap(1_000_000, 50_000),
    );
    tx.moves(3, w_sol, NATIVE_MINT, v1_sol, W, 1_000_000);
    tx.moves(3, v1_a, TOKEN_A, w_a, p1, 50_000);
    tx.inner(
        2,
        ROUTE,
        &[ROUTE],
        hop(VENUE, NATIVE_MINT, TOKEN_A, 1_000_000, 50_000),
    );
    let mut with_reserves = swap(50_000, 7_000);
    with_reserves.extend_from_slice(&900_000u64.to_le_bytes());
    with_reserves.extend_from_slice(&123_000u64.to_le_bytes());
    tx.inner(2, VENUE, &[W, p2, TOKEN_A, TOKEN_B], with_reserves);
    tx.moves(3, w_a, TOKEN_A, v2_a, W, 50_000);
    tx.moves(3, v2_b, TOKEN_B, w_b, p2, 7_000);
    tx.inner(
        2,
        ROUTE,
        &[ROUTE],
        hop(VENUE, TOKEN_A, TOKEN_B, 50_000, 7_000),
    );
    tx
}

/// **An aggregator's hops are not counted twice**: the route's legs are
/// the trade, the venues' legs under it give each hop its pool, and the
/// wallet bought what the route ended in for what it started with, once.
/// The same with no heights and no logs: the tree is a guess, the trade
/// the same, and it says so.
#[test]
fn an_aggregators_hops_are_not_counted_twice() {
    let check = |d: &Decoded, heights: Heights| {
        assert!(d.undecoded().is_empty(), "{:?}", d.undecoded());
        let roles: Vec<(CallAt, Role, Option<Address>)> = d
            .trade_legs()
            .iter()
            .map(|l| (l.leg.at, l.role, l.leg.pool))
            .collect();
        let route = Role::Hop {
            route: CallAt::top(0),
        };
        assert_eq!(
            roles,
            [
                (CallAt::top(0), Role::Trade, Some(made_up(30))),
                (CallAt::top(0), Role::Trade, Some(made_up(31))),
                (CallAt::inner(0, 0), route, Some(made_up(30))),
                (CallAt::inner(0, 4), route, Some(made_up(31))),
            ]
        );
        assert_eq!(d.trades().len(), 1, "{:#?}", d.trades());
        let t = d.main().unwrap();
        assert_eq!(
            (t.wallet, t.direction, t.part),
            (W, Direction::Buy, Part::Whole)
        );
        assert_eq!((t.base.mint, t.base.atoms), (TOKEN_B, 7_000));
        assert_eq!((t.quote.mint, t.quote.atoms), (NATIVE_MINT, 1_000_000));
        assert_eq!(t.quote.decimals, Some(9));
        assert_eq!((t.program, t.pool), (VENUE, Some(made_up(31))));
        assert_eq!(t.route, Some(ROUTE));
        // The second hop's pool after it, as its venue said: of the base
        // the route bought, and of what it paid in there.
        assert_eq!(
            t.reserves,
            Some(PoolReserves {
                base: 123_000,
                other: 900_000,
                other_mint: TOKEN_A
            })
        );
        assert_eq!(t.heights, heights);
        assert_eq!(d.legs_of(t).count(), 2);
        assert_eq!(d.co_trades().count(), 0);
    };
    let tx = routed();
    tx.read(&decoders(), |d| check(d, Heights::Given));
    let mut bare = routed();
    bare.buf
        .calls
        .iter_mut()
        .filter(|c| c.inner.is_some())
        .for_each(|c| c.height = None);
    bare.read(&decoders(), |d| check(d, Heights::Guessed));
}

/// **A compound is booked to the position**: a position's program
/// (no decoder reads it) collects the position's fees, swaps part of them
/// on the venue and deposits both back into the pool, all in one call
/// that a bot signs. The position's balances end where they started, and
/// the swap is still the position's, the owner its instruction names for
/// the swap's accounts: not the bot's that paid the fee. The program's
/// own moves around the swap say it again, and are no second leg.
#[test]
fn a_compound_is_booked_to_the_position() {
    let bot = made_up(40);
    let (position, pos_x, pos_y) = (made_up(41), made_up(42), made_up(43));
    let (pool, vault_x, vault_y) = (made_up(44), made_up(45), made_up(46));
    let mut tx = Tx::new(bot);
    tx.top(POSITIONS, &[bot, position, pool], vec![5]);
    // The fees collected out of the pool, into the position.
    tx.moves(2, vault_x, NATIVE_MINT, pos_x, pool, 100);
    // Part of them swapped.
    tx.inner(
        2,
        VENUE,
        &[position, pool, NATIVE_MINT, TOKEN_A],
        swap(40, 30),
    );
    tx.moves(3, pos_x, NATIVE_MINT, vault_x, position, 40);
    tx.moves(3, vault_y, TOKEN_A, pos_y, pool, 30);
    // Both deposited back.
    tx.moves(2, pos_x, NATIVE_MINT, vault_x, position, 60);
    tx.moves(2, pos_y, TOKEN_A, vault_y, position, 30);
    tx.account(pos_x, NATIVE_MINT, position, 0, 0);
    tx.account(pos_y, TOKEN_A, position, 0, 0);
    tx.account(vault_x, NATIVE_MINT, pool, 1_000, 1_000);
    tx.account(vault_y, TOKEN_A, pool, 500, 500);
    tx.lamports(&[(bot, 1_000_000_000, 999_995_000)]);
    tx.read(&decoders(), |d| {
        // No balance of the position moved.
        assert!(d.by_owner().iter().all(|c| c.owner != position));
        let roles: Vec<(Source, Role)> =
            d.trade_legs().iter().map(|l| (l.source, l.role)).collect();
        assert_eq!(
            roles,
            [
                (Source::Transfers, Role::Restated),
                (Source::Decoder(Kind::Venue), Role::Trade)
            ]
        );
        assert_eq!(d.trades().len(), 1);
        let t = d.main().unwrap();
        assert_eq!((t.wallet, t.by), (position, Attribution::Named));
        assert_eq!(t.direction, Direction::Buy);
        assert_eq!((t.base.mint, t.base.atoms), (TOKEN_A, 30));
        assert_eq!((t.quote.mint, t.quote.atoms), (NATIVE_MINT, 40));
        assert_eq!(t.route, Some(POSITIONS));
    });
}

/// A wallet's swap of SOL and the token split over the venue, which a
/// decoder reads, and the opaque venue, which none does: `read` and
/// `unread` are (SOL, tokens) of each, and `sells` says which way.
fn split(sells: bool, read: (u64, u64), unread: (u64, u64)) -> Tx {
    let (w_sol, w_t) = (made_up(51), made_up(52));
    let (p1, p2) = (made_up(53), made_up(54));
    let (v1_sol, v1_t, v2_sol, v2_t) = (made_up(55), made_up(56), made_up(57), made_up(58));
    let mut tx = Tx::new(W);
    let (sol, tokens) = (read.0 + unread.0, read.1 + unread.1);
    if sells {
        tx.top(VENUE, &[W, p1, TOKEN_A, NATIVE_MINT], swap(read.1, read.0));
        tx.moves(2, w_t, TOKEN_A, v1_t, W, read.1);
        tx.moves(2, v1_sol, NATIVE_MINT, w_sol, p1, read.0);
        tx.top(OPAQUE, &[W, p2], vec![0xEE]);
        tx.moves(2, w_t, TOKEN_A, v2_t, W, unread.1);
        if unread.0 > 0 {
            tx.moves(2, v2_sol, NATIVE_MINT, w_sol, p2, unread.0);
        }
        tx.account(w_sol, NATIVE_MINT, W, 0, sol);
        tx.account(w_t, TOKEN_A, W, tokens, 0);
    } else {
        tx.top(VENUE, &[W, p1, NATIVE_MINT, TOKEN_A], swap(read.0, read.1));
        tx.moves(2, w_sol, NATIVE_MINT, v1_sol, W, read.0);
        tx.moves(2, v1_t, TOKEN_A, w_t, p1, read.1);
        tx.top(OPAQUE, &[W, p2], vec![0xEE]);
        tx.moves(2, w_sol, NATIVE_MINT, v2_sol, W, unread.0);
        tx.moves(2, v2_t, TOKEN_A, w_t, p2, unread.1);
        tx.account(w_sol, NATIVE_MINT, W, sol, 0);
        tx.account(w_t, TOKEN_A, W, 0, tokens);
    }
    // The wrapped SOL account's lamports are its rent and its amount.
    let rent = 2_039_280;
    let (sol_before, sol_after) = if sells { (0, sol) } else { (sol, 0) };
    tx.lamports(&[
        (W, 1_000_000_000, 999_995_000),
        (w_sol, rent + sol_before, rent + sol_after),
    ]);
    tx
}

/// **A buy split over a branch no decoder reads books the whole
/// purchase**: the wallet paid 1,000,000 lamports and got 10,000 tokens,
/// 700,000 of them through the venue's leg for 7,000; the other 300,000
/// bought 3,000 through the opaque venue, at the leg's rate. The trade is
/// the wallet's whole buy, and says what no leg read.
#[test]
fn a_split_buy_books_the_whole_purchase() {
    split(false, (700_000, 7_000), (300_000, 3_000)).read(&decoders(), |d| {
        assert_eq!(d.undecoded(), [(CallAt::top(1), Undecoded::Layout)]);
        let t = d.main().unwrap();
        assert_eq!((t.wallet, t.direction), (W, Direction::Buy));
        assert_eq!((t.base.mint, t.base.atoms), (TOKEN_A, 10_000));
        assert_eq!((t.quote.mint, t.quote.atoms), (NATIVE_MINT, 1_000_000));
        assert_eq!(
            t.unread,
            Some(Unread {
                base: 3_000,
                quote: 300_000
            })
        );
        assert_eq!(d.legs_of(t).count(), 1);
    });
}

/// **The sale's side**: a sale split so books the seller's whole
/// proceeds for its whole net.
#[test]
fn a_split_sale_books_the_whole_proceeds() {
    split(true, (700_000, 7_000), (300_000, 3_000)).read(&decoders(), |d| {
        let t = d.main().unwrap();
        assert_eq!((t.wallet, t.direction), (W, Direction::Sell));
        assert_eq!((t.base.atoms, t.quote.atoms), (10_000, 1_000_000));
        assert_eq!(
            t.unread,
            Some(Unread {
                base: 3_000,
                quote: 300_000
            })
        );
    });
}

/// **Where the gap is not paid at the legs' rate, or is too large, it is
/// no branch**: tokens that left the seller for nothing (a cut), a branch
/// at 1.3 times the legs' rate, and one as large as the legs keep the
/// legs' amounts; at 1.2 times, it is a branch. The bounds to the atom:
/// a base of 1.5 times the legs' is out, one atom under is in; a rate a
/// quarter over or under the legs' is in, one atom past is out.
#[test]
fn a_gap_off_the_legs_rate_is_no_branch() {
    // (SOL, tokens) of the opaque branch, and what is read of it.
    let cases = [
        ((0, 3_000), None),
        ((390_000, 3_000), None),
        ((700_000, 7_000), None),
        (
            (360_000, 3_000),
            Some(Unread {
                base: 3_000,
                quote: 360_000,
            }),
        ),
        // The base at 1.5 times the legs' is out of the band; just under,
        // in it.
        ((350_000, 3_500), None),
        (
            (346_500, 3_465),
            Some(Unread {
                base: 3_465,
                quote: 346_500,
            }),
        ),
        // The gap's rate at a quarter over the legs' and under is a
        // branch; one atom past, it is not.
        (
            (375_000, 3_000),
            Some(Unread {
                base: 3_000,
                quote: 375_000,
            }),
        ),
        ((375_001, 3_000), None),
        (
            (225_000, 3_000),
            Some(Unread {
                base: 3_000,
                quote: 225_000,
            }),
        ),
        ((224_999, 3_000), None),
    ];
    for (unread, branch) in cases {
        split(true, (700_000, 7_000), unread).read(&decoders(), |d| {
            let t = d.main().unwrap();
            assert_eq!(t.unread, branch, "{unread:?}");
            if branch.is_none() {
                assert_eq!(
                    (t.base.atoms, t.quote.atoms),
                    (7_000, 700_000),
                    "{unread:?}"
                );
            }
        });
    }
}

/// **The swap of a program no decoder reads is read from its transfers**,
/// the right way round though its pool pays out before it takes in: the
/// wallet's accounts move outside the program's call, the pool's do not.
#[test]
fn an_unregistered_programs_swap_is_read_from_its_moves() {
    let (w_sol2, w_sol, w_y) = (made_up(61), made_up(62), made_up(63));
    let (pool, vault_sol, vault_y) = (made_up(64), made_up(65), made_up(66));
    let mut tx = Tx::new(W);
    tx.moves(1, w_sol2, NATIVE_MINT, w_sol, W, 500_000);
    tx.top(DARK, &[W, pool, w_sol, w_y, vault_sol, vault_y], vec![3]);
    tx.moves(2, vault_y, TOKEN_B, w_y, pool, 2_500);
    tx.moves(2, w_sol, NATIVE_MINT, vault_sol, W, 500_000);
    tx.account(w_sol2, NATIVE_MINT, W, 500_000, 0);
    tx.account(w_sol, NATIVE_MINT, W, 0, 0);
    tx.account(w_y, TOKEN_B, W, 0, 2_500);
    tx.account(vault_sol, NATIVE_MINT, pool, 9_000_000, 9_500_000);
    tx.account(vault_y, TOKEN_B, pool, 100_000, 97_500);
    tx.read(&decoders(), |d| {
        let legs: Vec<_> = d
            .trade_legs()
            .iter()
            .map(|l| (l.source, l.role, l.leg))
            .collect();
        let leg = Leg {
            at: CallAt::top(1),
            program: DARK,
            pool: None,
            trader: W,
            input: Side {
                mint: NATIVE_MINT,
                atoms: 500_000,
                decimals: Some(9),
                account: Some(w_sol),
            },
            output: Side {
                mint: TOKEN_B,
                atoms: 2_500,
                decimals: Some(6),
                account: Some(w_y),
            },
            fees: FeeList::new(),
            reserves_after: None,
            base: None,
        };
        assert_eq!(legs, [(Source::Transfers, Role::Trade, leg)]);
        let t = d.main().unwrap();
        assert_eq!((t.wallet, t.direction), (W, Direction::Buy));
        assert_eq!((t.base.atoms, t.quote.atoms), (2_500, 500_000));
        assert_eq!((t.program, t.route), (DARK, None));
    });
}

/// **A limit order's fill is its owner's**: a keeper signs, the order's
/// escrow sells on the venue, and the order's program names the owner.
#[test]
fn a_limit_orders_fill_is_its_owners() {
    let (keeper, escrow, owner, p1) = (made_up(70), made_up(71), made_up(72), made_up(73));
    let mut tx = Tx::new(keeper);
    tx.top(ORDERS, &[keeper, escrow, owner], vec![7]);
    tx.inner(
        2,
        VENUE,
        &[escrow, p1, TOKEN_A, NATIVE_MINT],
        swap(5_000, 50_000),
    );
    tx.read(&decoders(), |d| {
        assert_eq!(d.agents().len(), 1);
        let t = d.main().unwrap();
        assert_eq!((t.wallet, t.by), (owner, Attribution::Agent));
        assert_eq!(
            (t.direction, t.base.mint, t.base.atoms),
            (Direction::Sell, TOKEN_A, 5_000)
        );
        assert_eq!(t.route, Some(ORDERS));
    });
}

/// **Lamports into a wallet that had none fund it**, but not into an
/// account the System program made a program's; and where nothing was
/// traded, every move between two wallets is a holder edge.
#[test]
fn funding_and_holder_edges() {
    let (friend, made, w_t, f_t) = (made_up(80), made_up(81), made_up(82), made_up(83));
    let mut tx = Tx::new(W);
    let lamports = |n: u64| {
        let mut d = 2u32.to_le_bytes().to_vec();
        d.extend_from_slice(&n.to_le_bytes());
        d
    };
    tx.top(SYSTEM_PROGRAM, &[W, friend], lamports(2_000_000));
    let mut create = 0u32.to_le_bytes().to_vec();
    create.extend_from_slice(&1_000_000u64.to_le_bytes());
    create.extend_from_slice(&82u64.to_le_bytes());
    create.extend_from_slice(TOKEN_PROGRAM.as_ref());
    tx.top(SYSTEM_PROGRAM, &[W, made], create);
    tx.top(SYSTEM_PROGRAM, &[W, made], lamports(500_000));
    tx.moves(1, w_t, TOKEN_A, f_t, W, 10);
    tx.account(w_t, TOKEN_A, W, 10, 0);
    tx.account(f_t, TOKEN_A, friend, 0, 10);
    tx.lamports(&[
        (W, 10_000_000, 6_495_000),
        (friend, 0, 2_000_000),
        (made, 0, 1_500_000),
    ]);
    let friend_at = tx.key(friend);
    tx.read(&decoders(), |d| {
        assert!(d.trades().is_empty());
        let to = |t: &dad_decode::Transfer| t.destination;
        let funded: Vec<_> = d.funding().map(to).collect();
        assert_eq!(funded, [Some(friend_at)]);
        let edges: Vec<_> = d
            .holder_edges()
            .map(|t| (t.source_owner.unwrap(), t.destination_owner.unwrap()))
            .collect();
        assert_eq!(edges, [(W, friend), (W, friend)]);
    });
}

/// **A router's account between the wallet and the venue is not the
/// wallet**: a bot's program (no decoder reads it) takes the wallet's SOL
/// into its own account, swaps it on the venue as that account, and hands
/// the tokens on to the wallet. The buy is the wallet's; the program's
/// own moves around the swap say it again, and are no second leg.
#[test]
fn a_routers_account_hands_the_buy_to_the_wallet() {
    let bot = made_up(90);
    let (router, r_sol, r_t) = (made_up(91), made_up(92), made_up(93));
    let (w_sol, w_t, pool, v_sol, v_t) = (
        made_up(94),
        made_up(95),
        made_up(96),
        made_up(97),
        made_up(98),
    );
    let mut tx = Tx::new(W);
    tx.top(bot, &[W, router], vec![1]);
    tx.moves(2, w_sol, NATIVE_MINT, r_sol, W, 400_000);
    tx.inner(
        2,
        VENUE,
        &[router, pool, NATIVE_MINT, TOKEN_A],
        swap(400_000, 4_000),
    );
    tx.moves(3, r_sol, NATIVE_MINT, v_sol, router, 400_000);
    tx.moves(3, v_t, TOKEN_A, r_t, pool, 4_000);
    tx.moves(2, r_t, TOKEN_A, w_t, router, 4_000);
    tx.account(w_sol, NATIVE_MINT, W, 400_000, 0);
    tx.account(w_t, TOKEN_A, W, 0, 4_000);
    tx.account(r_sol, NATIVE_MINT, router, 0, 0);
    tx.account(r_t, TOKEN_A, router, 0, 0);
    tx.read(&decoders(), |d| {
        let roles: Vec<(Source, Role)> =
            d.trade_legs().iter().map(|l| (l.source, l.role)).collect();
        assert_eq!(
            roles,
            [
                (Source::Transfers, Role::Restated),
                (Source::Decoder(Kind::Venue), Role::Trade)
            ]
        );
        assert_eq!(d.trades().len(), 1);
        let t = d.main().unwrap();
        assert_eq!((t.wallet, t.by), (W, Attribution::PassedOn));
        assert_eq!(
            (t.base.atoms, t.quote.atoms, t.route),
            (4_000, 400_000, Some(bot))
        );
    });
}

/// **A venue that pays a router's buy straight into the wallet's account
/// pays the wallet**: a bot's program swaps the wallet's SOL on the venue
/// as its own account, and the venue sends the tokens to the wallet's
/// account itself, no hand-off after the swap. The router's account never
/// held them; the buy is the wallet's (`KtzCPBpF…`: a constant-product pool pays
/// OKX's ARu4n5… swap of NVDAVu, 16,170.974629 3Xiwhh, into AcTPXee6…'s
/// account). Seen red without the rule: the router's own buy.
#[test]
fn a_venue_that_pays_a_routers_buy_into_the_wallets_account_pays_the_wallet() {
    let bot = made_up(90);
    let (router, r_sol) = (made_up(91), made_up(92));
    let (w_sol, w_t, pool, v_sol, v_t) = (
        made_up(94),
        made_up(95),
        made_up(96),
        made_up(97),
        made_up(98),
    );
    let mut tx = Tx::new(W);
    tx.top(bot, &[W, router], vec![1]);
    tx.moves(2, w_sol, NATIVE_MINT, r_sol, W, 400_000);
    tx.inner(
        2,
        VENUE,
        &[router, pool, NATIVE_MINT, TOKEN_A],
        swap(400_000, 4_000),
    );
    tx.moves(3, r_sol, NATIVE_MINT, v_sol, router, 400_000);
    tx.moves(3, v_t, TOKEN_A, w_t, pool, 4_000);
    tx.account(w_sol, NATIVE_MINT, W, 400_000, 0);
    tx.account(w_t, TOKEN_A, W, 0, 4_000);
    tx.account(r_sol, NATIVE_MINT, router, 0, 0);
    tx.read(&decoders(), |d| {
        let t = d.main().unwrap();
        assert_eq!((t.wallet, t.by), (W, Attribution::PassedOn));
        assert_eq!((t.base.atoms, t.quote.atoms), (4_000, 400_000));
    });
}

/// **A fee the venue pays beside a router's buy is no delivery**: as
/// above, the venue pays the buy into the wallet's account, and a few atoms
/// to a fee account in the same call; the wallet is still the one the buy
/// went to (`5kKVWu7E…`: a constant-product pool pays 11 atoms of TTWofw to
/// 5YxQFd… beside the 41,781 of the swap). Seen red with any transfer of
/// the mint counted.
#[test]
fn a_fee_the_venue_pays_beside_a_routers_buy_is_no_delivery() {
    let bot = made_up(90);
    let (router, r_sol) = (made_up(91), made_up(92));
    let (w_sol, w_t, pool, v_sol, v_t) = (
        made_up(94),
        made_up(95),
        made_up(96),
        made_up(97),
        made_up(98),
    );
    let (fees, f_t) = (made_up(99), made_up(100));
    let mut tx = Tx::new(W);
    tx.top(bot, &[W, router], vec![1]);
    tx.moves(2, w_sol, NATIVE_MINT, r_sol, W, 400_000);
    tx.inner(
        2,
        VENUE,
        &[router, pool, NATIVE_MINT, TOKEN_A],
        swap(400_000, 4_000),
    );
    tx.moves(3, r_sol, NATIVE_MINT, v_sol, router, 400_000);
    tx.moves(3, v_t, TOKEN_A, w_t, pool, 4_000);
    tx.moves(3, v_t, TOKEN_A, f_t, pool, 11);
    tx.account(w_sol, NATIVE_MINT, W, 400_000, 0);
    tx.account(w_t, TOKEN_A, W, 0, 4_000);
    tx.account(f_t, TOKEN_A, fees, 0, 11);
    tx.account(r_sol, NATIVE_MINT, router, 0, 0);
    tx.read(&decoders(), |d| {
        let t = d.main().unwrap();
        assert_eq!((t.wallet, t.by), (W, Attribution::PassedOn));
    });
}

/// **A venue's payment a Token-2022 mint withheld some of is still the
/// delivery**: as above, the venue pays the buy into the wallet's account,
/// but the mint withholds a fee on the way, so the transfer carries more
/// than the leg's output and the wallet nets exactly that output; the
/// wallet is the one the buy went to (`KtzCPBpF…`: a constant-product pool sends
/// 16,671.107865 3Xiwhh, AcTPXee6… receives 16,170.974629). Seen red with
/// the transfer's atoms only ((router, Named)).
#[test]
fn a_delivery_a_mint_withheld_part_of_is_still_the_wallets() {
    let bot = made_up(90);
    let (router, r_sol) = (made_up(91), made_up(92));
    let (w_sol, w_t, pool, v_sol, v_t) = (
        made_up(94),
        made_up(95),
        made_up(96),
        made_up(97),
        made_up(98),
    );
    let mut tx = Tx::new(W);
    tx.top(bot, &[W, router], vec![1]);
    tx.moves(2, w_sol, NATIVE_MINT, r_sol, W, 400_000);
    tx.inner(
        2,
        VENUE,
        &[router, pool, NATIVE_MINT, TOKEN_A],
        swap(400_000, 3_900),
    );
    tx.moves(3, r_sol, NATIVE_MINT, v_sol, router, 400_000);
    tx.moves(3, v_t, TOKEN_A, w_t, pool, 4_000);
    tx.account(w_sol, NATIVE_MINT, W, 400_000, 0);
    tx.account(w_t, TOKEN_A, W, 0, 3_900);
    tx.account(r_sol, NATIVE_MINT, router, 0, 0);
    tx.read(&decoders(), |d| {
        let t = d.main().unwrap();
        assert_eq!((t.wallet, t.by), (W, Attribution::PassedOn));
    });
}

/// **A venue that pays the router through an account of its own delivers to
/// no one on the way**: the router buys TOKEN_A, which the venue sends from
/// its vault to an account of its own and from there to the router's, both in
/// the swap's call, and sells it for the TOKEN_B it hands the wallet
/// (`3wcndfzK…`: an order book pays a fill out through its global vault). It is
/// the wallet's one route. Seen red with the venue's own account read as the
/// buyer of TOKEN_A.
#[test]
fn a_venue_that_pays_through_its_own_account_is_no_delivery() {
    let bot = made_up(90);
    let (router, r_sol, r_a, r_b) = (made_up(91), made_up(92), made_up(93), made_up(94));
    let (w_sol, w_b) = (made_up(95), made_up(96));
    let (p1, v1_sol, v1_a) = (made_up(97), made_up(98), made_up(99));
    let (p2, v2_a, v2_b) = (made_up(100), made_up(101), made_up(102));
    let (own, own_a) = (made_up(103), made_up(104));
    let mut tx = Tx::new(W);
    tx.top(bot, &[W, router], vec![1]);
    tx.moves(2, w_sol, NATIVE_MINT, r_sol, W, 400_000);
    tx.inner(
        2,
        VENUE,
        &[router, p1, NATIVE_MINT, TOKEN_A],
        swap(400_000, 4_000),
    );
    tx.moves(3, r_sol, NATIVE_MINT, v1_sol, router, 400_000);
    tx.moves(3, v1_a, TOKEN_A, own_a, p1, 4_000);
    tx.moves(3, own_a, TOKEN_A, r_a, own, 4_000);
    tx.inner(2, VENUE, &[router, p2, TOKEN_A, TOKEN_B], swap(4_000, 700));
    tx.moves(3, r_a, TOKEN_A, v2_a, router, 4_000);
    tx.moves(3, v2_b, TOKEN_B, r_b, p2, 700);
    tx.moves(2, r_b, TOKEN_B, w_b, router, 700);
    tx.account(w_sol, NATIVE_MINT, W, 400_000, 0);
    tx.account(w_b, TOKEN_B, W, 0, 700);
    tx.account(r_sol, NATIVE_MINT, router, 0, 0);
    tx.account(r_a, TOKEN_A, router, 0, 0);
    tx.account(r_b, TOKEN_B, router, 0, 0);
    tx.account(own_a, TOKEN_A, own, 0, 0);
    tx.account(v1_a, TOKEN_A, p1, 4_000, 0);
    tx.account(v2_a, TOKEN_A, p2, 0, 4_000);
    tx.account(v2_b, TOKEN_B, p2, 700, 0);
    tx.read(&decoders(), |d| {
        let wallets: Vec<_> = d.trades().iter().map(|t| (t.wallet, t.by)).collect();
        assert_eq!(wallets, [(W, Attribution::PassedOn)]);
        let t = d.main().unwrap();
        assert_eq!((t.base.mint, t.base.atoms), (TOKEN_B, 700));
        assert_eq!((t.quote.mint, t.quote.atoms), (NATIVE_MINT, 400_000));
    });
}

/// **An arbitrage through a program no decoder reads is its two legs**:
/// the trader buys a token on the venue and sells it on the dark program,
/// and ends with none of it. What it sent the dark program's pool is that
/// swap's side, not a hand-off: the pool is no wallet, both legs are the
/// trader's, and its round trip, no clean route, is a trade a leg, each
/// marked as a round trip's.
#[test]
fn an_arbitrage_through_an_unread_program_is_its_two_legs() {
    let (w_sol, w_t, p1, v1_sol, v1_t) = (
        made_up(101),
        made_up(102),
        made_up(103),
        made_up(104),
        made_up(105),
    );
    let (dark_pool, v2_sol, v2_t) = (made_up(106), made_up(107), made_up(108));
    let mut tx = Tx::new(W);
    tx.top(
        VENUE,
        &[W, p1, NATIVE_MINT, TOKEN_A],
        swap(1_000_000, 9_000),
    );
    tx.moves(2, w_sol, NATIVE_MINT, v1_sol, W, 1_000_000);
    tx.moves(2, v1_t, TOKEN_A, w_t, p1, 9_000);
    tx.top(DARK, &[W, dark_pool], vec![2]);
    tx.moves(2, w_t, TOKEN_A, v2_t, W, 9_000);
    tx.moves(2, v2_sol, NATIVE_MINT, w_sol, dark_pool, 1_010_000);
    tx.account(w_sol, NATIVE_MINT, W, 1_000_000, 1_010_000);
    tx.account(w_t, TOKEN_A, W, 0, 0);
    tx.account(v2_t, TOKEN_A, dark_pool, 50_000, 59_000);
    tx.account(v2_sol, NATIVE_MINT, dark_pool, 9_000_000, 7_990_000);
    tx.read(&decoders(), |d| {
        let legs: Vec<(Source, Role, Address)> = d
            .trade_legs()
            .iter()
            .map(|l| (l.source, l.role, l.wallet))
            .collect();
        assert_eq!(
            legs,
            [
                (Source::Decoder(Kind::Venue), Role::Trade, W),
                (Source::Transfers, Role::Trade, W)
            ]
        );
        let trades: Vec<_> = d
            .trades()
            .iter()
            .map(|t| (t.wallet, t.part, t.direction, t.base.atoms, t.quote.atoms))
            .collect();
        assert_eq!(
            trades,
            [
                (W, Part::RoundTrip, Direction::Buy, 9_000, 1_000_000),
                (W, Part::RoundTrip, Direction::Sell, 9_000, 1_010_000)
            ]
        );
    });
}

/// **A program no decoder reads that moves two tokens, neither a quote,
/// makes no leg**: shares for a deposit, a position for its tokens; no
/// transfer says which side is the base. With the second a quote of the
/// build, it is a swap.
#[test]
fn moves_between_two_tokens_neither_a_quote_are_no_swap() {
    let (w_a, w_b, pool, v_a, v_b) = (
        made_up(110),
        made_up(111),
        made_up(112),
        made_up(113),
        made_up(114),
    );
    let mut tx = Tx::new(W);
    tx.top(DARK, &[W, pool], vec![4]);
    tx.moves(2, w_a, TOKEN_A, v_a, W, 1_000);
    tx.moves(2, v_b, TOKEN_B, w_b, pool, 10);
    tx.account(w_a, TOKEN_A, W, 1_000, 0);
    tx.account(w_b, TOKEN_B, W, 0, 10);
    tx.read(&decoders(), |d| {
        assert!(d.trade_legs().is_empty() && d.trades().is_empty());
    });
    static QUOTES: [Address; 2] = [NATIVE_MINT, TOKEN_B];
    tx.read(&decoders().with_quotes(&QUOTES), |d| {
        let t = d.main().unwrap();
        assert_eq!(
            (t.direction, t.base.mint, t.base.atoms),
            (Direction::Sell, TOKEN_A, 1_000)
        );
        assert_eq!((t.quote.mint, t.quote.atoms), (TOKEN_B, 10));
    });
}

/// **A swap paid from a wrapped SOL account opened and closed in the
/// transaction is the wallet's**: no balance lists the account, and its
/// opening names the wallet as its owner. The wallet opens it, funds it,
/// pays a program no decoder reads from it, and closes it.
#[test]
fn a_swap_from_a_temporary_account_is_its_owners() {
    let (tmp, w_y) = (made_up(121), made_up(122));
    let (pool, vault_sol, vault_y) = (made_up(123), made_up(124), made_up(125));
    let mut tx = Tx::new(W);
    let mut open = vec![18];
    open.extend_from_slice(W.as_ref());
    tx.top(TOKEN_PROGRAM, &[tmp, NATIVE_MINT], open);
    let mut fund = 2u32.to_le_bytes().to_vec();
    fund.extend_from_slice(&500_000u64.to_le_bytes());
    tx.top(SYSTEM_PROGRAM, &[W, tmp], fund);
    tx.top(DARK, &[W, pool, tmp, w_y], vec![3]);
    tx.moves(2, tmp, NATIVE_MINT, vault_sol, W, 500_000);
    tx.moves(2, vault_y, TOKEN_B, w_y, pool, 2_500);
    tx.top(TOKEN_PROGRAM, &[tmp, W, W], vec![9]);
    tx.account(w_y, TOKEN_B, W, 0, 2_500);
    tx.account(vault_sol, NATIVE_MINT, pool, 9_000_000, 9_500_000);
    tx.account(vault_y, TOKEN_B, pool, 100_000, 97_500);
    tx.read(&decoders(), |d| {
        let legs: Vec<_> = d
            .trade_legs()
            .iter()
            .map(|l| {
                (
                    l.source,
                    l.leg.trader,
                    l.leg.input.account,
                    l.leg.input.atoms,
                )
            })
            .collect();
        assert_eq!(legs, [(Source::Transfers, W, Some(tmp), 500_000)]);
        let t = d.main().unwrap();
        assert_eq!(
            (t.wallet, t.direction, t.base.atoms),
            (W, Direction::Buy, 2_500)
        );
    });
}

/// What each trade of a transaction bought or sold: its wallet, base
/// mint and atoms, and quote atoms.
fn booked(d: &Decoded) -> Vec<(Address, Address, u64, u64)> {
    d.trades()
        .iter()
        .map(|t| (t.wallet, t.base.mint, t.base.atoms, t.quote.atoms))
        .collect()
}

/// **A wallet's swaps that do not chain are trades of their own**: two
/// tokens bought with SOL on two pools are two buys, each at what was
/// paid for it, and two tokens sold are two sales. (Today's reader sums
/// every leg of a wallet from its first input to its last output, and
/// books one buy of the last token for all the SOL: a correction made on
/// purpose.)
#[test]
fn a_wallets_swaps_that_do_not_chain_are_trades_of_their_own() {
    let (p1, p2) = (made_up(150), made_up(151));
    let mut buys = Tx::new(W);
    buys.top(
        VENUE,
        &[W, p1, NATIVE_MINT, TOKEN_A],
        swap(1_000_000, 50_000),
    );
    buys.top(
        VENUE,
        &[W, p2, NATIVE_MINT, TOKEN_B],
        swap(2_000_000, 7_000),
    );
    buys.read(&decoders(), |d| {
        assert_eq!(
            booked(d),
            [
                (W, TOKEN_A, 50_000, 1_000_000),
                (W, TOKEN_B, 7_000, 2_000_000)
            ]
        );
    });
    let mut sales = Tx::new(W);
    sales.top(
        VENUE,
        &[W, p1, TOKEN_A, NATIVE_MINT],
        swap(50_000, 1_000_000),
    );
    sales.top(
        VENUE,
        &[W, p2, TOKEN_B, NATIVE_MINT],
        swap(7_000, 2_000_000),
    );
    sales.read(&decoders(), |d| {
        assert_eq!(
            booked(d),
            [
                (W, TOKEN_A, 50_000, 1_000_000),
                (W, TOKEN_B, 7_000, 2_000_000)
            ]
        );
        assert!(d.trades().iter().all(|t| t.direction == Direction::Sell));
    });
    // One token bought with SOL and again with USDC-like quote B: two buys.
    static QUOTES: [Address; 2] = [NATIVE_MINT, TOKEN_B];
    let mut two_quotes = Tx::new(W);
    two_quotes.top(
        VENUE,
        &[W, p1, NATIVE_MINT, TOKEN_A],
        swap(1_000_000, 50_000),
    );
    two_quotes.top(VENUE, &[W, p2, TOKEN_B, TOKEN_A], swap(300, 15_000));
    two_quotes.read(&decoders().with_quotes(&QUOTES), |d| {
        let quotes: Vec<_> = d
            .trades()
            .iter()
            .map(|t| (t.quote.mint, t.quote.atoms))
            .collect();
        assert_eq!(quotes, [(NATIVE_MINT, 1_000_000), (TOKEN_B, 300)]);
    });
}

/// **A split route is one trade**: a buy split over two pools of one pair,
/// and a route that goes SOL to A to B on one branch and SOL to B on the
/// other, each book the wallet's one buy; legs whose one mint goes two
/// ways (A to B, and A to a third token) are no clean route: each leg with
/// a quote side is its own trade (the buy of A), the others none.
#[test]
fn a_split_route_is_one_trade() {
    let (p1, p2, p3) = (made_up(152), made_up(153), made_up(154));
    let mut split = Tx::new(W);
    split.top(VENUE, &[W, p1, NATIVE_MINT, TOKEN_A], swap(600_000, 30_000));
    split.top(VENUE, &[W, p2, NATIVE_MINT, TOKEN_A], swap(400_000, 20_000));
    split.read(&decoders(), |d| {
        assert_eq!(booked(d), [(W, TOKEN_A, 50_000, 1_000_000)]);
    });
    let mut branches = Tx::new(W);
    branches.top(VENUE, &[W, p1, NATIVE_MINT, TOKEN_A], swap(600_000, 30_000));
    branches.top(VENUE, &[W, p2, TOKEN_A, TOKEN_B], swap(30_000, 4_000));
    branches.top(VENUE, &[W, p3, NATIVE_MINT, TOKEN_B], swap(400_000, 3_000));
    branches.read(&decoders(), |d| {
        assert_eq!(booked(d), [(W, TOKEN_B, 7_000, 1_000_000)]);
    });
    let mut forked = Tx::new(W);
    forked.top(VENUE, &[W, p1, NATIVE_MINT, TOKEN_A], swap(600_000, 30_000));
    forked.top(VENUE, &[W, p2, TOKEN_A, TOKEN_B], swap(10_000, 4_000));
    forked.top(VENUE, &[W, p3, TOKEN_A, made_up(118)], swap(20_000, 300));
    forked.read(&decoders(), |d| {
        assert_eq!(booked(d), [(W, TOKEN_A, 30_000, 600_000)]);
        assert_eq!(d.main().unwrap().part, Part::Leg);
    });
}

/// **A route between two tokens is cut at a quote all of it passes**, a sale
/// for it and a buy with it, each of every branch. One that sells for a
/// dollar, then buys straight and through SOL, is cut at the dollar, not at
/// the SOL one branch passes; two branches run one after the other are both
/// in the sale and both in the buy; and one that swaps the two tokens
/// straight beside a branch through the dollar is one trade.
#[test]
fn a_route_is_cut_at_a_quote_all_of_it_passes() {
    const DOLLAR: Address = made_up(119);
    static QUOTES: [Address; 2] = [NATIVE_MINT, DOLLAR];
    let route = |hops: &[(Address, Address, u64, u64)]| {
        let mut tx = Tx::new(W);
        for (i, (from, to, paid, got)) in hops.iter().enumerate() {
            let pool = made_up(160 + i as u8);
            tx.top(VENUE, &[W, pool, *from, *to], swap(*paid, *got));
        }
        let mut told = Vec::new();
        tx.read(&decoders().with_quotes(&QUOTES), |d| {
            told = d
                .trades()
                .iter()
                .map(|t| {
                    let (base, quote) = (t.base, t.quote);
                    (t.part, base.mint, base.atoms, quote.mint, quote.atoms)
                })
                .collect();
            for (t, legs) in d.trades().iter().map(|t| (t, d.legs_of(t))) {
                // Each leg is of the trade that counts it.
                assert!(legs.into_iter().any(|l| l.leg.at == t.at));
            }
        });
        told
    };
    assert_eq!(
        route(&[
            (TOKEN_A, DOLLAR, 1_000, 190),
            (DOLLAR, TOKEN_B, 180, 2_000),
            (DOLLAR, NATIVE_MINT, 10, 90),
            (NATIVE_MINT, TOKEN_B, 90, 120),
        ]),
        [
            (Part::Buy, TOKEN_B, 2_120, DOLLAR, 190),
            (Part::Sale, TOKEN_A, 1_000, DOLLAR, 190),
        ]
    );
    assert_eq!(
        route(&[
            (TOKEN_A, DOLLAR, 600, 60),
            (DOLLAR, TOKEN_B, 60, 300),
            (TOKEN_A, DOLLAR, 400, 41),
            (DOLLAR, TOKEN_B, 41, 199),
        ]),
        [
            (Part::Buy, TOKEN_B, 499, DOLLAR, 101),
            (Part::Sale, TOKEN_A, 1_000, DOLLAR, 101),
        ]
    );
    assert_eq!(
        route(&[
            (TOKEN_A, TOKEN_B, 700, 350),
            (TOKEN_A, DOLLAR, 300, 30),
            (DOLLAR, TOKEN_B, 30, 149),
        ]),
        [(Part::Whole, TOKEN_A, 1_000, TOKEN_B, 499)]
    );
}

/// **A mint passed on both sides of the quote is no branch around it**: a
/// route that sells through it and buys through it again is cut at SOL, alone
/// or beside a branch that passes it on one side only, whichever order the
/// legs ran in, each trade of every branch. Where some of it went on without
/// the quote, it is one trade.
#[test]
fn a_mint_passed_before_and_after_the_quote_is_no_branch_around_it() {
    const X: Address = made_up(119);
    const SOL: Address = NATIVE_MINT;
    let route = |hops: &[(Address, Address, u64, u64)]| {
        let mut tx = Tx::new(W);
        for (i, (from, to, paid, got)) in hops.iter().enumerate() {
            let pool = made_up(160 + i as u8);
            tx.top(VENUE, &[W, pool, *from, *to], swap(*paid, *got));
        }
        let mut told = Vec::new();
        tx.read(&decoders(), |d| {
            let of = |t: &dad_decode::Trade| {
                (
                    t.part,
                    t.base.mint,
                    t.base.atoms,
                    t.quote.mint,
                    t.quote.atoms,
                )
            };
            told = d.trades().iter().map(of).collect();
        });
        told
    };
    let cut = |bought, sol| {
        [
            (Part::Buy, TOKEN_B, bought, SOL, sol),
            (Part::Sale, TOKEN_A, 1_000, SOL, sol),
        ]
    };
    assert_eq!(
        route(&[
            (TOKEN_A, X, 1_000, 500),
            (X, SOL, 500, 200),
            (SOL, X, 200, 480),
            (X, TOKEN_B, 480, 900),
        ]),
        cut(900, 200)
    );
    // Two branches, `X` before SOL on one and after it on the other.
    let one = [
        (TOKEN_A, X, 600, 300),
        (X, SOL, 300, 120),
        (SOL, TOKEN_B, 120, 540),
    ];
    let other = [
        (TOKEN_A, SOL, 400, 80),
        (SOL, X, 80, 190),
        (X, TOKEN_B, 190, 350),
    ];
    assert_eq!(route(&[one, other].concat()), cut(890, 200));
    assert_eq!(route(&[other, one].concat()), cut(890, 200));
    assert_eq!(
        route(&[one[0], other[0], other[1], one[1], one[2], other[2]]),
        cut(890, 200)
    );
    assert_eq!(
        route(&[one[0], other[0], other[1], other[2], one[1], one[2]]),
        cut(890, 200)
    );
    // 100 of the 300 `X` go on to `B` beside the 380 bought with SOL.
    assert_eq!(
        route(&[
            one[0],
            (X, SOL, 200, 80),
            other[0],
            (SOL, X, 160, 380),
            (X, TOKEN_B, 480, 890),
        ]),
        [(Part::Whole, TOKEN_A, 1_000, TOKEN_B, 890)]
    );
}

/// **An agent names the owner of its own call's legs only**: a keeper
/// fills two owners' orders in one transaction through one escrow
/// authority, each fill under its order's call; each is its own owner's.
#[test]
fn an_agent_names_the_owner_of_its_own_calls_legs() {
    let (keeper, authority) = (made_up(160), made_up(161));
    let (o1, o2, p1) = (made_up(162), made_up(163), made_up(164));
    let mut tx = Tx::new(keeper);
    tx.top(ORDERS, &[keeper, authority, o1], vec![7]);
    tx.inner(
        2,
        VENUE,
        &[authority, p1, TOKEN_A, NATIVE_MINT],
        swap(5_000, 50_000),
    );
    tx.top(ORDERS, &[keeper, authority, o2], vec![7]);
    tx.inner(
        2,
        VENUE,
        &[authority, p1, TOKEN_A, NATIVE_MINT],
        swap(3_000, 30_000),
    );
    tx.read(&decoders(), |d| {
        assert_eq!(
            booked(d),
            [(o1, TOKEN_A, 5_000, 50_000), (o2, TOKEN_A, 3_000, 30_000)]
        );
        assert!(d.trades().iter().all(|t| t.by == Attribution::Agent));
    });
}

/// **A signer's buy is its own**, whatever it does with what it bought:
/// the wallet buys on the venue and sends all of it to a friend at the
/// top level; the buy is the wallet's, not the friend's, who paid nothing.
#[test]
fn a_signers_buy_is_its_own() {
    let friend = made_up(210);
    let (p1, w_sol, w_t, f_t) = (made_up(211), made_up(212), made_up(213), made_up(214));
    let (v_sol, v_t) = (made_up(215), made_up(216));
    let mut tx = Tx::new(W);
    tx.top(VENUE, &[W, p1, NATIVE_MINT, TOKEN_A], swap(400_000, 4_000));
    tx.moves(2, w_sol, NATIVE_MINT, v_sol, W, 400_000);
    tx.moves(2, v_t, TOKEN_A, w_t, p1, 4_000);
    tx.moves(1, w_t, TOKEN_A, f_t, W, 4_000);
    tx.account(w_sol, NATIVE_MINT, W, 400_000, 0);
    tx.account(w_t, TOKEN_A, W, 0, 0);
    tx.account(f_t, TOKEN_A, friend, 0, 4_000);
    tx.read(&decoders(), |d| {
        let t = d.main().unwrap();
        assert_eq!((t.wallet, t.by), (W, Attribution::Named));
    });
}

fn system_transfer(lamports: u64) -> Vec<u8> {
    let mut d = 2u32.to_le_bytes().to_vec();
    d.extend_from_slice(&lamports.to_le_bytes());
    d
}

/// **Lamports are a side only with one counterparty**: a program no
/// decoder reads that takes a lamport fee to its fee wallet and pays the
/// wallet tokens out of an escrow makes no swap; one that takes the
/// lamports into the pool that pays the tokens, beside a fee to another
/// wallet, does.
#[test]
fn lamports_are_a_side_only_with_one_counterparty() {
    let (escrow, fee_wallet, vault_x, w_x) =
        (made_up(180), made_up(181), made_up(182), made_up(183));
    let claim = |pool_takes: bool| {
        let mut tx = Tx::new(W);
        tx.top(DARK, &[W, escrow, fee_wallet, vault_x, w_x], vec![5]);
        if pool_takes {
            tx.inner(2, SYSTEM_PROGRAM, &[W, escrow], system_transfer(1_000_000));
        }
        tx.inner(2, SYSTEM_PROGRAM, &[W, fee_wallet], system_transfer(10_000));
        tx.moves(2, vault_x, TOKEN_A, w_x, escrow, 1_000_000_000);
        tx.account(vault_x, TOKEN_A, escrow, 5_000_000_000, 4_000_000_000);
        tx.account(w_x, TOKEN_A, W, 0, 1_000_000_000);
        tx
    };
    claim(false).read(&decoders(), |d| {
        assert!(d.trade_legs().is_empty() && d.trades().is_empty());
    });
    claim(true).read(&decoders(), |d| {
        assert_eq!(booked(d), [(W, TOKEN_A, 1_000_000_000, 1_010_000)]);
    });
}

/// **A deposit for a receipt minted to the wallet reads as its buy**, as
/// a stake pool's deposit does: a mint is a side. The limit is the page's.
#[test]
fn a_deposit_for_a_minted_receipt_reads_as_its_buy() {
    let receipt = made_up(190);
    let (vault, v_sol, w_sol, w_r) = (made_up(191), made_up(192), made_up(193), made_up(194));
    let mut tx = Tx::new(W);
    tx.top(DARK, &[W, vault, w_sol, v_sol, w_r, receipt], vec![6]);
    tx.moves(2, w_sol, NATIVE_MINT, v_sol, W, 1_000_000_000);
    let mut mint_to = vec![7];
    mint_to.extend_from_slice(&950_000_000u64.to_le_bytes());
    tx.inner(2, TOKEN_PROGRAM, &[receipt, w_r, vault], mint_to);
    tx.account(w_sol, NATIVE_MINT, W, 1_000_000_000, 0);
    tx.account(v_sol, NATIVE_MINT, vault, 0, 1_000_000_000);
    tx.account(w_r, receipt, W, 0, 950_000_000);
    tx.read(&decoders(), |d| {
        assert_eq!(booked(d), [(W, receipt, 950_000_000, 1_000_000_000)]);
    });
}

/// **A wallet's own moves at the top level are no part of a branch**: the
/// split buy, its wallet also paying a 20,000-lamport tip at the top
/// level, books the 1,000,000 its two branches cost, not the tip.
#[test]
fn a_tip_is_no_part_of_a_branch() {
    let mut tx = split(false, (700_000, 7_000), (300_000, 3_000));
    let (tip, w_sol, rent) = (made_up(200), made_up(51), 2_039_280);
    tx.top(SYSTEM_PROGRAM, &[W, tip], system_transfer(20_000));
    tx.lamports(&[
        (W, 1_000_000_000, 999_975_000),
        (w_sol, rent + 1_000_000, rent),
        (tip, 1_000_000_000, 1_000_020_000),
    ]);
    tx.read(&decoders(), |d| {
        let t = d.main().unwrap();
        assert_eq!((t.base.atoms, t.quote.atoms), (10_000, 1_000_000));
        assert_eq!(
            t.unread,
            Some(Unread {
                base: 3_000,
                quote: 300_000
            })
        );
    });
}

/// A bot's instruction that calls the route for the wallet, then a venue
/// itself for another wallet, on another pair.
fn bot_route_then_venue() -> Tx {
    let (bot, w2) = (made_up(170), made_up(171));
    let (p1, p3) = (made_up(172), made_up(173));
    let mut tx = Tx::new(W);
    tx.top(bot, &[W, w2], vec![1]);
    tx.inner(2, ROUTE, &[W], vec![9]);
    tx.inner(
        3,
        VENUE,
        &[W, p1, NATIVE_MINT, TOKEN_A],
        swap(1_000_000, 50_000),
    );
    tx.inner(
        3,
        ROUTE,
        &[ROUTE],
        hop(VENUE, NATIVE_MINT, TOKEN_A, 1_000_000, 50_000),
    );
    tx.inner(
        2,
        VENUE,
        &[w2, p3, NATIVE_MINT, TOKEN_B],
        swap(2_000_000, 7_000),
    );
    tx
}

/// **A swap called beside a route is a trade of its own**, with the tree
/// known and with it guessed: under a guess, a later leg is a hop only of
/// the venue and the mints of a route leg not yet matched.
#[test]
fn a_swap_beside_a_route_is_a_trade_of_its_own() {
    let w2 = made_up(171);
    let want = [
        (W, TOKEN_A, 50_000, 1_000_000),
        (w2, TOKEN_B, 7_000, 2_000_000),
    ];
    bot_route_then_venue().read(&decoders(), |d| {
        assert_eq!(booked(d), want);
        assert!(d.trades().iter().all(|t| t.heights == Heights::Given));
    });
    let mut bare = bot_route_then_venue();
    bare.buf
        .calls
        .iter_mut()
        .filter(|c| c.inner.is_some())
        .for_each(|c| c.height = None);
    bare.read(&decoders(), |d| {
        assert_eq!(booked(d), want);
        assert!(d.trades().iter().all(|t| t.heights == Heights::Guessed));
    });
}

/// **Nested routes count once**: the outer route's leg is the trade, the
/// inner route's and the venue's legs are its hops. (With no heights and
/// no logs, the guessed tree gives the outer route's events to the inner
/// route's call, and the trade is counted twice, marked as a guess: the
/// page says so.)
#[test]
fn nested_routes_count_once() {
    let p1 = made_up(220);
    let mut tx = Tx::new(W);
    tx.top(ROUTE, &[W], vec![9]);
    tx.inner(2, ROUTE, &[W], vec![9]);
    tx.inner(
        3,
        VENUE,
        &[W, p1, NATIVE_MINT, TOKEN_A],
        swap(1_000_000, 50_000),
    );
    tx.inner(
        3,
        ROUTE,
        &[ROUTE],
        hop(VENUE, NATIVE_MINT, TOKEN_A, 1_000_000, 50_000),
    );
    tx.inner(
        2,
        ROUTE,
        &[ROUTE],
        hop(ROUTE, NATIVE_MINT, TOKEN_A, 1_000_000, 50_000),
    );
    tx.read(&decoders(), |d| {
        assert_eq!(booked(d), [(W, TOKEN_A, 50_000, 1_000_000)]);
    });
}

/// **An aggregator whose events do not read leaves its venues' legs as
/// the trade**, once.
#[test]
fn a_route_unread_leaves_its_venues_legs_as_the_trade() {
    let mut tx = routed();
    for c in tx.buf.calls.iter_mut() {
        if c.data.starts_with(&EVENT_TAG) && c.data.get(8) == Some(&1) {
            c.data[8] = 2;
        }
    }
    tx.read(&decoders(), |d| {
        assert_eq!(d.undecoded().len(), 1);
        assert_eq!(booked(d), [(W, TOKEN_B, 7_000, 1_000_000)]);
    });
}

// ---- One proof a rule: each the page states, each seen red on its
// ---- rule taken away.

/// A plain swap of the venue for `wallet`: SOL in, `atoms` of A out.
fn venue_buy(tx: &mut Tx, wallet: Address, pool: Address, sol: u64, atoms: u64) {
    tx.top(
        VENUE,
        &[wallet, pool, NATIVE_MINT, TOKEN_A],
        swap(sol, atoms),
    );
}

/// **A leg read from transfers that moves under a thousandth of what a
/// trade's leg moves of its mint is dust**: a keeper's one atom beside a
/// fill of 50,000.
#[test]
fn a_leg_under_a_thousandth_of_a_trades_mint_is_dust() {
    let (keeper, pool, q) = (made_up(240), made_up(241), made_up(242));
    let (k_sol, q_sol, q_a, k_a) = (made_up(243), made_up(244), made_up(245), made_up(246));
    let mut tx = Tx::new(W);
    venue_buy(&mut tx, W, pool, 1_000_000, 50_000);
    tx.top(DARK, &[keeper, q], vec![1]);
    tx.moves(2, k_sol, NATIVE_MINT, q_sol, keeper, 64);
    tx.moves(2, q_a, TOKEN_A, k_a, q, 1);
    tx.account(k_sol, NATIVE_MINT, keeper, 64, 0);
    tx.account(q_sol, NATIVE_MINT, q, 0, 64);
    tx.account(q_a, TOKEN_A, q, 1, 0);
    tx.account(k_a, TOKEN_A, keeper, 0, 1);
    tx.read(&decoders(), |d| {
        let roles: Vec<_> = d.trade_legs().iter().map(|l| (l.source, l.role)).collect();
        assert_eq!(
            roles,
            [
                (Source::Decoder(Kind::Venue), Role::Trade),
                (Source::Transfers, Role::Dust)
            ]
        );
        assert_eq!(booked(d), [(W, TOKEN_A, 50_000, 1_000_000)]);
    });
}

/// **A leg read from transfers under a decoder's leg's call is part of
/// that swap**: a venue that calls a helper no decoder reads, which moves
/// the swap's tokens, books one buy, not two.
#[test]
fn a_leg_under_a_decoders_leg_is_restated() {
    let helper = made_up(7);
    let (pool, w_sol, v_sol, v_a, w_a) = (
        made_up(250),
        made_up(251),
        made_up(252),
        made_up(253),
        made_up(254),
    );
    let mut tx = Tx::new(W);
    venue_buy(&mut tx, W, pool, 1_000_000, 50_000);
    tx.inner(2, helper, &[W, pool], vec![1]);
    tx.moves(3, w_sol, NATIVE_MINT, v_sol, W, 1_000_000);
    tx.moves(3, v_a, TOKEN_A, w_a, pool, 50_000);
    tx.account(w_sol, NATIVE_MINT, W, 1_000_000, 0);
    tx.account(v_sol, NATIVE_MINT, pool, 0, 1_000_000);
    tx.account(v_a, TOKEN_A, pool, 50_000, 0);
    tx.account(w_a, TOKEN_A, W, 0, 50_000);
    tx.read(&decoders(), |d| {
        let roles: Vec<_> = d.trade_legs().iter().map(|l| (l.source, l.role)).collect();
        assert_eq!(
            roles,
            [
                (Source::Decoder(Kind::Venue), Role::Trade),
                (Source::Transfers, Role::Restated)
            ]
        );
        assert_eq!(booked(d), [(W, TOKEN_A, 50_000, 1_000_000)]);
    });
}

/// **A hop gives its pool to one route leg**: a route with two hops of
/// one venue and pair, and one venue's leg under it, gives the pool to the
/// first and none to the second.
#[test]
fn a_hop_gives_its_pool_to_one_route_leg() {
    let p1 = made_up(12);
    let mut tx = Tx::new(W);
    tx.top(ROUTE, &[W], vec![9]);
    tx.inner(
        2,
        VENUE,
        &[W, p1, NATIVE_MINT, TOKEN_A],
        swap(600_000, 30_000),
    );
    tx.inner(
        2,
        ROUTE,
        &[ROUTE],
        hop(VENUE, NATIVE_MINT, TOKEN_A, 600_000, 30_000),
    );
    tx.inner(
        2,
        ROUTE,
        &[ROUTE],
        hop(VENUE, NATIVE_MINT, TOKEN_A, 400_000, 20_000),
    );
    tx.read(&decoders(), |d| {
        let pools: Vec<_> = d
            .trade_legs()
            .iter()
            .filter(|l| l.role == Role::Trade)
            .map(|l| l.leg.pool)
            .collect();
        assert_eq!(pools, [Some(p1), None]);
    });
}

/// **A router's account that sold what a wallet handed it sells for that
/// wallet**: the wallet hands its tokens to the router's account, which
/// sells them on the venue as itself, keeping none.
#[test]
fn a_routers_account_sells_for_the_wallet_that_handed_it_the_tokens() {
    let bot = made_up(8);
    let (router, r_a, r_sol, w_a, w_sol) = (
        made_up(13),
        made_up(14),
        made_up(15),
        made_up(16),
        made_up(17),
    );
    let (pool, v_a, v_sol) = (made_up(18), made_up(19), made_up(24));
    let mut tx = Tx::new(W);
    tx.top(bot, &[W, router], vec![1]);
    tx.moves(2, w_a, TOKEN_A, r_a, W, 4_000);
    tx.inner(
        2,
        VENUE,
        &[router, pool, TOKEN_A, NATIVE_MINT],
        swap(4_000, 400_000),
    );
    tx.moves(3, r_a, TOKEN_A, v_a, router, 4_000);
    tx.moves(3, v_sol, NATIVE_MINT, r_sol, pool, 400_000);
    tx.moves(2, r_sol, NATIVE_MINT, w_sol, router, 400_000);
    tx.account(w_a, TOKEN_A, W, 4_000, 0);
    tx.account(r_a, TOKEN_A, router, 0, 0);
    tx.account(r_sol, NATIVE_MINT, router, 0, 0);
    tx.account(w_sol, NATIVE_MINT, W, 0, 400_000);
    tx.read(&decoders(), |d| {
        let t = d.main().unwrap();
        assert_eq!(
            (t.wallet, t.by, t.direction),
            (W, Attribution::PassedOn, Direction::Sell)
        );
    });
}

/// A router's account between `payer`, whose side is `w`, and the venue:
/// `payer` hands it `paid` of `sold`, it swaps `swapped` of them for
/// `out` of `bought`, hands `cut` of those to a fee account and `back` to
/// `payer`, and keeps the rest.
fn through_a_router(
    payer: Address,
    (sold, paid, swapped): (Address, u64, u64),
    (bought, out, cut, back): (Address, u64, u64, u64),
) -> Tx {
    let (bot, router, fees) = (made_up(100), made_up(101), made_up(102));
    let (r_in, r_out, w_in, w_out, f_out) = (
        made_up(103),
        made_up(104),
        made_up(105),
        made_up(106),
        made_up(107),
    );
    let (pool, v_in, v_out) = (made_up(108), made_up(109), made_up(110));
    let mut tx = Tx::new(W);
    tx.top(bot, &[W, router], vec![1]);
    tx.moves(2, w_in, sold, r_in, payer, paid);
    tx.inner(2, VENUE, &[router, pool, sold, bought], swap(swapped, out));
    tx.moves(3, r_in, sold, v_in, router, swapped);
    tx.moves(3, v_out, bought, r_out, pool, out);
    tx.moves(2, r_out, bought, f_out, router, cut);
    tx.moves(2, r_out, bought, w_out, router, back);
    tx.account(w_in, sold, payer, paid, 0);
    tx.account(r_in, sold, router, 0, paid - swapped);
    tx.account(r_out, bought, router, 0, out - cut - back);
    tx.account(f_out, bought, fees, 0, cut);
    tx.account(w_out, bought, payer, 0, back);
    tx
}

/// **A router that takes its commission on the way still trades for the
/// wallet**: the wallet that signed paid what the router's account sold,
/// SOL as well as a token, and was paid most of what it bought. The
/// commission may go to an account of its own, stay with the router, or
/// come off what the wallet paid.
#[test]
fn a_router_that_takes_a_cut_trades_for_the_wallet() {
    let cases = [
        // Off the tokens bought with SOL, to a fee account.
        (
            (NATIVE_MINT, 900_000, 900_000),
            (TOKEN_A, 54_000, 500, 53_500),
            Direction::Buy,
        ),
        // The same, kept by the router.
        (
            (NATIVE_MINT, 900_000, 900_000),
            (TOKEN_A, 54_000, 0, 53_500),
            Direction::Buy,
        ),
        // Off the SOL paid.
        (
            (NATIVE_MINT, 900_000, 890_000),
            (TOKEN_A, 54_000, 0, 54_000),
            Direction::Buy,
        ),
        // Off the tokens sold, kept, and off the SOL they brought.
        (
            (TOKEN_A, 54_000, 53_500),
            (NATIVE_MINT, 900_000, 9_000, 891_000),
            Direction::Sell,
        ),
    ];
    for (sold, bought, direction) in cases {
        through_a_router(W, sold, bought).read(&decoders(), |d| {
            assert_eq!(d.trades().len(), 1, "{sold:?} {bought:?}");
            let t = d.main().unwrap();
            assert_eq!(
                (t.wallet, t.by, t.direction),
                (W, Attribution::PassedOn, direction),
                "{sold:?} {bought:?}"
            );
        });
    }
}

/// **What a router's account trades is a wallet's only where that wallet
/// signed and got most of it**: an account no one signed for that paid the
/// SOL and got the tokens is as well a pool the router swapped with, and a
/// wallet that got a small part of what was bought was paid a share.
#[test]
fn a_router_that_takes_a_cut_trades_for_no_other() {
    let sold = (NATIVE_MINT, 900_000, 900_000);
    for (payer, bought) in [
        (made_up(111), (TOKEN_A, 54_000, 500, 53_500)),
        (W, (TOKEN_A, 54_000, 500, 20_000)),
    ] {
        through_a_router(payer, sold, bought).read(&decoders(), |d| {
            let t = d.main().unwrap();
            assert_eq!(
                (t.wallet, t.by),
                (made_up(101), Attribution::Named),
                "{payer}"
            );
        });
    }
}

/// **A route of two swaps through a router's account is one trade of the
/// wallet's**, from the SOL it paid to the token it got, though no swap of
/// the two has both.
#[test]
fn a_route_of_a_router_that_takes_a_cut_is_the_wallets() {
    let (bot, router, fees) = (made_up(100), made_up(101), made_up(102));
    let (r_sol, r_a, r_b) = (made_up(103), made_up(104), made_up(105));
    let (w_sol, w_b, f_b) = (made_up(106), made_up(107), made_up(108));
    let (p1, v1_sol, v1_a) = (made_up(109), made_up(110), made_up(111));
    let (p2, v2_a, v2_b) = (made_up(112), made_up(113), made_up(114));
    let mut tx = Tx::new(W);
    tx.top(bot, &[W, router], vec![1]);
    tx.moves(2, w_sol, NATIVE_MINT, r_sol, W, 900_000);
    tx.inner(
        2,
        VENUE,
        &[router, p1, NATIVE_MINT, TOKEN_A],
        swap(900_000, 54_000),
    );
    tx.moves(3, r_sol, NATIVE_MINT, v1_sol, router, 900_000);
    tx.moves(3, v1_a, TOKEN_A, r_a, p1, 54_000);
    tx.inner(
        2,
        VENUE,
        &[router, p2, TOKEN_A, TOKEN_B],
        swap(54_000, 7_000),
    );
    tx.moves(3, r_a, TOKEN_A, v2_a, router, 54_000);
    tx.moves(3, v2_b, TOKEN_B, r_b, p2, 7_000);
    tx.moves(2, r_b, TOKEN_B, f_b, router, 70);
    tx.moves(2, r_b, TOKEN_B, w_b, router, 6_930);
    tx.account(w_sol, NATIVE_MINT, W, 900_000, 0);
    tx.account(w_b, TOKEN_B, W, 0, 6_930);
    tx.account(f_b, TOKEN_B, fees, 0, 70);
    for (a, mint) in [(r_sol, NATIVE_MINT), (r_a, TOKEN_A), (r_b, TOKEN_B)] {
        tx.account(a, mint, router, 0, 0);
    }
    tx.read(&decoders(), |d| {
        assert_eq!(d.trades().len(), 1);
        let t = d.main().unwrap();
        assert_eq!(
            (t.wallet, t.by, t.direction, t.part),
            (W, Attribution::PassedOn, Direction::Buy, Part::Whole)
        );
        assert_eq!((t.base.mint, t.base.atoms), (TOKEN_B, 7_000));
        assert_eq!((t.quote.mint, t.quote.atoms), (NATIVE_MINT, 900_000));
    });
}

/// **A pool that keeps its tokens in another program's vaults is no wallet
/// that sold for the router**: the vault pays the pool's side in a call the
/// swap's own call made, so that move is the swap's, and the route through
/// that pool is one trade of the wallet that paid it. The SOL it ends in
/// reaches the wallet as its wrapped account is closed, which no transfer
/// says.
#[test]
fn a_vault_that_pays_a_pools_side_is_no_wallet() {
    let (bot, router) = (made_up(100), made_up(101));
    let (vaults, keeper) = (made_up(102), made_up(103));
    let (r_a, r_b, r_sol) = (made_up(104), made_up(105), made_up(106));
    let (p1, v1_a, v1_b) = (made_up(107), made_up(108), made_up(109));
    let (p2, v2_b, v2_sol) = (made_up(110), made_up(111), made_up(112));
    let w_a = made_up(113);
    let mut tx = Tx::new(W);
    tx.top(bot, &[W, router], vec![1]);
    tx.moves(2, w_a, TOKEN_A, r_a, W, 4_000);
    tx.inner(
        2,
        VENUE,
        &[router, p1, TOKEN_A, TOKEN_B],
        swap(4_000, 7_000),
    );
    tx.moves(3, r_a, TOKEN_A, v1_a, router, 4_000);
    tx.inner(3, vaults, &[keeper, v1_b, r_b], vec![2]);
    tx.moves(4, v1_b, TOKEN_B, r_b, keeper, 7_000);
    tx.inner(
        2,
        VENUE,
        &[router, p2, TOKEN_B, NATIVE_MINT],
        swap(7_000, 900_000),
    );
    tx.moves(3, r_b, TOKEN_B, v2_b, router, 7_000);
    tx.moves(3, v2_sol, NATIVE_MINT, r_sol, p2, 900_000);
    tx.account(w_a, TOKEN_A, W, 4_000, 0);
    tx.account(v1_b, TOKEN_B, keeper, 7_000, 0);
    tx.account(r_a, TOKEN_A, router, 0, 0);
    tx.account(r_b, TOKEN_B, router, 0, 0);
    tx.account(r_sol, NATIVE_MINT, router, 0, 0);
    // The fee paid, and the SOL of the closed account in.
    tx.lamports(&[(W, 1_000_000_000, 1_000_000_000 - 5_000 + 900_000)]);
    tx.read(&decoders(), |d| {
        assert!(d
            .trades()
            .iter()
            .all(|t| (t.wallet, t.by) == (W, Attribution::PassedOn)));
        let t = d.main().unwrap();
        assert_eq!((t.direction, t.base.mint), (Direction::Sell, TOKEN_A));
    });
}

/// **A pool whose vault the swap before paid is no wallet**: a router's
/// account swaps the wallet's SOL for a middle coin that the first pool pays
/// straight into the vault of the second, whose vaults an authority owns that
/// no record names. The buy is the wallet's, in one trade, and no leg is the
/// authority's.
#[test]
fn a_pools_vault_the_swap_before_paid_into_is_no_wallet() {
    let (bot, router, authority) = (made_up(100), made_up(101), made_up(102));
    let (r_sol, r_b, w_sol, w_b) = (made_up(103), made_up(104), made_up(105), made_up(106));
    let (p1, v1_sol, v1_a) = (made_up(107), made_up(108), made_up(109));
    let (p2, v2_a, v2_b) = (made_up(110), made_up(111), made_up(112));
    let mut tx = Tx::new(W);
    tx.top(bot, &[W, router], vec![1]);
    tx.moves(2, w_sol, NATIVE_MINT, r_sol, W, 900_000);
    tx.inner(
        2,
        VENUE,
        &[router, p1, NATIVE_MINT, TOKEN_A],
        swap(900_000, 54_000),
    );
    tx.moves(3, r_sol, NATIVE_MINT, v1_sol, router, 900_000);
    tx.moves(3, v1_a, TOKEN_A, v2_a, p1, 54_000);
    tx.inner(
        2,
        VENUE,
        &[router, p2, TOKEN_A, TOKEN_B],
        swap(54_000, 7_000),
    );
    tx.moves(3, v2_b, TOKEN_B, r_b, authority, 7_000);
    tx.moves(2, r_b, TOKEN_B, w_b, router, 7_000);
    tx.account(w_sol, NATIVE_MINT, W, 900_000, 0);
    tx.account(w_b, TOKEN_B, W, 0, 7_000);
    tx.account(v2_a, TOKEN_A, authority, 0, 54_000);
    tx.account(v2_b, TOKEN_B, authority, 7_000, 0);
    tx.account(r_sol, NATIVE_MINT, router, 0, 0);
    tx.account(r_b, TOKEN_B, router, 0, 0);
    tx.read(&decoders(), |d| {
        assert!(d.trade_legs().iter().all(|l| l.wallet != authority));
        assert_eq!(booked(d), [(W, TOKEN_B, 7_000, 900_000)]);
        assert_eq!(d.main().unwrap().by, Attribution::PassedOn);
    });
}

/// **A route of several swaps through a router's account is its wallet's in
/// every leg**, the branch through a middle coin with the one beside it: the
/// wallet, which a relayer signed for, hands in what the route sells, and only
/// the legs that end it hand anything back.
#[test]
fn a_split_route_through_a_routers_account_is_one_trade() {
    let (bot, router, relayer) = (made_up(100), made_up(101), made_up(107));
    let (r_a, r_b, r_sol) = (made_up(102), made_up(103), made_up(104));
    let (w_a, w_sol) = (made_up(105), made_up(106));
    let pools: [(Address, Address, Address); 3] = std::array::from_fn(|i| {
        let n = 110 + 3 * i as u8;
        (made_up(n), made_up(n + 1), made_up(n + 2))
    });
    let mut tx = Tx::new(relayer);
    tx.top(bot, &[relayer, router], vec![1]);
    tx.moves(2, w_a, TOKEN_A, r_a, W, 4_000);
    for (pool, (from, paid), (to, got)) in [
        (pools[0], (TOKEN_A, 3_000), (TOKEN_B, 7_000)),
        (pools[1], (TOKEN_A, 1_000), (NATIVE_MINT, 300_000)),
        (pools[2], (TOKEN_B, 7_000), (NATIVE_MINT, 900_000)),
    ] {
        let of = |mint| match mint {
            TOKEN_A => r_a,
            TOKEN_B => r_b,
            _ => r_sol,
        };
        tx.inner(2, VENUE, &[router, pool.0, from, to], swap(paid, got));
        tx.moves(3, of(from), from, pool.1, router, paid);
        tx.moves(3, pool.2, to, of(to), pool.0, got);
    }
    tx.moves(2, r_sol, NATIVE_MINT, w_sol, router, 1_200_000);
    tx.account(w_a, TOKEN_A, W, 4_000, 0);
    tx.account(w_sol, NATIVE_MINT, W, 0, 1_200_000);
    for (a, mint) in [(r_sol, NATIVE_MINT), (r_a, TOKEN_A), (r_b, TOKEN_B)] {
        tx.account(a, mint, router, 0, 0);
    }
    tx.read(&decoders(), |d| {
        assert!(d
            .trade_legs()
            .iter()
            .filter(|l| l.role == Role::Trade)
            .all(|l| (l.wallet, l.by) == (W, Attribution::PassedOn)));
        assert_eq!(booked(d), [(W, TOKEN_A, 4_000, 1_200_000)]);
        assert_eq!(d.main().unwrap().direction, Direction::Sell);
    });
}

/// **An account that fills two wallets' orders in one instruction runs no
/// route of theirs**, though the second sells the coin the first bought:
/// each wallet's trade is its own.
#[test]
fn two_wallets_orders_filled_by_one_account_are_no_route() {
    let (bot, filler) = (made_up(100), made_up(101));
    let (one, two) = (made_up(102), made_up(103));
    let (f_sol, f_a) = (made_up(104), made_up(105));
    let (one_sol, one_a, two_a, two_sol) = (made_up(106), made_up(107), made_up(108), made_up(109));
    let (p1, v1_sol, v1_a) = (made_up(110), made_up(111), made_up(112));
    let (p2, v2_a, v2_sol) = (made_up(113), made_up(114), made_up(115));
    let mut tx = Tx::new(W);
    tx.top(bot, &[W, filler], vec![1]);
    tx.moves(2, one_sol, NATIVE_MINT, f_sol, one, 900_000);
    tx.inner(
        2,
        VENUE,
        &[filler, p1, NATIVE_MINT, TOKEN_A],
        swap(900_000, 4_000),
    );
    tx.moves(3, f_sol, NATIVE_MINT, v1_sol, filler, 900_000);
    tx.moves(3, v1_a, TOKEN_A, f_a, p1, 4_000);
    tx.moves(2, f_a, TOKEN_A, one_a, filler, 4_000);
    tx.moves(2, two_a, TOKEN_A, f_a, two, 3_000);
    tx.inner(
        2,
        VENUE,
        &[filler, p2, TOKEN_A, NATIVE_MINT],
        swap(3_000, 600_000),
    );
    tx.moves(3, f_a, TOKEN_A, v2_a, filler, 3_000);
    tx.moves(3, v2_sol, NATIVE_MINT, f_sol, p2, 600_000);
    tx.moves(2, f_sol, NATIVE_MINT, two_sol, filler, 600_000);
    tx.account(one_sol, NATIVE_MINT, one, 900_000, 0);
    tx.account(one_a, TOKEN_A, one, 0, 4_000);
    tx.account(two_a, TOKEN_A, two, 3_000, 0);
    tx.account(two_sol, NATIVE_MINT, two, 0, 600_000);
    tx.account(f_sol, NATIVE_MINT, filler, 0, 0);
    tx.account(f_a, TOKEN_A, filler, 0, 0);
    tx.read(&decoders(), |d| {
        assert_eq!(
            booked(d),
            [
                (one, TOKEN_A, 4_000, 900_000),
                (two, TOKEN_A, 3_000, 600_000)
            ]
        );
    });
}

/// **A router's account that was handed tokens by one wallet and handed
/// what it bought to another is no one's hand-off**: the trade stays the
/// account's own.
#[test]
fn a_hand_off_from_one_wallet_to_another_is_none() {
    let bot = made_up(9);
    let (w1, w2, router) = (made_up(25), made_up(26), made_up(27));
    let (w1_a, w2_b, r_a, r_b) = (made_up(28), made_up(29), made_up(36), made_up(37));
    let (pool, v_a, v_b) = (made_up(38), made_up(39), made_up(47));
    let mut tx = Tx::new(W);
    tx.top(bot, &[W, router], vec![1]);
    tx.moves(2, w1_a, TOKEN_A, r_a, w1, 4_000);
    tx.inner(
        2,
        VENUE,
        &[router, pool, TOKEN_A, TOKEN_B],
        swap(4_000, 300),
    );
    tx.moves(3, r_a, TOKEN_A, v_a, router, 4_000);
    tx.moves(3, v_b, TOKEN_B, r_b, pool, 300);
    tx.moves(2, r_b, TOKEN_B, w2_b, router, 300);
    tx.account(w1_a, TOKEN_A, w1, 4_000, 0);
    tx.account(w2_b, TOKEN_B, w2, 0, 300);
    tx.account(r_a, TOKEN_A, router, 0, 0);
    tx.account(r_b, TOKEN_B, router, 0, 0);
    tx.read(&decoders(), |d| {
        let t = d.main().unwrap();
        assert_eq!((t.wallet, t.by), (router, Attribution::Named));
    });
}

/// **The main trade is the fee payer's**, though another wallet's comes
/// first.
#[test]
fn the_main_trade_is_the_fee_payers() {
    let (w2, p1) = (made_up(230), made_up(231));
    let mut tx = Tx::new(W);
    tx.top(VENUE, &[w2, p1, TOKEN_A, NATIVE_MINT], swap(9_000, 90_000));
    venue_buy(&mut tx, W, p1, 100_000, 9_900);
    tx.read(&decoders(), |d| {
        assert_eq!(d.trades().len(), 2);
        assert_eq!(d.main().unwrap().wallet, W);
        assert_eq!(d.co_trades().next().unwrap().wallet, w2);
    });
}

/// A program no decoder reads, for `W` against `pool`: its moves are
/// `(source, mint, destination, authority, atoms)`, each account's owner
/// in `owners`.
fn dark(
    moves: &[(Address, Address, Address, Address, u64)],
    owners: &[(Address, Address, Address)],
) -> Tx {
    let mut tx = Tx::new(W);
    tx.top(DARK, &[W, made_up(48)], vec![1]);
    for &(from, mint, to, authority, atoms) in moves {
        tx.moves(2, from, mint, to, authority, atoms);
    }
    for &(account, mint, owner) in owners {
        tx.account(account, mint, owner, 0, 0);
    }
    tx
}

/// **A pool's fee minted in its shares is no side**: a swap that also
/// mints a third mint to a fee account neither transfer names is the swap
/// of the two others.
#[test]
fn a_pools_fee_minted_in_shares_is_no_side() {
    let (pool, fee, shares) = (made_up(49), made_up(50), made_up(59));
    let (w_sol, v_sol, v_a, w_a, fee_s) = (
        made_up(60),
        made_up(67),
        made_up(68),
        made_up(69),
        made_up(74),
    );
    let mut tx = dark(
        &[
            (w_sol, NATIVE_MINT, v_sol, W, 1_000_000),
            (v_a, TOKEN_A, w_a, pool, 50_000),
        ],
        &[
            (w_sol, NATIVE_MINT, W),
            (v_sol, NATIVE_MINT, pool),
            (v_a, TOKEN_A, pool),
            (w_a, TOKEN_A, W),
            (fee_s, shares, fee),
        ],
    );
    let mut mint_to = vec![7];
    mint_to.extend_from_slice(&5u64.to_le_bytes());
    tx.inner(2, TOKEN_PROGRAM, &[shares, fee_s, pool], mint_to);
    tx.read(&decoders(), |d| {
        assert_eq!(booked(d), [(W, TOKEN_A, 50_000, 1_000_000)]);
    });
}

/// **Lamports and a token one owner sends both of are a deposit**: the
/// wallet sends the vault lamports and tokens, and the vault hands some
/// tokens back; no swap.
#[test]
fn lamports_and_a_token_one_owner_sends_are_no_swap() {
    let (vault, w_a, v_a) = (made_up(75), made_up(76), made_up(77));
    let mut tx = Tx::new(W);
    tx.top(DARK, &[W, vault], vec![1]);
    tx.inner(2, SYSTEM_PROGRAM, &[W, vault], system_transfer(16_544));
    tx.moves(2, w_a, TOKEN_A, v_a, W, 100);
    tx.moves(2, v_a, TOKEN_A, w_a, vault, 10);
    tx.account(w_a, TOKEN_A, W, 100, 10);
    tx.account(v_a, TOKEN_A, vault, 0, 90);
    tx.read(&decoders(), |d| {
        assert!(d.trade_legs().is_empty(), "{:#?}", d.trade_legs());
    });
}

/// **Under a guess, a hop is of its own instruction**: a route whose hop
/// names the venue and pair of another wallet's swap in the next
/// instruction, both instructions guessed, leaves that swap a trade.
#[test]
fn under_a_guess_a_hop_is_of_its_own_instruction() {
    let (w2, p1, w2_sol, v_sol) = (made_up(78), made_up(79), made_up(84), made_up(85));
    let mut tx = Tx::new(W);
    tx.top(ROUTE, &[W], vec![9]);
    tx.inner(
        2,
        ROUTE,
        &[ROUTE],
        hop(VENUE, NATIVE_MINT, TOKEN_A, 1_000_000, 50_000),
    );
    venue_buy(&mut tx, w2, p1, 2_000_000, 90_000);
    tx.moves(2, w2_sol, NATIVE_MINT, v_sol, w2, 2_000_000);
    for c in tx.buf.calls.iter_mut().filter(|c| c.inner.is_some()) {
        c.height = None;
    }
    tx.read(&decoders(), |d| {
        assert_eq!(
            booked(d),
            [
                (W, TOKEN_A, 50_000, 1_000_000),
                (w2, TOKEN_A, 90_000, 2_000_000)
            ]
        );
    });
}

/// **What a Token-2022 fee held back is not what the swapper got**: the
/// pool sends 1,000 with a fee of 10 held back; the swap's output is 990.
#[test]
fn a_token_2022_fee_held_back_is_not_received() {
    let (pool, w_sol, v_sol, v_a, w_a) = (
        made_up(86),
        made_up(87),
        made_up(88),
        made_up(89),
        made_up(99),
    );
    let mut tx = dark(
        &[(w_sol, NATIVE_MINT, v_sol, W, 50_000)],
        &[
            (w_sol, NATIVE_MINT, W),
            (v_sol, NATIVE_MINT, pool),
            (v_a, TOKEN_A, pool),
            (w_a, TOKEN_A, W),
        ],
    );
    let mut with_fee = vec![26, 1];
    with_fee.extend_from_slice(&1_000u64.to_le_bytes());
    with_fee.push(6);
    with_fee.extend_from_slice(&10u64.to_le_bytes());
    tx.inner(2, TOKEN_2022_PROGRAM, &[v_a, TOKEN_A, w_a, pool], with_fee);
    tx.read(&decoders(), |d| {
        assert_eq!(booked(d), [(W, TOKEN_A, 990, 50_000)]);
    });
}

/// **Where neither side's accounts move elsewhere, the one that signed
/// is the swapper**: the pool pays out first, and the wallet, which
/// signed, is still the one that bought.
#[test]
fn where_nothing_else_tells_the_signer_is_the_swapper() {
    let (pool, w_sol, v_sol, v_a, w_a) = (
        made_up(100),
        made_up(109),
        made_up(115),
        made_up(116),
        made_up(117),
    );
    let tx = dark(
        &[
            (v_a, TOKEN_A, w_a, pool, 50_000),
            (w_sol, NATIVE_MINT, v_sol, W, 1_000_000),
        ],
        &[
            (w_sol, NATIVE_MINT, W),
            (v_sol, NATIVE_MINT, pool),
            (v_a, TOKEN_A, pool),
            (w_a, TOKEN_A, W),
        ],
    );
    tx.read(&decoders(), |d| {
        let t = d.main().unwrap();
        assert_eq!(
            (t.wallet, t.direction, t.base.atoms),
            (W, Direction::Buy, 50_000)
        );
    });
}

/// **Legs that loop back through their start mint are a trade a leg**:
/// the wallet buys A with SOL, sells it back for SOL, and buys B with
/// SOL. The three are linked, but B was paid 2,000,000 and no more: the
/// loop is no clean route, and each leg is its own trade. The loop's own
/// two legs are marked as a round trip's, the buy of B is not.
#[test]
fn legs_that_loop_back_are_a_trade_a_leg() {
    let (p1, p2) = (made_up(118), made_up(119));
    let mut tx = Tx::new(W);
    tx.top(
        VENUE,
        &[W, p1, NATIVE_MINT, TOKEN_A],
        swap(1_000_000, 50_000),
    );
    tx.top(VENUE, &[W, p1, TOKEN_A, NATIVE_MINT], swap(50_000, 990_000));
    tx.top(
        VENUE,
        &[W, p2, NATIVE_MINT, TOKEN_B],
        swap(2_000_000, 7_000),
    );
    tx.read(&decoders(), |d| {
        let trades: Vec<_> = d
            .trades()
            .iter()
            .map(|t| {
                (
                    t.part,
                    t.direction,
                    t.base.mint,
                    t.base.atoms,
                    t.quote.atoms,
                )
            })
            .collect();
        assert_eq!(
            trades,
            [
                (Part::RoundTrip, Direction::Buy, TOKEN_A, 50_000, 1_000_000),
                (Part::RoundTrip, Direction::Sell, TOKEN_A, 50_000, 990_000),
                (Part::Leg, Direction::Buy, TOKEN_B, 7_000, 2_000_000)
            ]
        );
    });
}

/// **A fork is a trade a leg with a quote side**: the wallet sells A for
/// SOL, then buys B and buys a third token with that SOL; three trades,
/// none of them a round trip's.
/// Linked legs with no quote side make none: B to A, then A to a third
/// token and to a fourth, all between tokens.
#[test]
fn a_fork_is_a_trade_a_leg_with_a_quote_side() {
    let (p1, p2, p3, third) = (made_up(120), made_up(126), made_up(127), made_up(128));
    let mut tx = Tx::new(W);
    tx.top(
        VENUE,
        &[W, p1, TOKEN_A, NATIVE_MINT],
        swap(50_000, 2_000_000),
    );
    tx.top(
        VENUE,
        &[W, p2, NATIVE_MINT, TOKEN_B],
        swap(1_000_000, 7_000),
    );
    tx.top(
        VENUE,
        &[W, p3, NATIVE_MINT, third],
        swap(1_000_000, 150_000),
    );
    tx.read(&decoders(), |d| {
        assert_eq!(
            booked(d),
            [
                (W, TOKEN_A, 50_000, 2_000_000),
                (W, TOKEN_B, 7_000, 1_000_000),
                (W, third, 150_000, 1_000_000)
            ]
        );
        assert!(d.trades().iter().all(|t| t.part == Part::Leg));
    });
    let fourth = made_up(129);
    let mut no_quote = Tx::new(W);
    no_quote.top(VENUE, &[W, p1, TOKEN_B, TOKEN_A], swap(7_000, 50_000));
    no_quote.top(VENUE, &[W, p2, TOKEN_A, third], swap(20_000, 150_000));
    no_quote.top(VENUE, &[W, p3, TOKEN_A, fourth], swap(30_000, 900));
    no_quote.read(&decoders(), |d| {
        assert!(d.trades().is_empty(), "{:#?}", d.trades());
    });
}

/// **Between two tokens neither of which is a quote, a venue that says
/// which of its two mints its pool prices types the swap**: one into that
/// mint is its buy, one out of it its sale; where the venue does not say,
/// the swap is the sale of what went in. Seen red on the venue's word
/// taken away (a buy read as the sale of the mint paid).
#[test]
fn a_pools_base_types_a_swap_between_two_tokens() {
    let (pool, w_a, w_b) = (made_up(50), made_up(51), made_up(52));
    for (said, direction, base, quote) in [
        (Some(1u8), Direction::Buy, TOKEN_B, TOKEN_A),
        (Some(2), Direction::Sell, TOKEN_A, TOKEN_B),
        (None, Direction::Sell, TOKEN_A, TOKEN_B),
    ] {
        let mut tx = Tx::new(W);
        let mut data = swap(3_000, 70_000);
        if let Some(said) = said {
            data.extend_from_slice(&5u64.to_le_bytes());
            data.extend_from_slice(&6u64.to_le_bytes());
            data.push(said);
        }
        tx.top(VENUE, &[W, pool, TOKEN_A, TOKEN_B], data);
        tx.account(w_a, TOKEN_A, W, 3_000, 0);
        tx.account(w_b, TOKEN_B, W, 0, 70_000);
        tx.read(&decoders(), |d| {
            let [t] = d.trades() else {
                panic!("{said:?}: one trade, read {:?}", d.trades());
            };
            assert_eq!(
                (t.direction, t.base.mint, t.quote.mint, t.part),
                (direction, base, quote, Part::Whole),
                "{said:?}"
            );
            let atoms = if base == TOKEN_B { 70_000 } else { 3_000 };
            assert_eq!(t.base.atoms, atoms, "{said:?}");
        });
    }
}

/// The venue's swap, its data saying which of its mints the pool prices
/// where `said` is some: 1 the mint out, 2 the mint in.
fn said_swap(amount_in: u64, amount_out: u64, said: Option<u8>) -> Vec<u8> {
    let mut data = swap(amount_in, amount_out);
    if let Some(said) = said {
        data.extend_from_slice(&5u64.to_le_bytes());
        data.extend_from_slice(&6u64.to_le_bytes());
        data.push(said);
    }
    data
}

/// **A route's leg says the mint its hop's pool prices**: a swap of A for
/// B on a venue that says its pool prices B is the buy of B, called
/// directly or as the hop of an aggregator, whose own leg names no such
/// mint. Seen red on the hop's word not carried to the route's leg (the
/// routed swap read as the sale of A).
#[test]
fn a_routes_leg_takes_the_mint_its_hops_pool_prices() {
    let (pool, w_a, w_b, v_a, v_b) = (
        made_up(50),
        made_up(51),
        made_up(52),
        made_up(53),
        made_up(54),
    );
    let mut direct = Tx::new(W);
    direct.top(
        VENUE,
        &[W, pool, TOKEN_A, TOKEN_B],
        said_swap(3_000, 70_000, Some(1)),
    );
    let mut routed = Tx::new(W);
    routed.top(ROUTE, &[W, w_a, w_b], vec![9]);
    routed.inner(
        2,
        VENUE,
        &[W, pool, TOKEN_A, TOKEN_B],
        said_swap(3_000, 70_000, Some(1)),
    );
    routed.inner(
        2,
        ROUTE,
        &[ROUTE],
        hop(VENUE, TOKEN_A, TOKEN_B, 3_000, 70_000),
    );
    for (what, mut tx) in [("direct", direct), ("routed", routed)] {
        tx.moves(3, w_a, TOKEN_A, v_a, W, 3_000);
        tx.moves(3, v_b, TOKEN_B, w_b, pool, 70_000);
        tx.account(w_a, TOKEN_A, W, 3_000, 0);
        tx.account(w_b, TOKEN_B, W, 0, 70_000);
        tx.read(&decoders(), |d| {
            let [t] = d.trades() else {
                panic!("{what}: one trade, read {:?}", d.trades());
            };
            assert_eq!(
                (t.direction, t.base.mint, t.quote.mint, t.base.atoms),
                (Direction::Buy, TOKEN_B, TOKEN_A, 70_000),
                "{what}"
            );
        });
    }
}

/// **The mint a split's pools price types it whatever the order of its
/// branches**: A for B over two branches, one on a venue that says its
/// pool prices B, one on a venue that says nothing, is the buy of B
/// either way round. Seen red on the rule read off the last leg alone,
/// and off the first leg alone.
#[test]
fn a_splits_branches_type_it_in_any_order() {
    for order in [[Some(1u8), None], [None, Some(1u8)]] {
        let (p1, p2, w_a, w_b) = (made_up(55), made_up(56), made_up(57), made_up(58));
        let mut tx = Tx::new(W);
        tx.top(ROUTE, &[W, w_a, w_b], vec![9]);
        tx.inner(
            2,
            VENUE,
            &[W, p1, TOKEN_A, TOKEN_B],
            said_swap(1_000, 30_000, order[0]),
        );
        tx.inner(
            2,
            VENUE,
            &[W, p2, TOKEN_A, TOKEN_B],
            said_swap(2_000, 60_000, order[1]),
        );
        tx.account(w_a, TOKEN_A, W, 3_000, 0);
        tx.account(w_b, TOKEN_B, W, 0, 90_000);
        tx.read(&decoders(), |d| {
            let [t] = d.trades() else {
                panic!("{order:?}: one trade, read {:?}", d.trades());
            };
            assert_eq!(
                (t.direction, t.base.mint, t.base.atoms, t.quote.atoms),
                (Direction::Buy, TOKEN_B, 90_000, 3_000),
                "{order:?}"
            );
        });
    }
}

/// **A route's leg that names its pool takes only a hop of that pool, or
/// one that names none**: two hops of A for B on one venue, under a route
/// that names each hop's pool; the first on P1, whose call writes no leg,
/// the second on P2, which says its reserves after. P2's reserves are its
/// own route leg's, and P1's leg takes none. Seen red on a route leg that
/// names its pool taking the first hop of its venue and mints.
#[test]
fn a_route_leg_naming_its_pool_takes_no_other_pools_hop() {
    let (p1, p2, w_a, w_b) = (made_up(60), made_up(61), made_up(62), made_up(63));
    let pooled = |from_to: (u64, u64), pool: Address| {
        let mut e = hop(VENUE, TOKEN_A, TOKEN_B, from_to.0, from_to.1);
        e.extend_from_slice(pool.as_ref());
        e
    };
    let mut tx = Tx::new(W);
    tx.top(ROUTE, &[W, w_a, w_b], vec![9]);
    // The first hop's venue call says no swap: no leg.
    tx.inner(2, VENUE, &[W, p1, TOKEN_A, TOKEN_B], vec![0]);
    tx.inner(2, ROUTE, &[ROUTE], pooled((1_000, 30_000), p1));
    let mut second = swap(2_000, 60_000);
    second.extend_from_slice(&777u64.to_le_bytes());
    second.extend_from_slice(&888u64.to_le_bytes());
    tx.inner(2, VENUE, &[W, p2, TOKEN_A, TOKEN_B], second);
    tx.inner(2, ROUTE, &[ROUTE], pooled((2_000, 60_000), p2));
    tx.account(w_a, TOKEN_A, W, 3_000, 0);
    tx.account(w_b, TOKEN_B, W, 0, 90_000);
    tx.read(&decoders(), |d| {
        let route_legs: Vec<_> = d
            .trade_legs()
            .iter()
            .filter(|l| l.role == Role::Trade)
            .map(|l| (l.leg.pool, l.leg.reserves_after))
            .collect();
        assert_eq!(route_legs, [(Some(p1), None), (Some(p2), Some([777, 888]))]);
    });
}

/// **A split whose pools price both its mints is the sale of what it
/// started from**: A for B over two branches, one on a pool that says it
/// prices A, the other on one that says it prices B, in either order, is
/// the sale of A. Seen red on the rule that reads a buy of B wherever a
/// leg paying out B says its pool prices B.
#[test]
fn a_split_whose_pools_price_both_mints_is_the_sale_of_the_first() {
    for order in [[Some(2u8), Some(1u8)], [Some(1u8), Some(2u8)]] {
        let (p1, p2, w_a, w_b) = (made_up(64), made_up(65), made_up(66), made_up(67));
        let mut tx = Tx::new(W);
        tx.top(ROUTE, &[W, w_a, w_b], vec![9]);
        tx.inner(
            2,
            VENUE,
            &[W, p1, TOKEN_A, TOKEN_B],
            said_swap(1_000, 30_000, order[0]),
        );
        tx.inner(
            2,
            VENUE,
            &[W, p2, TOKEN_A, TOKEN_B],
            said_swap(2_000, 60_000, order[1]),
        );
        tx.account(w_a, TOKEN_A, W, 3_000, 0);
        tx.account(w_b, TOKEN_B, W, 0, 90_000);
        tx.read(&decoders(), |d| {
            let [t] = d.trades() else {
                panic!("{order:?}: one trade, read {:?}", d.trades());
            };
            assert_eq!(
                (t.direction, t.base.mint, t.base.atoms, t.quote.atoms),
                (Direction::Sell, TOKEN_A, 3_000, 90_000),
                "{order:?}"
            );
        });
    }
}

/// The System program's `Transfer` or `CreateAccount` (with no space and
/// the System program as owner) of `lamports`.
fn system(tag: u32, lamports: u64) -> Vec<u8> {
    let mut d = tag.to_le_bytes().to_vec();
    d.extend_from_slice(&lamports.to_le_bytes());
    if tag == 0 {
        d.extend_from_slice(&0u64.to_le_bytes());
        d.extend_from_slice(SYSTEM_PROGRAM.as_ref());
    }
    d
}

/// A withdrawal of `lamports`: a `u32` tag, then the lamports.
fn withdraw(tag: u32, lamports: u64) -> Vec<u8> {
    let mut d = tag.to_le_bytes().to_vec();
    d.extend_from_slice(&lamports.to_le_bytes());
    d
}

fn emptied_of(
    d: &Decoded,
    tx: &TxBuf,
) -> Vec<(Emptying, Address, Address, Option<Address>, u64, Address)> {
    let key = |k: u8| tx.keys[k as usize];
    d.emptied()
        .iter()
        .map(|e| {
            (
                e.kind,
                key(e.account),
                key(e.recipient),
                e.authority.map(key),
                e.lamports,
                key(e.funder),
            )
        })
        .collect()
}

fn funded_of(d: &Decoded, tx: &TxBuf) -> Vec<Address> {
    d.funding_emptied()
        .map(|e| tx.keys[e.recipient as usize])
        .collect()
}

/// **A stake account made and withdrawn in one transaction funds the
/// wallet from its payer**: the payer creates the account and puts in the
/// most, its withdrawer withdraws all of it into an empty wallet; the
/// withdrawal is no System transfer, and the funding candidates have it.
#[test]
fn a_stake_account_made_and_withdrawn_funds_the_wallet_from_its_payer() {
    let (stake, wallet, friend, clock, history, withdrawer) = (
        made_up(100),
        made_up(101),
        made_up(102),
        made_up(103),
        made_up(104),
        made_up(99),
    );
    let mut tx = Tx::new(W);
    tx.top(SYSTEM_PROGRAM, &[W, stake], system(0, 3_000_000));
    tx.top(SYSTEM_PROGRAM, &[friend, stake], system(2, 1_000_000));
    tx.top(
        STAKE_PROGRAM,
        &[stake, wallet, clock, history, withdrawer],
        withdraw(4, 4_000_000),
    );
    tx.lamports(&[(stake, 0, 0), (wallet, 0, 4_000_000)]);
    let buf = tx.buf.clone();
    tx.read(&decoders(), |d| {
        assert_eq!(
            emptied_of(d, &buf),
            [(
                Emptying::Stake,
                stake,
                wallet,
                Some(withdrawer),
                4_000_000,
                W
            )]
        );
        assert_eq!(funded_of(d, &buf), [wallet]);
        assert_eq!(d.funding().count(), 0);
        assert_eq!(d.emptied()[0].at, CallAt::top(2));
        assert_eq!(d.emptied()[0].recipient_owner, Some(wallet));
    });
}

/// **An account that held lamports before is its authority's**, and a
/// wallet that withdraws to itself what another put in for it did not
/// fund itself: the account did.
#[test]
fn an_account_held_before_is_its_authoritys_and_never_the_recipients() {
    let (stake, wallet, other, clock, history) = (
        made_up(105),
        made_up(106),
        made_up(107),
        made_up(108),
        made_up(109),
    );
    for (authority, funder) in [(other, other), (wallet, stake)] {
        let mut tx = Tx::new(W);
        tx.top(
            STAKE_PROGRAM,
            &[stake, wallet, clock, history, authority],
            withdraw(4, 2_500_000),
        );
        tx.lamports(&[(stake, 2_500_000, 0), (wallet, 0, 2_500_000)]);
        let buf = tx.buf.clone();
        tx.read(&decoders(), |d| {
            assert_eq!(
                emptied_of(d, &buf),
                [(
                    Emptying::Stake,
                    stake,
                    wallet,
                    Some(authority),
                    2_500_000,
                    funder
                )]
            );
        });
    }
}

/// **Between equal payers, the first to pay at the top level**: one pays
/// inside the first instruction, another as much at the top level after
/// it; the second is the funder.
#[test]
fn between_equal_payers_the_first_to_pay_at_the_top_level() {
    let (stake, wallet, inside, clock, history) = (
        made_up(110),
        made_up(111),
        made_up(112),
        made_up(113),
        made_up(114),
    );
    let mut tx = Tx::new(W);
    tx.top(OPAQUE, &[inside], vec![0]);
    tx.inner(2, SYSTEM_PROGRAM, &[inside, stake], system(2, 1_000_000));
    tx.top(SYSTEM_PROGRAM, &[W, stake], system(2, 1_000_000));
    tx.top(
        STAKE_PROGRAM,
        &[stake, wallet, clock, history, W],
        withdraw(4, 2_000_000),
    );
    tx.lamports(&[(stake, 0, 0), (wallet, 0, 2_000_000)]);
    let buf = tx.buf.clone();
    tx.read(&decoders(), |d| {
        assert_eq!(emptied_of(d, &buf)[0].5, W);
    });
}

/// **Each withdrawal and close at its own accounts**: a vote account's
/// and a nonce account's withdrawal (the lamports named), a lookup table
/// and a loader's account closed (what they held, and what was paid in);
/// an account closed into itself is none.
#[test]
fn each_withdrawal_and_close_at_its_own_accounts() {
    let (vote, nonce, table, buffer) = (made_up(115), made_up(116), made_up(117), made_up(118));
    let (r1, r2, r3, r4) = (made_up(119), made_up(120), made_up(121), made_up(122));
    let (a1, a2, a3, a4) = (made_up(123), made_up(124), made_up(125), made_up(126));
    let (blockhashes, rent) = (made_up(127), made_up(128));
    let mut tx = Tx::new(W);
    tx.top(VOTE_PROGRAM, &[vote, r1, a1], withdraw(3, 1_500_000));
    tx.top(
        SYSTEM_PROGRAM,
        &[nonce, r2, blockhashes, rent, a2],
        withdraw(5, 1_400_000),
    );
    tx.top(SYSTEM_PROGRAM, &[W, table], system(2, 300_000));
    tx.top(
        LOOKUP_TABLE_PROGRAM,
        &[table, a3, r3],
        4u32.to_le_bytes().to_vec(),
    );
    tx.top(
        UPGRADEABLE_LOADER,
        &[buffer, r4, a4],
        5u32.to_le_bytes().to_vec(),
    );
    tx.top(
        UPGRADEABLE_LOADER,
        &[buffer, buffer, a4],
        5u32.to_le_bytes().to_vec(),
    );
    tx.lamports(&[
        (vote, 9_000_000, 7_500_000),
        (nonce, 2_000_000, 600_000),
        (table, 1_200_000, 0),
        (buffer, 2_200_000, 0),
        (r1, 0, 1_500_000),
        (r2, 0, 1_400_000),
        (r3, 0, 1_500_000),
        (r4, 0, 2_200_000),
    ]);
    let buf = tx.buf.clone();
    tx.read(&decoders(), |d| {
        assert_eq!(
            emptied_of(d, &buf),
            [
                (Emptying::Vote, vote, r1, Some(a1), 1_500_000, a1),
                (Emptying::Nonce, nonce, r2, Some(a2), 1_400_000, a2),
                (Emptying::LookupTable, table, r3, Some(a3), 1_500_000, a3),
                (Emptying::ProgramBuffer, buffer, r4, Some(a4), 2_200_000, a4),
            ]
        );
        assert_eq!(funded_of(d, &buf), [r1, r2, r3, r4]);
    });
}

/// **A wrapped-SOL account closed into an empty wallet funds it**, with
/// all it held; one a token transfer filled (a swap's output, whose close
/// is the unwrap), and one of another mint, are no account emptied; a
/// wallet that held lamports before is in the list and no candidate.
#[test]
fn a_wrapped_sol_account_closed_into_an_empty_wallet_funds_it() {
    let (wsol, filled, other, src) = (made_up(130), made_up(131), made_up(132), made_up(137));
    let (w1, w2, w3) = (made_up(133), made_up(134), made_up(135));
    let close = vec![9];
    let mut tx = Tx::new(W);
    tx.account(wsol, NATIVE_MINT, W, 3_000_000, 0);
    tx.account(filled, NATIVE_MINT, W, 0, 0);
    tx.account(other, TOKEN_A, W, 0, 0);
    tx.account(src, NATIVE_MINT, made_up(138), 9_000_000, 7_000_000);
    tx.moves(1, src, NATIVE_MINT, filled, made_up(138), 2_000_000);
    tx.top(TOKEN_PROGRAM, &[wsol, w1, W], close.clone());
    tx.top(TOKEN_PROGRAM, &[filled, w2, W], close.clone());
    tx.top(TOKEN_2022_PROGRAM, &[other, w3, W], close.clone());
    tx.top(TOKEN_PROGRAM, &[wsol, wsol, W], close.clone());
    tx.lamports(&[
        (wsol, 5_039_280, 0),
        (w1, 0, 5_039_280),
        (w2, 0, 4_039_280),
        (w3, 0, 2_039_280),
    ]);
    let buf = tx.buf.clone();
    tx.read(&decoders(), |d| {
        assert_eq!(
            emptied_of(d, &buf),
            [(Emptying::TokenAccount, wsol, w1, Some(W), 5_039_280, W)]
        );
        assert_eq!(funded_of(d, &buf), [w1]);
    });
    // The same close into a wallet that held lamports before.
    let mut tx = Tx::new(W);
    tx.account(wsol, NATIVE_MINT, W, 3_000_000, 0);
    tx.top(TOKEN_PROGRAM, &[wsol, w1, W], close);
    tx.lamports(&[(wsol, 5_039_280, 0), (w1, 1, 5_039_281)]);
    let buf = tx.buf.clone();
    tx.read(&decoders(), |d| {
        assert_eq!(emptied_of(d, &buf).len(), 1);
        assert!(funded_of(d, &buf).is_empty());
    });
}

/// **A token account's mint is the one that opened it** where no balance
/// names it: a wrapped-SOL account opened and closed in the transaction,
/// what was paid into it before the close all it held.
#[test]
fn a_token_accounts_mint_is_the_one_that_opened_it() {
    let (wsol, wallet) = (made_up(140), made_up(141));
    let mut tx = Tx::new(W);
    tx.top(SYSTEM_PROGRAM, &[W, wsol], system(2, 2_100_000));
    let mut init = vec![18];
    init.extend_from_slice(W.as_ref());
    tx.top(TOKEN_PROGRAM, &[wsol, NATIVE_MINT], init);
    tx.top(TOKEN_PROGRAM, &[wsol, wallet, W], vec![9]);
    tx.lamports(&[(wsol, 0, 0), (wallet, 0, 2_100_000)]);
    let buf = tx.buf.clone();
    tx.read(&decoders(), |d| {
        assert_eq!(
            emptied_of(d, &buf),
            [(Emptying::TokenAccount, wsol, wallet, Some(W), 2_100_000, W)]
        );
    });
}

/// **What the System program moved into an account, by payer**: a
/// `CreateAccount`, a `Transfer` and a `TransferWithSeed` into it, the
/// top-level instructions first, then the inner calls; none from the
/// account itself, of no lamports, or into another account.
#[test]
fn what_the_system_program_moved_into_an_account_by_payer() {
    let (account, a, b, c, base) = (
        made_up(150),
        made_up(151),
        made_up(152),
        made_up(153),
        made_up(154),
    );
    let mut tx = Tx::new(W);
    tx.top(OPAQUE, &[a], vec![0]);
    tx.inner(2, SYSTEM_PROGRAM, &[a, account], system(2, 7));
    tx.top(SYSTEM_PROGRAM, &[b, account], system(0, 5));
    let mut seeded = 11u32.to_le_bytes().to_vec();
    seeded.extend_from_slice(&3u64.to_le_bytes());
    tx.top(SYSTEM_PROGRAM, &[c, base, account], seeded);
    tx.top(SYSTEM_PROGRAM, &[account, account], system(2, 9));
    tx.top(SYSTEM_PROGRAM, &[a, account], system(2, 0));
    tx.top(SYSTEM_PROGRAM, &[a, b], system(2, 4));
    tx.lamports(&[]);
    let buf = tx.buf.clone();
    let view = buf.view();
    let t = view.tx();
    let at = |k: Address| buf.keys.iter().position(|x| *x == k).unwrap() as u8;
    let got: Vec<(u8, u64)> = dad_decode::emptied::deposits(&t, at(account)).collect();
    assert_eq!(got, [(at(b), 5), (at(c), 3), (at(a), 7)]);
}

/// The System program's `CreateAccountWithSeed` of `lamports` on `base`
/// and `seed`: `space` bytes owned by `owner`.
fn create_with_seed(
    base: Address,
    seed: &[u8],
    lamports: u64,
    space: u64,
    owner: Address,
) -> Vec<u8> {
    let mut d = 3u32.to_le_bytes().to_vec();
    d.extend_from_slice(base.as_ref());
    d.extend_from_slice(&(seed.len() as u64).to_le_bytes());
    d.extend_from_slice(seed);
    d.extend_from_slice(&lamports.to_le_bytes());
    d.extend_from_slice(&space.to_le_bytes());
    d.extend_from_slice(owner.as_ref());
    d
}

/// **A stake account made on a seed is funded by the payer of its
/// create**: the lamports of a `CreateAccountWithSeed` are read past its
/// base and its seed; another pays less into the account, and withdraws
/// all of it into an empty wallet.
#[test]
fn a_stake_account_made_on_a_seed_funds_the_wallet_from_its_payer() {
    let (stake, wallet, friend, base, clock, history) = (
        made_up(142),
        made_up(143),
        made_up(144),
        made_up(145),
        made_up(146),
        made_up(147),
    );
    let mut tx = Tx::new(W);
    tx.top(
        SYSTEM_PROGRAM,
        &[W, stake, base],
        create_with_seed(base, b"stake:0", 3_000_000, 200, STAKE_PROGRAM),
    );
    tx.top(SYSTEM_PROGRAM, &[friend, stake], system(2, 1_000_000));
    tx.top(
        STAKE_PROGRAM,
        &[stake, wallet, clock, history, friend],
        withdraw(4, 4_000_000),
    );
    tx.lamports(&[(stake, 0, 0), (wallet, 0, 4_000_000)]);
    let buf = tx.buf.clone();
    let view = buf.view();
    let t = view.tx();
    let at = |k: Address| buf.keys.iter().position(|x| *x == k).unwrap() as u8;
    let paid: Vec<(u8, u64)> = dad_decode::emptied::deposits(&t, at(stake)).collect();
    assert_eq!(paid, [(at(W), 3_000_000), (at(friend), 1_000_000)]);
    tx.read(&decoders(), |d| {
        assert_eq!(
            emptied_of(d, &buf),
            [(Emptying::Stake, stake, wallet, Some(friend), 4_000_000, W)]
        );
        assert_eq!(funded_of(d, &buf), [wallet]);
    });
}

/// **The payer that moved the most in all funds**: one pays twice,
/// another once, more than either payment of the first and less than
/// both.
#[test]
fn the_payer_that_moved_the_most_in_all_funds_the_wallet() {
    let (stake, wallet, friend, clock, history) = (
        made_up(148),
        made_up(149),
        made_up(155),
        made_up(156),
        made_up(157),
    );
    let mut tx = Tx::new(W);
    tx.top(SYSTEM_PROGRAM, &[friend, stake], system(2, 1_500_000));
    tx.top(SYSTEM_PROGRAM, &[W, stake], system(2, 1_000_000));
    tx.top(SYSTEM_PROGRAM, &[W, stake], system(2, 1_000_000));
    tx.top(
        STAKE_PROGRAM,
        &[stake, wallet, clock, history, friend],
        withdraw(4, 3_500_000),
    );
    tx.lamports(&[(stake, 0, 0), (wallet, 0, 3_500_000)]);
    let buf = tx.buf.clone();
    tx.read(&decoders(), |d| {
        assert_eq!(emptied_of(d, &buf)[0].5, W);
    });
}

/// **A plain token `Transfer` fills a wrapped-SOL account as a
/// `TransferChecked` does**: the account's close is the unwrap, and no
/// account emptied.
#[test]
fn a_wrapped_sol_account_a_plain_transfer_filled_is_no_account_emptied() {
    let (wsol, src, wallet, other) = (made_up(158), made_up(159), made_up(165), made_up(166));
    let mut tx = Tx::new(W);
    tx.account(wsol, NATIVE_MINT, W, 0, 0);
    tx.account(src, NATIVE_MINT, other, 9_000_000, 7_000_000);
    let mut transfer = vec![3];
    transfer.extend_from_slice(&2_000_000u64.to_le_bytes());
    tx.top(TOKEN_PROGRAM, &[src, wsol, other], transfer);
    tx.top(TOKEN_PROGRAM, &[wsol, wallet, W], vec![9]);
    tx.lamports(&[(wsol, 2_039_280, 0), (wallet, 0, 4_039_280)]);
    let buf = tx.buf.clone();
    tx.read(&decoders(), |d| {
        assert!(emptied_of(d, &buf).is_empty());
        assert!(funded_of(d, &buf).is_empty());
    });
}

/// **An account emptied funds only an account a transfer would**: into
/// an empty wallet it does; into one that sends it all on, a token
/// account, an account the System program made, and a program a decoder
/// reads it does not. The recipient's owner is the wallet, or the token
/// account's owner.
#[test]
fn an_account_emptied_funds_only_an_account_a_transfer_would() {
    let (vote, authority, owner) = (made_up(167), made_up(168), made_up(169));
    let (fresh, gone, token, made, onward) = (
        made_up(174),
        made_up(175),
        made_up(176),
        made_up(177),
        made_up(178),
    );
    let mut tx = Tx::new(W);
    tx.account(token, TOKEN_A, owner, 0, 0);
    let mut create = 0u32.to_le_bytes().to_vec();
    create.extend_from_slice(&1_000_000u64.to_le_bytes());
    create.extend_from_slice(&165u64.to_le_bytes());
    create.extend_from_slice(TOKEN_PROGRAM.as_ref());
    tx.top(SYSTEM_PROGRAM, &[W, made], create);
    for to in [fresh, gone, token, made, VENUE] {
        tx.top(VOTE_PROGRAM, &[vote, to, authority], withdraw(3, 1_000_000));
    }
    tx.top(SYSTEM_PROGRAM, &[gone, onward], system(2, 1_000_000));
    tx.lamports(&[
        (vote, 9_000_000, 4_000_000),
        (fresh, 0, 1_000_000),
        (gone, 0, 0),
        (token, 0, 1_000_000),
        (made, 0, 2_000_000),
        (VENUE, 0, 1_000_000),
        (onward, 0, 1_000_000),
    ]);
    let buf = tx.buf.clone();
    tx.read(&decoders(), |d| {
        let to: Vec<Address> = emptied_of(d, &buf).iter().map(|e| e.2).collect();
        assert_eq!(to, [fresh, gone, token, made, VENUE]);
        assert_eq!(funded_of(d, &buf), [fresh]);
        let owners: Vec<_> = d.emptied().iter().map(|e| e.recipient_owner).collect();
        assert_eq!(
            owners,
            [
                Some(fresh),
                Some(gone),
                Some(owner),
                Some(made),
                Some(VENUE)
            ]
        );
    });
}

/// `CreateAccount` of a token account of 165 bytes for SPL Token, with
/// `lamports`.
fn create_token_account(lamports: u64) -> Vec<u8> {
    let mut d = 0u32.to_le_bytes().to_vec();
    d.extend_from_slice(&lamports.to_le_bytes());
    d.extend_from_slice(&165u64.to_le_bytes());
    d.extend_from_slice(TOKEN_PROGRAM.as_ref());
    d
}

/// `InitializeAccount3` of a token account of `W`'s.
fn init_of_w() -> Vec<u8> {
    let mut d = vec![18];
    d.extend_from_slice(W.as_ref());
    d
}

/// A token `Transfer` (3) or `TransferChecked` (12) of `atoms`.
fn token_transfer(tag: u8, atoms: u64) -> Vec<u8> {
    let mut d = vec![tag];
    d.extend_from_slice(&atoms.to_le_bytes());
    if tag == 12 {
        d.push(9);
    }
    d
}

const RENT: u64 = 2_039_280;

/// **A close moves what the account held when it was closed**: a
/// wrapped-SOL account made with 1 SOL, 0.6 of it sent on by a
/// `TransferChecked` and 0.1 by a plain `Transfer` inside an earlier
/// instruction, then closed into an empty wallet, moved the rent and 0.3
/// SOL, not what was put in.
#[test]
fn a_close_after_a_transfer_out_moves_what_was_left() {
    let (wsol, wallet, other) = (made_up(180), made_up(181), made_up(182));
    let mut tx = Tx::new(W);
    tx.top(SYSTEM_PROGRAM, &[W, wsol], create_token_account(RENT));
    tx.top(SYSTEM_PROGRAM, &[W, wsol], system(2, 1_000_000_000));
    tx.top(TOKEN_PROGRAM, &[wsol, NATIVE_MINT], init_of_w());
    tx.top(
        TOKEN_PROGRAM,
        &[wsol, NATIVE_MINT, other, W],
        token_transfer(12, 600_000_000),
    );
    tx.top(OPAQUE, &[wsol, other], vec![0]);
    tx.inner(
        2,
        TOKEN_PROGRAM,
        &[wsol, other, W],
        token_transfer(3, 100_000_000),
    );
    tx.top(TOKEN_PROGRAM, &[wsol, wallet, W], vec![9]);
    tx.lamports(&[(wsol, 0, 0), (wallet, 0, RENT + 300_000_000)]);
    let buf = tx.buf.clone();
    tx.read(&decoders(), |d| {
        assert_eq!(
            emptied_of(d, &buf),
            [(
                Emptying::TokenAccount,
                wsol,
                wallet,
                Some(W),
                RENT + 300_000_000,
                W
            )]
        );
        assert_eq!(funded_of(d, &buf), [wallet]);
    });
}

/// `UnwrapLamports` (`[source, destination, authority]`, then the optional
/// amount) of a wrapped-SOL account made with 1 SOL, then its close into an
/// empty wallet.
fn wrap_unwrap_close(amount: Option<u64>) -> (Tx, Address, Address) {
    let (wsol, wallet, other) = (made_up(183), made_up(184), made_up(185));
    let mut tx = Tx::new(W);
    tx.top(SYSTEM_PROGRAM, &[W, wsol], create_token_account(RENT));
    tx.top(SYSTEM_PROGRAM, &[W, wsol], system(2, 1_000_000_000));
    tx.top(TOKEN_PROGRAM, &[wsol, NATIVE_MINT], init_of_w());
    let unwrap = match amount {
        Some(l) => [&[45u8, 1][..], &l.to_le_bytes()].concat(),
        None => vec![45, 0],
    };
    tx.top(TOKEN_PROGRAM, &[wsol, other, W], unwrap);
    tx.top(TOKEN_PROGRAM, &[wsol, wallet, W], vec![9]);
    let left = RENT + 1_000_000_000 - amount.unwrap_or(1_000_000_000);
    tx.lamports(&[(wsol, 0, 0), (wallet, 0, left)]);
    (tx, wsol, wallet)
}

/// **An `UnwrapLamports` with an amount sends that much on before the
/// close**: 0.3 of the 1 SOL leaves, the close moves the rent and 0.7. The
/// unwrap is an account emptied into `other` of its own.
#[test]
fn a_close_after_an_unwrap_moves_what_was_left() {
    let (tx, wsol, wallet) = wrap_unwrap_close(Some(300_000_000));
    let other = tx.buf.keys[tx.buf.calls[3].accounts[1] as usize];
    let buf = tx.buf.clone();
    tx.read(&decoders(), |d| {
        assert_eq!(
            emptied_of(d, &buf),
            [
                (Emptying::TokenAccount, wsol, other, Some(W), 300_000_000, W),
                (
                    Emptying::TokenAccount,
                    wsol,
                    wallet,
                    Some(W),
                    RENT + 700_000_000,
                    W
                )
            ]
        );
    });
}

/// **An `UnwrapLamports` into the account itself sends nothing on**: the
/// close moves the rent and the whole 1 SOL.
#[test]
fn an_unwrap_into_the_account_itself_sends_nothing_on() {
    let (mut tx, wsol, wallet) = wrap_unwrap_close(Some(300_000_000));
    tx.buf.calls[3].accounts[1] = tx.buf.calls[3].accounts[0];
    tx.lamports(&[(wsol, 0, 0), (wallet, 0, RENT + 1_000_000_000)]);
    let buf = tx.buf.clone();
    tx.read(&decoders(), |d| {
        assert_eq!(
            emptied_of(d, &buf),
            [(
                Emptying::TokenAccount,
                wsol,
                wallet,
                Some(W),
                RENT + 1_000_000_000,
                W
            )]
        );
    });
}

/// **After an `UnwrapLamports` of the whole balance the close is not
/// read**: what it sent on is the account's token balance, which the
/// transaction does not state.
#[test]
fn a_close_after_an_unwrap_of_the_whole_balance_is_not_read() {
    let (tx, _, _) = wrap_unwrap_close(None);
    let buf = tx.buf.clone();
    tx.read(&decoders(), |d| {
        assert!(emptied_of(d, &buf).is_empty());
        assert!(funded_of(d, &buf).is_empty());
    });
}

/// **What reaches an account after its close is not the close's**: a
/// wrapped-SOL account made with 1 SOL and closed into one wallet, made
/// again with 0.5 SOL and closed into another; and 0.2 SOL sent to its
/// address after.
#[test]
fn what_reaches_an_account_after_its_close_is_not_the_closes() {
    let (wsol, first, second) = (made_up(186), made_up(187), made_up(188));
    let mut tx = Tx::new(W);
    for (lamports, to) in [(1_000_000_000, first), (500_000_000, second)] {
        tx.top(SYSTEM_PROGRAM, &[W, wsol], create_token_account(RENT));
        tx.top(SYSTEM_PROGRAM, &[W, wsol], system(2, lamports));
        tx.top(TOKEN_PROGRAM, &[wsol, NATIVE_MINT], init_of_w());
        tx.top(TOKEN_PROGRAM, &[wsol, to, W], vec![9]);
    }
    tx.top(SYSTEM_PROGRAM, &[W, wsol], system(2, 200_000_000));
    tx.lamports(&[
        (wsol, 0, 200_000_000),
        (first, 0, RENT + 1_000_000_000),
        (second, 0, RENT + 500_000_000),
    ]);
    let buf = tx.buf.clone();
    tx.read(&decoders(), |d| {
        assert_eq!(
            emptied_of(d, &buf),
            [
                (
                    Emptying::TokenAccount,
                    wsol,
                    first,
                    Some(W),
                    RENT + 1_000_000_000,
                    W
                ),
                (
                    Emptying::TokenAccount,
                    wsol,
                    second,
                    Some(W),
                    RENT + 500_000_000,
                    W
                ),
            ]
        );
    });
}

/// **Each token program's wrapped SOL is of its own native mint**: a
/// Token-2022 account of Token-2022's native mint, made with 1 SOL by the
/// payer and closed into an empty wallet, funds it as SPL Token's wrapped
/// SOL does; a Token-2022 account of SPL Token's native mint, or an SPL
/// Token account of Token-2022's, cannot be made on chain
/// (`InitializeAccount` takes only a mint its own program owns), and its
/// close is not read.
#[test]
fn each_token_programs_wrapped_sol_is_of_its_own_native_mint() {
    let (wsol, wallet) = (made_up(190), made_up(191));
    for (program, mint, read) in [
        (TOKEN_2022_PROGRAM, TOKEN_2022_NATIVE_MINT, true),
        (TOKEN_2022_PROGRAM, NATIVE_MINT, false),
        (TOKEN_PROGRAM, TOKEN_2022_NATIVE_MINT, false),
    ] {
        let mut tx = Tx::new(W);
        tx.top(SYSTEM_PROGRAM, &[W, wsol], create_token_account(RENT));
        tx.top(SYSTEM_PROGRAM, &[W, wsol], system(2, 1_000_000_000));
        tx.top(program, &[wsol, mint], init_of_w());
        tx.top(program, &[wsol, wallet, W], vec![9]);
        tx.lamports(&[(wsol, 0, 0), (wallet, 0, RENT + 1_000_000_000)]);
        let buf = tx.buf.clone();
        tx.read(&decoders(), |d| {
            let want = if read {
                vec![(
                    Emptying::TokenAccount,
                    wsol,
                    wallet,
                    Some(W),
                    RENT + 1_000_000_000,
                    W,
                )]
            } else {
                vec![]
            };
            assert_eq!(emptied_of(d, &buf), want, "{program:?} {mint:?}");
            assert_eq!(funded_of(d, &buf), if read { vec![wallet] } else { vec![] });
        });
    }
}

/// A wrapped-SOL account made with 1 SOL by `W`: its create, the wrap and
/// its `InitializeAccount3`, the calls a case of a close starts with.
fn wrapped(tx: &mut Tx, wsol: Address, lamports: u64) {
    tx.top(SYSTEM_PROGRAM, &[W, wsol], create_token_account(RENT));
    tx.top(SYSTEM_PROGRAM, &[W, wsol], system(2, lamports));
    tx.top(TOKEN_PROGRAM, &[wsol, NATIVE_MINT], init_of_w());
}

/// The close of the case's first account, `(lamports, funder)`, or none.
fn closed_of(d: &Decoded, buf: &TxBuf, wsol: Address) -> Vec<u64> {
    emptied_of(d, buf)
        .iter()
        .filter(|e| e.1 == wsol)
        .map(|e| e.4)
        .collect()
}

/// **Wrapped SOL sent to an account closed into the same wallet reaches
/// it**: an account made with 1 SOL sends all of it by a `Transfer`, or
/// 0.6 by a `TransferChecked`, to a second wrapped-SOL account, and both
/// are closed into the wallet; the first close moves the rent and the
/// whole 1 SOL (the second is filled by a token transfer and not read).
/// Closed into another wallet, the second account took the SOL away; an
/// instruction of another program that starts with the same byte is no
/// close of it.
#[test]
fn wrapped_sol_sent_to_an_account_closed_into_the_same_wallet_reaches_it() {
    let (wsol, second, wallet, other) = (made_up(200), made_up(201), made_up(202), made_up(203));
    for (tag, sent, into, closer, want) in [
        (
            3,
            1_000_000_000,
            wallet,
            TOKEN_PROGRAM,
            RENT + 1_000_000_000,
        ),
        (12, 600_000_000, wallet, TOKEN_PROGRAM, RENT + 1_000_000_000),
        (3, 600_000_000, other, TOKEN_PROGRAM, RENT + 400_000_000),
        (3, 600_000_000, wallet, OPAQUE, RENT + 400_000_000),
    ] {
        let mut tx = Tx::new(W);
        wrapped(&mut tx, wsol, 1_000_000_000);
        tx.account(second, NATIVE_MINT, wallet, 0, 0);
        let to: &[Address] = if tag == 3 {
            &[wsol, second, W]
        } else {
            &[wsol, NATIVE_MINT, second, W]
        };
        tx.top(TOKEN_PROGRAM, to, token_transfer(tag, sent));
        tx.top(closer, &[second, into, W], vec![9]);
        tx.top(TOKEN_PROGRAM, &[wsol, wallet, W], vec![9]);
        tx.lamports(&[(wsol, 0, 0), (second, 0, 0), (wallet, 0, want)]);
        let buf = tx.buf.clone();
        tx.read(&decoders(), |d| {
            assert_eq!(closed_of(d, &buf, wsol), [want], "{tag} {sent} {closer:?}");
        });
    }
}

/// **An `UnwrapLamports` into the close's own recipient is not sent on**:
/// 0.3 SOL of the 1 SOL unwrapped into the wallet, or all of it with no
/// amount, then the close into the same wallet: the close is read with the
/// rent and the whole 1 SOL, what the wallet got of the account.
#[test]
fn an_unwrap_into_the_closes_recipient_is_not_sent_on() {
    let (wsol, wallet) = (made_up(204), made_up(205));
    for unwrap in [
        [&[45u8, 1][..], &300_000_000u64.to_le_bytes()].concat(),
        vec![45, 0],
    ] {
        let mut tx = Tx::new(W);
        wrapped(&mut tx, wsol, 1_000_000_000);
        tx.top(TOKEN_PROGRAM, &[wsol, wallet, W], unwrap.clone());
        tx.top(TOKEN_PROGRAM, &[wsol, wallet, W], vec![9]);
        tx.lamports(&[(wsol, 0, 0), (wallet, 0, RENT + 1_000_000_000)]);
        let buf = tx.buf.clone();
        tx.read(&decoders(), |d| {
            assert_eq!(
                closed_of(d, &buf, wsol),
                [RENT + 1_000_000_000],
                "{unwrap:?}"
            );
        });
    }
}

/// **An earlier close ends an unknown balance**: the whole balance
/// unwrapped with no amount and the account closed into another wallet,
/// inside an earlier instruction's calls, then made again at the top level
/// with 0.5 SOL and closed into the wallet: that close moves the rent and
/// 0.5. The first close moves the rent and the whole 1 SOL to the wallet
/// the unwrap went to.
#[test]
fn an_earlier_close_ends_an_unknown_balance() {
    let (wsol, wallet, other) = (made_up(206), made_up(207), made_up(208));
    let mut tx = Tx::new(W);
    wrapped(&mut tx, wsol, 1_000_000_000);
    tx.top(OPAQUE, &[wsol, other], vec![0]);
    tx.inner(2, TOKEN_PROGRAM, &[wsol, other, W], vec![45, 0]);
    tx.inner(2, TOKEN_PROGRAM, &[wsol, other, W], vec![9]);
    wrapped(&mut tx, wsol, 500_000_000);
    tx.top(TOKEN_PROGRAM, &[wsol, wallet, W], vec![9]);
    tx.lamports(&[(wsol, 0, 0), (wallet, 0, RENT + 500_000_000)]);
    let buf = tx.buf.clone();
    tx.read(&decoders(), |d| {
        assert_eq!(
            closed_of(d, &buf, wsol),
            [RENT + 1_000_000_000, RENT + 500_000_000]
        );
    });
}

/// **What the walk does not see come in leaves the balance unknown**:
/// another account closed into the account (a move the walk does not
/// read), then more sent on than the walk saw come in, then a deposit: no
/// amount, rather than the deposit alone. An `UnwrapLamports` of 1 SOL into
/// the account is read, and its close moves the rent and 0.6; one with no
/// amount leaves it unknown.
#[test]
fn what_the_walk_does_not_see_come_in_leaves_the_balance_unknown() {
    let (wsol, wallet, other, onward) = (made_up(209), made_up(210), made_up(211), made_up(212));
    let unwrap_1 = [&[45u8, 1][..], &1_000_000_000u64.to_le_bytes()].concat();
    for (inflow, want) in [
        (vec![9], None),
        (unwrap_1, Some(RENT + 600_000_000)),
        (vec![45, 0], None),
    ] {
        let mut tx = Tx::new(W);
        wrapped(&mut tx, wsol, 100_000_000);
        tx.account(other, NATIVE_MINT, W, 1_000_000_000, 0);
        tx.top(TOKEN_PROGRAM, &[other, wsol, W], inflow.clone());
        tx.top(
            TOKEN_PROGRAM,
            &[wsol, onward, W],
            token_transfer(3, 500_000_000),
        );
        if want.is_none() {
            tx.top(SYSTEM_PROGRAM, &[W, wsol], system(2, 500_000_000));
        }
        tx.top(TOKEN_PROGRAM, &[wsol, wallet, W], vec![9]);
        tx.lamports(&[(wsol, 0, 0), (wallet, 0, RENT + 600_000_000)]);
        let buf = tx.buf.clone();
        tx.read(&decoders(), |d| {
            let got = closed_of(d, &buf, wsol);
            assert_eq!(got, want.into_iter().collect::<Vec<_>>(), "{inflow:?}");
        });
    }
}

/// **An `UnwrapLamports` of a whole balance into the account leaves it
/// unknown**: another account's whole token balance unwrapped into it,
/// then its close, is not read.
#[test]
fn an_unwrap_of_a_whole_balance_into_the_account_leaves_it_unknown() {
    let (wsol, wallet, other) = (made_up(213), made_up(214), made_up(215));
    let mut tx = Tx::new(W);
    wrapped(&mut tx, wsol, 100_000_000);
    tx.account(other, NATIVE_MINT, W, 1_000_000_000, 0);
    tx.top(TOKEN_PROGRAM, &[other, wsol, W], vec![45, 0]);
    tx.top(TOKEN_PROGRAM, &[wsol, wallet, W], vec![9]);
    tx.lamports(&[(wsol, 0, 0), (wallet, 0, RENT + 1_100_000_000)]);
    let buf = tx.buf.clone();
    tx.read(&decoders(), |d| {
        assert!(closed_of(d, &buf, wsol).is_empty());
    });
}

/// `UnwrapLamports` of `amount` (`None`: the whole balance).
fn unwrap_lamports(amount: Option<u64>) -> Vec<u8> {
    match amount {
        Some(l) => [&[45u8, 1][..], &l.to_le_bytes()].concat(),
        None => vec![45, 0],
    }
}

/// A p-token `Batch` of `ixs`: its accounts, each instruction's in turn,
/// and its data, each instruction's account count, data length and data.
fn batch(ixs: &[(&[Address], Vec<u8>)]) -> (Vec<Address>, Vec<u8>) {
    let (mut accounts, mut data) = (Vec::new(), vec![255u8]);
    for (a, d) in ixs {
        accounts.extend_from_slice(a);
        data.push(a.len() as u8);
        data.push(d.len() as u8);
        data.extend_from_slice(d);
    }
    (accounts, data)
}

/// **An `UnwrapLamports` into an empty wallet funds it**: 0.6 of a
/// wrapped-SOL account's 1 SOL unwrapped straight into the wallet, with no
/// close, by `W` who put the SOL in. With no amount it moves a token
/// balance the transaction does not state, and is not read.
#[test]
fn an_unwrap_into_an_empty_wallet_funds_it() {
    let (wsol, wallet) = (made_up(217), made_up(218));
    for (amount, want) in [(Some(600_000_000), Some(600_000_000)), (None, None)] {
        let mut tx = Tx::new(W);
        wrapped(&mut tx, wsol, 1_000_000_000);
        tx.top(TOKEN_PROGRAM, &[wsol, wallet, W], unwrap_lamports(amount));
        let got = want.unwrap_or(1_000_000_000);
        tx.lamports(&[(wsol, 0, RENT + 1_000_000_000 - got), (wallet, 0, got)]);
        let buf = tx.buf.clone();
        tx.read(&decoders(), |d| {
            let row = want.map(|l| (Emptying::TokenAccount, wsol, wallet, Some(W), l, W));
            assert_eq!(emptied_of(d, &buf), row.into_iter().collect::<Vec<_>>());
            let funded: &[Address] = if want.is_some() { &[wallet] } else { &[] };
            assert_eq!(funded_of(d, &buf), funded, "{amount:?}");
        });
    }
}

/// **An unwrap a later close into the same wallet counts is not read
/// again**: 0.3 SOL unwrapped into the wallet, then the account closed into
/// it; the close moves the rent and the whole 1 SOL, and is the only row.
#[test]
fn an_unwrap_before_a_close_into_the_same_wallet_is_the_closes() {
    let (wsol, wallet) = (made_up(219), made_up(221));
    let mut tx = Tx::new(W);
    wrapped(&mut tx, wsol, 1_000_000_000);
    tx.top(
        TOKEN_PROGRAM,
        &[wsol, wallet, W],
        unwrap_lamports(Some(300_000_000)),
    );
    tx.top(TOKEN_PROGRAM, &[wsol, wallet, W], vec![9]);
    tx.lamports(&[(wsol, 0, 0), (wallet, 0, RENT + 1_000_000_000)]);
    let buf = tx.buf.clone();
    tx.read(&decoders(), |d| {
        assert_eq!(
            emptied_of(d, &buf),
            [(
                Emptying::TokenAccount,
                wsol,
                wallet,
                Some(W),
                RENT + 1_000_000_000,
                W
            )]
        );
    });
}

/// **An unwrap of an account a token transfer filled funds the wallet**: a
/// swap's wrapped-SOL output, a sale's proceeds, unwrapped straight into an
/// empty wallet is its first funding, though the close of that output is
/// not read.
#[test]
fn an_unwrap_of_a_filled_account_funds_the_wallet() {
    let (wsol, wallet, other) = (made_up(222), made_up(223), made_up(224));
    let mut tx = Tx::new(W);
    wrapped(&mut tx, wsol, 100_000_000);
    tx.account(other, NATIVE_MINT, W, 1_000_000_000, 500_000_000);
    tx.top(
        TOKEN_PROGRAM,
        &[other, wsol, W],
        token_transfer(3, 500_000_000),
    );
    tx.top(
        TOKEN_PROGRAM,
        &[wsol, wallet, W],
        unwrap_lamports(Some(500_000_000)),
    );
    tx.lamports(&[(wsol, 0, RENT + 100_000_000), (wallet, 0, 500_000_000)]);
    let buf = tx.buf.clone();
    tx.read(&decoders(), |d| {
        assert_eq!(
            emptied_of(d, &buf),
            [(
                Emptying::TokenAccount,
                wsol,
                wallet,
                Some(W),
                500_000_000,
                W
            )]
        );
        assert_eq!(funded_of(d, &buf), [wallet]);
    });
}

/// Top-level calls of SPL Token: their accounts and data.
type Calls = Vec<(Vec<Address>, Vec<u8>)>;

/// **A `Batch` is read as the instructions it carries**: 0.6 of 1 SOL sent
/// on by a `Transfer` in a batch before the close, or in the same batch as
/// the close, leaves the rent and 0.4 to the close; an `UnwrapLamports` of
/// 0.5 into the wallet in a batch funds it; a `Transfer` into the account
/// in a batch fills it, and its close is not read.
#[test]
fn a_batch_is_read_as_the_instructions_it_carries() {
    let (wsol, wallet, other) = (made_up(225), made_up(226), made_up(227));
    let out = |l| token_transfer(3, l);
    // (the calls after the wrap, the close's or the unwrap's lamports)
    let cases: [(Calls, Option<u64>); 4] = [
        (
            vec![
                batch(&[(&[wsol, other, W], out(600_000_000))]),
                (vec![wsol, wallet, W], vec![9]),
            ],
            Some(RENT + 400_000_000),
        ),
        (
            vec![batch(&[
                (&[wsol, other, W], out(600_000_000)),
                (&[wsol, wallet, W], vec![9]),
            ])],
            Some(RENT + 400_000_000),
        ),
        (
            vec![batch(&[(
                &[wsol, wallet, W],
                unwrap_lamports(Some(500_000_000)),
            )])],
            Some(500_000_000),
        ),
        (
            vec![
                batch(&[(&[other, wsol, W], out(500_000_000))]),
                (vec![wsol, wallet, W], vec![9]),
            ],
            None,
        ),
    ];
    for (i, (calls, want)) in cases.into_iter().enumerate() {
        let mut tx = Tx::new(W);
        wrapped(&mut tx, wsol, 1_000_000_000);
        tx.account(other, NATIVE_MINT, W, 1_000_000_000, 1_000_000_000);
        for (accounts, data) in calls {
            tx.top(TOKEN_PROGRAM, &accounts, data);
        }
        tx.lamports(&[(wsol, 0, 0), (wallet, 0, want.unwrap_or(RENT))]);
        let buf = tx.buf.clone();
        tx.read(&decoders(), |d| {
            let got = closed_of(d, &buf, wsol);
            assert_eq!(got, want.into_iter().collect::<Vec<_>>(), "case {i}");
        });
    }
}

/// **What a second account closed into the wallet sends on does not reach
/// it** (c18): an account made with 1 SOL sends it all to a second
/// wrapped-SOL account, which sends 0.6 on to a pool, and both are closed
/// into the wallet: the first close moves the rent and 0.4, not the whole
/// 1 SOL. Sent in two transfers of 0.5, the 0.6 is charged once. Where the
/// second account unwraps its whole balance with no amount, what reached
/// the wallet is not stated, and the close is not read.
#[test]
fn what_a_second_account_closed_into_the_wallet_sends_on_does_not_reach_it() {
    let (wsol, second, wallet, pool) = (made_up(228), made_up(229), made_up(232), made_up(233));
    let on = token_transfer(3, 600_000_000);
    for (sends, onward, want) in [
        (vec![1_000_000_000], on.clone(), Some(RENT + 400_000_000)),
        (vec![500_000_000, 500_000_000], on, Some(RENT + 400_000_000)),
        (vec![1_000_000_000], unwrap_lamports(None), None),
    ] {
        let mut tx = Tx::new(W);
        wrapped(&mut tx, wsol, 1_000_000_000);
        tx.account(second, NATIVE_MINT, wallet, 0, 0);
        for &l in &sends {
            tx.top(TOKEN_PROGRAM, &[wsol, second, W], token_transfer(3, l));
        }
        tx.top(TOKEN_PROGRAM, &[second, pool, W], onward.clone());
        tx.top(TOKEN_PROGRAM, &[second, wallet, W], vec![9]);
        tx.top(TOKEN_PROGRAM, &[wsol, wallet, W], vec![9]);
        tx.lamports(&[
            (wsol, 0, 0),
            (second, 0, 0),
            (wallet, 0, 2 * RENT + 400_000_000),
        ]);
        let buf = tx.buf.clone();
        tx.read(&decoders(), |d| {
            let got = closed_of(d, &buf, wsol);
            assert_eq!(
                got,
                want.into_iter().collect::<Vec<_>>(),
                "{sends:?} {onward:?}"
            );
        });
    }
}

/// A transaction recorded from mainnet, from `tests/data/tx`.
fn recorded(name: &str) -> TxBuf {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/tx")
        .join(format!("{name}.dadtx"));
    let bytes = std::fs::read(&path).expect("a recorded transaction");
    TxBuf::named(name, &bytes).expect("a file named by its hash")
}

/// **A swap whose two sides one `Batch` moves is one leg**, on one recorded
/// from mainnet. `5tuRXPE2…` (slot 485493014): the program called at 1/9
/// moves the 429,515 USDC in and the 40,598,733 RENDER out by the two
/// `Transfer`s of a single SPL Token `Batch`. Read by a build that prices
/// in USDC, with no decoder.
#[test]
fn a_swap_settled_in_one_batch_is_one_leg() {
    static QUOTES: [Address; 2] = [
        NATIVE_MINT,
        Address::from_str_const("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"),
    ];
    let a = Address::from_str_const;
    let buf = recorded("8c4c47c5e055e7d578e3d080edc8c915cd5f8d80648c6859227d5a7f1a389163");
    let view = buf.view();
    let mut scratch = Scratch::default();
    let decoders = Decoders::new([]).unwrap().with_quotes(&QUOTES);
    let d = decoders.decode(&view.tx(), &mut scratch);
    assert_eq!(d.malformed(), None);
    let at = CallAt::inner(1, 9);
    let moved: Vec<_> = d
        .transfers()
        .iter()
        .filter(|t| t.by == Some(at))
        .map(|t| (t.kind, t.mint, t.atoms))
        .collect();
    let usdc = QUOTES[1];
    let render = a("rndrizKT3MK1iimdxRdWabcF7Zg7AR5T4nud4EkHBof");
    assert_eq!(
        moved,
        [
            (Move::Transfer, Some(usdc), 429_515),
            (Move::Transfer, Some(render), 40_598_733),
        ]
    );
    let legs: Vec<_> = d
        .trade_legs()
        .iter()
        .filter(|l| l.leg.at == at)
        .map(|l| {
            let (i, o) = (&l.leg.input, &l.leg.output);
            (l.source, l.leg.trader, i.mint, i.atoms, o.mint, o.atoms)
        })
        .collect();
    let trader = a("3yZVBT1EJdoFJUShFmb1B6cJS1K7x5NpZjjEKGwa6NjL");
    assert_eq!(
        legs,
        [(Source::Transfers, trader, usdc, 429_515, render, 40_598_733)]
    );
}

/// **A sale's proceeds unwrapped straight into an empty wallet fund it**,
/// on two such sales recorded from mainnet. `2sC89Ksv…` (slot
/// 470705384): `9AhMm4Jz…` signs and pays, sells through Jupiter into a
/// wrapped-SOL account it makes (`DBBwQv8U…`, filled by the swap), and an
/// `UnwrapLamports` moves the 147,360,420 into the empty `AJ6NDQTw…`; the
/// seller funded it. `3p5wm2j3…` (slot 470705437), a gasless sale:
/// `AgmLJBMD…` pays the fee and the account's rent, the seller `GFwwa7MY…`
/// at 0 lamports owns it, gets the 132,471,223 by the unwrap, and the
/// account is closed into it after (not read: the swap filled it).
#[test]
fn a_sales_proceeds_unwrapped_into_an_empty_wallet_fund_it() {
    let a = Address::from_str_const;
    let cases = [
        (
            "ba5e940610a063541679c2c0b73e3c6562f6521c41e676d814faa3cc109a3aeb",
            a("DBBwQv8UPDqVqYRDi8RRBJiDpV7mU9NCcerGAfmTitEc"),
            a("AJ6NDQTwdoCieft2HRc2VqymzCNWH1MkQpnTg9UBThqU"),
            a("9AhMm4JzzV5L9mpAJhW6MDV2BT3ovVHDx5uHfmS1NiJV"),
            147_360_420,
            a("9AhMm4JzzV5L9mpAJhW6MDV2BT3ovVHDx5uHfmS1NiJV"),
        ),
        (
            "d530ca67a9f24626faf9d194db54cbb1c1931e6894de1b1281e66428e2841ff4",
            a("GmZy7BHkKa5rsjU4ti6fY7Zejfxz2jNypZYKieNrcSYe"),
            a("GFwwa7MYrzxPQU5Bds4XALaHGQ29QnyLHVe72XkZnbD2"),
            a("GFwwa7MYrzxPQU5Bds4XALaHGQ29QnyLHVe72XkZnbD2"),
            132_471_223,
            a("AgmLJBMDCqWynYnQiPCuj9ewsNNsBJXyzoUhD9LJzN51"),
        ),
    ];
    for (name, account, wallet, authority, lamports, funder) in cases {
        let buf = recorded(name);
        let view = buf.view();
        let tx = view.tx();
        let mut scratch = Scratch::default();
        let d = decoders().decode(&tx, &mut scratch);
        let into: Vec<_> = emptied_of(d, &buf)
            .into_iter()
            .filter(|e| e.2 == wallet)
            .collect();
        assert_eq!(
            into,
            [(
                Emptying::TokenAccount,
                account,
                wallet,
                Some(authority),
                lamports,
                funder
            )],
            "{name}"
        );
        assert!(funded_of(d, &buf).contains(&wallet), "{name}");
    }
}

/// A call its decoder gave back for want of its logs is read from its
/// moves only where they are a swap: a deposit into a pool for a receipt
/// minted to the depositor (a concentrated pool's position) is none.
/// `3HAryMtv…`, a concentrated pool's `open_position_with_token22_nft` with no
/// lines: 686.505899 USDC into the pool's vault, one atom of the
/// position's mint to the wallet.
#[test]
fn a_deposit_for_a_receipt_a_decoder_gave_back_is_no_swap() {
    let (pool, receipt, w_receipt, w_b, vault_b) = (
        made_up(195),
        made_up(196),
        made_up(197),
        made_up(198),
        made_up(199),
    );
    let mut tx = Tx::new(W);
    tx.top(
        LINELESS,
        &[W, pool, receipt, w_receipt, w_b, vault_b],
        vec![1],
    );
    tx.moves(2, w_b, TOKEN_B, vault_b, W, 686_505_899);
    let mut mint = vec![7];
    mint.extend_from_slice(&1u64.to_le_bytes());
    tx.inner(2, TOKEN_PROGRAM, &[receipt, w_receipt, pool], mint);
    tx.account(w_receipt, receipt, W, 0, 1);
    tx.account(w_b, TOKEN_B, W, 686_505_899, 0);
    tx.account(vault_b, TOKEN_B, pool, 728_442_200_280, 729_128_706_179);
    tx.read(&decoders(), |d| {
        assert!(d.trade_legs().is_empty(), "{:?}", d.trade_legs());
        assert!(d.trades().is_empty(), "{:?}", d.trades());
    });
}
