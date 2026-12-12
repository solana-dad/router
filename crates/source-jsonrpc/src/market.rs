//! A provider's market is a list of hints. Only addresses are kept;
//! account bytes and pool state come from the normal cold reads.

use dad_source::{PoolNote, ReadError};
use dad_venue::{info::VenueId, Address};
use serde::Deserialize;
use serde_json::value::RawValue;

const MOST: usize = 32;

pub(crate) fn request(id: u64, mint: &Address) -> Vec<u8> {
    format!(
        r#"{{"jsonrpc":"2.0","id":{id},"method":"getMarket","params":{{"market":"{mint}","kind":"spot","include":["pools"],"poolsLimit":{MOST}}}}}"#
    )
    .into_bytes()
}

#[derive(Deserialize)]
pub(crate) struct Market<'a> {
    #[serde(borrow)]
    pools: Section<'a>,
}

#[derive(Deserialize)]
struct Section<'a> {
    settled: bool,
    truncated: bool,
    #[serde(borrow)]
    pools: Vec<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pool<'a> {
    venue: &'a str,
    pool: &'a str,
    base_mint: Option<&'a str>,
    quote_mint: Option<&'a str>,
    pos: Option<[u64; 3]>,
    closure_pos: Option<[u64; 3]>,
    closure: Option<&'a RawValue>,
}

// Only fields of the existing static closure that can help the next read.
// Do not use config data, decoded reserves or token flags as local state.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reads<'a> {
    config: Option<&'a str>,
    global_config: Option<&'a str>,
    platform_config: Option<&'a str>,
    amm_config: Option<&'a str>,
    observation_state: Option<&'a str>,
    base_vault: Option<&'a str>,
    quote_vault: Option<&'a str>,
    pool_base_vault: Option<&'a str>,
    pool_quote_vault: Option<&'a str>,
    token0_vault: Option<&'a str>,
    token1_vault: Option<&'a str>,
    token_a_vault: Option<&'a str>,
    token_b_vault: Option<&'a str>,
}

impl Market<'_> {
    pub(crate) fn notes(
        self,
        mint: &Address,
        venues: &[(&str, VenueId)],
    ) -> Result<Vec<PoolNote>, ReadError> {
        let s = self.pools;
        let mut incomplete = !s.settled || s.truncated || s.pools.len() > MOST;
        let mut notes = Vec::new();
        for row in s.pools.into_iter().take(MOST) {
            let Ok(p) = serde_json::from_str::<Pool<'_>>(row.get()) else {
                incomplete = true;
                continue;
            };
            let Some((_, id)) = venues.iter().find(|(name, _)| *name == p.venue) else {
                continue;
            };
            match p.note(*id) {
                Some(n) if n.mints.contains(mint) && n.mints[0] != n.mints[1] => notes.push(n),
                _ => incomplete = true,
            }
        }
        if notes.is_empty() && incomplete {
            return Err(ReadError::Transient(
                "no usable pools in a partial market".into(),
            ));
        }
        Ok(notes)
    }
}

impl Pool<'_> {
    fn note(self, id: VenueId) -> Option<PoolNote> {
        let pool = self.pool.parse().ok()?;
        let mints = [
            self.base_mint?.parse().ok()?,
            self.quote_mint?.parse().ok()?,
        ];
        let seen_slot = self
            .pos
            .into_iter()
            .chain(self.closure_pos)
            .map(|p| p[0])
            .max()?;
        let c: Reads<'_> = self
            .closure
            .and_then(|v| serde_json::from_str(v.get()).ok())
            .unwrap_or_default();
        let reads = mints.into_iter().chain(
            [
                c.config,
                c.global_config,
                c.platform_config,
                c.amm_config,
                c.observation_state,
                c.base_vault,
                c.quote_vault,
                c.pool_base_vault,
                c.pool_quote_vault,
                c.token0_vault,
                c.token1_vault,
                c.token_a_vault,
                c.token_b_vault,
            ]
            .into_iter()
            .flatten()
            .filter_map(|key| key.parse().ok()),
        );
        Some(PoolNote::new(pool, id, mints, reads, seen_slot))
    }
}
