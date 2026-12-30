//! Explorer : la recherche et le parcours par genre.

use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use serde_json::Value;
use slint::{Model, VecModel};

use crate::app::{self, App, card, model, strings};
use crate::model::Item;
use crate::net::Error;
use crate::{Tile, home, tmdb};

/// (nom, genre côté films, genre côté séries, couleur)
const GENRES: [(&str, &str, &str, u32); 10] = [
    ("Action", "28", "10759", 0xf5b942),
    ("Comédies", "35", "35", 0xff9f6b),
    ("Drames", "18", "18", 0x8c99ff),
    ("Science-fiction", "878", "10765", 0x7fb8ff),
    ("Horreur", "27", "9648", 0xd96f8c),
    ("Thrillers", "53", "80", 0xb78cff),
    ("Animation", "16", "16", 0xffd27a),
    ("En famille", "10751", "10751", 0xa9b4ff),
    ("Romance", "10749", "", 0xe59ac6),
    ("Documentaires", "99", "99", 0xc9b48a),
];

/// Les genres proposés : un profil enfant n'a ni l'horreur, ni les thrillers, ni la romance.
fn offered(kid: bool) -> Vec<usize> {
    (0..GENRES.len()).filter(|&i| !kid || !["27", "53", "10749"].contains(&GENRES[i].1)).collect()
}

#[derive(Default)]
pub struct State {
    pub run: u64,
    pub items: Vec<Item>,
    seen: HashSet<String>,
    page: u32,
    done: bool,
    loading: bool,
    ready: bool,
}

pub fn shown(app: &Rc<App>) {
    crate::hub::explore(app);
    if app.s.borrow().search.ready {
        return;
    }
    app.s.borrow_mut().search.ready = true;
    let offered = offered(app.s.borrow().me.kid);
    let tiles = offered
        .iter()
        .map(|&i| Tile { id: i as i32, name: GENRES[i].0.into(), tint: slint::Color::from_argb_encoded(0xff00_0000 | GENRES[i].3), ..Default::default() })
        .collect();
    app.ui().set_genres(model(tiles));
    let mut chips = vec![strings("Tous les genres")];
    chips.extend(offered.iter().map(|&i| strings(GENRES[i].0)));
    app.ui().set_genre_chips(model(chips));
    decorate(app);
    if app.ui().get_query().is_empty() && app.ui().get_genre() < 0 {
        start(app);
    }
}

/// Une affiche différente dans chaque tuile de genre.
fn decorate(app: &Rc<App>) {
    let kid = app.s.borrow().me.kid;
    app::bg(
        move || {
            let lists: Vec<Vec<Item>> = std::thread::scope(|scope| {
                let jobs: Vec<_> = GENRES
                    .iter()
                    .map(|g| {
                        scope.spawn(move || {
                            let params = [("sort_by", "popularity.desc"), ("vote_count.gte", "300"), ("with_genres", g.1)];
                            home::allowed(tmdb::list("/discover/movie", &params, "movie").unwrap_or_default(), kid, &[])
                        })
                    })
                    .collect();
                jobs.into_iter().map(|j| j.join().unwrap_or_default()).collect()
            });
            let mut used = HashSet::new();
            lists.iter().map(|list| list.iter().find(|x| x.poster.is_some() && used.insert(x.id)).and_then(|x| x.poster.clone())).collect::<Vec<_>>()
        },
        |_app, posters| {
            for (i, poster) in posters.into_iter().enumerate() {
                let Some(poster) = poster else { continue };
                crate::img::load(tmdb::image(&poster, "w185"), 185, move |image| {
                    app::with(|app| {
                        let tiles = app.ui().get_genres();
                        // Les tuiles d'un profil enfant n'ont pas tous les genres : on retrouve la bonne.
                        if let Some(row) = (0..tiles.row_count()).find(|&row| tiles.row_data(row).is_some_and(|t| t.id == i as i32))
                            && let Some(mut tile) = tiles.row_data(row)
                        {
                            tile.art = image;
                            tile.has_art = true;
                            tiles.set_row_data(row, tile);
                        }
                    });
                });
            }
        },
    );
}

