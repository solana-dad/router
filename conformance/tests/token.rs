//! **What `dad-tx` and `dad-token` say of a token account is the token
//! programs' own doing**, on every mint the cases hold: the account the
//! associated token program makes for a mint is as long as `dad-token`
//! says, and the instruction that creates it if it is not there burns
//! what `dad-tx` declares for it.
//!
//! A caller counts the rent of an account a swap creates, and the bytes a
//! transaction loads, from that length; and it declares a transaction's
//! compute limit from what each creation it carries burns.

use std::collections::{BTreeMap, BTreeSet};

use dad_conformance::bench::COMPUTE_BUDGET_INSTRUCTION_UNITS;
use dad_conformance::case::sha256;
use dad_conformance::proof::{
    creation_may_be_under, creation_model, each_recorded, made_for, recorded,
};
use dad_conformance::Bench;
use dad_token::address::{
    is_token_program, ASSOCIATED_TOKEN_PROGRAM, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM,
    WRAPPED_SOL_MINT, WRAPPED_SOL_MINT_2022,
};
use dad_token::mint::{self, MINT_LEN};
use dad_token::pda;
use dad_tx::budget::{
    Creation, COMPUTE_UNITS_ACCOUNT_FOUND, COMPUTE_UNITS_ACCOUNT_FUNDED,
    COMPUTE_UNITS_ACCOUNT_MADE, COMPUTE_UNITS_ACCOUNT_MADE_2022, COMPUTE_UNITS_A_TRY,
    COMPUTE_UNITS_MOST,
};
use dad_tx::ix;
use dad_venue::{AccountMeta, Address, TokenAccount};
use solana_account::Account as Stored;

#[test]
fn a_token_account_is_as_long_as_its_mint_makes_it() {
    // Each mint once, with what was measured: its program, its own
    // length, and its accounts' length.
    let mut seen: BTreeMap<String, (bool, usize, usize)> = BTreeMap::new();
    for (name, case, fresh) in each_recorded("") {
        for (address, account) in &case.accounts {
            if !is_token_program(&account.owner) || !is_mint(&account.data) {
                continue;
            }
            // A mint several cases hold is measured once.
            if seen.contains_key(&address.to_string()) {
                continue;
            }
            let what = format!("{name}: {address}");
            let said = mint::token_account_len(&account.data, &account.owner)
                .unwrap_or_else(|e| panic!("{what}: {}", e.reason()))
                .unwrap_or_else(|| panic!("{what}: no length said"));
            let mut bench = fresh.clone();
            let trader = bench.trader;
            bench
                .fund(&trader, address, &account.owner, 0)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let made = bench
                .account(&pda::ata(&trader, &account.owner, address).unwrap())
                .unwrap_or_else(|| panic!("{what}: no account was made"));
            assert_eq!(made.owner, account.owner, "{what}");
            assert_eq!(made.data.len(), said, "{what}: the account's length");
            seen.insert(
                address.to_string(),
                (
                    account.owner == TOKEN_2022_PROGRAM,
                    account.data.len(),
                    said,
                ),
            );
        }
    }
    for (address, (extended, mint_len, account_len)) in &seen {
        println!(
            "{address}: {} mint of {mint_len} bytes, accounts of {account_len}",
            if *extended { "a Token-2022" } else { "a" }
        );
    }
    let longer = seen.values().filter(|(_, _, len)| *len > 165).count();
    let extended = seen.values().filter(|(extended, _, _)| *extended).count();
    // The cases' own numbers.
    assert_eq!(
        (seen.len(), extended, longer),
        (417, 127, 127),
        "mints, under Token-2022, with accounts longer than the token program's"
    );
}

/// `true` for a mint's bytes among what a token program owns: a mint with
/// no extension by its length, one with extensions by the kind it states
/// after the base state.
fn is_mint(data: &[u8]) -> bool {
    data.len() == MINT_LEN || (data.len() > 165 && data[165] == 1)
}

/// The tries a creation is measured at on every mint: an address of bump
/// 255, 254, 251 and 247. And twelve, on the first mint of each token
/// program.
const TRIES: [u32; 4] = [1, 2, 5, 9];
const TRIES_DEEP: u32 = 12;

/// splitmix64: reproducible addresses with no dependency.
fn address(state: &mut u64) -> Address {
    let mut bytes = [0u8; 32];
    for word in bytes.chunks_mut(8) {
        *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        word.copy_from_slice(&(z ^ (z >> 31)).to_le_bytes());
    }
    Address::new_from_array(bytes)
}

/// **A wallet nobody has whose token account of `mint` is at an address
/// `wanted` takes**: wallets are tried until one is. An address of bump
/// 247, nine tries of the associated token program's, is one wallet in
/// 512.
fn a_wallet(
    state: &mut u64,
    token_program: &Address,
    mint: &Address,
    wanted: impl Fn(&Address, u8) -> bool,
) -> (Address, Address, u8) {
    loop {
        let owner = address(state);
        if let Some((account, bump)) = pda::ata_with_bump(&owner, token_program, mint) {
            if wanted(&account, bump) {
                return (owner, account, bump);
            }
        }
    }
}

/// An address with `lamports` and no account.
fn lamports_at(bench: &mut Bench, address: Address, lamports: u64) {
    let sent = Stored {
        lamports,
        data: Vec::new(),
        owner: SYSTEM_PROGRAM,
        executable: false,
        rent_epoch: u64::MAX,
    };
    bench.svm.set_account(address, sent).unwrap();
}

/// What the creations of one kind burnt, besides their tries: the least
/// and the most, and how many were measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Measured {
    least: u64,
    most: u64,
    creations: u32,
}

/// **A wallet nobody has whose token account of `mint` is at an address
/// of one try that starts with the bytes `with`**. Two bytes are one
/// wallet in 65,536, and an address is found by its hash before it is
/// derived: the first address the associated token program tries is the
/// SHA-256 of the seeds, the bump 255, the program and a marker, where
/// that is no point of the curve, which `dad-token` says.
fn a_wallet_at(
    state: &mut u64,
    token_program: &Address,
    mint: &Address,
    with: &[u8],
) -> (Address, Address) {
    loop {
        let owner = address(state);
        let mut hashed = Vec::with_capacity(150);
        for seed in [owner.as_ref(), token_program.as_ref(), mint.as_ref()] {
            hashed.extend_from_slice(seed);
        }
        hashed.push(255);
        hashed.extend_from_slice(ASSOCIATED_TOKEN_PROGRAM.as_ref());
        hashed.extend_from_slice(b"ProgramDerivedAddress");
        if !sha256(&hashed).starts_with(with) {
            continue;
        }
        if let Some((account, 255)) = pda::ata_with_bump(&owner, token_program, mint) {
            assert!(account.as_ref().starts_with(with));
            return (owner, account);
        }
    }
}

/// **Sends the creation of `owner`'s account of `mint` alone, with the
/// bench's payer paying, and holds what it burnt to the model of a
/// creation, to the unit** ([`creation_model`]): the instruction and its
/// creation are `dad-tx`'s, from what the bench holds at the address.
/// What it was, and what it burnt.
fn sent(
    bench: &mut Bench,
    owner: &Address,
    mint: &Address,
    token_program: &Address,
    what: &str,
) -> (Creation, u64) {
    sent_beside(bench, owner, mint, token_program, &[], what)
}

/// **[`sent`], in a transaction that says `marks` of some accounts**: an
/// instruction of the compute budget program goes first and names them,
/// as signing or as written to. That program reads no account, and a
/// message marks an account by every instruction that names it: the
/// creation is handed its own accounts with those marks.
fn sent_beside(
    bench: &mut Bench,
    owner: &Address,
    mint: &Address,
    token_program: &Address,
    marks: &[AccountMeta],
    what: &str,
) -> (Creation, u64) {
    let (instruction, creation) =
        ix::create_associated_account(&bench.payer, owner, mint, token_program, &bench.chain())
            .unwrap_or_else(|| panic!("{what}: no instruction"));
    let account = TokenAccount {
        address: instruction.accounts[1].pubkey,
        owner: *owner,
        mint: *mint,
        token_program: *token_program,
    };
    let mut instructions = Vec::new();
    if !marks.is_empty() {
        let mut first = ix::compute_unit_limit(COMPUTE_UNITS_MOST);
        first.accounts = marks.to_vec();
        instructions.push(first);
    }
    instructions.push(instruction);
    let outcome = bench
        .send(&instructions)
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    let made = bench
        .account(&account.address)
        .unwrap_or_else(|| panic!("{what}: no account"));
    assert_eq!(made.owner, *token_program, "{what}");
    let burnt = outcome.units[instructions.len() - 1];
    // The transaction burnt that, and what the runtime charges for an
    // instruction of the compute budget program where it carries one.
    let beside = COMPUTE_BUDGET_INSTRUCTION_UNITS * (instructions.len() as u64 - 1);
    assert_eq!(outcome.compute_units, burnt + beside, "{what}");
    let model = creation_model(bench, &outcome, &account, &creation)
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    assert_eq!(burnt, model, "{what}: {creation:?} against its model");
    (creation, burnt)
}

/// **[`sent`], held to what `dad-tx` declares for the creation**: the
/// associated token program burns no more than its number, and under it
/// by no more than its kind moves. What it was, and what it burnt besides
/// its tries.
fn create(
    bench: &mut Bench,
    owner: &Address,
    mint: &Address,
    token_program: &Address,
    what: &str,
) -> (Creation, u64) {
    let (creation, burnt) = sent(bench, owner, mint, token_program, what);
    let declared = u64::from(creation.units());
    assert!(
        burnt <= declared && declared - burnt <= creation_may_be_under(&creation),
        "{what}: {creation:?} burnt {burnt}, and {declared} is declared for it"
    );
    let its_tries = u64::from(COMPUTE_UNITS_A_TRY * creation.tries());
    (creation, burnt - its_tries)
}

