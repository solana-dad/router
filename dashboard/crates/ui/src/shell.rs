//! The page around the boards: which one is shown, how a new one comes, and
//! how the routers do.

use std::cell::Cell;
use std::rc::Rc;

use dash_model::board::Board;
use dash_model::query::Status;
use dash_visual::{names, text, Frame};
use gloo_net::http::Request;
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{Element, Event, HtmlInputElement, Node};

use crate::address::{Asked, At};
use crate::board::{BoardPage, Shared};
use crate::live::is_shown;
use crate::Site;

/// Between two looks at how the routers do.
const STATUS_MS: u32 = 2_000;

/// Between two looks for mints that were written and not asked, and after
/// some were: a live table has new ones each time.
const NAMES_MS: u32 = 250;
const NAMED_MS: u32 = 2_000;

/// A board, as the server lists it.
#[derive(Clone, PartialEq, Eq, serde::Deserialize)]
pub(crate) struct Listed {
    pub name: String,
    pub title: String,
    pub saved: bool,
    pub built_in: bool,
}

/// **What is around a board**, for the board to read and to change.
#[derive(Clone, Copy)]
pub(crate) struct Around {
    pub site: Shared,
    pub boards: RwSignal<Vec<Listed>>,
    /// What the address asked, and how many times the page went anywhere.
    shown: RwSignal<(At, u32)>,
    /// The board that is shown, by its file.
    pub here: RwSignal<Option<String>>,
    /// It has changes no file has.
    pub unsaved: RwSignal<bool>,
    /// The list is to be read again.
    pub again: Trigger,
    /// A board brought from a file, to be shown.
    pub brought: RwSignal<Option<Board>>,
    /// The names of tokens changed.
    pub named: Trigger,
}

impl Around {
    /// Goes to `at`, there already or not.
    pub fn go(&self, at: At) {
        let null = wasm_bindgen::JsValue::NULL;
        if let Ok(history) = window().history() {
            let _ = history.push_state_with_url(&null, "", Some(&at.hash()));
        }
        self.show(at);
    }

    fn show(&self, at: At) {
        self.shown.update(|(shown, times)| {
            *shown = at;
            *times += 1;
        });
    }
}

fn hash() -> String {
    window().location().hash().unwrap_or_default()
}

/// What the server answers at `path`.
pub(crate) async fn ask<T: serde::de::DeserializeOwned>(path: &str) -> Result<T, String> {
    let why = |e: gloo_net::Error| e.to_string();
    let response = Request::get(path).send().await.map_err(why)?;
    if !response.ok() {
        return Err(response.text().await.map_err(why)?);
    }
    response.json().await.map_err(why)
}

/// Keeps the names of the venues, and of the tokens the page writes.
fn keep_names(site: Shared, named: Trigger) {
    let answered = Rc::new(Cell::new(true));
    let open = move |ask, answered: Rc<Cell<bool>>| {
        let told = move |result: Result<Frame, String>| {
            answered.set(true);
            if result.is_ok_and(|frame| names::take(&frame)) {
                named.notify();
            }
        };
        site.with_value(|s| s.live.open(ask, 5_000, told))
    };
    let venues = open(names::venues(), Rc::default());
    spawn_local(async move {
        // As long as the page.
        let _venues = venues;
        let mut _tokens = None;
        loop {
            gloo_timers::future::TimeoutFuture::new(NAMES_MS).await;
            // What was asked is not let go before its answer.
            if let Some(ask) = answered.get().then(names::tokens).flatten() {
                answered.set(false);
                _tokens = Some(open(ask, answered.clone()));
                gloo_timers::future::TimeoutFuture::new(NAMED_MS).await;
            }
        }
    });
}

