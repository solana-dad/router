//! **The visuals that are drawn**, each a [`Kind`] of its own: the pages
//! list them ([`kinds`]) and know nothing else of this crate.

mod candles;
#[cfg(target_arch = "wasm32")]
mod card;
#[cfg(not(target_arch = "wasm32"))]
#[path = "no_card.rs"]
mod card;
mod cells;
mod chart;
mod depth;
mod dots;
mod flat;
mod line;
mod scale;

use dash_visual::Kind;

/// Every visual of this crate.
pub fn kinds() -> Vec<Kind> {
    vec![
        line::KIND,
        cells::KIND,
        dots::KIND,
        depth::KIND,
        candles::KIND,
    ]
}