/// **A creation burns what `dad-tx` declares for it**, on the associated
/// token program and the two token programs of the cases, for every mint
/// the cases hold.
///
/// What `dad-tx` declares is a number for what the instruction meets at
/// the account's address, and 1,500 units for each address the program
/// tries on its way to it. So wallets are found whose account of the mint
/// is at an address of 1, 2, 5 and 9 tries (and 12, on the first mint of
/// each token program), and for each the instruction is sent where
/// nothing is at the address, where the account is, where lamports are
/// that are short of the account's rent, and where they cover it. Each
/// burn is held to that number: no more, and under it by no more than
/// the kind moves. Then what moves a kind is run to its ends: the payer's
/// own account, an account with a delegate and a close authority, a
/// native one, an address that starts with the byte its mint's starts
/// with, and one that starts with the payer's, each with nothing at it
/// and with lamports, a mint written with no extension. The highest each
/// kind was measured at is the number `dad-tx` declares it at, to the
/// unit.
///
/// And every one of those creations is held to the model of what a
/// creation burns, to the unit ([`creation_model`]): the proof knows the
/// addresses, and says what each burns and not only what it burns at the
/// most. The numbers are the highest measured at an address that shares
/// one byte with the start of its mint's or of the payer's; an address
/// that shares two burns nine units more than is declared for it, which
/// is pinned on the heaviest mint of each token program.
#[test]
fn a_creation_burns_what_is_declared_for_it() {
    let mut state = 0x7ac0_u64;
    let mut seen: BTreeMap<Address, ()> = BTreeMap::new();
    // By kind and token program: found, made, and made at an address with
    // lamports short of the rent and covering it.
    let mut measured: BTreeMap<(&'static str, bool), Measured> = BTreeMap::new();
    let mut note = |kind: &'static str, token_2022: bool, besides_its_tries: u64| {
        let entry = measured.entry((kind, token_2022)).or_insert(Measured {
            least: u64::MAX,
            most: 0,
            creations: 0,
        });
        entry.least = entry.least.min(besides_its_tries);
        entry.most = entry.most.max(besides_its_tries);
        entry.creations += 1;
    };
    let mut deep = [false; 2];
    // The mints an address was found for that starts as the payer's, and
    // of each token program the mint whose accounts burn the most to
    // create: what it burnt at an address that starts as the mint's.
    let mut as_the_payers = 0;
    let mut heaviest: [Option<(u64, String, Address, Bench)>; 2] = [None, None];
    for (name, case, fresh) in each_recorded("") {
        for (mint, account) in &case.accounts {
            if !is_token_program(&account.owner) || !is_mint(&account.data) {
                continue;
            }
            if seen.insert(*mint, ()).is_some() {
                continue;
            }
            let token_program = account.owner;
            let token_2022 = token_program == TOKEN_2022_PROGRAM;
            let mut tries = TRIES.to_vec();
            if !std::mem::replace(&mut deep[usize::from(token_2022)], true) {
                tries.push(TRIES_DEEP);
            }
            // What a creation that finds its account burns besides its
            // tries is the same at every one of them, to the unit: the
            // tries are all the bump moves.
            let mut found_at = Vec::new();
            for tries in tries {
                let what = format!("{name}: {mint}, {tries} tries");
                let (owner, at, bump) = a_wallet(&mut state, &token_program, mint, |_, bump| {
                    256 - u32::from(bump) == tries
                });
                // Nothing at the address, then the account.
                let mut bench = fresh.clone();
                let (creation, besides) = create(&mut bench, &owner, mint, &token_program, &what);
                let made = Creation::Made {
                    bump,
                    token_program,
                };
                assert_eq!((creation, creation.tries()), (made, tries), "{what}");
                note("made", token_2022, besides);
                let (creation, besides) = create(&mut bench, &owner, mint, &token_program, &what);
                assert_eq!(creation, Creation::Found { bump }, "{what}");
                note("found", token_2022, besides);
                found_at.push(besides);
                // Lamports at the address: the least anybody can send
                // there, which is short of the account's rent; and the
                // account's rent itself.
                let rent = bench
                    .svm
                    .minimum_balance_for_rent_exemption(bench.account(&at).unwrap().data.len());
                let short = fresh.svm.minimum_balance_for_rent_exemption(0);
                for (kind, lamports) in [("short of the rent", short), ("the rent", rent)] {
                    let mut bench = fresh.clone();
                    lamports_at(&mut bench, at, lamports);
                    let (creation, besides) =
                        create(&mut bench, &owner, mint, &token_program, &what);
                    let funded = Creation::Funded {
                        bump,
                        token_program,
                    };
                    assert_eq!(creation, funded, "{what}: {kind}");
                    note(kind, token_2022, besides);
                    assert_eq!(bench.account(&at).unwrap().lamports, rent, "{what}: {kind}");
                }
            }
            assert!(
                found_at.iter().all(|besides| *besides == found_at[0]),
                "{name}: {mint}: {found_at:?}"
            );
            // The payer's own account: the wallet is named once among the
            // instruction's accounts, and the program reads one less.
            let what = format!("{name}: {mint}, the payer's own");
            let mut bench = fresh.clone();
            let payer = bench.payer;
            let (creation, besides) = create(&mut bench, &payer, mint, &token_program, &what);
            assert!(matches!(creation, Creation::Made { .. }), "{what}");
            note("made", token_2022, besides);
            let (creation, besides) = create(&mut bench, &payer, mint, &token_program, &what);
            assert!(matches!(creation, Creation::Found { .. }), "{what}");
            note("found", token_2022, besides);
            let at = pda::ata(&payer, &token_program, mint).unwrap();
            let rent = bench.account(&at).unwrap().lamports;
            let mut bench = fresh.clone();
            lamports_at(&mut bench, at, rent);
            let (creation, besides) = create(&mut bench, &payer, mint, &token_program, &what);
            assert!(matches!(creation, Creation::Funded { .. }), "{what}");
            note("the rent", token_2022, besides);
            // An address that starts with the byte its mint's starts with:
            // the associated token program compares the two a byte at a
            // time where it hands them to the token program, whatever
            // was at the address.
            let what = format!("{name}: {mint}, an address that starts as its mint's");
            let first = mint.as_ref()[0];
            // One byte and no more: each byte more is nine units more.
            let (owner, _, _) = a_wallet(&mut state, &token_program, mint, |account, _| {
                account.as_ref()[0] == first && account.as_ref()[1] != mint.as_ref()[1]
            });
            let mut bench = fresh.clone();
            let (_, besides) = create(&mut bench, &owner, mint, &token_program, &what);
            note("made", token_2022, besides);
            let most = &mut heaviest[usize::from(token_2022)];
            if most.as_ref().is_none_or(|most| besides > most.0) {
                *most = Some((besides, name.clone(), *mint, fresh.clone()));
            }
            let at = pda::ata(&owner, &token_program, mint).unwrap();
            let rent = bench.account(&at).unwrap().lamports;
            let short = fresh.svm.minimum_balance_for_rent_exemption(0);
            for (kind, lamports) in [("short of the rent", short), ("the rent", rent)] {
                let mut bench = fresh.clone();
                lamports_at(&mut bench, at, lamports);
                let (creation, besides) = create(&mut bench, &owner, mint, &token_program, &what);
                assert!(
                    matches!(creation, Creation::Funded { .. }),
                    "{what}: {kind}"
                );
                note(kind, token_2022, besides);
            }
            // And one that starts with the byte the payer's starts with:
            // the same nine units where the payer sends the address
            // lamports, for the same comparison where the two are handed
            // to the system program.
            let what = format!("{name}: {mint}, an address that starts as the payer's");
            let payer = fresh.payer;
            if payer.as_ref()[0] != first {
                // One byte and no more, as of the mint's.
                let owner = loop {
                    let (owner, at) =
                        a_wallet_at(&mut state, &token_program, mint, &payer.as_ref()[..1]);
                    if at.as_ref()[1] != payer.as_ref()[1] {
                        break owner;
                    }
                };
                let mut bench = fresh.clone();
                let (_, besides) = create(&mut bench, &owner, mint, &token_program, &what);
                note("made", token_2022, besides);
                // With lamports there that are short of the rent the
                // payer sends the rest, and the nine units are burnt;
                // with the rent there it sends nothing, and they are not.
                let at = pda::ata(&owner, &token_program, mint).unwrap();
                let rent = bench.account(&at).unwrap().lamports;
                let short = fresh.svm.minimum_balance_for_rent_exemption(0);
                for (kind, lamports) in [("short of the rent", short), ("the rent", rent)] {
                    let mut bench = fresh.clone();
                    lamports_at(&mut bench, at, lamports);
                    let (creation, besides) =
                        create(&mut bench, &owner, mint, &token_program, &what);
                    assert!(
                        matches!(creation, Creation::Funded { .. }),
                        "{what}: {kind}"
                    );
                    note(kind, token_2022, besides);
                }
                as_the_payers += 1;
            }
            // An account with a delegate and a close authority, and
            // native: every field of it that moves what reading it burns.
            let what = format!("{name}: {mint}, an account with every field set");
            let (owner, at, bump) = a_wallet(&mut state, &token_program, mint, |_, _| true);
            let mut bench = fresh.clone();
            create(&mut bench, &owner, mint, &token_program, &what);
            let mut account = bench.account(&at).unwrap();
            account.data[72..76].copy_from_slice(&[1, 0, 0, 0]);
            account.data[76..108].copy_from_slice(&[7; 32]);
            account.data[109..113].copy_from_slice(&[1, 0, 0, 0]);
            account.data[113..121].copy_from_slice(&2_039_280u64.to_le_bytes());
            account.data[121..129].copy_from_slice(&u64::MAX.to_le_bytes());
            account.data[129..133].copy_from_slice(&[1, 0, 0, 0]);
            account.data[133..165].copy_from_slice(&[9; 32]);
            bench.svm.set_account(at, account).unwrap();
            let (creation, besides) = create(&mut bench, &owner, mint, &token_program, &what);
            assert_eq!(creation, Creation::Found { bump }, "{what}");
            note("found", token_2022, besides);
        }
    }
    // A mint with no extension at all under Token-2022, which no case
    // holds: the bytes of a mint of the token program, written under the
    // other. The least a creation under Token-2022 burns.
    let (_, case, fresh) = recorded("raydium-clmm-token-2022").remove(0);
    let plain = case
        .accounts
        .values()
        .find(|account| account.owner == TOKEN_PROGRAM && account.data.len() == MINT_LEN)
        .expect("a mint of the token program");
    let mut bench = fresh;
    // Use an ATA that shares no prefix with its payer or mint: a byte
    // in common adds nine units, which would not measure the least burn.
    let payer = bench.payer;
    let mint = loop {
        let mint = address(&mut state);
        let ata = pda::ata(&payer, &TOKEN_2022_PROGRAM, &mint).unwrap();
        if ata.as_ref()[0] != mint.as_ref()[0] && ata.as_ref()[0] != payer.as_ref()[0] {
            break mint;
        }
    };
    let written = Stored {
        lamports: plain.lamports,
        data: plain.data.clone(),
        owner: TOKEN_2022_PROGRAM,
        executable: false,
        rent_epoch: u64::MAX,
    };
    bench.svm.set_account(mint, written).unwrap();
    let what = "a mint written with no extension under Token-2022";
    let (creation, plain_made) = create(&mut bench, &payer, &mint, &TOKEN_2022_PROGRAM, what);
    assert!(matches!(creation, Creation::Made { .. }), "{what}");
    let at = pda::ata(&payer, &TOKEN_2022_PROGRAM, &mint).unwrap();
    let made = bench.account(&at).unwrap();
    assert_eq!(made.data.len(), 170, "{what}");
    // And the same at an address that holds its rent already: the least
    // a creation declared at the most burns.
    bench.svm.set_account(at, Default::default()).unwrap();
    lamports_at(&mut bench, at, made.lamports);
    let (creation, plain_covered) = create(&mut bench, &payer, &mint, &TOKEN_2022_PROGRAM, what);
    assert!(matches!(creation, Creation::Funded { .. }), "{what}");

    for ((kind, token_2022), measured) in &measured {
        println!(
            "{kind}, under {}: {measured:?}",
            if *token_2022 {
                "Token-2022"
            } else {
                "the token program"
            }
        );
    }
    println!("{what}: {plain_made}");
    let of = |kind: &'static str, token_2022: bool| {
        let measured = measured[&(kind, token_2022)];
        (measured.least, measured.most, measured.creations)
    };
    // The number `dad-tx` declares each kind at is the highest it was
    // measured at, to the unit; and the lowest is as far under it as the
    // bench lets a creation be ([`creation_may_be_under`]).
    let found = |token_2022| of("found", token_2022);
    assert_eq!(
        found(false),
        (2_838, 2_994, 1_741),
        "under the token program"
    );
    assert_eq!(found(true), (2_857, 3_013, 763), "under Token-2022");
    assert_eq!(COMPUTE_UNITS_ACCOUNT_FOUND, 3_013);
    let made = |token_2022| of("made", token_2022);
    assert_eq!(
        made(false),
        (11_913, 12_027, 2_031),
        "under the token program"
    );
    assert_eq!(made(true), (14_347, 19_508, 890), "under Token-2022");
    assert_eq!(
        (COMPUTE_UNITS_ACCOUNT_MADE, COMPUTE_UNITS_ACCOUNT_MADE_2022),
        (12_027, 19_508)
    );
    assert_eq!(plain_made, 14_347, "{what}");
    // An address with lamports short of the rent costs 3,081 more than
    // one with none, and 1,746 less than that where they cover it.
    let short = |token_2022| of("short of the rent", token_2022);
    assert_eq!(
        short(false),
        (15_095, 15_108, 1_741),
        "under the token program"
    );
    assert_eq!(short(true), (17_529, 22_589, 763), "under Token-2022");
    assert_eq!(COMPUTE_UNITS_ACCOUNT_FUNDED, 3_081);
    let covered = |token_2022| of("the rent", token_2022);
    assert_eq!(
        covered(false),
        (13_248, 13_362, 2_031),
        "under the token program"
    );
    assert_eq!(covered(true), (15_682, 20_843, 890), "under Token-2022");
    assert_eq!(plain_covered, 15_682, "{what}");
    // And the bench lets a creation be under its number by what its kind
    // was measured to move, and no more.
    let under = |creation: Creation, least: u64| {
        let besides_its_tries = u64::from(creation.units() - COMPUTE_UNITS_A_TRY);
        (creation_may_be_under(&creation), besides_its_tries - least)
    };
    let (token, token_2022) = (TOKEN_PROGRAM, TOKEN_2022_PROGRAM);
    let made_under = |token_program| Creation::Made {
        bump: 255,
        token_program,
    };
    let funded_under = |token_program| Creation::Funded {
        bump: 255,
        token_program,
    };
    assert_eq!(under(Creation::Found { bump: 255 }, 2_838), (175, 175));
    assert_eq!(under(made_under(token), 11_913), (114, 114));
    assert_eq!(under(made_under(token_2022), plain_made), (5_161, 5_161));
    assert_eq!(under(funded_under(token), 13_248), (1_860, 1_860));
    assert_eq!(
        under(funded_under(token_2022), plain_covered),
        (6_907, 6_907)
    );
    assert_eq!(seen.len(), 417, "the mints of the cases");
    // The numbers are the highest measured, at an address that starts
    // with one byte of its mint's or of the payer's: one address in 128.
    // Each byte more is nine units more, and no number carries room for
    // it. On the mint of each token program whose accounts burn the most
    // to create, an address of two bytes, of the mint's and of the
    // payer's, each one address in 65,536: the creation burns nine units
    // more than `dad-tx` declares for it, and the model says so to the
    // unit ([`sent`]). The nine are the margin's, whose share for one
    // creation is 2,705 units at the least.
    assert_eq!(
        as_the_payers,
        seen.len(),
        "mints with an address that starts as the payer's"
    );
    let mut two_bytes = Vec::new();
    for (token_2022, most) in heaviest.into_iter().enumerate() {
        let (most, name, mint, fresh) = most.expect("a mint of each token program");
        let token_program = if token_2022 == 1 {
            TOKEN_2022_PROGRAM
        } else {
            TOKEN_PROGRAM
        };
        let declared = Creation::Made {
            bump: 255,
            token_program,
        };
        assert_eq!(
            most + u64::from(COMPUTE_UNITS_A_TRY),
            u64::from(declared.units()),
            "{name}: {mint}"
        );
        for (whose, with) in [("its mint's", mint), ("the payer's", fresh.payer)] {
            let what = format!("{name}: {mint}, an address that starts as {whose} by two bytes");
            let (owner, _) = a_wallet_at(&mut state, &token_program, &mint, &with.as_ref()[..2]);
            let mut bench = fresh.clone();
            let (creation, burnt) = sent(&mut bench, &owner, &mint, &token_program, &what);
            assert_eq!(creation, declared, "{what}");
            two_bytes.push((token_2022 == 1, whose, burnt - u64::from(creation.units())));
        }
    }
    assert_eq!(
        two_bytes,
        [
            (false, "its mint's", 9),
            (false, "the payer's", 9),
            (true, "its mint's", 9),
            (true, "the payer's", 9)
        ],
        "what an address of two bytes burnt over the number declared"
    );
}