pub fn clear(app: &Rc<App>) {
    app.ui().set_query(Default::default());
    app.ui().set_genre(-1);
    start(app);
}

pub fn edited(app: &Rc<App>, _text: String) {
    // On attend que la frappe se calme.
    let run = {
        let mut s = app.s.borrow_mut();
        s.search.run += 1;
        s.search.run
    };
    if !app.ui().get_query().is_empty() {
        app.ui().set_genre(-1);
    }
    slint::Timer::single_shot(Duration::from_millis(320), move || {
        app::with(|app| {
            if app.s.borrow().search.run == run {
                start(app);
            }
        });
    });
}

pub fn kind(app: &Rc<App>, kind: i32) {
    app.ui().set_kind(kind);
    start(app);
}

pub fn genre(app: &Rc<App>, id: i32) {
    let position = offered(app.s.borrow().me.kid).iter().position(|&i| i as i32 == id);
    let ui = app.ui();
    ui.set_genre(id);
    ui.set_genre_chip(position.map_or(0, |p| p as i32 + 1));
    ui.set_search_sort(0);
    ui.set_query(Default::default());
    start(app);
}

/// Une pastille de la rangée des genres ; la première ramène à tous les genres.
pub fn genre_chip(app: &Rc<App>, chip: usize) {
    let offered = offered(app.s.borrow().me.kid);
    match chip.checked_sub(1).and_then(|i| offered.get(i)) {
        Some(&id) => genre(app, id as i32),
        None => clear(app),
    }
}

pub fn sort(app: &Rc<App>, sort: i32) {
    app.ui().set_search_sort(sort.clamp(0, 2));
    start(app);
}

fn start(app: &Rc<App>) {
    {
        let mut s = app.s.borrow_mut();
        s.search.run += 1;
        s.search.items.clear();
        s.search.seen.clear();
        s.search.page = 0;
        s.search.done = false;
        s.search.loading = false;
    }
    let ui = app.ui();
    ui.set_results(model(vec![]));
    ui.set_search_nonce(ui.get_search_nonce() + 1);
    let query = ui.get_query().trim().to_string();
    let genre = ui.get_genre();
    ui.set_results_title(strings(if !query.is_empty() {
        String::new()
    } else if genre >= 0 {
        GENRES[genre as usize].0.to_string()
    } else {
        "Les plus regardés".to_string()
    }));
    more(app);
}

