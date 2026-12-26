//! What is edited beside the board: a panel ([`EditPanel`]), or the board
//! itself ([`EditBoard`]). Each change is drawn at once, and kept when the
//! board is saved.

use dash_model::board::{settle, Board, Panel, Range, Variable, COLUMNS};
use dash_model::query;
use dash_model::table::{Kind as Type, Table};
use dash_visual::{Kind, Opt, OptKind};
use leptos::html::Textarea;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;
use web_sys::KeyboardEvent;

use crate::board::{Here, Sheet};
use crate::panel::{Column, Says};
use crate::shell::ask;

/// The units a column may be read in.
const UNITS: [(&str, &str); 14] = [
    ("", "none"),
    ("bps", "basis points"),
    ("%", "hundredths"),
    ("us", "microseconds"),
    ("ms", "milliseconds"),
    ("bytes", "bytes"),
    ("atoms", "atoms of a token"),
    ("slot", "slot"),
    ("mint", "token, by its symbol"),
    ("venue", "venue, by its name"),
    ("address", "address"),
    ("signature", "signature"),
    ("code", "refusal code"),
    ("id", "id"),
];

/// A first query of a table: its newest rows.
fn newest(table: &str) -> String {
    format!("select * from {table}\nwhere at between $from and $to\norder by at desc\nlimit 100")
}

/// A panel for a board to begin with.
pub(crate) fn new_panel(board: &Board) -> Panel {
    let under = board.panels.iter().map(|p| p.place.y + p.place.h).max();
    Panel {
        id: board.free_id(),
        title: "New panel".to_string(),
        place: dash_model::board::Place {
            x: 0,
            y: under.unwrap_or(0),
            w: 12,
            h: 7,
        },
        query: newest("quotes"),
        empty: String::new(),
        rows: None,
        visual: "table".to_string(),
        units: Default::default(),
        options: Default::default(),
    }
}

/// The sheet beside the board, with its title and the way out.
#[component]
fn Beside(title: &'static str, here: Here, children: Children) -> impl IntoView {
    let leaves = move |e: KeyboardEvent| {
        if e.key() == "Escape" {
            here.sheet.set(None);
        }
    };
    view! {
        <aside class="sheet" aria-label=title on:keydown=leaves>
            <div class="sheet-top">
                <h2>{title}</h2>
                <button on:click=move |_| here.sheet.set(None)>"Close"</button>
            </div>
            {children()}
        </aside>
    }
}

/// A field of one line, taken when it is left.
#[component]
fn Line(
    #[prop(into)] label: String,
    #[prop(optional, into)] about: String,
    #[prop(into)] value: Signal<String>,
    #[prop(default = "text")] kind: &'static str,
    takes: impl Fn(String) + 'static,
) -> impl IntoView {
    view! {
        <label class="field">
            <span>{label}</span>
            <input type=kind prop:value=value on:change=move |e| takes(event_target_value(&e))/>
            {(!about.is_empty()).then(|| view! { <small>{about}</small> })}
        </label>
    }
}

/// A choice of one among words, each with its label.
#[component]
fn OneOf(
    #[prop(into)] label: String,
    #[prop(optional, into)] about: String,
    choices: Vec<(String, String)>,
    value: String,
    takes: impl Fn(String) + 'static,
) -> impl IntoView {
    // One the choices do not have stays, and is seen.
    let there = choices.iter().any(|(v, _)| *v == value);
    let other = (!there)
        .then(|| view! { <option value=value.clone() selected=true>{value.clone()}</option> });
    let one = |(v, label): (String, String)| {
        let here = v == value;
        view! { <option value=v selected=here>{label}</option> }
    };
    view! {
        <label class="field">
            <span>{label}</span>
            <select on:change=move |e| takes(event_target_value(&e))>
                {other}
                {choices.into_iter().map(one).collect_view()}
            </select>
            {(!about.is_empty()).then(|| view! { <small>{about}</small> })}
        </label>
    }
}

/// Changes the panel `id` of the board.
fn change(here: Here, id: &str, how: impl FnOnce(&mut Panel)) {
    here.board.update(|b| {
        if let Some(panel) = b.panels.iter_mut().find(|p| p.id == id) {
            how(panel);
        }
    });
}

