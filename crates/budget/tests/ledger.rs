//! The ledger: bounds from the limit, what is over them, room, the
//! kernel's cut, and a report where every part and every refusal is.

use dad_budget::{Bound, BudgetError, Ledger, Limit, PartId, PartSpec, Tier, GIB, MEMO_BPS_MAX};

const MIB: u64 = 1 << 20;

fn parts() -> Vec<PartSpec> {
    vec![
        PartSpec {
            name: "store.rows",
            tier: Tier::State,
            bound: Bound::Rest,
        },
        PartSpec {
            name: "store.data",
            tier: Tier::State,
            bound: Bound::Rest,
        },
        PartSpec {
            name: "search.routes",
            tier: Tier::Memo,
            bound: Bound::Share {
                bps: 50,
                max: Some(64 * MIB),
            },
        },
        PartSpec {
            name: "build.shapes",
            tier: Tier::Memo,
            bound: Bound::Share { bps: 25, max: None },
        },
        PartSpec {
            name: "ingest.queue",
            tier: Tier::Fixed,
            bound: Bound::Bytes(64 * MIB),
        },
    ]
}

fn ledger(gib: Option<u64>) -> (Ledger, Vec<PartId>) {
    let limit = gib.map(|g| Limit::from_bytes(g * GIB).expect("a limit"));
    Ledger::new(limit, &parts()).expect("the parts fit")
}

#[test]
fn a_refusal_reaches_the_report_and_a_part_that_never_reported_is_named() {
    let (ledger, ids) = ledger(Some(8));
    let report = ledger.report();
    let names: Vec<_> = report.parts.iter().map(|p| p.name).collect();
    assert_eq!(
        names,
        parts().iter().map(|p| p.name).collect::<Vec<_>>(),
        "every part has its line, in order"
    );
    assert_eq!(
        report.silent().collect::<Vec<_>>(),
        names,
        "no part has said anything"
    );
    assert_eq!(report.refusing().count(), 0);

    ledger.charge(ids[0], 3, 480);
    ledger.credit(ids[1], 0, 0);
    ledger.refused(ids[2]);
    ledger.oldest(ids[4], 17);
    let report = ledger.report();
    assert_eq!(report.refusing().collect::<Vec<_>>(), ["search.routes"]);
    let routes = report.part("search.routes").expect("its line");
    assert_eq!((routes.refused, routes.entries, routes.bytes), (1, 0, 0));
    assert_eq!(
        report.part("ingest.queue").and_then(|p| p.oldest_slots),
        Some(17)
    );
    assert_eq!(report.part("store.rows").and_then(|p| p.oldest_slots), None);
    assert_eq!(
        report.silent().collect::<Vec<_>>(),
        ["build.shapes"],
        "the part that never said anything"
    );
    ledger.charge(ids[3], 1, 96);
    assert_eq!(ledger.report().silent().count(), 0);
    ledger.refused(ids[2]);
    ledger.refused(ids[0]);
    let report = ledger.report();
    assert_eq!(
        report.refusing().collect::<Vec<_>>(),
        ["store.rows", "search.routes"]
    );
    assert_eq!(report.part("search.routes").map(|p| p.refused), Some(2));
}

#[test]
fn bounds_follow_from_the_limit_and_the_state_tier_has_the_rest() {
    let (ledger, ids) = ledger(Some(8));
    let budget = 8 * GIB * 95 / 138;
    assert_eq!(ledger.budget(), budget);
    let routes = budget * 50 / 10_000;
    let shapes = budget * 25 / 10_000;
    assert!(routes < 64 * MIB);
    assert_eq!(ledger.bound(ids[2]), routes);
    assert_eq!(ledger.bound(ids[3]), shapes);
    assert_eq!(ledger.bound(ids[4]), 64 * MIB);
    let state = budget - routes - shapes - 64 * MIB;
    assert_eq!(ledger.bound(ids[0]), state);
    assert_eq!(
        ledger.bound(ids[1]),
        state,
        "the state parts share one bound"
    );
    let memory = ledger.report().memory;
    assert_eq!(
        (memory.limit, memory.budget, memory.state_bound),
        (Some(8 * GIB), budget, state)
    );

    // A share past its most is held at it.
    let (big, ids) = self::ledger(Some(64));
    assert_eq!(big.bound(ids[2]), 64 * MIB);
    assert_eq!(big.bound(ids[3]), big.budget() * 25 / 10_000);
}

