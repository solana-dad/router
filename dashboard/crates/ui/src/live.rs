//! The WebSocket of the live queries, one for the page. It comes back by
//! itself, and asks again what was open.
//!
//! **Only what somebody may be looking at is kept running**: nothing while
//! the page is hidden, and of a panel that is off the screen its first
//! answer alone, so that it is there when it is scrolled to.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use dash_model::query::{Ask, Failed, Say};
use dash_visual::Frame;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{BinaryType, MessageEvent, WebSocket};

/// Between a connection that ends and the next.
const AGAIN_MS: u32 = 1_000;

type Told = Rc<dyn Fn(Result<Frame, String>)>;

struct Asked {
    ask: Ask,
    every_ms: u32,
    told: Told,
    /// It is on the screen, or may be.
    seen: bool,
    /// It had an answer.
    answered: bool,
    /// The server runs it.
    runs: bool,
}

struct Shared {
    socket: RefCell<Option<WebSocket>>,
    open: RefCell<BTreeMap<u32, Asked>>,
    next: Cell<u32>,
    /// The page is not behind another.
    shown: Cell<bool>,
}

/// **The live queries of the page.** A clone is the same connection.
#[derive(Clone)]
pub struct Live(Rc<Shared>);

/// A query kept open: dropped, it is closed.
pub struct Open {
    live: Live,
    id: u32,
}

impl Open {
    /// Says whether it is on the screen: it is, until this is said.
    pub fn seen(&self, seen: bool) {
        if let Some(asked) = self.live.0.open.borrow_mut().get_mut(&self.id) {
            asked.seen = seen;
        }
        self.live.settle();
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let asked = self.live.0.open.borrow_mut().remove(&self.id);
        if asked.is_some_and(|a| a.runs) {
            self.live.say(&Say::Close { id: self.id });
        }
    }
}

/// Whether the page is not behind another, or its window minimized.
pub(crate) fn is_shown() -> bool {
    let page = web_sys::window().and_then(|w| w.document());
    page.is_none_or(|p| !p.hidden())
}

impl Live {
    pub(crate) fn connect() -> Live {
        let live = Live(Rc::new(Shared {
            socket: RefCell::new(None),
            open: RefCell::new(BTreeMap::new()),
            next: Cell::new(1),
            shown: Cell::new(is_shown()),
        }));
        live.dial();
        let here = live.clone();
        let turned = Closure::<dyn FnMut()>::new(move || {
            here.0.shown.set(is_shown());
            here.settle();
        });
        if let Some(page) = web_sys::window().and_then(|w| w.document()) {
            let on = turned.as_ref().unchecked_ref();
            let _ = page.add_event_listener_with_callback("visibilitychange", on);
        }
        // As long as the page.
        turned.forget();
        live
    }

    /// Has the server run what is to run, and nothing else.
    fn settle(&self) {
        if !self.is_open() {
            return;
        }
        let shown = self.0.shown.get();
        for (id, asked) in &mut *self.0.open.borrow_mut() {
            let runs = shown && (asked.seen || !asked.answered);
            if runs == asked.runs {
                continue;
            }
            asked.runs = runs;
            self.say(&match runs {
                true => Say::Open {
                    id: *id,
                    ask: asked.ask.clone(),
                    every_ms: asked.every_ms,
                },
                false => Say::Close { id: *id },
            });
        }
    }

    /// **Asks `ask`**, and tells `told` each answer, or why there is none,
    /// until the value given back is dropped.
    pub fn open(
        &self,
        ask: Ask,
        every_ms: u32,
        told: impl Fn(Result<Frame, String>) + 'static,
    ) -> Open {
        let id = self.0.next.replace(self.0.next.get() + 1);
        let asked = Asked {
            ask,
            every_ms,
            told: Rc::new(told),
            seen: true,
            answered: false,
            runs: false,
        };
        self.0.open.borrow_mut().insert(id, asked);
        self.settle();
        Open {
            live: self.clone(),
            id,
        }
    }

    fn is_open(&self) -> bool {
        let socket = self.0.socket.borrow();
        socket
            .as_ref()
            .is_some_and(|s| s.ready_state() == WebSocket::OPEN)
    }

    /// Said now where the socket is open; else [`Live::settle`] says it all
    /// when it opens.
    fn say(&self, say: &Say) {
        if let (true, Some(socket)) = (self.is_open(), &*self.0.socket.borrow()) {
            let _ = socket.send_with_str(&serde_json::to_string(say).unwrap_or_default());
        }
    }

    fn dial(&self) {
        let page = web_sys::window().and_then(|w| w.location().href().ok());
        let url = beside(&page.unwrap_or_default());
        let Ok(socket) = WebSocket::new(&url) else {
            return;
        };
        socket.set_binary_type(BinaryType::Arraybuffer);

        let live = self.clone();
        let opened = Closure::<dyn FnMut()>::new(move || {
            for asked in live.0.open.borrow_mut().values_mut() {
                asked.runs = false;
            }
            live.settle();
        });
        socket.set_onopen(Some(opened.as_ref().unchecked_ref()));
        let live = self.clone();
        let heard = Closure::<dyn FnMut(MessageEvent)>::new(move |e| live.hear(&e));
        socket.set_onmessage(Some(heard.as_ref().unchecked_ref()));
        let live = self.clone();
        let closed = Closure::<dyn FnMut()>::new(move || {
            let live = live.clone();
            gloo_timers::callback::Timeout::new(AGAIN_MS, move || live.dial()).forget();
        });
        socket.set_onclose(Some(closed.as_ref().unchecked_ref()));
        // As long as the page: a connection that ended is rare, and small.
        opened.forget();
        heard.forget();
        closed.forget();
        *self.0.socket.borrow_mut() = Some(socket);
    }

    fn hear(&self, e: &MessageEvent) {
        let (id, result) = if let Some(text) = e.data().as_string() {
            match serde_json::from_str::<Failed>(&text) {
                Ok(failed) => (failed.id, Err(failed.error)),
                Err(_) => return,
            }
        } else {
            let bytes = js_sys::Uint8Array::new(&e.data()).to_vec();
            let Some((id, stream)) = bytes.split_first_chunk::<4>() else {
                return;
            };
            (u32::from_le_bytes(*id), Frame::read(stream))
        };
        // Let go before it is told: what is told may open or close another.
        let told = self.0.open.borrow_mut().get_mut(&id).map(|asked| {
            asked.answered = true;
            asked.told.clone()
        });
        if let Some(told) = told {
            told(result);
        }
        self.settle();
    }
}

/// The live queries' address, beside the page's own: `http` becomes `ws`,
/// `https` `wss`, and what is before the page (`/router/`) stays.
fn beside(page: &str) -> String {
    let page = page.split(['#', '?']).next().unwrap_or_default();
    let folder = page.rsplit_once('/').map_or(page, |(folder, _)| folder);
    format!("{}/api/live", folder.replacen("http", "ws", 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_asked_beside_the_page() {
        let alone = beside("http://127.0.0.1:4800/#/board/a?last=1h");
        assert_eq!(alone, "ws://127.0.0.1:4800/api/live");
        let under = beside("https://a.b/router/?x#/new");
        assert_eq!(under, "wss://a.b/router/api/live");
    }
}