/// **What a creation burns moves by what the account it finds holds, and
/// by what the rest of its transaction says of its accounts, to the
/// unit**: on the first mint of each token program the cases hold.
///
/// An account that is there is read field by field, and each field that
/// is set is read further: a delegate, a close authority, and the
/// lamports of a native account. Each is written alone into an account
/// the token program made, and the creation that finds it burns that
/// much more.
///
/// And a program is handed each of its accounts as the whole message
/// marks it, signing or written to, whichever instruction says so. The
/// creation names the account's owner and its mint as only read; here an
/// instruction ahead of it names the owner as signing, as written to,
/// and the same of the mint, and the creation burns less: reading a mark
/// that is set costs a unit less than reading one that is not, and the
/// token program is handed the mint again, and the owner's marks are
/// read once more, where the account is created. A swap has its trader
/// sign and pay, and a mint signs the transaction that creates it.
///
/// Each creation is held to its model with those marks ([`sent_beside`]),
/// which is what holds every creation a swap of any proof carries.
#[test]
fn a_creation_burns_by_what_it_finds_and_by_what_its_transaction_says() {
    let mut state = 0x51a7_u64;
    let mut done = [false; 2];
    let mut fields = Vec::new();
    let mut marked = Vec::new();
    for (name, case, fresh) in each_recorded("") {
        for (mint, account) in &case.accounts {
            // A mint of wrapped SOL makes a native account already.
            if !is_token_program(&account.owner)
                || !is_mint(&account.data)
                || [WRAPPED_SOL_MINT, WRAPPED_SOL_MINT_2022].contains(mint)
            {
                continue;
            }
            let token_program = account.owner;
            let token_2022 = token_program == TOKEN_2022_PROGRAM;
            if std::mem::replace(&mut done[usize::from(token_2022)], true) {
                continue;
            }
            let (owner, at, _) = a_wallet(&mut state, &token_program, mint, |_, bump| bump == 255);
            // The states the address is in before the creation: nothing,
            // the account, lamports short of its rent and its rent.
            let mut with_the_account = fresh.clone();
            let what = format!("{name}: {mint}");
            sent(&mut with_the_account, &owner, mint, &token_program, &what);
            let made = with_the_account.account(&at).unwrap();
            let mut short = fresh.clone();
            let least = fresh.svm.minimum_balance_for_rent_exemption(0);
            lamports_at(&mut short, at, least);
            let mut covered = fresh.clone();
            lamports_at(&mut covered, at, made.lamports);
            // What the account holds.
            let (_, plain) = sent(
                &mut with_the_account.clone(),
                &owner,
                mint,
                &token_program,
                &what,
            );
            type Write = fn(&mut Vec<u8>);
            let holds: [(&str, Write); 3] = [
                ("a delegate", |data| {
                    data[72..76].copy_from_slice(&[1, 0, 0, 0]);
                    data[76..108].copy_from_slice(&[7; 32]);
                    data[121..129].copy_from_slice(&u64::MAX.to_le_bytes());
                }),
                ("native", |data| {
                    data[109..113].copy_from_slice(&[1, 0, 0, 0]);
                    data[113..121].copy_from_slice(&2_039_280u64.to_le_bytes());
                }),
                ("a close authority", |data| {
                    data[129..133].copy_from_slice(&[1, 0, 0, 0]);
                    data[133..165].copy_from_slice(&[9; 32]);
                }),
            ];
            for (field, write) in holds {
                let what = format!("{what}: an account with {field}");
                let mut bench = with_the_account.clone();
                let mut written = made.clone();
                write(&mut written.data);
                bench.svm.set_account(at, written).unwrap();
                let (creation, burnt) = sent(&mut bench, &owner, mint, &token_program, &what);
                assert!(matches!(creation, Creation::Found { .. }), "{what}");
                fields.push((token_2022, field, burnt - plain));
            }
            // What the transaction says.
            let mark = |key: &Address, signs: bool, written: bool| AccountMeta {
                pubkey: *key,
                is_signer: signs,
                is_writable: written,
            };
            let says = [
                ("the owner signs", vec![mark(&owner, true, false)]),
                ("the owner is written to", vec![mark(&owner, false, true)]),
                ("the mint is written to", vec![mark(mint, false, true)]),
                ("the mint signs", vec![mark(mint, true, false)]),
                (
                    "all of them",
                    vec![mark(&owner, true, true), mark(mint, true, true)],
                ),
            ];
            let states = [
                ("nothing", &fresh),
                ("the account", &with_the_account),
                ("lamports short of the rent", &short),
                ("the rent", &covered),
            ];
            for (state, before) in states {
                let none = [mark(&Address::new_from_array([0x77; 32]), false, false)];
                let what = format!("{what}: {state}");
                let (_, unmarked) = sent_beside(
                    &mut (*before).clone(),
                    &owner,
                    mint,
                    &token_program,
                    &none,
                    &what,
                );
                let (_, alone) = sent(&mut (*before).clone(), &owner, mint, &token_program, &what);
                assert_eq!(
                    unmarked, alone,
                    "{what}: beside an instruction that marks nothing"
                );
                for (said, marks) in &says {
                    let what = format!("{what}, {said}");
                    let (_, burnt) = sent_beside(
                        &mut (*before).clone(),
                        &owner,
                        mint,
                        &token_program,
                        marks,
                        &what,
                    );
                    marked.push((token_2022, state, *said, alone - burnt));
                }
            }
        }
    }
    assert_eq!(done, [true; 2]);
    // The token program's first, whichever case comes first.
    fields.sort_by_key(|(token_2022, _, _)| *token_2022);
    marked.sort_by_key(|(token_2022, _, _, _)| *token_2022);
    println!("{fields:#?}");
    println!("{marked:#?}");
    let by_field = [("a delegate", 26), ("native", 1), ("a close authority", 30)];
    let fields_of = |token_2022| by_field.map(|(field, more)| (token_2022, field, more));
    assert_eq!(
        fields,
        [fields_of(false), fields_of(true)].concat(),
        "what a field of the account that is there burns more"
    );
    // One unit for each mark where the account is there; two for each of
    // the owner's and three for each of the mint's where it is created,
    // whatever was at its address.
    let found = [1, 1, 1, 1, 4];
    let created = [2, 2, 3, 3, 10];
    let said = [
        "the owner signs",
        "the owner is written to",
        "the mint is written to",
        "the mint signs",
        "all of them",
    ];
    let mut expected = Vec::new();
    for token_2022 in [false, true] {
        for (state, less) in [
            ("nothing", created),
            ("the account", found),
            ("lamports short of the rent", created),
            ("the rent", created),
        ] {
            for (said, less) in said.iter().zip(less) {
                expected.push((token_2022, state, *said, less));
            }
        }
    }
    assert_eq!(marked, expected, "what a mark lowers a creation by");
}