#[test]
fn the_state_tier_is_over_as_one_and_has_room_under_ninety_percent() {
    let (ledger, ids) = ledger(Some(4));
    let bound = ledger.bound(ids[0]);
    // The least the tier holds at 90 % of its bound.
    let ninety = (bound * 9).div_ceil(10);
    ledger.charge(ids[0], 10, ninety / 2);
    ledger.charge(ids[1], 10, ninety - ninety / 2 - 1);
    assert!(ledger.room());
    ledger.charge(ids[1], 1, 1);
    assert!(
        !ledger.room(),
        "at 90 % there is no room for work nobody asked for"
    );
    assert_eq!(ledger.over(ids[0]), 0);
    ledger.charge(ids[1], 1, bound - ninety + 1000);
    assert_eq!(
        ledger.over(ids[0]),
        1000,
        "the tier's excess, whichever part holds it"
    );
    assert_eq!(ledger.over(ids[1]), 1000);
    ledger.evicted(ids[0], 4, 1500);
    assert_eq!(ledger.over(ids[1]), 0);
    let rows = ledger
        .report()
        .part("store.rows")
        .copied()
        .expect("its line");
    assert_eq!(
        (rows.entries, rows.bytes, rows.evicted, rows.evicted_bytes),
        (6, ninety / 2 - 1500, 4, 1500)
    );
    assert_eq!(ledger.report().memory.state_bytes, bound - 500);
    assert_eq!(ledger.state_bytes(), bound - 500, "the tier's figure alone");

    // A memo is over on its own.
    ledger.charge(ids[3], 1, ledger.bound(ids[3]) + 7);
    assert_eq!(ledger.over(ids[3]), 7);
    assert_eq!(ledger.over(ids[2]), 0);
    // A credit never takes a part below zero.
    ledger.credit(ids[2], 5, 5);
    let routes = ledger
        .report()
        .part("search.routes")
        .copied()
        .expect("its line");
    assert_eq!((routes.entries, routes.bytes), (0, 0));
    ledger.credit(ids[1], 0, u64::MAX);
    assert_eq!(ledger.report().memory.state_bytes, ninety / 2 - 1500);
    assert_eq!(ledger.state_bytes(), ninety / 2 - 1500);
    // A memo's bytes are not the tier's.
    assert_eq!(ledger.report().parts[3].bytes, ledger.bound(ids[3]) + 7);
}

#[test]
fn with_no_limit_the_state_tier_is_unbounded_and_the_others_keep_their_bounds_at_eight_gib() {
    let (free, ids) = ledger(None);
    let (eight, same) = ledger(Some(8));
    assert_eq!(free.bound(ids[0]), u64::MAX);
    assert!(free.room());
    free.charge(ids[0], 1, 1 << 50);
    assert!(free.room());
    assert_eq!(free.over(ids[0]), 0);
    for i in 2..5 {
        assert_eq!(
            free.bound(ids[i]),
            eight.bound(same[i]),
            "{}",
            parts()[i].name
        );
    }
    assert_eq!(free.report().memory.limit, None);
    free.resident(100 * GIB);
    assert_eq!(free.bound(ids[0]), u64::MAX, "no limit, no cut");
}