pub(crate) fn shell(site: Rc<Site>) -> impl IntoView {
    let pages = site.pages.clone();
    let site: Shared = StoredValue::new_local(site);
    let around = Around {
        site,
        boards: RwSignal::new(Vec::new()),
        shown: RwSignal::new((At::read(&hash()), 0)),
        here: RwSignal::new(None),
        unsaved: RwSignal::new(false),
        again: Trigger::new(),
        brought: RwSignal::new(None),
        named: Trigger::new(),
    };
    let status = RwSignal::new(Vec::<Status>::new());
    let away = RwSignal::new(false);
    keep_names(site, around.named);

    // A board with changes is not left without a word.
    let last = StoredValue::new(hash());
    let moved = Closure::<dyn FnMut()>::new(move || {
        let words = "Leave this board? Its changes are not saved.";
        let stays =
            around.unsaved.get_untracked() && !window().confirm_with_message(words).unwrap_or(true);
        if stays {
            let null = wasm_bindgen::JsValue::NULL;
            if let Ok(history) = window().history() {
                let _ = history.replace_state_with_url(&null, "", Some(&last.get_value()));
            }
            return;
        }
        last.set_value(hash());
        around.show(At::read(&hash()));
    });
    let _ = window().add_event_listener_with_callback("hashchange", moved.as_ref().unchecked_ref());
    moved.forget();
    let leaves = Closure::<dyn FnMut(Event)>::new(move |e: Event| {
        if around.unsaved.get_untracked() {
            e.prevent_default();
        }
    });
    let on = leaves.as_ref().unchecked_ref();
    let _ = window().add_event_listener_with_callback("beforeunload", on);
    leaves.forget();

    let pressed = Closure::<dyn FnMut(Event)>::new(|e: Event| menus_close(&e));
    let on = pressed.as_ref().unchecked_ref();
    let _ = window().add_event_listener_with_callback("click", on);
    pressed.forget();

    Effect::new(move |_| {
        around.again.track();
        spawn_local(async move {
            // The server may start after the page: asked until it answers.
            loop {
                if let Ok(all) = ask::<Vec<Listed>>("api/boards").await {
                    around.boards.set(all);
                    break;
                }
                gloo_timers::future::TimeoutFuture::new(STATUS_MS).await;
            }
        });
    });
    spawn_local(async move {
        loop {
            while !is_shown() {
                gloo_timers::future::TimeoutFuture::new(STATUS_MS).await;
            }
            match ask::<Vec<Status>>("api/status").await {
                Ok(now) => {
                    if crate::table::routers(now.len()) {
                        around.named.notify();
                    }
                    status.set(now);
                    away.set(false);
                }
                Err(_) => away.set(true),
            }
            gloo_timers::future::TimeoutFuture::new(STATUS_MS).await;
        }
    });

    // The first board, once the list came: a list read again shows no
    // other.
    let shown = Memo::new(move |_| {
        let (at, times) = around.shown.get();
        let first = || around.boards.with(|b| b.first().map(|b| b.name.clone()));
        let at = match at {
            At::First => first().map_or(At::First, |name| At::Board(name, Asked::default())),
            at => at,
        };
        (at, times)
    });
    let tabs = pages.clone();
    let links = move || {
        let board = |b: Listed| {
            let name = b.name.clone();
            let here = move || around.here.with(|h| h.as_ref() == Some(&name));
            let to = At::Board(b.name, Asked::default()).hash();
            view! { <a href=to class:here=here>{b.title}</a> }
        };
        let page = |p: &crate::Page| {
            let at = At::Page(p.name.to_string());
            let to = at.hash();
            view! { <a href=to class:here=move || shown.with(|s| s.0 == at)>{p.title}</a> }
        };
        (
            around.boards.get().into_iter().map(board).collect_view(),
            tabs.iter().map(page).collect_view(),
        )
    };
    let body = move || match shown.get().0 {
        At::Page(name) => {
            around.here.set(None);
            match pages.iter().find(|p| p.name == name) {
                Some(page) => (page.view)(site.get_value()),
                None => view! { <p class="note">"This dashboard has no such page."</p> }.into_any(),
            }
        }
        At::Board(name, asked) => {
            view! { <BoardPage name=Some(name) asked=asked page=around/> }.into_any()
        }
        At::New => view! { <BoardPage name=None asked=Asked::default() page=around/> }.into_any(),
        At::First => view! { <p class="note">"Reaching the dashboard's server"</p> }.into_any(),
    };
    view! {
        <style>{include_str!("style.css")}</style>
        <header>
            <strong>"Router dashboard"</strong>
            <nav>{links}</nav>
            <Bring around=around/>
            <div class="routers">
                {move || routers(&status.get(), away.get())}
            </div>
        </header>
        <main>{body}</main>
    }
}

/// A menu closes at the next press, on one of its choices or beside it; its
/// own name opens it and closes it by itself.
fn menus_close(e: &Event) {
    let on = e.target().and_then(|t| t.dyn_into::<Node>().ok());
    let Ok(open) = document().query_selector_all("details.menu[open]") else {
        return;
    };
    for menu in (0..open.length()).filter_map(|i| open.item(i)) {
        let menu: Element = menu.unchecked_into();
        let name = menu.query_selector("summary").ok().flatten();
        if !name.is_some_and(|n| n.contains(on.as_ref())) {
            let _ = menu.remove_attribute("open");
        }
    }
}

/// The way in of another board: an empty one, or a file.
#[component]
fn Bring(around: Around) -> impl IntoView {
    let why = RwSignal::new(None::<String>);
    let brings = move |e: Event| {
        let input = e
            .target()
            .and_then(|t| t.dyn_into::<HtmlInputElement>().ok());
        let Some(input) = input else {
            return;
        };
        let file = input.files().and_then(|f| f.get(0));
        // The same file again is a change too.
        input.set_value("");
        let Some(file) = file else {
            return;
        };
        let name = file.name();
        spawn_local(async move {
            let text = wasm_bindgen_futures::JsFuture::from(file.text()).await;
            let text = text.ok().and_then(|t| t.as_string()).unwrap_or_default();
            match Board::read(&text) {
                Ok(board) => {
                    why.set(None);
                    around.brought.set(Some(board));
                    around.go(At::New);
                }
                Err(said) => why.set(Some(format!("{name} is no board: {said}"))),
            }
        });
    };
    let new = move |_| {
        why.set(None);
        around.go(At::New);
    };
    view! {
        <details class="menu">
            <summary>"New board"</summary>
            <div>
                <button on:click=new>"An empty board"</button>
                <label class="button">
                    "From a file"
                    <input type="file" accept=".json,application/json" on:change=brings/>
                </label>
            </div>
        </details>
        {move || why.get().map(|why| view! { <p class="told bad">{why}</p> })}
    }
}

/// A word for each router: live, or why it is not, and what was lost.
fn routers(all: &[Status], away: bool) -> AnyView {
    if away {
        return view! { <span class="router down">"The dashboard's server does not answer"</span> }
            .into_any();
    }
    if all.is_empty() {
        return view! { <span class="router down">"No router: start it with --router"</span> }
            .into_any();
    }
    all.iter()
        .map(|r| {
            let does = match (r.connected, r.why.is_empty()) {
                (true, _) => "live".to_string(),
                (false, true) => "connecting".to_string(),
                (false, false) => r.why.clone(),
            };
            let lost = (r.lost > 0).then(|| {
                let lost = text::number(&r.lost.to_string(), "");
                view! { <span class="lost">{format!("{lost} events lost")}</span> }
            });
            view! {
                <span class="router" class:down=!r.connected>
                    <b>{r.router.clone()}</b>
                    " "
                    {does}
                    {lost}
                </span>
            }
        })
        .collect_view()
        .into_any()
}
