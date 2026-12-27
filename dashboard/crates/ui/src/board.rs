//! A board: its time, its choices, its panels on the grid; and what makes
//! one: editing it, saving it, taking it elsewhere and bringing it back.

use std::collections::BTreeMap;
use std::rc::Rc;

use dash_model::board::{Board, Range, Variable};
use dash_model::query::{self, Ask};
use dash_visual::{names, text, Frame};
use gloo_net::http::Request;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;
use wasm_bindgen::JsCast;

use crate::address::{Asked, At};
use crate::edit::{new_panel, sheet};
use crate::live::Open;
use crate::panel::Shows;
use crate::shell::{ask, Around};
use crate::Site;

pub(crate) type Shared = StoredValue<Rc<Site>, LocalStorage>;
type Values = BTreeMap<String, Value>;

/// What is open beside the board.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Sheet {
    Board,
    Panel(String),
}

/// **The board shown**, for its panels and what edits it.
#[derive(Clone, Copy)]
pub(crate) struct Here {
    pub site: Shared,
    pub board: RwSignal<Board>,
    pub range: RwSignal<Range>,
    pub values: RwSignal<Values>,
    pub editing: RwSignal<bool>,
    pub sheet: RwSignal<Option<Sheet>>,
    /// Tells that the names of tokens changed.
    pub named: Trigger,
}

/// The stretches the range offers, in milliseconds.
const LAST: [(u64, &str); 9] = [
    (60_000, "Last minute"),
    (300_000, "Last 5 minutes"),
    (900_000, "Last 15 minutes"),
    (3_600_000, "Last hour"),
    (21_600_000, "Last 6 hours"),
    (86_400_000, "Last 24 hours"),
    (604_800_000, "Last 7 days"),
    (2_592_000_000, "Last 30 days"),
    (7_776_000_000, "Last 90 days"),
];

/// The board `name` as the address asks it; with no name, one not saved
/// yet: the one brought from a file, or an empty one.
#[component]
pub(crate) fn BoardPage(name: Option<String>, asked: Asked, page: Around) -> impl IntoView {
    let Some(name) = name else {
        let brought = page.brought.try_update(Option::take).flatten();
        let board = brought.unwrap_or_else(|| {
            let mut board = Board::empty("New board");
            board.panels.push(new_panel(&board));
            board
        });
        return view! { <Shown name=None board=board asked=asked page=page/> }.into_any();
    };
    let board = RwSignal::new(None::<Result<Board, String>>);
    let path = format!("api/boards/{name}");
    spawn_local(async move {
        let read = ask::<Board>(&path).await;
        let _ = board.try_set(Some(read));
    });
    let read = move || match board.get() {
        None => ().into_any(),
        Some(Err(why)) => view! { <p class="note">{why}</p> }.into_any(),
        Some(Ok(board)) => {
            let (name, asked) = (Some(name.clone()), asked.clone());
            view! { <Shown name=name board=board asked=asked page=page/> }.into_any()
        }
    };
    read.into_any()
}

/// A variable's value as a choice names it, and as the address does.
fn word(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// A title as a file's name: `My board` as `my-board`.
fn file_name(title: &str) -> String {
    let small = title.to_lowercase();
    let words = small.split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit()));
    let words: Vec<&str> = words.filter(|w| !w.is_empty()).collect();
    let mut name = words.join("-");
    name.truncate(48);
    match name.trim_end_matches('-') {
        "" => "board".to_string(),
        name => name.to_string(),
    }
}

/// Hands the browser a file to keep.
fn download(name: &str, text: &str) -> Option<()> {
    let parts = js_sys::Array::of1(&text.into());
    let blob = web_sys::Blob::new_with_str_sequence(&parts).ok()?;
    let url = web_sys::Url::create_object_url_with_blob(&blob).ok()?;
    let link = document().create_element("a").ok()?;
    let link: web_sys::HtmlAnchorElement = link.dyn_into().ok()?;
    link.set_href(&url);
    link.set_download(name);
    link.click();
    web_sys::Url::revoke_object_url(&url).ok()
}