/// **Above 90 % of the limit the kernel's figure sets what the parts may
/// count together**: what they count now, times the limit less 5 % over
/// the figure, and the state tier what the others leave of it. While that
/// cuts, every figure is read: one over the limit less 5 % cuts by its
/// excess over the last one cut for, and one that stays where it was cuts
/// nothing more; one at or under it leaves the parts the room it has, in
/// the same proportion, under 90 % too, never less than they count nor
/// than the cut that stands. With
/// no cut, a figure under 90 % is not read. Memos and fixed parts are not
/// cut.
///
/// Red: a cut of the excess over 95 % over 1.38, from 97 %; every figure
/// over the limit less 5 % cutting; a figure that stays over it cut for
/// again after sixty figures; a figure under 90 % not read while the
/// bound is cut; a cut in the figure's proportion; a figure at or under
/// the limit less 5 % lowering the cut that stands to what is counted; a
/// figure over it again, after figures under it that gave no room back,
/// cutting of what is counted.
#[test]
fn the_kernels_figure_sets_what_the_parts_may_count_and_cuts_once_for_an_excess() {
    let (ledger, ids) = ledger(Some(10));
    let limit = 10 * GIB;
    let target = u128::from(limit) * 95 / 100;
    assert_eq!(target, 9_728 * u128::from(MIB));
    let full = ledger.bound(ids[0]);
    // The state tier counts `mib` MiB, and the process holds `held` MiB.
    let state = std::cell::Cell::new(0u64);
    let figure = |mib: u64, held: u64| {
        ledger.credit(ids[0], 0, state.get());
        ledger.charge(ids[0], 1, mib * MIB);
        state.set(mib * MIB);
        ledger.resident(held * MIB);
    };
    // `count` MiB in the proportion of the target to a figure of `held`.
    let in_proportion =
        |count: u64, held: u64| (u128::from(count * MIB) * target / u128::from(held * MIB)) as u64;
    assert_eq!(ledger.report().memory.resident, None);
    // No cut, and under 90 %: not read, whatever the proportion.
    figure(1_000, 8_000);
    assert_eq!(ledger.bound(ids[0]), full);
    assert_eq!(ledger.report().memory.resident, Some(8_000 * MIB));
    // Over 90 %, 2.4 times what is counted: the parts may count what they
    // count in the proportion of the room left, a little more.
    figure(4_000, 9_600);
    let mut may = in_proportion(4_000, 9_600);
    assert!(may > 4_000 * MIB && may < full);
    assert_eq!(ledger.bound(ids[0]), may);
    assert_eq!(ledger.report().memory.cut, full - may);
    // Over the limit less 5 %: a byte less counted for each byte over, of
    // what is counted now.
    figure(4_050, 9_900);
    may = (4_050 - (9_900 - 9_728)) * MIB;
    assert_eq!(ledger.bound(ids[0]), may);
    // The parts forgot for it, and the figure stays where it was, or
    // falls and stays over the limit less 5 %: nothing more is cut,
    // however often it is read.
    for held in [9_900, 9_900, 9_850, 9_800, 9_900].repeat(60) {
        figure(3_500, held);
        assert_eq!(ledger.bound(ids[0]), may);
    }
    // It rises: cut by its excess over the last figure cut for.
    figure(3_500, 9_950);
    may -= 50 * MIB;
    assert_eq!(ledger.bound(ids[0]), may);
    // At or under the limit less 5 %, a figure leaves the parts the room
    // it has, in proportion, but never less than the cut that stands: the
    // store forgets down to 90 % of its bound once it starts, and a bound
    // that fell to what is counted would make it forget a tenth more at
    // each figure while the allocator is slow to give back.
    figure(3_500, 9_700);
    assert!(in_proportion(3_500, 9_700) >= 3_500 * MIB);
    assert!(in_proportion(3_500, 9_700) < may);
    for held in [9_700, 9_650, 9_728].repeat(20) {
        figure(3_500, held);
        assert_eq!(ledger.bound(ids[0]), may, "{held}");
    }
    // None of them gave room back: the excess cut for stands. A figure
    // over the limit less 5 % again, under the last one cut for, cuts
    // nothing; over it, by its excess over that one, of the cut.
    figure(3_500, 9_800);
    assert_eq!(ledger.bound(ids[0]), may);
    figure(3_500, 9_960);
    may -= 10 * MIB;
    assert_eq!(ledger.bound(ids[0]), may);
    // The allocator gives back, under 90 % of the limit: the parts may
    // count more, in the proportion of the room.
    figure(3_500, 7_000);
    assert!(in_proportion(3_500, 7_000) > may);
    may = in_proportion(3_500, 7_000);
    assert_eq!(ledger.bound(ids[0]), may);
    // That ended the excess: a figure over the limit less 5 % cuts by its
    // excess over it again, of what is counted.
    figure(3_500, 9_800);
    may = (3_500 - (9_800 - 9_728)) * MIB;
    assert_eq!(ledger.bound(ids[0]), may);
    // What another part holds is not the state tier's: 100 MiB of the
    // queue's, counted with the state's 4,400.
    ledger.charge(ids[4], 1, 100 * MIB);
    figure(4_400, 8_700);
    assert_eq!(
        ledger.bound(ids[0]),
        in_proportion(4_500, 8_700) - 100 * MIB
    );
    ledger.credit(ids[4], 1, 100 * MIB);
    // Room for the whole budget: no cut, and under 90 % not read again.
    figure(6_000, 7_000);
    assert_eq!(
        (ledger.bound(ids[0]), ledger.report().memory.cut),
        (full, 0)
    );
    figure(1_000, 8_000);
    assert_eq!(ledger.bound(ids[0]), full);
    // Memos and fixed parts are not cut.
    figure(4_000, 9_600);
    assert!(ledger.bound(ids[0]) < full);
    assert_eq!(ledger.bound(ids[4]), 64 * MIB);
}