/// Extensions of a Token-2022 mint, in an order: each one's kind and its
/// bytes.
type Extensions = Vec<(u16, Vec<u8>)>;

/// The extensions of a Token-2022 mint, in the order its bytes hold
/// them.
fn extensions(data: &[u8]) -> Extensions {
    let mut found = Vec::new();
    let mut at = 166;
    while at + 4 <= data.len() {
        let kind = u16::from_le_bytes([data[at], data[at + 1]]);
        let len = usize::from(u16::from_le_bytes([data[at + 2], data[at + 3]]));
        if kind == 0 {
            break;
        }
        found.push((kind, data[at + 4..at + 4 + len].to_vec()));
        at += 4 + len;
    }
    found
}

/// The bytes of a Token-2022 mint that starts as `mint` does and carries
/// `extensions`, in the order given.
fn mint_with(mint: &[u8], extensions: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let mut data = mint[..MINT_LEN].to_vec();
    data.resize(165, 0);
    // What the bytes are: a mint.
    data.push(1);
    for (kind, bytes) in extensions {
        data.extend_from_slice(&kind.to_le_bytes());
        data.extend_from_slice(&u16::try_from(bytes.len()).unwrap().to_le_bytes());
        data.extend_from_slice(bytes);
    }
    data
}

/// The extensions a Token-2022 mint can carry, by the number the program
/// gives each, with the length of the ones whose length is fixed.
const TRANSFER_FEE: u16 = 1;
const CLOSE_AUTHORITY: u16 = 3;
const CONFIDENTIAL: u16 = 4;
const DEFAULT_STATE: u16 = 6;
const NON_TRANSFERABLE: u16 = 9;
const INTEREST: u16 = 10;
const PERMANENT_DELEGATE: u16 = 12;
const TRANSFER_HOOK: u16 = 14;
const CONFIDENTIAL_FEE: u16 = 16;
const METADATA_POINTER: u16 = 18;
const METADATA: u16 = 19;
const GROUP_POINTER: u16 = 20;
const GROUP: u16 = 21;
const MEMBER_POINTER: u16 = 22;
const MEMBER: u16 = 23;
const CONFIDENTIAL_MINT_BURN: u16 = 24;
const SCALED_UI: u16 = 25;
const PAUSABLE: u16 = 26;

/// An extension the heaviest recorded mint does not carry, written
/// empty: zeroes of its length, and for the default state of an account
/// the one that is not frozen.
fn written_empty(kind: u16) -> (u16, Vec<u8>) {
    let bytes = match kind {
        DEFAULT_STATE => vec![1],
        NON_TRANSFERABLE => Vec::new(),
        INTEREST => vec![0; 52],
        GROUP_POINTER | MEMBER_POINTER => vec![0; 64],
        GROUP => vec![0; 80],
        MEMBER => vec![0; 72],
        CONFIDENTIAL_MINT_BURN => vec![0; 196],
        SCALED_UI => vec![0; 56],
        PAUSABLE => vec![0; 33],
        other => panic!("{other}: an extension the recorded mint carries"),
    };
    (kind, bytes)
}