#[component]
fn Shown(name: Option<String>, board: Board, asked: Asked, page: Around) -> impl IntoView {
    let is_new = name.is_none();
    let first = |v: &Variable| {
        let of = |w: &String| {
            let typed = v.choices.iter().find(|c| word(c) == *w).cloned();
            typed.unwrap_or_else(|| w.clone().into())
        };
        let value = asked.values.get(&v.name).map_or(v.value.clone(), of);
        (v.name.clone(), value)
    };
    let here = Here {
        site: page.site,
        range: RwSignal::new(asked.range.unwrap_or(board.range)),
        values: RwSignal::new(board.variables.iter().map(first).collect::<Values>()),
        editing: RwSignal::new(is_new),
        sheet: RwSignal::new(None),
        named: page.named,
        board: RwSignal::new(board.clone()),
    };
    // The board as its file has it: what "Discard" goes back to.
    let kept = RwSignal::new(board);
    let name = RwSignal::new(name);
    let changed = Memo::new(move |_| here.board.with(|b| kept.with(|k| b != k)));
    let said = RwSignal::new(None::<Result<String, String>>);
    Effect::new(move |_| page.unsaved.set(changed.get()));
    Effect::new(move |_| page.here.set(name.get()));
    on_cleanup(move || {
        let _ = page.unsaved.try_set(false);
    });

    // A variable that is new to the board has its value too.
    Effect::new(move |_| {
        let new: Vec<(String, Value)> = here.board.with(|b| {
            let values = here.values.get_untracked();
            let new = b.variables.iter().filter(|v| !values.contains_key(&v.name));
            new.map(|v| (v.name.clone(), v.value.clone())).collect()
        });
        if !new.is_empty() {
            here.values.update(|v| v.extend(new));
        }
    });

    // The address follows what is shown.
    Effect::new(move |_| {
        let (range, values) = (here.range.get(), here.values.get());
        let Some(name) = name.get() else {
            return;
        };
        let own = here.board.with_untracked(|b| b.range);
        let values = values.iter().filter(|(_, v)| !v.is_null());
        let asked = Asked {
            range: Some(range).filter(|r| *r != own),
            values: values.map(|(n, v)| (n.clone(), word(v))).collect(),
        };
        let hash = At::Board(name, asked).hash();
        let null = wasm_bindgen::JsValue::NULL;
        if let Ok(history) = window().history() {
            let _ = history.replace_state_with_url(&null, "", Some(&hash));
        }
    });

    let saves = move |_| {
        let board = here.board.get_untracked();
        let to = name.get_untracked().unwrap_or_else(|| {
            let own = file_name(&board.title);
            let taken = |n: &String| {
                page.boards
                    .with_untracked(|b| b.iter().any(|l| l.name == *n))
            };
            let others = (2..).map(|n| format!("{own}-{n}"));
            let mut names = std::iter::once(own.clone()).chain(others);
            names.find(|n| !taken(n)).unwrap_or(own)
        });
        spawn_local(async move {
            let text = serde_json::to_string_pretty(&board).unwrap_or_default();
            let sent = match Request::put(&format!("api/boards/{to}")).body(text) {
                Ok(request) => request.send().await,
                Err(e) => Err(e),
            };
            let done = match sent {
                Ok(answer) if answer.ok() => Ok(()),
                Ok(answer) => Err(answer.text().await.unwrap_or_default()),
                Err(e) => Err(e.to_string()),
            };
            match done {
                Ok(()) => {
                    kept.set(board);
                    name.set(Some(to));
                    here.editing.set(false);
                    here.sheet.set(None);
                    said.set(Some(Ok("Saved".to_string())));
                    page.again.notify();
                }
                Err(why) => said.set(Some(Err(why))),
            }
        });
    };
    let discards = move |_| {
        here.sheet.set(None);
        here.editing.set(false);
        here.board.set(kept.get_untracked());
        if name.with_untracked(Option::is_none) {
            let _ = window().location().set_hash("#/");
        }
    };
    let adds = move |_| {
        let panel = here.board.with_untracked(new_panel);
        let id = panel.id.clone();
        here.board.update(|b| b.panels.push(panel));
        here.sheet.set(Some(Sheet::Panel(id)));
    };
    // A copy, not saved yet, of a name of its own.
    let copies = move |_| {
        name.set(None);
        here.board.update(|b| b.title = format!("{} copy", b.title));
        here.editing.set(true);
        let null = wasm_bindgen::JsValue::NULL;
        if let Ok(history) = window().history() {
            let _ = history.replace_state_with_url(&null, "", Some(&At::New.hash()));
        }
    };
    let downloads = move |_| {
        let board = here.board.get_untracked();
        let file = format!(
            "{}.board.json",
            name.get_untracked()
                .unwrap_or_else(|| file_name(&board.title))
        );
        let _ = download(
            &file,
            &serde_json::to_string_pretty(&board).unwrap_or_default(),
        );
    };
    let links = move |_| {
        let link = window().location().href().unwrap_or_default();
        let _ = window().navigator().clipboard().write_text(&link);
        said.set(Some(Ok("Link copied".to_string())));
    };
    let listed = move || {
        let name = name.get()?;
        page.boards
            .with(|b| b.iter().find(|l| l.name == name).cloned())
    };
    let deletes = move |_| {
        let Some(is) = untrack(listed) else {
            return;
        };
        let words = if is.built_in {
            "Go back to the board as it came? Your changes to it are lost."
        } else {
            "Delete this board?"
        };
        if !window().confirm_with_message(words).unwrap_or(false) {
            return;
        }
        spawn_local(async move {
            let _ = Request::delete(&format!("api/boards/{}", is.name))
                .send()
                .await;
            page.again.notify();
            // The one that came is read again; of the other nothing is left.
            page.go(if is.built_in {
                At::Board(is.name, Asked::default())
            } else {
                At::First
            });
        });
    };

    let ids = Memo::new(move |_| {
        here.board
            .with(|b| b.panels.iter().map(|p| p.id.clone()).collect::<Vec<_>>())
    });
    let variables = Memo::new(move |_| here.board.with(|b| b.variables.clone()));
    let buttons = move || {
        if here.editing.get() {
            view! {
                <button on:click=adds>"Add a panel"</button>
                <button on:click=move |_| here.sheet.set(Some(Sheet::Board))>"Board"</button>
                <button on:click=discards>"Discard"</button>
                <button class="main" on:click=saves>"Save"</button>
            }
            .into_any()
        } else {
            let away = move || {
                let is = listed()?;
                is.saved.then(|| {
                    let word = if is.built_in {
                        "Go back to the original"
                    } else {
                        "Delete"
                    };
                    view! { <button on:click=deletes>{word}</button> }
                })
            };
            view! {
                <button on:click=move |_| {
                    said.set(None);
                    here.editing.set(true);
                }>"Edit"</button>
                <details class="menu">
                    <summary>"More"</summary>
                    <div>
                        <button on:click=links>"Copy a link to this"</button>
                        <button on:click=downloads>"Download the board"</button>
                        <button on:click=copies>"Make a copy"</button>
                        {away}
                    </div>
                </details>
            }
            .into_any()
        }
    };
    let says = move || {
        said.get().map(|said| match said {
            Ok(words) => view! { <p class="told">{words}</p> }.into_any(),
            Err(why) => view! { <p class="told bad">{why}</p> }.into_any(),
        })
    };
    let own = Signal::derive(move || here.board.with(|b| b.range));
    view! {
        <div class="board" class:editing=here.editing class:beside=move || here.sheet.get().is_some()>
            <div class="bar">
                <h1>{move || here.board.with(|b| b.title.clone())}</h1>
                <p>{move || here.board.with(|b| b.about.clone())}</p>
                {move || {
                    variables
                        .get()
                        .into_iter()
                        .map(|v| view! { <Choice variable=v here=here/> })
                        .collect_view()
                }}
                <Times range=here.range own=own/>
                {says}
                {buttons}
            </div>
            <div class="grid">
                <For each=move || ids.get() key=|id| id.clone() let:id>
                    <Shows id=id here=here/>
                </For>
            </div>
            {move || {
                ids.with(Vec::is_empty)
                    .then(|| view! { <p class="note">"An empty board: press Edit, then Add a panel."</p> })
            }}
            {sheet(here)}
        </div>
    }
}

