//! Créer un profil ou modifier le sien (prénom, avatar, code), comme sur le site.

use std::rc::Rc;

use serde_json::{Map, Value, json};
use slint::{Model, SharedString};

use crate::app::{self, App, model, strings};
use crate::model::Profile;
use crate::{AvatarChoice, img, net};

/// Les avatars pèsent lourd : on les montre par paquets.
const BATCH: usize = 16;

#[derive(Default)]
pub struct State {
    run: u64,
    /// Numéro de la grille affichée : les images d'un autre univers arrivées en retard sont ignorées.
    art: u64,
    /// (nom du dossier, fichiers), tels que le serveur les liste.
    groups: Vec<(String, Vec<String>)>,
    /// Les grands dossiers (Disney+, Netflix…), et pour chacun ses univers dans `groups`.
    tops: Vec<(String, Vec<usize>)>,
    top: usize,
    group: usize,
    shown: usize,
    /// L'avatar choisi dans l'éditeur ("" : aucun).
    avatar: String,
    before: String,
}

/// Le nom lisible d'un dossier d'avatars.
fn label(folder: &str) -> String {
    let known = match folder {
        "hbo" => "HBO",
        "starwars" => "Star Wars",
        "disney_channel" => "Disney Channel",
        "prime_video" => "Prime Video",
        "aot" => "L’Attaque des Titans",
        "bbt" => "The Big Bang Theory",
        "ttg" => "Teen Titans Go",
        "db_daima" => "Dragon Ball Daima",
        "chainsawman" => "Chainsaw Man",
        "op_gear_five" => "One Piece Gear 5",
        "le_seigneur_des_anneaux_les_anneauxuvoir" => "Les Anneaux de pouvoir",
        _ => "",
    };
    if !known.is_empty() {
        return known.into();
    }
    let words = folder.replace('_', " ");
    let mut c = words.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// « netflix/arcane » → le dossier « netflix », l'univers « arcane ».
fn split(group: &str) -> (&str, &str) {
    group.split_once('/').unwrap_or((group, ""))
}

fn avatar_url(path: &str) -> String {
    net::get().url(&format!("/avatars/{}", path.split('/').map(net::enc).collect::<Vec<_>>().join("/")))
}

fn initial(name: &str) -> SharedString {
    strings(name.trim().chars().next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_else(|| "?".into()))
}

pub fn open(app: &Rc<App>, mode: &str) {
    let me = app.s.borrow().me.clone();
    let new = mode == "new";
    if new && me.kid {
        return;
    }
    let ui = app.ui();
    ui.set_edit_name(strings(if new { String::new() } else { me.name.clone() }));
    ui.set_edit_initial(if new { "?".into() } else { initial(&me.name) });
    ui.set_edit_kid(false);
    ui.set_edit_can_lock(!me.kid);
    ui.set_edit_locked(!new && me.locked);
    ui.set_edit_pin(SharedString::new());
    ui.set_edit_unlock(false);
    ui.set_edit_busy(false);
    ui.set_edit_tint(if new { slint::Color::from_rgb_u8(0x8c, 0x99, 0xff) } else { ui.get_me_tint() });
    let avatar = if new { String::new() } else { me.avatar.clone().unwrap_or_default() };
    ui.set_edit_has_image(!new && ui.get_me_has_image());
    ui.set_edit_image(if new { Default::default() } else { ui.get_me_image() });
    ui.set_avatar_choices(model(vec![]));
    ui.set_avatar_more(false);
    let run = {
        let mut s = app.s.borrow_mut();
        s.editor.run += 1;
        s.editor.art += 1;
        s.editor.before = avatar.clone();
        s.editor.avatar = avatar;
        s.editor.run
    };
    ui.set_editor(mode.into());
    app::bg(
        || net::get().get_json("/api/avatars"),
        move |app, out| {
            if app.s.borrow().editor.run != run {
                return;
            }
            let v = match out {
                Ok(v) => v,
                Err(e) => return app.fail(&e),
            };
            let groups: Vec<(String, Vec<String>)> = v
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|g| {
                            let files: Vec<String> = g["files"].as_array()?.iter().filter_map(|f| f.as_str().map(String::from)).collect();
                            Some((g["group"].as_str()?.to_string(), files))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let mut tops: Vec<(String, Vec<usize>)> = Vec::new();
            for (i, g) in groups.iter().enumerate() {
                let top = split(&g.0).0;
                match tops.iter_mut().find(|t| t.0 == top) {
                    Some(t) => t.1.push(i),
                    None => tops.push((top.to_string(), vec![i])),
                }
            }
            app.ui().set_avatar_groups(model(tops.iter().map(|t| strings(label(&t.0))).collect()));
            let (top, sub) = {
                let mut s = app.s.borrow_mut();
                // On ouvre sur l'univers de l'avatar actuel.
                let at = groups.iter().position(|g| g.1.contains(&s.editor.avatar)).unwrap_or(0);
                let top = tops.iter().position(|t| t.1.contains(&at)).unwrap_or(0);
                let sub = tops.get(top).and_then(|t| t.1.iter().position(|&i| i == at)).unwrap_or(0);
                s.editor.groups = groups;
                s.editor.tops = tops;
                (top, sub)
            };
            group(app, top);
            self::sub(app, sub);
        },
    );
}

/// Un grand dossier : ses univers, et le premier d'entre eux.
pub fn group(app: &Rc<App>, index: usize) {
    let names: Vec<SharedString> = {
        let mut s = app.s.borrow_mut();
        let Some(top) = s.editor.tops.get(index) else { return };
        let names = if top.1.len() < 2 {
            Vec::new()
        } else {
            top.1.iter().map(|&i| split(&s.editor.groups[i].0).1).map(|n| if n.is_empty() { strings("Classiques") } else { strings(label(n)) }).collect()
        };
        s.editor.top = index;
        names
    };
    app.ui().set_avatar_group(index as i32);
    app.ui().set_avatar_subs(model(names));
    sub(app, 0);
}

pub fn sub(app: &Rc<App>, index: usize) {
    {
        let mut s = app.s.borrow_mut();
        let Some(&group) = s.editor.tops.get(s.editor.top).and_then(|t| t.1.get(index)) else { return };
        s.editor.group = group;
        s.editor.shown = 0;
        s.editor.art += 1;
    }
    app.ui().set_avatar_sub(index as i32);
    app.ui().set_avatar_choices(model(vec![]));
    more(app);
}

/// Le paquet d'avatars suivant du groupe choisi.
pub fn more(app: &Rc<App>) {
    let (art, from, files, total, chosen) = {
        let mut s = app.s.borrow_mut();
        let Some(g) = s.editor.groups.get(s.editor.group) else { return };
        let from = s.editor.shown;
        let files: Vec<String> = g.1.iter().skip(from).take(BATCH).cloned().collect();
        let total = g.1.len();
        s.editor.shown = from + files.len();
        (s.editor.art, from, files, total, s.editor.avatar.clone())
    };
    let list = app.ui().get_avatar_choices();
    let mut rows: Vec<AvatarChoice> = (0..list.row_count()).filter_map(|i| list.row_data(i)).collect();
    rows.extend(files.iter().map(|f| AvatarChoice { path: strings(f), chosen: *f == chosen, ..Default::default() }));
    app.ui().set_avatar_choices(model(rows));
    app.ui().set_avatar_more(from + files.len() < total);
    for (i, file) in files.into_iter().enumerate() {
        let url = avatar_url(&file);
        img::load(url, 200, move |image| {
            app::with(|app| {
                if app.s.borrow().editor.art != art {
                    return;
                }
                let list = app.ui().get_avatar_choices();
                if let Some(mut c) = list.row_data(from + i)
                    && c.path == file.as_str()
                {
                    c.image = image;
                    c.has_image = true;
                    list.set_row_data(from + i, c);
                }
            });
        });
    }
}

pub fn pick(app: &Rc<App>, index: usize) {
    let ui = app.ui();
    let list = ui.get_avatar_choices();
    let Some(choice) = list.row_data(index) else { return };
    app.s.borrow_mut().editor.avatar = choice.path.to_string();
    for i in 0..list.row_count() {
        if let Some(mut c) = list.row_data(i)
            && c.chosen != (i == index)
        {
            c.chosen = i == index;
            list.set_row_data(i, c);
        }
    }
    if choice.has_image {
        ui.set_edit_image(choice.image);
        ui.set_edit_has_image(true);
    }
}

pub fn name_changed(app: &Rc<App>) {
    let ui = app.ui();
    ui.set_edit_initial(initial(&ui.get_edit_name()));
}

pub fn close(app: &Rc<App>) {
    app.s.borrow_mut().editor.run += 1;
    let ui = app.ui();
    ui.set_editor(SharedString::new());
    ui.set_avatar_choices(model(vec![]));
    ui.set_avatar_subs(model(vec![]));
    ui.set_avatar_groups(model(vec![]));
}

pub fn save(app: &Rc<App>) {
    let ui = app.ui();
    if ui.get_edit_busy() {
        return;
    }
    let new = ui.get_editor() == "new";
    let name = ui.get_edit_name().trim().to_string();
    let pin = ui.get_edit_pin().trim().to_string();
    if name.is_empty() {
        return app.toast("Il faut un prénom.");
    }
    if !pin.is_empty() && !(pin.len() == 4 && pin.chars().all(|c| c.is_ascii_digit())) {
        return app.toast("Le code fait 4 chiffres.");
    }
    let (me, avatar, before) = {
        let s = app.s.borrow();
        (s.me.id.clone(), s.editor.avatar.clone(), s.editor.before.clone())
    };
    let kid = ui.get_edit_kid();
    let mut body = Map::new();
    body.insert("name".into(), Value::String(name));
    if avatar != before {
        body.insert("avatar".into(), Value::String(avatar));
    }
    if new {
        body.insert("kid".into(), Value::Bool(kid));
    }
    if ui.get_edit_can_lock() && !kid {
        if !pin.is_empty() {
            body.insert("pin".into(), Value::String(pin));
        } else if ui.get_edit_unlock() {
            body.insert("pin".into(), json!(""));
        }
    }
    ui.set_edit_busy(true);
    let run = app.s.borrow().editor.run;
    app::bg(
        move || {
            let body = Value::Object(body);
            if new { net::get().post("/api/profiles", body) } else { net::get().put(&format!("/api/profiles/{me}"), body) }
        },
        move |app, out| {
            if app.s.borrow().editor.run != run {
                return;
            }
            app.ui().set_edit_busy(false);
            let v = match out {
                Ok(v) => v,
                Err(e) => return app.fail(&e),
            };
            let saved: Profile = serde_json::from_value(v).unwrap_or_default();
            close(app);
            if new {
                app.toast(&format!("Profil « {} » créé. Il est dans « Changer de profil ».", saved.name));
            } else {
                app.me_changed(saved);
                app.toast("Profil enregistré.");
            }
        },
    );
}