/// **What a Token-2022 mint of other extensions than the recorded ones,
/// or of the same in another order, burns over the number `dad-tx`
/// declares for an account of it.**
///
/// `dad-tx` declares a creation under Token-2022 at what the heaviest
/// recorded mint burns, and does not read the mint. The program does: it
/// looks through the mint's extensions, one at a time, for each one that
/// sizes the account or sets it up, so what it burns goes by which
/// extensions the mint carries and by where they are among its bytes.
/// Here mints are written from the heaviest recorded one, which carries
/// eight:
///
/// - its own extensions in its own order, which burns what the recorded
///   mint burns, to the unit;
/// - the same eight in three other orders: turned round, and with the
///   permanent delegate last and first, which of the 40,320 orders of the
///   eight are the one that burns the most and the one that burns the
///   least (each was tried once to find them; the proof writes the two);
/// - with one, two and three extensions more, before and after them;
/// - with every extension a mint can carry, eighteen, which no mint the
///   program initialized carries together: in four orders, the last the
///   one that burnt the most of six thousand tried;
/// - with sixteen of them, which a mint the chain holds can carry: the
///   eighteen in the order that burnt the most, without the one that
///   stops every transfer, which no pool can trade, and without one of
///   the two the program refuses together, an interest rate and a scaled
///   amount;
/// - with metadata 5,000 bytes longer, which costs two units for each
///   250 bytes: the program is handed the mint twice, and the runtime
///   charges the bytes of an account handed to a program it calls; and
///   with metadata of the most a value holds, 65,535 bytes, its length
///   a number of 16 bits: the eight, and the sixteen.
///
/// Each is measured at an address of one try that starts with one byte
/// of the mint's, as the number is, and held to the model of a creation
/// to the unit. What each burns over the number is pinned, and whether
/// that is past what the margin adds for the creation itself, a fifth of
/// what it is declared at: none is, the heaviest a chain can hold, the
/// sixteen with the longest metadata, among them. The rest of it is paid by the
/// margin of what else the transaction declares.
///
/// And the creation sent again, which finds the account it made: on every
/// one of these mints it burns what it burns on a mint of none, under the
/// number declared for it, as the account it reads does not grow with
/// the mint's extensions past a few bytes.
#[test]
fn what_a_mint_of_other_extensions_burns_over_the_number_is_measured() {
    // The recorded mint the orders below were found for, of eight
    // extensions; and the recorded mint with the most, of ten, whose
    // creation is the number.
    let eight = [
        CLOSE_AUTHORITY,
        PERMANENT_DELEGATE,
        TRANSFER_FEE,
        CONFIDENTIAL,
        CONFIDENTIAL_FEE,
        TRANSFER_HOOK,
        METADATA_POINTER,
        METADATA,
    ];
    let mut of_eight: Option<(String, Vec<u8>, Bench)> = None;
    let mut most = (0, String::new());
    for (name, case, fresh) in each_recorded("") {
        for account in case.accounts.values() {
            if account.owner != TOKEN_2022_PROGRAM || !is_mint(&account.data) {
                continue;
            }
            let kinds: Vec<u16> = extensions(&account.data)
                .iter()
                .map(|(kind, _)| *kind)
                .collect();
            if kinds.len() > most.0 {
                most = (kinds.len(), name.clone());
            }
            if kinds == eight && of_eight.is_none() {
                of_eight = Some((name.clone(), account.data.clone(), fresh.clone()));
            }
        }
    }
    assert_eq!(
        most.0, 10,
        "the recorded mint with the most extensions: {most:?}"
    );
    let (name, recorded_mint, fresh) = of_eight.expect("a recorded mint of the eight");
    let carried = extensions(&recorded_mint);
    let kinds: Vec<u16> = carried.iter().map(|(kind, _)| *kind).collect();
    println!(
        "{name}: a mint of {} bytes, extensions {kinds:?}",
        recorded_mint.len()
    );
    let turned: Vec<_> = carried.iter().rev().cloned().collect();
    // In the order of `kinds`, each with the recorded mint's bytes for it
    // or written empty.
    let ordered = |kinds: &[u16]| -> Extensions {
        kinds
            .iter()
            .map(|kind| {
                carried
                    .iter()
                    .find(|(carried, _)| carried == kind)
                    .cloned()
                    .unwrap_or_else(|| written_empty(*kind))
            })
            .collect()
    };
    let rest: Vec<u16> = kinds
        .iter()
        .copied()
        .filter(|kind| *kind != PERMANENT_DELEGATE)
        .collect();
    let delegate_last = ordered(&[&rest[..], &[PERMANENT_DELEGATE]].concat());
    let delegate_first = ordered(&[&[PERMANENT_DELEGATE], &rest[..]].concat());
    // Of six thousand orders of the eighteen tried once, the one that
    // burnt the most.
    let heaviest_found = ordered(&[
        MEMBER_POINTER,
        SCALED_UI,
        MEMBER,
        TRANSFER_FEE,
        PAUSABLE,
        GROUP_POINTER,
        GROUP,
        CONFIDENTIAL_FEE,
        METADATA,
        CONFIDENTIAL_MINT_BURN,
        CONFIDENTIAL,
        NON_TRANSFERABLE,
        CLOSE_AUTHORITY,
        TRANSFER_HOOK,
        INTEREST,
        METADATA_POINTER,
        PERMANENT_DELEGATE,
        DEFAULT_STATE,
    ]);
    assert_eq!(heaviest_found.len(), 18);
    // And of some eighteen thousand more orders, each tried once: the
    // order of the eighteen that burnt the least, and, of six thousand
    // orders of the eight with a pause, a default state and a scaled
    // amount, the one that burnt the most.
    let lightest_found = ordered(&[
        DEFAULT_STATE,
        PERMANENT_DELEGATE,
        MEMBER_POINTER,
        SCALED_UI,
        MEMBER,
        TRANSFER_FEE,
        PAUSABLE,
        GROUP_POINTER,
        GROUP,
        CONFIDENTIAL_FEE,
        METADATA,
        CONFIDENTIAL_MINT_BURN,
        CONFIDENTIAL,
        NON_TRANSFERABLE,
        CLOSE_AUTHORITY,
        TRANSFER_HOOK,
        INTEREST,
        METADATA_POINTER,
    ]);
    assert_eq!(lightest_found.len(), 18);
    let eleven_heaviest_found = ordered(&[
        SCALED_UI,
        PAUSABLE,
        METADATA,
        METADATA_POINTER,
        TRANSFER_HOOK,
        CONFIDENTIAL_FEE,
        CONFIDENTIAL,
        TRANSFER_FEE,
        CLOSE_AUTHORITY,
        PERMANENT_DELEGATE,
        DEFAULT_STATE,
    ]);
    let with = |before: &[u16], after: &[u16]| -> Extensions {
        before
            .iter()
            .map(|kind| written_empty(*kind))
            .chain(carried.iter().cloned())
            .chain(after.iter().map(|kind| written_empty(*kind)))
            .collect()
    };
    let others = [
        DEFAULT_STATE,
        NON_TRANSFERABLE,
        INTEREST,
        GROUP_POINTER,
        GROUP,
        MEMBER_POINTER,
        MEMBER,
        CONFIDENTIAL_MINT_BURN,
        SCALED_UI,
        PAUSABLE,
    ];
    // The extensions of a mint that the program gives an account
    // something for, or sets it up by, are the ones it looks for: put
    // last, every search for one of them goes through all the others.
    let looked_for = [
        NON_TRANSFERABLE,
        TRANSFER_FEE,
        TRANSFER_HOOK,
        PAUSABLE,
        DEFAULT_STATE,
    ];
    let mut every = with(&[], &others);
    every.sort_by_key(|(kind, _)| *kind);
    let set_up_last: Vec<_> = every
        .iter()
        .filter(|(kind, _)| !looked_for.contains(kind))
        .chain(looked_for.iter().map(|wanted| {
            every
                .iter()
                .find(|(kind, _)| kind == wanted)
                .expect("every extension")
        }))
        .cloned()
        .collect();
    assert_eq!(set_up_last.len(), 18);
    let mut long = carried.clone();
    long.last_mut().unwrap().1.extend_from_slice(&[0; 5_000]);
    // The metadata's value at the most its length's 16 bits hold.
    let longest = |mut carries: Extensions| -> Extensions {
        for (kind, value) in &mut carries {
            if *kind == METADATA {
                value.resize(usize::from(u16::MAX), 0);
            }
        }
        carries
    };
    // Sixteen a mint the chain holds can carry, in the order of the
    // eighteen that burnt the most.
    let sixteen = |without: u16| -> Extensions {
        heaviest_found
            .iter()
            .filter(|(kind, _)| *kind != NON_TRANSFERABLE && *kind != without)
            .cloned()
            .collect()
    };
    let mints: Vec<(&str, Extensions)> = vec![
        ("as recorded", carried.clone()),
        ("the same eight turned round", turned),
        ("the same eight, the permanent delegate last", delegate_last),
        (
            "the same eight, the permanent delegate first",
            delegate_first,
        ),
        ("and a pause, after", with(&[], &[PAUSABLE])),
        ("and a pause, before", with(&[PAUSABLE], &[])),
        (
            "and a pause and a default state, after",
            with(&[], &[PAUSABLE, DEFAULT_STATE]),
        ),
        (
            "and a pause, a default state and a scaled amount, after",
            with(&[], &[PAUSABLE, DEFAULT_STATE, SCALED_UI]),
        ),
        (
            "and a pause, a default state and a scaled amount, in the order that burnt the most",
            eleven_heaviest_found,
        ),
        ("every extension, the others after", with(&[], &others)),
        ("every extension, the others before", with(&others, &[])),
        (
            "every extension by its number, the ones an account is set up by last",
            set_up_last,
        ),
        (
            "every extension, in the order that burnt the most",
            heaviest_found.clone(),
        ),
        (
            "every extension, in the order that burnt the least",
            lightest_found,
        ),
        (
            "sixteen, no interest rate, in the order that burnt the most",
            sixteen(INTEREST),
        ),
        (
            "sixteen, no scaled amount, in the order that burnt the most",
            sixteen(SCALED_UI),
        ),
        ("metadata 5,000 bytes longer", long),
        ("metadata of 65,535 bytes", longest(carried.clone())),
        (
            "sixteen, no interest rate, metadata of 65,535 bytes",
            longest(sixteen(INTEREST)),
        ),
        (
            "sixteen, no scaled amount, metadata of 65,535 bytes",
            longest(sixteen(SCALED_UI)),
        ),
    ];
    let declared = Creation::Made {
        bump: 255,
        token_program: TOKEN_2022_PROGRAM,
    };
    let its_own_margin = u64::from(declared.units()) / 5;
    let mut state = 0x7e57_u64;
    let mut over = Vec::new();
    let mut found = Vec::new();
    for (which, carries) in mints {
        let what = format!("{name}: a mint written {which}");
        let mint = address(&mut state);
        let mut bench = fresh.clone();
        let written = Stored {
            lamports: 10_000_000_000,
            data: mint_with(&recorded_mint, &carries),
            owner: TOKEN_2022_PROGRAM,
            executable: false,
            rent_epoch: u64::MAX,
        };
        bench.svm.set_account(mint, written).unwrap();
        let payer = bench.payer;
        assert_ne!(payer.as_ref()[0], mint.as_ref()[0], "{what}");
        let (owner, _) = a_wallet_at(&mut state, &TOKEN_2022_PROGRAM, &mint, &mint.as_ref()[..1]);
        let (creation, burnt) = sent(&mut bench, &owner, &mint, &TOKEN_2022_PROGRAM, &what);
        assert_eq!(creation, declared, "{what}");
        let account = pda::ata(&owner, &TOKEN_2022_PROGRAM, &mint).unwrap();
        let len = bench.account(&account).unwrap().data.len();
        let more = i64::try_from(burnt).unwrap() - i64::from(declared.units());
        println!(
            "{what}: {} extensions, an account of {len} bytes, {more:+}",
            carries.len()
        );
        let past_its_own_margin = more > i64::try_from(its_own_margin).unwrap();
        over.push((which, carries.len(), len, more, past_its_own_margin));
        // The same creation again finds the account: held to its number,
        // whatever the mint carries.
        let (creation, besides) = create(&mut bench, &owner, &mint, &TOKEN_2022_PROGRAM, &what);
        assert_eq!(creation, Creation::Found { bump: 255 }, "{what}");
        found.push(besides);
    }
    assert_eq!(its_own_margin, 4_201);
    // What a creation that finds its account burns besides its tries is
    // one number on every mint written, the heaviest a chain can hold
    // among them: the program reads the account and not the mint's
    // extensions.
    assert_eq!(found.len(), 20);
    assert!(
        found.iter().all(|besides| *besides == found[0]),
        "{found:?}"
    );
    assert_eq!(found[0], 2_956);
    assert_eq!(
        over,
        [
            ("as recorded", 8, 187, -464, false),
            ("the same eight turned round", 8, 187, -194, false),
            (
                "the same eight, the permanent delegate last",
                8,
                187,
                -140,
                false
            ),
            (
                "the same eight, the permanent delegate first",
                8,
                187,
                -518,
                false
            ),
            ("and a pause, after", 9, 191, 202, false),
            ("and a pause, before", 9, 191, 256, false),
            (
                "and a pause and a default state, after",
                10,
                191,
                486,
                false
            ),
            (
                "and a pause, a default state and a scaled amount, after",
                11,
                191,
                702,
                false
            ),
            (
                "and a pause, a default state and a scaled amount, in the order that burnt the most",
                11,
                191,
                1_188,
                false
            ),
            ("every extension, the others after", 18, 195, 2_831, false),
            ("every extension, the others before", 18, 195, 2_939, false),
            (
                "every extension by its number, the ones an account is set up by last",
                18,
                195,
                3_425,
                false
            ),
            (
                "every extension, in the order that burnt the most",
                18,
                195,
                4_127,
                false
            ),
            (
                "every extension, in the order that burnt the least",
                18,
                195,
                2_399,
                false
            ),
            (
                "sixteen, no interest rate, in the order that burnt the most",
                16,
                191,
                2_812,
                false
            ),
            (
                "sixteen, no scaled amount, in the order that burnt the most",
                16,
                191,
                2_812,
                false
            ),
            ("metadata 5,000 bytes longer", 8, 187, -424, false),
            ("metadata of 65,535 bytes", 8, 187, 58, false),
            (
                "sixteen, no interest rate, metadata of 65,535 bytes",
                16,
                191,
                3_336,
                false
            ),
            (
                "sixteen, no scaled amount, metadata of 65,535 bytes",
                16,
                191,
                3_336,
                false
            ),
        ],
        "by mint: its extensions, the length of its accounts, what creating one burnt over \
         the number declared, and whether that is past the creation's own fifth"
    );
}