/// The range: the last so long, live; or the stretch a drag chose, with the
/// way back.
#[component]
fn Times(range: RwSignal<Range>, own: Signal<Range>) -> impl IntoView {
    let chosen = move |e| {
        if let Ok(last_ms) = event_target_value(&e).parse() {
            range.set(Range::Last { last_ms });
        }
    };
    move || match range.get() {
        Range::Between { from_ms, to_ms } => {
            let (from, to) = (
                text::time(from_ms as f64, false),
                text::time(to_ms as f64, false),
            );
            view! {
                <button on:click=move |_| range.set(own.get_untracked())>
                    {format!("{from} – {to} UTC")} " " <b>"Back to live"</b>
                </button>
            }
            .into_any()
        }
        Range::Last { last_ms } => {
            let known = LAST.iter().any(|(ms, _)| *ms == last_ms);
            let other = (!known).then(|| {
                let words = format!("Last {}", text::number(&last_ms.to_string(), "ms"));
                view! { <option value=last_ms.to_string() selected=true>{words}</option> }
            });
            view! {
                <select aria-label="Time range" on:change=chosen>
                    {other}
                    {LAST
                        .iter()
                        .map(|(ms, words)| {
                            view! {
                                <option value=ms.to_string() selected=*ms == last_ms>{*words}</option>
                            }
                        })
                        .collect_view()}
                </select>
            }
            .into_any()
        }
    }
}