fn no_word(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// One of a visual's options, asked by what it holds.
fn option(here: Here, id: String, opt: &'static Opt, columns: &[Column], now: &Value) -> AnyView {
    let set = move |value: Value| {
        change(here, &id, |p| {
            if value.is_null() || value == Value::Bool(false) || value == "" {
                p.options.remove(opt.name);
            } else {
                p.options.insert(opt.name.to_string(), value);
            }
        });
    };
    let named = |c: &Column| (c.name.clone(), c.name.clone());
    match opt.kind {
        OptKind::Switch => view! {
            <label class="field check">
                <input
                    type="checkbox"
                    checked=*now == Value::Bool(true)
                    on:change=move |e| set(event_target_checked(&e).into())
                />
                <span>{opt.label}</span>
                <small>{opt.about}</small>
            </label>
        }
        .into_any(),
        OptKind::Choice(words) => {
            let first = words.first().copied().unwrap_or_default();
            let word = |w: &&str| ((*w).to_string(), (*w).to_string());
            let now = no_word(now);
            view! {
                <OneOf
                    label=opt.label
                    about=opt.about
                    choices=words.iter().map(word).collect()
                    value=if now.is_empty() { first.to_string() } else { now }
                    takes=move |w| set(if w == first { Value::Null } else { w.into() })
                />
            }
            .into_any()
        }
        OptKind::Column => {
            let mut choices = vec![(String::new(), "–".to_string())];
            choices.extend(columns.iter().map(named));
            view! {
                <OneOf
                    label=opt.label
                    about=opt.about
                    choices=choices
                    value=no_word(now)
                    takes=move |w| set(w.into())
                />
            }
            .into_any()
        }
        OptKind::Columns => {
            let on: Vec<String> = now
                .as_array()
                .map_or(Vec::new(), |all| all.iter().map(no_word).collect());
            let held = StoredValue::new(on.clone());
            let set = std::rc::Rc::new(set);
            let one = |c: &Column| {
                let (name, set) = (c.name.clone(), set.clone());
                let checked = on.contains(&name);
                let label = name.clone();
                let turned = move |e| {
                    held.update_value(|on| {
                        on.retain(|n| *n != name);
                        if event_target_checked(&e) {
                            on.push(name.clone());
                        }
                    });
                    let on = held.get_value();
                    set(if on.is_empty() {
                        Value::Null
                    } else {
                        on.into()
                    });
                };
                view! {
                    <label class="check">
                        <input type="checkbox" checked=checked on:change=turned/>
                        <span>{label}</span>
                    </label>
                }
            };
            view! {
                <fieldset class="field">
                    <legend>{opt.label}</legend>
                    {columns.iter().filter(|c| c.is_number).map(one).collect_view()}
                    <small>{opt.about}</small>
                </fieldset>
            }
            .into_any()
        }
        OptKind::Number => {
            let value = no_word(now);
            let takes = move |w: String| {
                let number = w.trim().parse::<f64>().ok();
                set(number.map_or(Value::Null, Value::from));
            };
            view! { <Line label=opt.label about=opt.about kind="number" value=Signal::derive(move || value.clone()) takes=takes/> }
                .into_any()
        }
        _ => {
            let value = no_word(now);
            view! {
                <Line
                    label=opt.label
                    about=opt.about
                    value=Signal::derive(move || value.clone())
                    takes=move |w| set(w.into())
                />
            }
            .into_any()
        }
    }
}

/// Every table and its columns, to write a query by.
#[component]
fn Tables(takes: impl Fn(String) + Copy + Send + 'static) -> impl IntoView {
    let tables = RwSignal::new(Vec::<Table>::new());
    spawn_local(async move {
        if let Ok(all) = ask::<Vec<Table>>("api/tables").await {
            let _ = tables.try_set(all);
        }
    });
    let kind = |k: Type| match k {
        Type::Text => "text",
        Type::U64 | Type::I64 => "whole number",
        Type::F64 => "number",
        Type::Bool => "true or false",
        Type::Time => "time",
        Type::Other => "other",
    };
    let one = move |t: Table| {
        let column = move |c: dash_model::table::Column| {
            let unit = if c.unit.is_empty() {
                String::new()
            } else {
                format!(", {}", c.unit)
            };
            view! {
                <dt>{c.name} <i>{kind(c.kind)} {unit}</i></dt>
                <dd>{c.about}</dd>
            }
        };
        let name = t.name.clone();
        view! {
            <details>
                <summary>{t.name}</summary>
                <p>{t.about}</p>
                <button on:click=move |_| takes(newest(&name))>"Show its newest rows"</button>
                <dl>{t.columns.into_iter().map(column).collect_view()}</dl>
            </details>
        }
    };
    view! {
        <details class="field tables">
            <summary>"Tables and columns"</summary>
            {move || tables.get().into_iter().map(one).collect_view()}
        </details>
    }
}

/// The panel `id`: what it asks, and how it is drawn.
#[component]
pub(crate) fn EditPanel(
    id: String,
    here: Here,
    had: RwSignal<Vec<Column>>,
    says: RwSignal<Says>,
) -> impl IntoView {
    let id = StoredValue::new(id);
    let panel = Memo::new(move |_| {
        here.board
            .with(|b| b.panels.iter().find(|p| p.id == id.get_value()).cloned())
    });
    let of = move |read: fn(&Panel) -> String| {
        Signal::derive(move || panel.with(|p| p.as_ref().map(read).unwrap_or_default()))
    };
    let set = move |how: Box<dyn FnOnce(&mut Panel)>| change(here, &id.get_value(), how);

    let query = NodeRef::<Textarea>::new();
    let runs = move || {
        if let Some(query) = query.get_untracked() {
            let sql = query.value();
            set(Box::new(move |p| p.query = sql));
        }
    };
    let sql = of(|p| p.query.clone());
    let typed = move |e: KeyboardEvent| {
        if e.key() == "Enter" && (e.ctrl_key() || e.meta_key()) {
            runs();
        }
    };
    let begins = move |sql: String| set(Box::new(move |p| p.query = sql));

    let kinds: Vec<Kind> = here.site.with_value(|s| s.visuals.clone());
    let visuals = kinds
        .iter()
        .map(|k| (k.name.to_string(), k.label.to_string()));
    let visuals: Vec<(String, String)> = visuals.collect();
    let kinds = StoredValue::new_local(kinds);
    let visual = Memo::new(move |_| of(|p| p.visual.clone()).get());
    let options = move || {
        let (name, columns) = (visual.get(), had.get());
        let kind = kinds.with_value(|k| k.iter().find(|k| k.name == name).cloned());
        let now = panel.with_untracked(|p| p.as_ref().map(|p| p.options.clone()));
        let now = now.unwrap_or_default();
        let kind = kind?;
        let each = kind.options.iter().map(|opt| {
            let now = now.get(opt.name).cloned().unwrap_or_default();
            option(here, id.get_value(), opt, &columns, &now)
        });
        Some(view! {
            <p class="about">{kind.about}</p>
            {each.collect_view()}
        })
    };

    let units = move || {
        let now = panel.with_untracked(|p| p.as_ref().map(|p| p.units.clone()));
        let now = now.unwrap_or_default();
        let one = |c: Column| {
            let own = c.unit.clone();
            let label = |(unit, words): &(&str, &str)| {
                let words = if *unit == own {
                    format!("{words} (as it comes)")
                } else {
                    (*words).to_string()
                };
                ((*unit).to_string(), words)
            };
            let choices: Vec<(String, String)> = UNITS.iter().map(label).collect();
            let (name, value) = (c.name.clone(), now.get(&c.name).unwrap_or(&c.unit).clone());
            let takes = move |unit: String| {
                let (name, own) = (name.clone(), own.clone());
                set(Box::new(move |p| {
                    if unit == own {
                        p.units.remove(&name);
                    } else {
                        p.units.insert(name, unit);
                    }
                }));
            };
            view! {
                <OneOf label=c.name.clone() choices=choices value=value takes=takes/>
            }
        };
        had.get().into_iter().map(one).collect_view()
    };
    let wide = move |w: String| {
        if let Ok(w) = w.parse::<u32>() {
            here.board.update(|b| {
                let id = id.get_value();
                if let Some(p) = b.panels.iter_mut().find(|p| p.id == id) {
                    p.place.w = w.clamp(2, COLUMNS);
                }
                settle(&mut b.panels, Some(&id));
            });
        }
    };
    let high = move |h: String| {
        if let Ok(h) = h.parse::<u32>() {
            here.board.update(|b| {
                let id = id.get_value();
                if let Some(p) = b.panels.iter_mut().find(|p| p.id == id) {
                    p.place.h = h.clamp(2, 40);
                }
                settle(&mut b.panels, Some(&id));
            });
        }
    };
    let most = move |n: String| {
        if let Ok(n) = n.parse::<u32>() {
            let n = n.max(1);
            set(Box::new(move |p| {
                p.rows = (n != query::rows()).then_some(n)
            }));
        }
    };
    let why = move || match says.get() {
        Says::Fails(why) => Some(view! { <pre class="bad">{why}</pre> }),
        _ => None,
    };
    view! {
        <Beside title="Panel" here=here>
            <Line label="Title" value=of(|p| p.title.clone()) takes=move |w| set(Box::new(move |p| p.title = w))/>
            <label class="field">
                <span>"Query"</span>
                <textarea
                    node_ref=query
                    rows="9"
                    spellcheck="false"
                    prop:value=sql
                    on:keydown=typed
                    on:change=move |_| runs()
                ></textarea>
            </label>
            {why}
            <div class="row">
                <button class="main" on:click=move |_| runs()>"Run"</button>
                <small>
                    "SQL. $from and $to are the board's time, $step cuts it: date_bin($step, at)."
                </small>
            </div>
            <Tables takes=begins/>
            <OneOf
                label="Drawn as"
                choices=visuals
                value=visual.get_untracked()
                takes=move |w| set(Box::new(move |p| p.visual = w))
            />
            {options}
            <details class="field">
                <summary>"Units of the columns"</summary>
                {units}
            </details>
            <div class="row">
                <Line label="Width, of 12" kind="number" value=of(|p| p.place.w.to_string()) takes=wide/>
                <Line label="Height, in rows" kind="number" value=of(|p| p.place.h.to_string()) takes=high/>
            </div>
            <Line
                label="Rows, at most"
                kind="number"
                value=of(|p| p.rows.unwrap_or_else(query::rows).to_string())
                takes=most
            />
            <Line
                label="Where there is no row, it says"
                value=of(|p| p.empty.clone())
                takes=move |w| set(Box::new(move |p| p.empty = w))
            />
        </Beside>
    }
}

/// The board itself: its words, its time, its choices.
#[component]
pub(crate) fn EditBoard(here: Here) -> impl IntoView {
    let of = move |read: fn(&Board) -> String| Signal::derive(move || here.board.with(read));
    let every = |w: &str| (w.parse::<f64>().unwrap_or(1.0) * 1e3).clamp(250.0, 3.6e6) as u32;
    let opens = move |_| {
        let now = here.range.get_untracked();
        here.board.update(|b| b.range = now);
    };
    let range = move || match here.board.with(|b| b.range) {
        Range::Last { last_ms } => {
            let long = dash_visual::text::number(&last_ms.to_string(), "ms");
            format!("The board opens on its last {long}.")
        }
        Range::Between { .. } => "The board opens on a stretch of the past.".to_string(),
    };
    let count = Memo::new(move |_| here.board.with(|b| b.variables.len()));
    let variable = move |i: usize| {
        let of = move |read: fn(&Variable) -> String| {
            Signal::derive(move || {
                here.board
                    .with(|b| b.variables.get(i).map(read).unwrap_or_default())
            })
        };
        let set = move |how: Box<dyn FnOnce(&mut Variable)>| {
            here.board.update(|b| {
                if let Some(v) = b.variables.get_mut(i) {
                    how(v);
                }
            });
        };
        let names = move |w: String| {
            let word = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
            let name: String = w.to_lowercase().chars().filter(|c| word(*c)).collect();
            if !name.is_empty() {
                set(Box::new(move |v| v.name = name));
            }
        };
        let goes = move |_| {
            here.board.update(|b| {
                b.variables.remove(i);
            });
        };
        view! {
            <fieldset class="field">
                <legend>{move || format!("${}", of(|v| v.name.clone()).get())}</legend>
                <Line label="Name in a query" value=of(|v| v.name.clone()) takes=names/>
                <Line label="Label" value=of(|v| v.label.clone()) takes=move |w| set(Box::new(move |v| v.label = w))/>
                <Line
                    label="Its choices, a query"
                    about="The first column of the answer."
                    value=of(|v| v.query.clone())
                    takes=move |w| set(Box::new(move |v| v.query = w))
                />
                <button on:click=goes>"Delete it"</button>
            </fieldset>
        }
    };
    let adds = move |_| {
        here.board.update(|b| {
            let names = (b.variables.len() + 1..).map(|n| format!("choice_{n}"));
            let taken = |n: &String| b.variables.iter().any(|v| v.name == *n);
            let name = names.into_iter().find(|n| !taken(n)).unwrap_or_default();
            b.variables.push(Variable {
                name,
                label: "Venue".to_string(),
                query: "select distinct venue from steps order by 1".to_string(),
                choices: Vec::new(),
                value: Value::Null,
            });
        });
    };
    view! {
        <Beside title="Board" here=here>
            <Line label="Title" value=of(|b| b.title.clone()) takes=move |w| here.board.update(|b| b.title = w)/>
            <Line label="About" value=of(|b| b.about.clone()) takes=move |w| here.board.update(|b| b.about = w)/>
            <Line
                label="Asks again every (seconds)"
                kind="number"
                value=of(|b| (f64::from(b.every_ms) / 1e3).to_string())
                takes=move |w| here.board.update(|b| b.every_ms = every(&w))
            />
            <p class="about">{range}</p>
            <button on:click=opens>"Open it on the time shown now"</button>
            <h3>"Choices"</h3>
            <p class="about">
                "Each is a list at the top of the board, and a word in its queries: "
                <code>"where ($venue is null or venue = $venue)"</code>
            </p>
            {move || (0..count.get()).map(variable).collect_view()}
            <button on:click=adds>"Add a choice"</button>
        </Beside>
    }
}

/// Which sheet is open, past a panel's own.
pub(crate) fn sheet(here: Here) -> impl IntoView {
    move || (here.sheet.get() == Some(Sheet::Board)).then(|| view! { <EditBoard here=here/> })
}