/// A model of a store on an allocator: the state tier fills to its bound,
/// a twentieth of it a second, and over it forgets down to 90 % of it, as
/// the store does; the process holds what `held` says of what the tier
/// counts each second, which the ledger is fed. What the tier counted at
/// the end, the least it counted after `from` seconds, and the last
/// figure. The figure is under `limit` at every second.
fn modelled(
    ledger: &Ledger,
    state_part: PartId,
    limit: u64,
    seconds: u64,
    from: u64,
    mut held: impl FnMut(u64, u64) -> u64,
) -> (u64, u64, u64) {
    let (mut state, mut least, mut last) = (0u64, u64::MAX, 0u64);
    for second in 0..seconds {
        let bound = ledger.bound(state_part);
        let next = if state > bound {
            bound / 10 * 9
        } else {
            (state + bound / 20).min(bound)
        };
        if next > state {
            ledger.charge(state_part, 0, next - state);
        } else {
            ledger.credit(state_part, 0, state - next);
        }
        state = next;
        if second >= from {
            least = least.min(state);
        }
        last = held(second, state);
        assert!(last < limit, "second {second}: {last} of {limit}");
        ledger.resident(last);
    }
    (state, least, last)
}

/// **A cut is taken once for an excess, whatever the allocator's delay.**
/// An allocator that holds, for what was forgotten, the holes it left:
/// the process holds what the tier counts, 2 % of the limit beside, and
/// holes that grow to half of the most the tier ever counted over five
/// minutes with the tier full; what is forgotten leaves the figure a byte
/// for a byte, thirty seconds later. The figure stays under 99 % of the
/// limit at every second, and the tier never counts under 85 % of what
/// fits (what the limit less 5 % leaves beside the holes).
///
/// Red: every figure over the limit less 5 % cutting, of what is counted
/// now (each figure that still holds what was forgotten cuts again: the
/// tier counts nothing at the least); a cut in the figure's proportion,
/// and a cut of the excess over 95 % over 1.38, from 97 % ("second 272:
/// 4253182140 of 4252017528").
#[test]
fn a_cut_is_taken_once_for_an_excess_whatever_the_allocators_delay() {
    let (ledger, ids) = ledger(Some(4));
    let limit = 4 * GIB;
    let mut most = 0u64;
    let mut recent = [0u64; 30];
    let (state, least, last) = modelled(
        &ledger,
        ids[0],
        limit / 100 * 99,
        1_800,
        300,
        |second, state| {
            most = most.max(state);
            recent[(second % 30) as usize] = state;
            let lagging = recent.iter().copied().max().unwrap_or(0);
            lagging + most / 2 * second.min(300) / 300 + limit / 50
        },
    );
    let fits = limit * 95 / 100 - most / 2 - limit / 50;
    assert!(
        least >= fits / 100 * 85,
        "the tier counts {state}, counted {least} at the least, and {fits} fits; the process \
         holds {last}"
    );
}

/// **An allocator that never gives back is cut for once.** The process
/// holds the most the tier ever counted times a factor that rises from
/// 1.30 to 1.45 over five minutes, and 2 % of the limit beside: nothing
/// the tier forgets brings its figure down. The figure stays under the
/// limit; the tier is cut for what the figure passed the limit less 5 %
/// by, a byte for a byte, and after half an hour counts over 85 % of the
/// most it counted: it is not made to forget, again and again, for a
/// figure that forgetting does not move.
///
/// Red: a figure that stays over the limit less 5 % cut for again after
/// sixty figures, and every figure over it cutting ("the tier counts 0
/// of the 2867396419 it counted").
#[test]
fn an_allocator_that_never_gives_back_is_cut_for_once() {
    let (ledger, ids) = ledger(Some(4));
    let limit = 4 * GIB;
    let mut most = 0u64;
    let (state, _, last) = modelled(&ledger, ids[0], limit, 1_800, 0, |second, state| {
        most = most.max(state);
        most * (130 + second.min(300) * 15 / 300) / 100 + limit / 50
    });
    assert!(
        last > limit / 100 * 95,
        "the figure passed the target: {last}"
    );
    assert!(
        state * 100 >= most * 85,
        "the tier counts {state} of the {most} it counted; the process holds {last}"
    );
}

