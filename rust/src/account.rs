//! « Moi » : ma liste, les préférences, ce qui se télécharge, la mise à jour.

use std::rc::Rc;
use std::time::Duration;

use serde_json::{Value, json};
use slint::Model;

use crate::app::{self, App, card, model, strings};
use crate::net;
use crate::{Card, Download, Stat, tmdb, title, update};

pub fn show_prefs(app: &Rc<App>) {
    let me = app.s.borrow().me.clone();
    let ui = app.ui();
    let or = |v: String, d: &str| if v.is_empty() { d.to_string() } else { v };
    ui.set_pref_audio(strings(or(me.pref("audio"), "fre")));
    ui.set_pref_sub(strings(me.pref("sub")));
    ui.set_pref_quality(strings(or(me.pref("quality"), "auto")));
    ui.set_pref_next(me.flag("autoNext", true));
}

pub fn shown(app: &Rc<App>) {
    show_prefs(app);
    let list = app.s.borrow().data.list.clone();
    let ui = app.ui();
    ui.set_my_list(model(list.iter().map(card).collect::<Vec<Card>>()));
    for (i, x) in list.iter().enumerate() {
        if let Some(path) = &x.poster {
            app::load_card(tmdb::image(path, "w342"), 342, strings(x.key()), i, |ui| Some(ui.get_my_list()));
        }
    }
    stats(app, None);
    follows(app);
    downloads(app);
}

/// Les trois chiffres sous le nom : ce qu'on a vu, ce qu'on garde, ce qu'on suit.
fn stats(app: &Rc<App>, followed: Option<usize>) {
    let (seen, listed, kid) = {
        let s = app.s.borrow();
        let seen = s.data.seen.values().filter(|v| v["r"].as_f64().is_some_and(|r| r >= 0.88)).count();
        (seen, s.data.list.len(), s.me.kid)
    };
    let ui = app.ui();
    let mut out = vec![
        Stat { value: strings(seen.to_string()), label: (if seen > 1 { "déjà vus" } else { "déjà vu" }).into() },
        Stat { value: strings(listed.to_string()), label: "dans ta liste".into() },
    ];
    if !kid {
        // Tant que la réponse n'est pas là, on garde le chiffre déjà affiché.
        let followed = followed.unwrap_or_else(|| ui.get_follows().row_count());
        out.push(Stat { value: strings(followed.to_string()), label: (if followed > 1 { "séries suivies" } else { "série suivie" }).into() });
    }
    ui.set_me_stats(model(out));
}

fn follows(app: &Rc<App>) {
    if app.s.borrow().me.kid {
        app.ui().set_follows(model(vec![]));
        return;
    }
    let profile = app.s.borrow().me.id.clone();
    app::bg(
        || net::get().get_json("/api/follows"),
        move |app, out| {
            if app.s.borrow().me.id != profile {
                return;
            }
            let Ok(v) = out else { return };
            let shows = v.as_array().cloned().unwrap_or_default();
            let cards: Vec<Card> = shows
                .iter()
                .map(|x| {
                    let waiting = x["waiting"].as_array().is_some_and(|a| !a.is_empty());
                    let last = x["last"]["code"].as_str().unwrap_or_default();
                    Card {
                        key: strings(format!("tv-{}", x["id"].as_u64().unwrap_or(0))),
                        title: strings(x["title"].as_str().unwrap_or_default()),
                        sub: strings(if waiting { "Épisode en route".to_string() } else if last.is_empty() { "À jour".to_string() } else { format!("Dernier arrivé : {last}") }),
                        ..Default::default()
                    }
                })
                .collect();
            app.ui().set_follows(model(cards));
            for (i, x) in shows.iter().enumerate() {
                if let Some(path) = x["poster"].as_str() {
                    let key = strings(format!("tv-{}", x["id"].as_u64().unwrap_or(0)));
                    app::load_card(tmdb::image(path, "w342"), 342, key, i, |ui| Some(ui.get_follows()));
                }
            }
            stats(app, Some(shows.len()));
        },
    );
}

fn downloads(app: &Rc<App>) {
    if app.s.borrow().me.kid {
        return;
    }
    app::bg(
        || net::get().get_json("/api/downloads"),
        |app, out| {
            let Ok(v) = out else { return };
            let rows: Vec<Download> = v
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|t| {
                            let size = t["size"].as_f64().unwrap_or(0.0);
                            let done = t["done"].as_f64().unwrap_or(0.0);
                            let state = t["state"].as_str().unwrap_or_default();
                            let pending = size > 0.0 && done < size || state.starts_with("copie") || state.starts_with("attend");
                            if !pending {
                                return None;
                            }
                            let ratio = if size > 0.0 { (done / size) as f32 } else { 0.0 };
                            let name = t["info"]["title"].as_str().or_else(|| t["name"].as_str()).unwrap_or("Téléchargement");
                            let mut detail = format!("{:.0} % de {}", ratio * 100.0, title::size(size));
                            let down = t["down"].as_f64().unwrap_or(0.0);
                            if down > 1000.0 {
                                detail.push_str(&format!(" · {} Mo/s", format!("{:.1}", down / 1e6).replace('.', ",")));
                            }
                            detail.push_str(&format!(" · {state}"));
                            Some(Download { name: strings(name), detail: strings(detail), progress: ratio })
                        })
                        .take(8)
                        .collect()
                })
                .unwrap_or_default();
            let more = !rows.is_empty();
            app.ui().set_downloads(model(rows));
            // Tant qu'on regarde cet onglet et que ça descend, on rafraîchit.
            if more && app.ui().get_tab() == 4 && app.ui().get_screen() == "main" {
                slint::Timer::single_shot(Duration::from_secs(5), || {
                    app::with(|app| {
                        if app.ui().get_tab() == 4 && app.ui().get_screen() == "main" {
                            downloads(app);
                        }
                    });
                });
            }
        },
    );
}

pub fn set_pref(app: &Rc<App>, name: String, value: String) {
    let (id, mut prefs) = {
        let s = app.s.borrow();
        (s.me.id.clone(), s.me.prefs.clone())
    };
    if !prefs.is_object() {
        prefs = json!({});
    }
    prefs[name.as_str()] = if name == "autoNext" { Value::Bool(value == "1") } else { Value::String(value) };
    app.s.borrow_mut().me.prefs = prefs.clone();
    show_prefs(app);
    app::bg(
        move || net::get().put(&format!("/api/profiles/{id}"), json!({ "prefs": prefs })),
        |app, out| {
            if let Err(e) = out {
                app.fail(&e);
            }
        },
    );
}

pub fn update(app: &Rc<App>) {
    update::tap(app);
}