/// **What a transaction carries that the compute limit is not told of**,
/// measured: the instructions `dad-tx` writes around a leg besides the
/// creations. The margin pays for them.
///
/// - an instruction of the compute budget program: 150 units, and a
///   transaction carries one to three;
/// - a transfer of lamports, which wraps SOL into a token account with
///   the instruction that follows: 150;
/// - `sync_native`, which has a native account count its lamports: 201;
/// - `close_account`, which unwraps what is left: 118 under the token
///   program, which wrapped SOL is under; and 1,867 for an account of
///   the recorded mint of eight extensions under Token-2022, where the
///   program looks through the account's extensions before it closes it
///   (2,029 for the one of ten, below).
///
/// A transaction that wraps and unwraps SOL and carries three
/// instructions of the compute budget program burns 919 units that no
/// number declares.
///
/// And a caller that closes a token account a sale emptied carries the
/// `close_account` of that account: an empty account of every recorded
/// mint is closed, and the mints are counted by what it burnt.
#[test]
fn what_dad_tx_writes_beside_a_leg_and_does_not_count_is_measured() {
    let (name, case, fresh) = recorded("raydium-clmm-sol-usdc").remove(0);
    let payer = fresh.payer;
    // The compute budget's three.
    let mut bench = fresh;
    let outcome = bench
        .send(&[
            ix::compute_unit_limit(200_000),
            ix::compute_unit_price(1_000),
            ix::loaded_accounts_data_size_limit(1_000_000),
        ])
        .unwrap();
    assert_eq!(
        (outcome.compute_units, outcome.units),
        (3 * COMPUTE_BUDGET_INSTRUCTION_UNITS, vec![0, 0, 0]),
        "the three instructions of the compute budget program"
    );
    // Wrapping and unwrapping, under the token program of the wrapped
    // SOL mint: the payer's own account, created, sent lamports, told to
    // count them, and closed.
    let mint = WRAPPED_SOL_MINT;
    assert!(case.accounts.contains_key(&mint), "{name}");
    let (create, _) =
        ix::create_associated_account(&payer, &payer, &mint, &TOKEN_PROGRAM, &bench.chain())
            .unwrap();
    let account = create.accounts[1].pubkey;
    let outcome = bench
        .send(&[
            create,
            ix::transfer(&payer, &account, 1_000_000_000),
            ix::sync_native(&TOKEN_PROGRAM, &account),
            ix::close_account(&TOKEN_PROGRAM, &account, &payer, &payer),
        ])
        .unwrap();
    // The system program logs no count of its own: its transfer is what
    // the transaction burnt beyond what the other three logged.
    let logged: u64 = outcome.units.iter().sum();
    assert_eq!(
        (
            outcome.compute_units - logged,
            outcome.units[1],
            outcome.units[2],
            outcome.units[3]
        ),
        (150, 0, 201, 118),
        "a transfer, and what it logged; `sync_native`; `close_account`"
    );
    // And closing an account under Token-2022, of the recorded mint of
    // eight extensions: the cases hold no native mint of that program to
    // wrap under.
    let (name, case, fresh) = recorded("raydium-clmm-token-2022").remove(0);
    let (mint, _) = case
        .accounts
        .iter()
        .filter(|(_, account)| account.owner == TOKEN_2022_PROGRAM && is_mint(&account.data))
        .max_by_key(|(_, account)| account.data.len())
        .unwrap_or_else(|| panic!("{name}: no Token-2022 mint"));
    let mut bench = fresh;
    let payer = bench.payer;
    let (create, _) =
        ix::create_associated_account(&payer, &payer, mint, &TOKEN_2022_PROGRAM, &bench.chain())
            .unwrap();
    let account = create.accounts[1].pubkey;
    let outcome = bench
        .send(&[
            create,
            ix::close_account(&TOKEN_2022_PROGRAM, &account, &payer, &payer),
        ])
        .unwrap();
    assert_eq!(
        outcome.units[1], 1_867,
        "{name}: `close_account` under Token-2022"
    );
    // And an empty account of every recorded mint, closed: what a
    // caller that sells all it holds and closes the account carries.
    // By token program and by what it burnt: the mints.
    let mut closed: BTreeMap<(bool, u64), u32> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for (name, case, fresh) in each_recorded("") {
        for (mint, account) in &case.accounts {
            if !is_token_program(&account.owner) || !is_mint(&account.data) || !seen.insert(*mint) {
                continue;
            }
            let mut bench = fresh.clone();
            let payer = bench.payer;
            let at = bench
                .fund(&payer, mint, &account.owner, 0)
                .unwrap_or_else(|why| panic!("{name}: {mint}: {why}"));
            let outcome = bench
                .send(&[ix::close_account(&account.owner, &at, &payer, &payer)])
                .unwrap_or_else(|why| panic!("{name}: {mint}: {why}"));
            *closed
                .entry((account.owner == TOKEN_2022_PROGRAM, outcome.units[0]))
                .or_default() += 1;
        }
    }
    println!("an empty account closed, by token program and burn: {closed:?}");
    assert_eq!(
        closed.into_iter().collect::<Vec<_>>(),
        [
            // Wrapped SOL, and the other mints of the token program.
            ((false, 118), 1),
            ((false, 120), 289),
            // Under Token-2022: a mint with its metadata and a pointer
            // to it, or with no extension at all; with a transfer hook,
            // or a transfer fee; those with eight extensions; and the two
            // with ten.
            ((true, 1_466), 78),
            ((true, 1_682), 6),
            ((true, 1705), 29),
            ((true, 1_867), 3),
            ((true, 1_898), 9),
            ((true, 2_029), 2),
        ],
        "under Token-2022 or not, what closing an empty account burnt, and the recorded \
         mints it burnt that for"
    );
}

/// **What creating an account burns, by the recorded mints, and how much
/// of it is the token program's.** The number `dad-tx` declares for a
/// creation under Token-2022 is the heaviest recorded mint's: here each
/// recorded mint is given an account at an address of one try, another
/// wallet paying, and the mints are counted by what the creation burnt
/// and by what the token program burnt of it, in the calls the
/// associated token program made of it.
#[test]
fn what_a_creation_burns_is_counted_by_the_recorded_mints() {
    // Under Token-2022 or not, what the creation burnt, what the token
    // program burnt of it: the mints.
    let mut made: BTreeMap<(bool, u64, u64), u32> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut state = 0x7e58_u64;
    for (name, case, fresh) in each_recorded("") {
        for (mint, account) in &case.accounts {
            if !is_token_program(&account.owner) || !is_mint(&account.data) || !seen.insert(*mint) {
                continue;
            }
            let what = format!("{name}: {mint}");
            let mut bench = fresh.clone();
            let payer = bench.payer;
            let (owner, _, _) = a_wallet(&mut state, &account.owner, mint, |at, bump| {
                bump == 255
                    && at.as_ref()[0] != mint.as_ref()[0]
                    && at.as_ref()[0] != payer.as_ref()[0]
            });
            let (create, creation) =
                ix::create_associated_account(&payer, &owner, mint, &account.owner, &bench.chain())
                    .unwrap_or_else(|| panic!("{what}: no instruction"));
            assert!(
                matches!(creation, Creation::Made { bump: 255, .. }),
                "{what}"
            );
            let outcome = bench
                .send(&[create])
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                Ok(outcome.units[0]),
                made_for(&fresh, mint, &account.owner),
                "{what}: the mint's own number"
            );
            let of_the_token_program: u64 = outcome.token_calls().iter().map(|(_, n)| *n).sum();
            *made
                .entry((
                    account.owner == TOKEN_2022_PROGRAM,
                    outcome.units[0],
                    of_the_token_program,
                ))
                .or_default() += 1;
        }
    }
    println!("a creation, by token program, burn and the token program's part: {made:?}");
    assert_eq!(
        made.into_iter().collect::<Vec<_>>(),
        [
            // Wrapped SOL, and the other mints of the token program.
            ((false, 13_514, 445), 1),
            ((false, 13_518, 449), 289),
            // Under Token-2022: a mint with no extension at all; with a
            // transfer fee alone; with its metadata and a pointer to it;
            // with a permanent delegate or a transfer fee too; with a
            // transfer hook; those with eight extensions; and the two
            // with ten, whose number `dad-tx` declares for all of them,
            // the try apart.
            ((true, 15_948, 3_145), 11),
            ((true, 17_815, 5_012), 4),
            ((true, 18_120, 5_315), 5),
            ((true, 18_141, 5_336), 54),
            ((true, 18_161, 5_336), 1),
            ((true, 18458, 5653), 1),
            ((true, 18_465, 5_660), 7),
            ((true, 18_474, 5_669), 1),
            ((true, 18_768, 5_963), 7),
            ((true, 18770, 5963), 15),
            ((true, 18_773, 5_968), 1),
            ((true, 19054, 6247), 1),
            ((true, 19_099, 6_292), 1),
            ((true, 19_423, 6_616), 2),
            ((true, 19_441, 6_634), 1),
            ((true, 19_716, 6_909), 2),
            ((true, 20_274, 7_467), 7),
            ((true, 20_382, 7_575), 1),
            ((true, 20_535, 7_726), 3),
            ((true, 20_999, 8_190), 2),
        ],
        "under Token-2022 or not, what a creation of one try burnt, what the token program \
         burnt of it, and the recorded mints it burnt that for"
    );
    assert_eq!(
        20_999 + 9,
        COMPUTE_UNITS_ACCOUNT_MADE_2022 + COMPUTE_UNITS_A_TRY,
        "the heaviest, with the byte the address can share with its mint's"
    );
}

// --- what a transfer burns -------------------------------------------------

/// The value a mint's extension of `kind` is written with where the
/// proof wants it there and saying nothing: zeroes of the length the
/// program gives the type, a default state that is not frozen, and
/// metadata of a name, a symbol and an address.
fn written(kind: u16) -> (u16, Vec<u8>) {
    let bytes = match kind {
        TRANSFER_FEE => vec![0; 108],
        CLOSE_AUTHORITY => vec![0; 32],
        // A delegate that is somebody, as the mints that have one name
        // one.
        PERMANENT_DELEGATE => vec![9; 32],
        CONFIDENTIAL => vec![0; 65],
        TRANSFER_HOOK | METADATA_POINTER => vec![0; 64],
        CONFIDENTIAL_FEE => vec![0; 129],
        METADATA => {
            let mut bytes = vec![0u8; 64];
            for text in [
                &b"a coin"[..],
                b"COIN",
                b"https://example.invalid/coin.json",
            ] {
                bytes.extend_from_slice(&u32::try_from(text.len()).unwrap().to_le_bytes());
                bytes.extend_from_slice(text);
            }
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes
        }
        other => return written_empty(other),
    };
    (kind, bytes)
}

/// A schedule of a transfer fee: the epoch it starts at, the most it
/// takes and its rate in basis points.
type Schedule = (u64, u64, u16);

/// A transfer fee of two schedules.
fn a_fee(older: Schedule, newer: Schedule) -> (u16, Vec<u8>) {
    let mut bytes = vec![0u8; 72];
    for (epoch, maximum, rate) in [older, newer] {
        bytes.extend_from_slice(&epoch.to_le_bytes());
        bytes.extend_from_slice(&maximum.to_le_bytes());
        bytes.extend_from_slice(&rate.to_le_bytes());
    }
    (TRANSFER_FEE, bytes)
}

/// The instruction that moves `amount` of `mint` between two accounts,
/// with the mint and its decimals named.
fn transfer_checked(
    token_program: &Address,
    source: &Address,
    mint: &Address,
    destination: &Address,
    owner: &Address,
    amount: u64,
    decimals: u8,
) -> dad_venue::Instruction {
    let mut data = vec![12u8];
    data.extend_from_slice(&amount.to_le_bytes());
    data.push(decimals);
    dad_venue::Instruction {
        program_id: *token_program,
        accounts: vec![
            AccountMeta::new(*source, false),
            AccountMeta::new_readonly(*mint, false),
            AccountMeta::new(*destination, false),
            AccountMeta::new_readonly(*owner, true),
        ],
        data,
    }
}

/// The wallet a transfer of the proofs pays: one nobody has.
const RECEIVER: Address = Address::new_from_array([0xD5; 32]);

