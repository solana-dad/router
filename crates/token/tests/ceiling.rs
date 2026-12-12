//! **The two stand-ins are over every recorded mint they stand for**
//! ([`dad_token::ceiling`]): every mint of Token-2022 the repository
//! records (`venues/*/tests/data/`, read as mainnet held them) that a
//! transfer moves, under [`WHOLE_MINT`] in every number a leg declares a
//! mint by, its extensions and its length; and every coin of them that
//! carries only its metadata pointer and its metadata, nobody to update
//! it, under [`METADATA_COIN`].

use std::path::Path;

use dad_token::address::TOKEN_2022_PROGRAM;
use dad_token::ceiling::{METADATA_COIN, WHOLE_MINT};
use dad_token::compute::{fee_look, handed_units, own_extensions, own_units, transfer_units};
use dad_token::mint::{extensions, transfer_guards};
use dad_venue::Address;

/// The numbers a leg declares a mint under Token-2022 by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Numbers {
    transfer: u32,
    handed: u32,
    to_a_wallet: u32,
    from_a_wallet: u32,
    own_extensions: u32,
    fee_look: u32,
    past_the_last: bool,
    extensions: usize,
    len: usize,
}

fn numbers(mint: &[u8]) -> Numbers {
    let p = &TOKEN_2022_PROGRAM;
    let look = fee_look(mint, p).unwrap();
    Numbers {
        transfer: transfer_units(&Address::new_from_array([1; 32]), mint, p).unwrap(),
        handed: handed_units(mint.len()),
        to_a_wallet: own_units(mint, p, false).unwrap(),
        from_a_wallet: own_units(mint, p, true).unwrap(),
        own_extensions: own_extensions(mint, p).unwrap(),
        fee_look: look.entries,
        past_the_last: look.past_the_last,
        extensions: extensions(mint).unwrap().count(),
        len: mint.len(),
    }
}

fn under(mint: &Numbers, ceiling: &Numbers) -> bool {
    mint.transfer <= ceiling.transfer
        && mint.handed <= ceiling.handed
        && mint.to_a_wallet <= ceiling.to_a_wallet
        && mint.from_a_wallet <= ceiling.from_a_wallet
        && mint.own_extensions <= ceiling.own_extensions
        // A look that runs past the last extension is one entry more.
        && mint.fee_look + u32::from(mint.past_the_last) <= ceiling.fee_look
        && mint.extensions <= ceiling.extensions
        && mint.len <= ceiling.len
}

/// Every `.bin` under `dir` that reads as a mint of Token-2022 with
/// extensions.
fn recorded(dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            recorded(&path, out);
        } else if path.extension().is_some_and(|e| e == "bin") {
            let bytes = std::fs::read(&path).unwrap();
            let entries = extensions(&bytes).map(|e| e.collect::<Result<Vec<_>, _>>());
            if bytes.len() > 166 && matches!(entries, Ok(Ok(_))) {
                out.push((path.display().to_string(), bytes));
            }
        }
    }
}

#[test]
fn every_recorded_mint_is_under_its_stand_in() {
    let venues = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../venues");
    let mut mints = Vec::new();
    for venue in std::fs::read_dir(&venues).unwrap() {
        let data = venue.unwrap().path().join("tests/data");
        if data.is_dir() {
            recorded(&data, &mut mints);
        }
    }
    let whole = numbers(&WHOLE_MINT);
    let coin = numbers(&METADATA_COIN);
    let (mut moving, mut coins) = (0, 0);
    for (path, mint) in &mints {
        if transfer_guards(mint).unwrap().non_transferable {
            continue;
        }
        let n = numbers(mint);
        assert!(under(&n, &whole), "{path}: {n:?} over {whole:?}");
        moving += 1;
        let kinds: Vec<(u16, Vec<u8>)> = extensions(mint)
            .unwrap()
            .map(|e| e.map(|(k, v)| (k, v.to_vec())).unwrap())
            .collect();
        // A metadata pointer and an immutable metadata: nobody updates it.
        if let [(18, _), (19, metadata)] = kinds.as_slice() {
            if metadata[..32].iter().all(|b| *b == 0) {
                assert!(under(&n, &coin), "{path}: {n:?} over {coin:?}");
                coins += 1;
            }
        }
    }
    assert!(moving >= 20, "{moving} mints");
    assert!(coins >= 3, "{coins} coins");
}