/// A variable of the board: its choices, from its list or its query.
#[component]
fn Choice(variable: Variable, here: Here) -> impl IntoView {
    let choices = RwSignal::new(variable.choices.clone());
    // What they are: tokens and venues are chosen by their names.
    let unit = RwSignal::new(String::new());
    let open = StoredValue::new_local(None::<Open>);
    if !variable.query.is_empty() {
        let query = variable.query.clone();
        Effect::new(move |_| {
            let ask = Ask {
                sql: query.clone(),
                range: here.range.get(),
                points: 1,
                variables: Values::new(),
                rows: query::rows(),
            };
            let told = move |result: Result<Frame, String>| {
                if let Ok(frame) = result {
                    let now = if frame.columns() > 0 {
                        frame.unit(0)
                    } else {
                        ""
                    };
                    if unit.with_untracked(|u| u != now) {
                        unit.set(now.to_string());
                    }
                    let rows = (0..frame.rows()).map(|r| frame.plain(0, r));
                    let now: Vec<Value> = rows.filter(|w| !w.is_empty()).map(Value::from).collect();
                    if choices.with_untracked(|c| *c != now) {
                        choices.set(now);
                    }
                }
            };
            let live = here.site.with_value(|s| s.live.clone());
            open.set_value(Some(live.open(ask, 30_000, told)));
        });
    }
    let name = StoredValue::new(variable.name.clone());
    let label = if variable.label.is_empty() {
        variable.name
    } else {
        variable.label
    };
    let chosen = move |e| {
        let chosen = event_target_value(&e);
        let value = choices.with_untracked(|c| c.iter().find(|c| word(c) == chosen).cloned());
        here.values.update(|v| {
            v.insert(name.get_value(), value.unwrap_or_default());
        });
    };
    let now = Memo::new(move |_| {
        here.values
            .with(|v| v.get(&name.get_value()).map(word).unwrap_or_default())
    });
    view! {
        <label>
            <span>{label}</span>
            <select on:change=chosen>
                <option value="" selected=move || now.get().is_empty()>"All"</option>
                {move || {
                    let now = now.get();
                    let mut words: Vec<String> = choices.with(|c| c.iter().map(word).collect());
                    // The one chosen stays, where this stretch of time has it not.
                    if !now.is_empty() && !words.contains(&now) {
                        words.insert(0, now.clone());
                    }
                    here.named.track();
                    let one = |c: String| {
                        let chosen = c == now;
                        let words = unit.with(|u| match u.as_str() {
                            "mint" => names::mint(&c),
                            "venue" => names::venue(&c),
                            _ => c.clone(),
                        });
                        view! { <option value=c selected=chosen>{words}</option> }
                    };
                    words.into_iter().map(one).collect_view()
                }}
            </select>
        </label>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_a_files_name() {
        assert_eq!(file_name("My board: 2nd, façade!"), "my-board-2nd-fa-ade");
        assert_eq!(file_name("…"), "board");
        assert!(file_name(&"a ".repeat(100)).len() <= 48);
    }
}