/// **Moves `amount` of `mint` from the bench's trader to another
/// wallet**, each holding it in the account the associated token program
/// makes for the mint as it is on the bench, in a transaction of that
/// one instruction: what the token program burnt for it. The trader
/// loses `amount`. `touch` is handed the two accounts before the
/// transfer, the trader's first.
fn moved(
    bench: &mut Bench,
    mint: &Address,
    token_program: &Address,
    amount: u64,
    touch: impl FnOnce(&mut Bench, Address, Address),
) -> Result<u64, String> {
    let trader = bench.trader;
    let decimals =
        mint::decimals(&bench.account(mint).ok_or("no mint")?.data).map_err(|e| e.to_string())?;
    let source = bench.fund(&trader, mint, token_program, amount)?;
    let destination = bench.fund(&RECEIVER, mint, token_program, 0)?;
    touch(bench, source, destination);
    let outcome = bench.send(&[transfer_checked(
        token_program,
        &source,
        mint,
        &destination,
        &trader,
        amount,
        decimals,
    )])?;
    if outcome.token_delta(&source) != -i128::from(amount) {
        return Err(format!(
            "the source lost {} of {amount}",
            -outcome.token_delta(&source)
        ));
    }
    Ok(outcome.units[0])
}

/// Thaws the two accounts of a mint that opens its accounts frozen, as
/// its issuer does for the wallets it lets hold it.
fn thaw(bench: &mut Bench, source: Address, destination: Address) {
    const STATE: usize = 108;
    const INITIALIZED: u8 = 1;
    const FROZEN: u8 = 2;
    for key in [source, destination] {
        let mut account = bench.account(&key).unwrap();
        if account.data[STATE] == FROZEN {
            account.data[STATE] = INITIALIZED;
            bench.svm.set_account(key, account).unwrap();
        }
    }
}

/// The bench with `mint` written as `data`.
fn with_mint(fresh: &Bench, mint: &Address, data: Vec<u8>) -> Bench {
    let mut bench = fresh.clone();
    let mut account = bench.account(mint).expect("the mint");
    account.data = data;
    account.lamports = 1_000_000_000;
    bench.svm.set_account(*mint, account).unwrap();
    bench
}

/// What `dad-token` reads off the mint as the bench holds it.
fn modelled(bench: &Bench, mint: &Address, token_program: &Address) -> u32 {
    dad_token::compute::transfer_units(mint, &bench.account(mint).unwrap().data, token_program)
        .unwrap_or_else(|e| panic!("{mint}: {e}"))
}