fn page(query: &str, kind: i32, genre: i32, sort: i32, kid: bool, page: u32) -> Result<(Vec<Item>, bool), Error> {
    let number = page.to_string();
    let p = ("page", number.as_str());
    let finished = |v: &Value| v["total_pages"].as_u64().unwrap_or(1) <= page as u64;
    // Anime : l'animation japonaise, films et séries mêlés.
    let anime = |x: &Item| x.genres.contains(&16) && (x.lang == "ja" || x.lang.is_empty());
    if !query.is_empty() {
        let (path, fallback) = match kind {
            1 => ("/search/movie", "movie"),
            2 => ("/search/tv", "tv"),
            _ => ("/search/multi", "movie"),
        };
        let v = tmdb::get(path, &[("query", query), p])?;
        let mut items = tmdb::items(&v["results"], fallback);
        // Un acteur cherché : ses titres les plus connus.
        if let Some(results) = v["results"].as_array() {
            for person in results.iter().filter(|r| r["media_type"] == "person").take(2) {
                items.extend(tmdb::items(&person["known_for"], "movie"));
            }
        }
        if kind == 3 {
            items.retain(anime);
        }
        return Ok((items, finished(&v)));
    }
    let mut items = Vec::new();
    let mut done = true;
    for (wanted, name) in [(1, "movie"), (2, "tv")] {
        if kind != 0 && kind != 3 && kind != wanted {
            continue;
        }
        let v = if kind == 3 {
            let g = if genre < 0 { "" } else if name == "movie" { GENRES[genre as usize].1 } else { GENRES[genre as usize].2 };
            if genre >= 0 && g.is_empty() {
                continue;
            }
            let wanted = if g.is_empty() || g == "16" { "16".to_string() } else { format!("16,{g}") };
            let (by, votes) = match sort {
                1 => ("vote_average.desc", "300"),
                2 if name == "tv" => ("first_air_date.desc", "30"),
                2 => ("primary_release_date.desc", "30"),
                _ => ("popularity.desc", "40"),
            };
            tmdb::get(&format!("/discover/{name}"), &[("with_genres", wanted.as_str()), ("with_original_language", "ja"), ("sort_by", by), ("vote_count.gte", votes), p])?
        } else if genre >= 0 {
            let g = if name == "movie" { GENRES[genre as usize].1 } else { GENRES[genre as usize].2 };
            if g.is_empty() {
                continue;
            }
            // Profil enfant : on ne demande que ce qui est aussi « en famille », sinon les pages arrivent vides.
            let family = format!("{g},10751");
            let wanted = if kid && g != "10751" && g != "16" { family.as_str() } else { g };
            let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
            let mut params = vec![("with_genres", wanted), p];
            match sort {
                1 => params.extend([("sort_by", "vote_average.desc"), ("vote_count.gte", "600")]),
                2 if name == "tv" => params.extend([("sort_by", "first_air_date.desc"), ("first_air_date.lte", today.as_str()), ("vote_count.gte", "60")]),
                2 => params.extend([("sort_by", "primary_release_date.desc"), ("primary_release_date.lte", today.as_str()), ("vote_count.gte", "60")]),
                _ => params.extend([("sort_by", "popularity.desc"), ("vote_count.gte", if kid { "40" } else { "150" })]),
            }
            if name == "tv" {
                params.push(("without_genres", "10763,10764,10766,10767"));
            }
            tmdb::get(&format!("/discover/{name}"), &params)?
        } else {
            tmdb::get(&format!("/trending/{name}/week"), &[p])?
        };
        done = done && finished(&v);
        items.push(tmdb::items(&v["results"], name));
    }
    // Films et séries en alternance.
    let longest = items.iter().map(Vec::len).max().unwrap_or(0);
    let mixed = (0..longest).flat_map(|i| items.iter().filter_map(move |list| list.get(i).cloned())).collect();
    Ok((mixed, done))
}

pub fn more(app: &Rc<App>) {
    let (run, number) = {
        let mut s = app.s.borrow_mut();
        if s.search.loading || s.search.done || s.search.page >= 12 {
            return;
        }
        s.search.loading = true;
        (s.search.run, s.search.page + 1)
    };
    let ui = app.ui();
    ui.set_searching(true);
    let query = ui.get_query().trim().to_string();
    let (kind, genre, sort) = (ui.get_kind(), ui.get_genre(), ui.get_search_sort());
    let kid = app.s.borrow().me.kid;
    app::bg(
        move || page(&query, kind, genre, sort, kid, number),
        move |app, out| {
            if app.s.borrow().search.run != run {
                return;
            }
            app.ui().set_searching(false);
            app.s.borrow_mut().search.loading = false;
            let (found, done) = match out {
                Ok(x) => x,
                Err(e) => return app.fail(&e),
            };
            let kid = app.s.borrow().me.kid;
            let fresh: Vec<Item> = {
                let mut s = app.s.borrow_mut();
                s.search.page = number;
                s.search.done = done;
                let fresh: Vec<Item> = home::allowed(found, kid, &[]).into_iter().filter(|x| x.poster.is_some() && s.search.seen.insert(x.key())).collect();
                s.search.items.extend(fresh.iter().cloned());
                fresh
            };
            let results = app.ui().get_results();
            let Some(list) = results.as_any().downcast_ref::<VecModel<crate::Card>>() else { return };
            let start = list.row_count();
            list.extend(fresh.iter().map(card));
            for (i, item) in fresh.iter().enumerate() {
                let Some(path) = item.poster.clone() else { continue };
                app::load_card(tmdb::image(&path, "w342"), 342, strings(item.key()), start + i, |ui| Some(ui.get_results()));
            }
        },
    );
}