/// **A figure that crosses the target again and again is cut for once.**
/// The state tier fills to its bound for a minute, the process holding
/// what it counts and a load beside it, under 90 % of the limit; then
/// nothing new comes (a replay after its load: what is forgotten is not
/// asked for again), and for two minutes the allocator keeps what is
/// forgotten: the figure crosses the limit less 5 %, a few MiB over then a
/// few under, whatever the tier forgets. Then it gives back. The tier,
/// cut for the highest figure, forgets once, to 90 % of the cut, and never
/// counts under 85 % of the most it counted; the figure stays under the
/// limit.
///
/// Red: a figure over the limit less 5 % again, after figures under it
/// that gave no room back, cutting of what is counted, which the store
/// forgot down to 90 % of the cut: a tenth more forgotten at each crossing
/// ("counted 38 MiB at the least, of 2734 MiB").
#[test]
fn a_figure_that_crosses_the_target_again_and_again_is_cut_for_once() {
    let (ledger, ids) = ledger(Some(4));
    let limit = 4 * GIB;
    let target = limit / 100 * 95;
    let wobble = [8, 4, 0, 2, 12, 6, 15, 3, 10, 1];
    let (mut state, mut most, mut least) = (0u64, 0u64, u64::MAX);
    for second in 0..600u64 {
        let bound = ledger.bound(ids[0]);
        let next = if state > bound {
            bound / 10 * 9
        } else if second < 60 {
            (state + bound / 20).min(bound)
        } else {
            state
        };
        if next > state {
            ledger.charge(ids[0], 0, next - state);
        } else {
            ledger.credit(ids[0], 0, state - next);
        }
        state = next;
        if second < 60 {
            most = most.max(state);
        } else {
            least = least.min(state);
        }
        let figure = match second {
            0..60 => (state + 768 * MIB).min(target - 16 * MIB),
            60..180 => target + 4 * MIB - wobble[(second % 10) as usize] * MIB,
            _ => state + limit / 4,
        };
        assert!(figure < limit, "second {second}: {figure}");
        ledger.resident(figure);
    }
    assert!(
        least * 100 >= most * 85,
        "counted {} MiB at the least, of {} MiB",
        least / MIB,
        most / MIB
    );
}

/// **A process that holds `F` times what is counted stays under its
/// limit, whatever `F`.** An allocator that gives back at once: the
/// process holds `F` times what the parts count and 2 % of the limit
/// beside them. For `F` of 1.2, 1.5, 1.6, 1.7, 1.8, 2.0 and 3.0, the
/// figure is under the limit at every second and ends under 97 % of it;
/// from 1.5 up, where the factor cuts, it ends over 93 % of it: the tier
/// holds what fits.
///
/// Red: a cut of the excess over 95 % over 1.38, from 97 %: with
/// `k = F / 1.38` the figure settles at `(L − 5 %) · 2k / (1 + k)`, over
/// the limit for `F` past 1.53.
#[test]
fn a_process_holding_any_factor_stays_under_its_limit() {
    for hundredths in [120u64, 150, 160, 170, 180, 200, 300] {
        let (ledger, ids) = ledger(Some(4));
        let limit = 4 * GIB;
        let others = 64 * MIB;
        ledger.charge(ids[4], 1, others);
        let (_, _, last) = modelled(&ledger, ids[0], limit, 300, 0, |_, state| {
            (state + others) * hundredths / 100 + limit / 50
        });
        assert!(last * 100 < limit * 97, "F {hundredths}: ends at {last}");
        assert!(
            hundredths < 150 || last * 100 > limit * 93,
            "F {hundredths}: ends at {last}"
        );
    }
}

