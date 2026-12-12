//! **The inbox**: what other threads post to the loop. A post never waits,
//! and rings the bell the loop sleeps on: posted while the feed says
//! nothing, it is applied at once, not at the feed's next word.

use std::sync::Arc;

use crate::api::Ask;
use crate::queue::{Bell, Shared};
use crate::repair::{Desk, Repairs};

/// **The loop's side of the inbox** ([`inbox`]).
pub struct Inbox {
    pub(crate) shared: Arc<Shared<Ask>>,
    pub(crate) desk: Arc<Desk>,
}

impl Inbox {
    /// **The repairs' side for the background** ([`Repairs`]): what the
    /// loop asks to be read, and how it is answered. Any number of clones.
    pub fn repairs(&self) -> Repairs {
        Repairs::new(self.desk.clone(), Poster(self.shared.clone()))
    }
}

/// **Where other threads post to the loop** ([`inbox`]). It never waits.
#[derive(Clone)]
pub struct Poster(pub(crate) Arc<Shared<Ask>>);

/// **An inbox to the loop**, and its poster, which any thread clones.
pub fn inbox() -> (Inbox, Poster) {
    let shared = Shared::new(Arc::new(Bell::default()));
    (
        Inbox {
            shared: shared.clone(),
            desk: Arc::new(Desk::default()),
        },
        Poster(shared),
    )
}

impl Poster {
    /// Posts `ask` for the loop to apply, and wakes it.
    pub fn post(&self, ask: Ask) {
        self.0.put(ask, 0);
    }
}