/// **A transfer burns in its token program what `dad-token` reads off
/// the mint** ([`dad_token::compute::transfer_units`]).
///
/// A swap's transfers are the token programs', and a module declares
/// each in its leg's number from the mint alone. Here the instruction a
/// venue's program hands the token program is sent on its own, between
/// two accounts the associated token program made for the mint, and what
/// the program burnt is held to the number, which is one unit more: a
/// program called by another burns that unit, and each venue's proofs
/// hold the transfers of its swaps to the number itself.
///
/// - Every mint the cases hold, under both programs, wrapped SOL among
///   them: to the unit. The accounts of a mint that opens them frozen are
///   thawed first.
/// - Under Token-2022, mints written from a recorded one: with no
///   extension though with room for one; with one to twelve the program
///   does not look for; with each of the four it looks for, alone and
///   first, in the middle and last among six others; with the four
///   together, first and last; with the seventeen a mint that moves can
///   carry, in their order, turned round and in two hundred orders of as
///   many of them as chance picked; with bytes after the last extension,
///   too few for an entry and enough for one. Each at an atom, at a
///   billion and at the most a balance holds: to the unit, whatever the
///   amount.
/// - A fee: a mint neither schedule of which takes anything, to the
///   unit; and with a schedule that takes a fee, in force or not, capped
///   at nothing or not, alone and after a pause and a hook, at amounts
///   from an atom to the most there is: no transfer burns over the
///   number, one burns it to the unit, and the furthest under it is
///   pinned.
/// - Wrapped SOL under Token-2022, which the cases do not hold: its mint
///   is written, the program makes its accounts as it makes that mint's,
///   and a transfer burns its number.
/// - An account its owner gave an extension of its own burns over the
///   number, one extension on one transfer: the guard against a
///   program's call, off, 140 units on the sender's and 108 on the
///   receiver's; a memo wanted, off, 122 on the receiver's and 108 on the
///   sender's; the two on one account 176 to 248 by their order and the
///   account; the trader its own delegate 39 on the sender's, and with
///   the two 233 and 287; under the token program the delegate 6.
/// - A mint that does not move is refused by the program.
#[test]
fn a_transfer_burns_what_dad_token_reads_off_its_mint() {
    // Every recorded mint, once, as the first case that holds it has it:
    // its program and its bytes. Each is moved on that case's bench while
    // the walk is at the case. Of the benches, the proof keeps the two it
    // writes mints on below: of the recorded mints of Token-2022 with an
    // extension, and of those of the token program but wrapped SOL, the
    // first by its address.
    let mut mints: BTreeMap<Address, (Address, Vec<u8>)> = BTreeMap::new();
    let mut of_token_2022: Option<(Address, Bench)> = None;
    let mut of_token: Option<(Address, Bench)> = None;
    // How far under its number each transfer sent alone burnt, by
    // program: nothing under SPL Token, and under Token-2022 the unit a
    // called program burns more. A mint whose fee takes any is declared
    // at the most its transfers burn: those are apart.
    let mut under: BTreeMap<Address, BTreeSet<i64>> = BTreeMap::new();
    let mut charged: BTreeSet<i64> = Default::default();
    let mut transfers = 0u32;
    for (_, case, fresh) in each_recorded("") {
        for (mint, account) in &case.accounts {
            let (program, data) = (&account.owner, &account.data);
            if !is_token_program(program)
                || !is_mint(data)
                || mint::decimals(data).is_err()
                || mints.contains_key(mint)
            {
                continue;
            }
            mints.insert(*mint, (*program, data.clone()));
            let takes = *program == TOKEN_2022_PROGRAM
                && mint::transfer_fee_config(data).unwrap().is_some_and(|fee| {
                    fee.older.transfer_fee_basis_points != 0
                        || fee.newer.transfer_fee_basis_points != 0
                });
            for amount in [1u64, 1_000_000_007] {
                let mut bench = fresh.clone();
                let burnt = moved(&mut bench, mint, program, amount, thaw)
                    .unwrap_or_else(|why| panic!("{mint}: {why}"));
                let model = modelled(&bench, mint, program);
                let by = i64::from(model) - i64::try_from(burnt).unwrap();
                if takes {
                    charged.insert(by);
                } else {
                    under.entry(*program).or_default().insert(by);
                }
                transfers += 1;
            }
            let first =
                |kept: &Option<(Address, Bench)>| kept.as_ref().is_none_or(|(kept, _)| mint < kept);
            if *program == TOKEN_2022_PROGRAM && data.len() > MINT_LEN && first(&of_token_2022) {
                of_token_2022 = Some((*mint, fresh.clone()));
            }
            if *program == TOKEN_PROGRAM && *mint != WRAPPED_SOL_MINT && first(&of_token) {
                of_token = Some((*mint, fresh.clone()));
            }
        }
    }
    println!(
        "{} recorded mints, {transfers} transfers; under the number: {under:?}; of a fee that \
         takes any: {charged:?}",
        mints.len()
    );
    assert!(
        mints.contains_key(&WRAPPED_SOL_MINT),
        "the cases hold wrapped SOL"
    );
    assert_eq!(
        under.into_iter().collect::<Vec<_>>(),
        [
            (TOKEN_PROGRAM, BTreeSet::from([0i64])),
            (TOKEN_2022_PROGRAM, BTreeSet::from([1i64])),
        ],
        "sent alone: the number under SPL Token, one unit under it under Token-2022"
    );
    assert_eq!(
        (
            mints.len(),
            transfers,
            charged.into_iter().collect::<Vec<_>>()
        ),
        (417, 834, vec![22, 30, 31, 130, 138, 387]),
        "the recorded mints, their transfers, and how far under its number a fee that takes any \
         burnt"
    );

    // A recorded Token-2022 mint to write others from.
    let (mint, fresh) = of_token_2022.as_ref().expect("a Token-2022 mint");
    let recorded_mint = &mints[mint].1;
    let program = TOKEN_2022_PROGRAM;
    // What one written mint burns, at each amount, held to the unit.
    let exact = |entries: &[(u16, Vec<u8>)], more: usize, what: &str| -> u32 {
        let mut data = mint_with(recorded_mint, entries);
        data.resize(data.len() + more, 0);
        let mut ran = 0;
        for amount in [1u64, 1_000_000_007, u64::MAX] {
            let mut bench = with_mint(fresh, mint, data.clone());
            let burnt = moved(&mut bench, mint, &program, amount, |_, _, _| {})
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                burnt + 1,
                u64::from(modelled(&bench, mint, &program)),
                "{what}, {amount}"
            );
            ran += 1;
        }
        ran
    };
    let of = |kinds: &[u16]| -> Extensions { kinds.iter().map(|kind| written(*kind)).collect() };
    let mut written_mints = 0u32;
    let mut run = |entries: &[(u16, Vec<u8>)], more: usize, what: &str| {
        written_mints += 1;
        exact(entries, more, what)
    };
    // With room for extensions and none; then one to twelve the program
    // does not look for.
    const OTHERS: [u16; 12] = [
        CLOSE_AUTHORITY,
        METADATA_POINTER,
        METADATA,
        SCALED_UI,
        INTEREST,
        DEFAULT_STATE,
        CONFIDENTIAL,
        CONFIDENTIAL_FEE,
        GROUP_POINTER,
        GROUP,
        MEMBER_POINTER,
        MEMBER,
    ];
    let mut exactly = 0u32;
    for n in 0..=OTHERS.len() {
        exactly += run(
            &of(&OTHERS[..n]),
            0,
            &format!("{n} the program does not look for"),
        );
    }
    // Each of the four it looks for, where it finds it.
    const LOOKED_FOR: [u16; 4] = [TRANSFER_FEE, PAUSABLE, PERMANENT_DELEGATE, TRANSFER_HOOK];
    for kind in LOOKED_FOR {
        exactly += run(&of(&[kind]), 0, &format!("{kind} alone"));
        for at in [0usize, 3, 6] {
            let mut kinds = OTHERS[..6].to_vec();
            kinds.insert(at, kind);
            exactly += run(&of(&kinds), 0, &format!("{kind} at {at} among six"));
        }
    }
    exactly += run(&of(&LOOKED_FOR), 0, "the four");
    // A delegate written as nobody: the extension with no key in it.
    for kinds in [&[][..], &OTHERS[..3]] {
        let mut entries = of(kinds);
        entries.push((PERMANENT_DELEGATE, vec![0; 32]));
        exactly += run(&entries, 0, "a delegate that is nobody");
    }
    exactly += run(
        &of(&[&LOOKED_FOR[..], &OTHERS[..6]].concat()),
        0,
        "the four, first of ten",
    );
    exactly += run(
        &of(&[&OTHERS[..6], &LOOKED_FOR[..]].concat()),
        0,
        "the four, last of ten",
    );
    // The seventeen a mint that moves can carry: in their order, turned
    // round, and in two hundred orders of as many as chance picks.
    let mut all: Vec<u16> = [&LOOKED_FOR[..], &OTHERS[..], &[CONFIDENTIAL_MINT_BURN]].concat();
    all.sort_unstable();
    assert_eq!(all.len(), 17);
    exactly += run(&of(&all), 0, "the seventeen");
    let turned: Vec<u16> = all.iter().rev().copied().collect();
    exactly += run(&of(&turned), 0, "the seventeen, turned round");
    let mut state = 0x007a_5fe2_u64;
    let mut draw = |below: usize| -> usize {
        let word = address(&mut state).to_bytes();
        usize::try_from(u64::from_le_bytes(word[..8].try_into().unwrap()) % below as u64).unwrap()
    };
    for order in 0..200 {
        let mut kinds = all.clone();
        // A shuffle, then the first few.
        for at in (1..kinds.len()).rev() {
            kinds.swap(at, draw(at + 1));
        }
        kinds.truncate(1 + draw(kinds.len()));
        exactly += run(&of(&kinds), 0, &format!("order {order}: {kinds:?}"));
    }
    // Bytes after the last extension.
    for more in [1usize, 3, 4, 8, 5_000] {
        exactly += run(&of(&[]), more, &format!("no extension and {more} bytes"));
        exactly += run(
            &of(&OTHERS[..2]),
            more,
            &format!("two extensions and {more} bytes"),
        );
        exactly += run(
            &of(&[PERMANENT_DELEGATE, CLOSE_AUTHORITY]),
            more,
            &format!("a delegate, another and {more} bytes"),
        );
    }
    // A fee that takes nothing, whatever else its schedules say.
    let epoch = fresh.clock().epoch;
    for (older, newer) in [
        ((0, 0, 0), (0, 0, 0)),
        ((0, u64::MAX, 0), (epoch, 7, 0)),
        ((0, 5, 0), (epoch + 9, 0, 0)),
    ] {
        for kinds in [&[][..], &OTHERS[..3]] {
            let mut entries = of(kinds);
            entries.push(a_fee(older, newer));
            exactly += run(&entries, 0, &format!("a fee of {older:?} and {newer:?}"));
            entries.rotate_right(1);
            exactly += run(
                &entries,
                0,
                &format!("first, a fee of {older:?} and {newer:?}"),
            );
        }
    }
    println!("{written_mints} written mints, {exactly} transfers to the unit");
    assert_eq!((written_mints, exactly), (263, 789));

    // A fee that takes any: in force, not yet, no longer; capped at
    // nothing, at seven atoms, at more than any amount.
    let takes: Vec<(Schedule, Schedule)> = {
        let mut list = Vec::new();
        for rate in [1u16, 100, 9_999, 10_000] {
            for maximum in [0u64, 7, 1_000_000_000_000_000_000, u64::MAX] {
                list.push(((0, maximum, rate), (0, maximum, rate)));
            }
        }
        // Not yet in force, and no longer.
        list.push(((0, 0, 0), (epoch + 1, u64::MAX, 100)));
        list.push(((0, u64::MAX, 100), (epoch, 0, 0)));
        // Another in force than the one before it.
        list.push(((0, 3, 9_999), (epoch, u64::MAX, 1)));
        list
    };
    const AMOUNTS: [u64; 10] = [
        1,
        999,
        10_000,
        1_000_000_007,
        u32::MAX as u64,
        (1 << 48) + 1,
        1_000_000_000_000_000_003,
        u64::MAX / 10_000,
        u64::MAX / 10_000 + 1,
        u64::MAX,
    ];
    let (mut charged, mut least, mut most) = (0u32, i64::MAX, i64::MIN);
    for (older, newer) in &takes {
        for kinds in [
            &[TRANSFER_FEE][..],
            &[METADATA_POINTER, METADATA, TRANSFER_FEE],
            &[PAUSABLE, TRANSFER_HOOK, TRANSFER_FEE],
            &[TRANSFER_FEE, PAUSABLE, TRANSFER_HOOK],
        ] {
            let entries: Extensions = kinds
                .iter()
                .map(|kind| match *kind {
                    TRANSFER_FEE => a_fee(*older, *newer),
                    other => written(other),
                })
                .collect();
            for amount in AMOUNTS {
                let what = format!("{kinds:?}, a fee of {older:?} and {newer:?}, {amount}");
                let mut bench = with_mint(fresh, mint, mint_with(recorded_mint, &entries));
                let burnt = moved(&mut bench, mint, &program, amount, |_, _, _| {})
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                let model = i64::from(modelled(&bench, mint, &program));
                let under = model - i64::try_from(burnt + 1).unwrap();
                assert!(
                    under >= 0,
                    "{what}: burnt {burnt}, and the number is {model}"
                );
                (least, most) = (least.min(under), most.max(under));
                charged += 1;
            }
        }
    }
    println!(
        "{charged} transfers of a mint whose fee takes any: under the number by {least} to {most}"
    );
    // The number of a mint whose fee takes any is the most such a
    // transfer burnt: one of these is at it to the unit.
    assert_eq!((charged, least, most), (760, 0, 494));

    // Wrapped SOL under Token-2022: its mint written at its address,
    // with no extension, and its accounts made by the program, which
    // marks them as holding the lamports they stand for.
    let native = WRAPPED_SOL_MINT_2022;
    let mut bench = fresh.clone();
    let mut account = bench.account(mint).unwrap();
    account.data.truncate(MINT_LEN);
    account.data[44] = 9;
    bench.svm.set_account(native, account).unwrap();
    let burnt = moved(
        &mut bench,
        &native,
        &program,
        1_000_000_007,
        |bench, source, _| {
            let mut account = bench.account(&source).unwrap();
            assert_eq!(account.data[109..113], [1, 0, 0, 0], "a native account");
            account.lamports += 1_000_000_007;
            bench.svm.set_account(source, account).unwrap();
        },
    )
    .unwrap_or_else(|why| panic!("wrapped SOL under Token-2022: {why}"));
    assert_eq!(
        (burnt + 1, modelled(&bench, &native, &program)),
        (2_087, 2_087),
        "wrapped SOL under Token-2022"
    );

    // An account its owner gave extensions of its own, switched off: the
    // guard against a program's call (11) and a memo wanted on what it
    // receives (8), on the trader's and on the receiver's, each alone and
    // the two in either order; and the trader its own account's delegate,
    // for all it holds, alone and beside the two. The number is of
    // accounts as the associated token program makes them, and such an
    // account burns more than it. Under the token program, which reads no
    // extension, the delegate.
    let plain = mint_with(recorded_mint, &of(&OTHERS[..2]));
    let given = |bench: &mut Bench, key: Address, kinds: &[u16], delegate: bool| {
        let mut account = bench.account(&key).unwrap();
        for kind in kinds {
            account.data.extend_from_slice(&kind.to_le_bytes());
            account.data.extend_from_slice(&1u16.to_le_bytes());
            account.data.push(0);
        }
        account.lamports += 1_000_000;
        if delegate {
            account.data[72..76].copy_from_slice(&1u32.to_le_bytes());
            account.data[76..108].copy_from_slice(&bench.trader.to_bytes());
            account.data[121..129].copy_from_slice(&u64::MAX.to_le_bytes());
        }
        bench.svm.set_account(key, account).unwrap();
    };
    let mut more = Vec::new();
    for (on_source, kinds, delegate) in [
        (true, &[11u16][..], false),
        (false, &[8][..], false),
        (false, &[11][..], false),
        (true, &[8][..], false),
        (true, &[11, 8][..], false),
        (true, &[8, 11][..], false),
        (false, &[11, 8][..], false),
        (false, &[8, 11][..], false),
        (true, &[][..], true),
        (true, &[11, 8][..], true),
        (true, &[8, 11][..], true),
    ] {
        let mut bench = with_mint(fresh, mint, plain.clone());
        let burnt = moved(
            &mut bench,
            mint,
            &program,
            1_000,
            |bench, source, destination| {
                let key = if on_source { source } else { destination };
                given(bench, key, kinds, delegate);
            },
        )
        .unwrap_or_else(|why| panic!("an account with {kinds:?}, {delegate}: {why}"));
        more.push((
            on_source,
            kinds.to_vec(),
            delegate,
            i64::try_from(burnt + 1).unwrap() - i64::from(modelled(&bench, mint, &program)),
        ));
    }
    println!("an account's own extensions and delegate, over the number: {more:?}");
    assert_eq!(
        more,
        [
            (true, vec![11], false, 140),
            (false, vec![8], false, 122),
            (false, vec![11], false, 108),
            (true, vec![8], false, 108),
            (true, vec![11, 8], false, 194),
            (true, vec![8, 11], false, 248),
            (false, vec![11, 8], false, 230),
            (false, vec![8, 11], false, 176),
            (true, vec![], true, 39),
            (true, vec![11, 8], true, 233),
            (true, vec![8, 11], true, 287),
        ],
        "an account with extensions of its own, and a delegate, over the number: on the \
         trader's and on the receiver's"
    );
    // Under the token program: a recorded mint that is not wrapped SOL,
    // the trader its own account's delegate.
    let (spl, spl_fresh) = of_token.as_ref().expect("a mint of the token program");
    let mut bench = spl_fresh.clone();
    let burnt = moved(
        &mut bench,
        spl,
        &TOKEN_PROGRAM,
        1_000,
        |bench, source, _| given(bench, source, &[], true),
    )
    .unwrap_or_else(|why| panic!("a delegate under the token program: {why}"));
    let spl_delegate =
        i64::try_from(burnt).unwrap() - i64::from(modelled(&bench, spl, &TOKEN_PROGRAM));
    println!(
        "the trader its own delegate under the token program, over the number: {spl_delegate}"
    );
    assert_eq!(
        spl_delegate, 6,
        "the trader its own delegate under the token program"
    );

    // A mint that does not move: the program makes its accounts and
    // refuses to move it.
    let mut bench = with_mint(
        fresh,
        mint,
        mint_with(recorded_mint, &of(&[NON_TRANSFERABLE])),
    );
    let refused = moved(&mut bench, mint, &program, 1_000, |_, _, _| {});
    assert!(
        refused
            .as_ref()
            .is_err_and(|why| why.contains("Custom(37)")),
        "a mint that does not move: {refused:?}"
    );
}

#[test]
fn defect() {
    panic!("a defect");
}
