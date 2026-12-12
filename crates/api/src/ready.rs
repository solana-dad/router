//! **`GET /ready`, as a pure function**: what the router says of itself
//! ([`ReadyView`]), written as the body and the status readers have always
//! read.
//!
//! `/ready` is a gate. **200 when nothing is red, 503 when anything is**,
//! on both ports: what watches the router reads only the status, and a red
//! router answers every quote and build with 503 and its reds. The body is
//! snake_case, as it has always been:
//!
//! - `ready`, and `reasons`: every red, each its sentence in the build's
//!   dialect, in the order the router lists them; none when ready;
//! - `warming` while the reread of what the store covers is behind,
//!   `red_pass` the venues held out of routes and `probation` those let
//!   back in not yet proved, `warnings` what is wrong and closes no gate,
//!   each left out when it has nothing to say;
//! - then what is new, after them: `codes`, one word a red at its
//!   sentence's place (`cannot_admit:store` for a red that names its
//!   part), `warning_codes`, one a warning (`unclaimed:KitWalk` for one
//!   that names its venue), each left out when its list is empty, and
//!   `memory`, as the ledger of bytes reports it.
//!
//! A green router with nothing to warn of and no memory figure answers
//! `{"ready":true,"reasons":[]}`, byte for byte as before.

use crate::codes::written;
use crate::dialect::Dialect;
use crate::shapes::ReadyBody;
use crate::ReadyView;

/// **`/ready`'s body** for `view`, its sentences in `dialect`.
pub fn body(view: &ReadyView, dialect: &dyn Dialect) -> ReadyBody {
    let codes = |list: Vec<String>| (!list.is_empty()).then_some(list);
    ReadyBody {
        ready: view.ready(),
        reasons: view
            .reds
            .iter()
            .map(|red| dialect.sentence(red.code, &red.detail))
            .collect(),
        warming: view.warming,
        red_pass: view.red_pass.clone(),
        probation: view.probation.clone(),
        warnings: view
            .warnings
            .iter()
            .map(|warning| dialect.warning(warning.code, &warning.detail))
            .collect(),
        codes: codes(
            view.reds
                .iter()
                .map(|red| written(red.code.code(), red.code.about(), red.name.as_deref()))
                .collect(),
        ),
        warning_codes: codes(
            view.warnings
                .iter()
                .map(|warning| {
                    written(
                        warning.code.code(),
                        warning.code.about(),
                        warning.name.as_deref(),
                    )
                })
                .collect(),
        ),
        memory: view.memory,
    }
}

/// **The answer to `/ready`**: its status ([`ReadyView::status`]) and its
/// body's bytes. A body of strings, numbers and switches always writes.
pub fn answer(view: &ReadyView, dialect: &dyn Dialect) -> (u16, Vec<u8>) {
    (
        view.status(),
        serde_json::to_vec(&body(view, dialect)).unwrap_or_default(),
    )
}