#[test]
fn parts_that_do_not_fit_together_are_refused_by_name() {
    let limit = Limit::from_bytes(4 * GIB);
    let state = PartSpec {
        name: "a",
        tier: Tier::State,
        bound: Bound::Rest,
    };
    let refused = |parts: &[PartSpec]| Ledger::new(limit, parts).err();
    assert_eq!(refused(&[state, state]), Some(BudgetError::Twice("a")));
    assert_eq!(
        refused(&[PartSpec { name: "", ..state }]),
        Some(BudgetError::Unnamed)
    );
    for (tier, bound) in [
        (Tier::State, Bound::Bytes(1)),
        (Tier::Fixed, Bound::Rest),
        (Tier::Fixed, Bound::Share { bps: 1, max: None }),
        (Tier::Memo, Bound::Bytes(1)),
        (Tier::Memo, Bound::Rest),
    ] {
        assert_eq!(
            refused(&[PartSpec {
                name: "b",
                tier,
                bound
            }]),
            Some(BudgetError::Mismatched("b")),
            "{tier:?}"
        );
    }
    let memo = |name, bps| PartSpec {
        name,
        tier: Tier::Memo,
        bound: Bound::Share { bps, max: None },
    };
    assert!(
        refused(&[memo("m", 300), memo("n", 50)]).is_none(),
        "3.5 % is allowed"
    );
    assert_eq!(
        refused(&[memo("m", 300), memo("n", 51)]),
        Some(BudgetError::Shares(MEMO_BPS_MAX + 1))
    );
    let fixed = PartSpec {
        name: "f",
        tier: Tier::Fixed,
        bound: Bound::Bytes(3 * GIB),
    };
    assert!(matches!(
        refused(&[state, fixed]),
        Some(BudgetError::TooSmall { .. })
    ));
    assert!(
        Ledger::new(None, &[state, fixed]).is_ok(),
        "with no limit nothing is too small"
    );
    let names: Vec<&'static str> = (0..257).map(|i| &*String::leak(format!("p{i}"))).collect();
    let many: Vec<_> = names
        .iter()
        .map(|&name| PartSpec { name, ..state })
        .collect();
    assert_eq!(refused(&many), Some(BudgetError::TooManyParts(257)));
    assert!(refused(&many[..256]).is_none());
    let (ledger, ids) = Ledger::new(limit, &many[..256]).expect("256 parts");
    assert_eq!(ids[255].index(), 255);
    assert_eq!(ledger.part("p255"), Some(ids[255]));
    assert_eq!(ledger.part("p256"), None);
}

/// Room is under 90 %, strictly: a state tier at 90 % exactly has none.
#[test]
fn at_ninety_percent_exactly_there_is_no_room() {
    // 276 · 4,000,000 bytes: a budget of 760,000,000, whose 90 % is whole.
    let limit = Limit::from_bytes(276 * 4_000_000);
    let state = PartSpec {
        name: "store.rows",
        tier: Tier::State,
        bound: Bound::Rest,
    };
    let (ledger, ids) = Ledger::new(limit, &[state]).expect("one part");
    assert_eq!(ledger.bound(ids[0]), 760_000_000);
    ledger.charge(ids[0], 1, 683_999_999);
    assert!(ledger.room());
    ledger.charge(ids[0], 1, 1);
    assert!(!ledger.room(), "684,000,000 of 760,000,000 is 90 %");
    // The oldest age at its most still reads as said.
    ledger.oldest(ids[0], u64::MAX);
    assert_eq!(ledger.report().parts[0].oldest_slots, Some(u64::MAX - 1));
}

#[test]
fn a_name_asked_for_and_not_declared_is_remembered_once_in_the_order_asked() {
    let (ledger, ids) = ledger(Some(8));
    assert_eq!(ledger.part("store.rows"), Some(ids[0]));
    assert!(ledger.undeclared().is_empty());
    assert_eq!(ledger.part("store.waiting"), None);
    assert_eq!(ledger.part("index.pools"), None);
    assert_eq!(ledger.part("store.waiting"), None);
    assert_eq!(ledger.part("ingest.queue"), Some(ids[4]));
    assert_eq!(ledger.undeclared(), ["store.waiting", "index.pools"]);
    // Bounded: a name asked past the most kept is not.
    for i in 0..2 * dad_budget::UNDECLARED_MOST {
        assert_eq!(ledger.part(&format!("made.up{i}")), None);
    }
    let names = ledger.undeclared();
    assert_eq!(names.len(), dad_budget::UNDECLARED_MOST);
    assert_eq!(names[..2], ["store.waiting", "index.pools"]);
}
