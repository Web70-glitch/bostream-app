//! L'accueil : les mêmes rangées que le site, les affiches chargées au fil du défilement.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use serde_json::{Value, json};
use slint::{Model, VecModel};

use crate::app::{self, App, card, model, strings};
use crate::model::{Item, LibEntry, UserData};
use crate::net::{self, Error};
use crate::{Hero, Orb, Row, tmdb, title};

const ROW_HEIGHT: f32 = 236.0;

#[derive(Clone, Default)]
pub struct Shelf {
    pub id: String,
    pub title: String,
    pub items: Vec<Item>,
    pub ranked: bool,
    pub wide: bool,
    pub loaded: usize,
}

#[derive(Default)]
pub struct State {
    pub shelves: Vec<Shelf>,
    pub others: Vec<Shelf>,
    pub heroes: Vec<Item>,
    pub run: u64,
    first: usize,
    last: usize,
    /// Bulle de genre choisie (0 : toutes) et tri de la grille.
    genre: usize,
    sort: usize,
    grid: Grid,
}

#[derive(Default)]
struct Grid {
    run: u64,
    page: u32,
    done: bool,
    loading: bool,
    seen: HashSet<String>,
}

/// Les bulles de l'accueil : identifiant TMDB du genre (« anime » : séries d'animation japonaises).
const BUBBLES: [(&str, &str); 13] = [
    ("28", "Action"), ("anime", "Anime"), ("35", "Comédies"), ("53", "Thrillers"), ("878", "Science-fiction"), ("27", "Horreur"), ("10749", "Romance"),
    ("16", "Animation"), ("18", "Drames"), ("80", "Crime"), ("14", "Fantastique"), ("99", "Documentaires"), ("10751", "En famille"),
];
const NOISE: &str = "10763,10764,10766,10767";

/// Un profil enfant n'a ni l'horreur, ni le policier, ni la romance, ni les animes.
fn genres(kid: bool) -> Vec<(&'static str, &'static str)> {
    BUBBLES.iter().filter(|g| !kid || ["28", "35", "878", "16", "14", "10751"].contains(&g.0)).copied().collect()
}

/// La date d'il y a `days` jours, au format de TMDB.
fn ago(days: i64) -> String {
    (chrono::Utc::now() - chrono::Duration::days(days)).format("%Y-%m-%d").to_string()
}

pub fn genre_name(id: u64) -> &'static str {
    match id {
        28 => "Action",
        12 => "Aventure",
        16 => "Animation",
        35 => "Comédie",
        80 => "Crime",
        99 => "Documentaire",
        18 => "Drame",
        10751 => "En famille",
        14 => "Fantastique",
        36 => "Histoire",
        27 => "Horreur",
        10402 => "Musique",
        9648 => "Mystère",
        10749 => "Romance",
        878 => "Science-fiction",
        53 => "Thriller",
        10752 => "Guerre",
        37 => "Western",
        10759 => "Action et aventure",
        10762 => "Jeunesse",
        10765 => "SF et fantastique",
        10768 => "Guerre et politique",
        _ => "",
    }
}

/// Ce que ce profil a le droit (et envie) de voir.
pub fn allowed(items: Vec<Item>, kid: bool, never: &[u64]) -> Vec<Item> {
    items.into_iter().filter(|x| (!kid || x.for_kids()) && !x.genres.iter().any(|g| never.contains(g))).collect()
}

struct Loaded {
    data: UserData,
    library: HashMap<String, LibEntry>,
    reco: Value,
    lists: Vec<(&'static str, &'static str, bool, Vec<Item>)>,
    trending: Vec<Item>,
    error: Option<Error>,
}

fn fetch_library() -> HashMap<String, LibEntry> {
    net::get()
        .get_json("/api/library")
        .ok()
        .and_then(|v| serde_json::from_value::<Vec<LibEntry>>(v).ok())
        .map(|list| list.into_iter().map(|e| (e.key.clone(), e)).collect())
        .unwrap_or_default()
}

fn fetch_data() -> Result<UserData, Error> {
    net::get().get_json("/api/data").map(|v| serde_json::from_value(v).unwrap_or_default())
}

fn discover(kind: &'static str, genre: &'static str, extra: &[(&'static str, &'static str)]) -> Result<Vec<Item>, Error> {
    let mut params = vec![("sort_by", "popularity.desc"), ("vote_count.gte", "150")];
    if !genre.is_empty() {
        params.push(("with_genres", genre));
    }
    if kind == "tv" {
        params.push(("without_genres", "10763,10764,10766,10767"));
    }
    for (k, v) in extra {
        params.retain(|(name, _)| name != k);
        params.push((k, v));
    }
    tmdb::list(&format!("/discover/{kind}"), &params, kind)
}

fn gather() -> Loaded {
    type Source = (&'static str, &'static str, bool, fn() -> Result<Vec<Item>, Error>);
    let sources: [Source; 13] = [
        ("day", "Tendances du jour", false, || tmdb::list("/trending/all/day", &[], "movie")),
        ("top-films", "Top 10 des films aujourd’hui", true, || tmdb::list("/trending/movie/day", &[], "movie")),
        ("series", "Les séries dont on parle", false, || discover("tv", "", &[("vote_count.gte", "300")])),
        ("top-series", "Top 10 des séries aujourd’hui", true, || tmdb::list("/trending/tv/day", &[], "tv")),
        ("salles", "En salles en ce moment", false, || tmdb::list("/movie/now_playing", &[], "movie")),
        ("acclames", "Acclamés par la critique", false, || discover("movie", "", &[("sort_by", "vote_average.desc"), ("vote_count.gte", "4000")])),
        ("action", "Action", false, || discover("movie", "28", &[])),
        ("comedies", "Comédies", false, || discover("movie", "35", &[])),
        ("frissons", "Pour frissonner", false, || discover("movie", "27|53", &[("vote_average.gte", "6")])),
        ("sf", "Séries de science-fiction", false, || discover("tv", "10765", &[])),
        ("anime", "Animation japonaise", false, || discover("tv", "16", &[("with_original_language", "ja"), ("vote_count.gte", "80")])),
        ("docs", "Documentaires", false, || discover("movie", "99", &[])),
        ("famille", "En famille", false, || discover("movie", "10751", &[])),
    ];
    std::thread::scope(|scope| {
        let data = scope.spawn(fetch_data);
        let library = scope.spawn(fetch_library);
        let reco = scope.spawn(|| net::get().get_json("/api/reco").unwrap_or(Value::Null));
        let trending = scope.spawn(|| tmdb::list("/trending/all/week", &[], "movie"));
        let lists: Vec<_> = sources.iter().map(|&(id, title, ranked, source)| (id, title, ranked, scope.spawn(source))).collect();
        let mut error = None;
        let data = data.join().unwrap_or_else(|_| Ok(UserData::default())).unwrap_or_else(|e| {
            error = Some(e);
            UserData::default()
        });
        let trending = trending.join().ok().and_then(|r| r.map_err(|e| error = Some(e)).ok()).unwrap_or_default();
        Loaded {
            data,
            library: library.join().unwrap_or_default(),
            reco: reco.join().unwrap_or(Value::Null),
            lists: lists.into_iter().map(|(id, title, ranked, job)| (id, title, ranked, job.join().ok().and_then(Result::ok).unwrap_or_default())).collect(),
            trending,
            error,
        }
    })
}

pub fn load(app: &Rc<App>) {
    let run = {
        let mut s = app.s.borrow_mut();
        s.home.run += 1;
        s.home.genre = 0;
        s.home.run
    };
    let ui = app.ui();
    ui.set_orb(0);
    ui.set_orbs(model(vec![]));
    ui.set_home_loading(true);
    ui.set_home_error(Default::default());
    ui.set_rows(model(vec![]));
    ui.set_heroes(model(vec![]));
    ui.set_hero_index(0);
    app::bg(gather, move |app, loaded| {
        if app.s.borrow().home.run != run {
            return;
        }
        app.ui().set_home_loading(false);
        if matches!(loaded.error, Some(Error::Auth)) {
            return app.show_login("Ta session a expiré, reconnecte-toi.");
        }
        if let Some(e) = &loaded.error
            && loaded.trending.is_empty()
        {
            app.ui().set_home_error(strings(e.to_string()));
        }
        build(app, loaded);
    });
}

fn never(app: &Rc<App>) -> Vec<u64> {
    app.s.borrow().me.prefs["never"].as_array().map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default()
}

fn build(app: &Rc<App>, loaded: Loaded) {
    let kid = app.s.borrow().me.kid;
    let never = never(app);
    let mut others = Vec::new();
    if let Some(rows) = loaded.reco["rows"].as_array() {
        for r in rows {
            let items: Vec<Item> = serde_json::from_value(r["items"].clone()).unwrap_or_default();
            others.push(Shelf {
                id: r["id"].as_str().unwrap_or("reco").into(),
                title: r["title"].as_str().unwrap_or("Pour toi").into(),
                items: allowed(items, kid, &never),
                ..Default::default()
            });
        }
    }
    for (id, title, ranked, mut items) in loaded.lists {
        items = allowed(items, kid, &never);
        if ranked {
            items.truncate(10);
        }
        others.push(Shelf { id: id.into(), title: title.into(), items, ranked, ..Default::default() });
    }
    others.retain(|x| x.items.len() >= 4);

    // La grande affiche : un tirage parmi ce qui est en vogue, différent à chaque ouverture.
    let mut seen = HashSet::new();
    let mut pool: Vec<Item> = allowed(loaded.trending, kid, &never)
        .into_iter()
        .chain(others.iter().filter(|x| ["day", "top-films", "top-series", "salles"].contains(&x.id.as_str())).flat_map(|x| x.items.iter().cloned()))
        .filter(|x| x.poster.is_some() && seen.insert(x.key()))
        .collect();
    shuffle(&mut pool);
    // Ce qu'on peut lire tout de suite a une place réservée, sans occuper tout le carrousel.
    let mut heroes: Vec<Item> = pool.iter().filter(|x| loaded.library.contains_key(&x.key())).take(3).cloned().collect();
    heroes.extend(pool.into_iter().filter(|x| !loaded.library.contains_key(&x.key())).take(7 - heroes.len()));
    shuffle(&mut heroes);
    {
        let mut s = app.s.borrow_mut();
        s.data = loaded.data;
        s.library = loaded.library;
    }
    app::index_badges(app);
    {
        let mut s = app.s.borrow_mut();
        s.home.others = others;
        s.home.heroes = heroes;
        s.home.first = 0;
        s.home.last = 3;
    }
    paint_hero(app);
    paint(app);
    orbs(app);
    app.arrive();
}

/// Mélange sur place (Fisher-Yates), graine prise à l'horloge.
fn shuffle<T>(list: &mut [T]) {
    let mut seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1;
    for i in (1..list.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        list.swap(i, (seed % (i as u64 + 1)) as usize);
    }
}

/// Les bulles : « Tout » puis les genres, chacun illustré par un de ses titres.
fn orbs(app: &Rc<App>) {
    let pictures: Vec<(&'static str, Option<String>)> = {
        let s = app.s.borrow();
        let mut used = HashSet::new();
        genres(s.me.kid)
            .iter()
            .map(|&(id, name)| {
                let fits = |x: &Item| match id.parse::<u64>() {
                    Ok(g) => x.genres.contains(&g),
                    Err(_) => x.genres.contains(&16) && x.lang == "ja",
                };
                let art = s.home.others.iter().flat_map(|x| x.items.iter()).find(|x| x.backdrop.is_some() && fits(x) && used.insert(x.id)).and_then(|x| x.backdrop.clone());
                (name, art)
            })
            .collect()
    };
    let mut rows = vec![Orb { name: "Tout".into(), ..Default::default() }];
    rows.extend(pictures.iter().map(|p| Orb { name: strings(p.0), ..Default::default() }));
    app.ui().set_orbs(model(rows));
    for (i, (name, art)) in pictures.into_iter().enumerate() {
        let Some(art) = art else { continue };
        crate::img::load(tmdb::image(&art, "w300"), 200, move |image| {
            app::with(|app| {
                let list = app.ui().get_orbs();
                if let Some(mut o) = list.row_data(i + 1)
                    && o.name == name
                {
                    o.image = image;
                    o.has_image = true;
                    list.set_row_data(i + 1, o);
                }
            });
        });
    }
}

/// Une bulle choisie : la grille du genre ; « Tout » : les rangées.
pub fn pick_orb(app: &Rc<App>, orb: usize) {
    let kid = app.s.borrow().me.kid;
    if orb > genres(kid).len() {
        return;
    }
    {
        let mut s = app.s.borrow_mut();
        s.home.genre = orb;
        s.home.sort = 0;
    }
    app.ui().set_orb(orb as i32);
    app.ui().set_sort(0);
    restart_grid(app);
}

pub fn pick_sort(app: &Rc<App>, sort: usize) {
    app.s.borrow_mut().home.sort = sort.min(2);
    app.ui().set_sort(sort.min(2) as i32);
    restart_grid(app);
}

fn restart_grid(app: &Rc<App>) {
    let (genre, kid) = {
        let mut s = app.s.borrow_mut();
        let run = s.home.grid.run + 1;
        s.home.grid = Grid { run, ..Default::default() };
        (s.home.genre, s.me.kid)
    };
    app.ui().set_grid(model(vec![]));
    let Some((_, name)) = genre.checked_sub(1).and_then(|i| genres(kid).get(i).copied()) else { return };
    app.ui().set_grid_title(name.into());
    more(app);
}

/// La page suivante de la grille du genre.
pub fn more(app: &Rc<App>) {
    let (run, page, genre, sort) = {
        let mut s = app.s.borrow_mut();
        if s.home.genre == 0 || s.home.grid.loading || s.home.grid.done || s.home.grid.page >= 12 {
            return;
        }
        s.home.grid.loading = true;
        (s.home.grid.run, s.home.grid.page + 1, s.home.genre, s.home.sort)
    };
    let kid = app.s.borrow().me.kid;
    let Some(&(id, _)) = genres(kid).get(genre - 1) else { return };
    let anime = id == "anime";
    let id = if anime { "16" } else { id };
    let kind: &'static str = if anime { "tv" } else { "movie" };
    app.ui().set_grid_busy(true);
    app::bg(
        move || {
            // Profil enfant : on ne demande que du « tout public en famille », sinon les pages arrivent vides.
            let wanted = if kid && id != "10751" && id != "16" { format!("{id},10751") } else { id.to_string() };
            let mut params = vec![("with_genres", wanted), ("page", page.to_string())];
            if anime {
                params.push(("with_original_language", "ja".to_string()));
            }
            match sort {
                1 => params.extend([("sort_by", "vote_average.desc".to_string()), ("vote_count.gte", "600".to_string())]),
                2 => {
                    let (by, until) = if kind == "tv" { ("first_air_date.desc", "first_air_date.lte") } else { ("primary_release_date.desc", "primary_release_date.lte") };
                    params.extend([("sort_by", by.to_string()), (until, ago(0)), ("vote_count.gte", "60".to_string())]);
                }
                _ => params.extend([("sort_by", "popularity.desc".to_string()), ("vote_count.gte", "40".to_string())]),
            }
            if kind == "tv" {
                params.push(("without_genres", NOISE.to_string()));
            }
            let params: Vec<(&str, &str)> = params.iter().map(|(k, v)| (*k, v.as_str())).collect();
            tmdb::get(&format!("/discover/{kind}"), &params)
        },
        move |app, out| {
            if app.s.borrow().home.grid.run != run {
                return;
            }
            app.ui().set_grid_busy(false);
            app.s.borrow_mut().home.grid.loading = false;
            let v = match out {
                Ok(v) => v,
                Err(e) => return app.fail(&e),
            };
            let kid = app.s.borrow().me.kid;
            let never = never(app);
            let fresh: Vec<Item> = {
                let found = allowed(tmdb::items(&v["results"], kind), kid, &never);
                let mut s = app.s.borrow_mut();
                s.home.grid.page = page;
                s.home.grid.done = v["total_pages"].as_u64().unwrap_or(1) <= page as u64;
                found.into_iter().filter(|x| x.poster.is_some() && s.home.grid.seen.insert(x.key())).collect()
            };
            let grid = app.ui().get_grid();
            let Some(list) = grid.as_any().downcast_ref::<VecModel<crate::Card>>() else { return };
            let start = list.row_count();
            list.extend(fresh.iter().map(card));
            for (i, item) in fresh.iter().enumerate() {
                if let Some(path) = &item.poster {
                    app::load_card(tmdb::image(path, "w342"), 342, strings(item.key()), start + i, |ui| Some(ui.get_grid()));
                }
            }
            // Un filtre (profil enfant) a pu vider la page : on continue.
            if list.row_count() < 9 {
                more(app);
            }
        },
    );
}

pub fn paint_hero(app: &Rc<App>) {
    let slides: Vec<(Item, bool, bool)> = {
        let s = app.s.borrow();
        s.home.heroes.iter().map(|item| (item.clone(), s.library.contains_key(&item.key()), s.data.listed(&item.key()))).collect()
    };
    let ui = app.ui();
    let old = ui.get_heroes();
    let same = old.row_count() == slides.len() && slides.iter().enumerate().all(|(i, x)| old.row_data(i).is_some_and(|h| h.key == x.0.key().as_str()));
    let rows: Vec<Hero> = slides
        .iter()
        .enumerate()
        .map(|(i, (hero, playable, listed))| {
            let mut meta = vec![if hero.kind == "tv" { "Série".to_string() } else { "Film".to_string() }];
            if !hero.year.is_empty() {
                meta.push(hero.year.clone());
            }
            meta.extend(hero.genres.iter().map(|&g| genre_name(g)).filter(|n| !n.is_empty()).take(2).map(String::from));
            let kept = if same { old.row_data(i).unwrap_or_default() } else { Hero::default() };
            Hero {
                key: strings(&hero.key()),
                title: strings(&hero.title),
                overview: strings(&hero.overview),
                meta: strings(meta.join("  ·  ")),
                in_list: *listed,
                playable: *playable,
                ..kept
            }
        })
        .collect();
    if same {
        for (i, row) in rows.into_iter().enumerate() {
            old.set_row_data(i, row);
        }
    } else {
        ui.set_heroes(model(rows));
        ui.set_hero_index(0);
    }
    for (i, (item, ..)) in slides.into_iter().enumerate() {
        if !ui.get_heroes().row_data(i).is_some_and(|h| h.has_image) {
            hero_art(app, i, item);
        }
    }
}

/// L'affiche du carrousel qu'on a sous les yeux.
fn shown(app: &Rc<App>) -> Option<Item> {
    let at = app.ui().get_hero_index().max(0) as usize;
    app.s.borrow().home.heroes.get(at).cloned()
}

/// Habille la grande affiche : une version sans texte et le logo du titre, quand TMDB les a.
fn hero_art(app: &Rc<App>, at: usize, hero: Item) {
    let key = hero.key();
    let (kind, id) = (hero.kind.clone(), hero.id);
    let fallback = hero.poster.or(hero.backdrop);
    let _ = app;
    app::bg(
        move || tmdb::get(&format!("/{kind}/{id}/images"), &[("include_image_language", "fr,en,null")]).ok(),
        move |_app, images| {
            let best = |list: &Value, wanted: &dyn Fn(Option<&str>, &str) -> i32| -> Option<String> {
                list.as_array()?
                    .iter()
                    .filter_map(|x| {
                        let path = x["file_path"].as_str()?;
                        let rank = wanted(x["iso_639_1"].as_str(), path);
                        (rank > 0).then(|| (rank, (x["vote_average"].as_f64().unwrap_or(0.0) * 100.0) as i64, path.to_string()))
                    })
                    .max()
                    .map(|x| x.2)
            };
            let images = images.unwrap_or_default();
            let clean = best(&images["posters"], &|lang, _| if lang.is_none() { 1 } else { 0 });
            let logo = clean.as_ref().and_then(|_| {
                best(&images["logos"], &|lang, path| match lang {
                    _ if !path.ends_with(".png") => 0,
                    Some("fr") => 2,
                    Some("en") => 1,
                    _ => 0,
                })
            });
            let Some(poster) = clean.or(fallback) else { return };
            let wanted = key.clone();
            crate::img::load(tmdb::image(&poster, "w780"), 780, move |image| {
                app::with(|app| {
                    let list = app.ui().get_heroes();
                    if let Some(mut h) = list.row_data(at)
                        && h.key == wanted.as_str()
                    {
                        h.image = image;
                        h.has_image = true;
                        list.set_row_data(at, h);
                    }
                });
            });
            if let Some(logo) = logo {
                crate::img::load(tmdb::image(&logo, "w500"), 640, move |image| {
                    app::with(|app| {
                        let list = app.ui().get_heroes();
                        if let Some(mut h) = list.row_data(at)
                            && h.key == key.as_str()
                        {
                            h.logo = image;
                            h.has_logo = true;
                            list.set_row_data(at, h);
                        }
                    });
                });
            }
        },
    );
}

/// Recompose les rangées : « Continuer » et « Ma liste » d'abord, puis le reste.
pub fn paint(app: &Rc<App>) {
    let shelves = {
        let mut s = app.s.borrow_mut();
        let mut shelves = Vec::new();
        let resume: Vec<Item> = s.data.resume().iter().map(|p| p.item.clone()).filter(|x| x.id > 0).collect();
        if !resume.is_empty() {
            shelves.push(Shelf { id: "resume".into(), title: format!("Continuer à regarder avec {}", s.me.name), items: resume, wide: true, ..Default::default() });
        }
        let listed: Vec<Item> = s.data.list.iter().take(30).cloned().collect();
        if !listed.is_empty() {
            shelves.push(Shelf { id: "liste".into(), title: "Ma liste".into(), items: listed, ..Default::default() });
        }
        shelves.extend(s.home.others.iter().cloned());
        s.home.shelves = shelves.clone();
        shelves
    };
    let rows: Vec<Row> = shelves
        .iter()
        .map(|shelf| {
            let cards = shelf.items.iter().map(|x| {
                let mut c = card(x);
                if shelf.wide {
                    let s = app.s.borrow();
                    if let Some(p) = s.data.progress.get(&x.key()) {
                        c.progress = if p.d > 0.0 { (p.t / p.d) as f32 } else { 0.0 };
                        c.sub = match (p.season, p.episode) {
                            (Some(se), Some(ep)) => strings(format!("Saison {se} · épisode {ep}")),
                            _ if p.d > 0.0 => strings(format!("Il reste {} min", (((p.d - p.t) / 60.0).round() as i64).max(1))),
                            _ => c.sub,
                        };
                    }
                }
                c
            });
            Row {
                id: strings(&shelf.id),
                title: strings(&shelf.title),
                cards: model(cards.collect()),
                ranked: shelf.ranked,
                wide: shelf.wide,
                caption: shelf.wide,
            }
        })
        .collect();
    app.ui().set_rows(model(rows));
    let (first, last) = {
        let s = app.s.borrow();
        (s.home.first, s.home.last)
    };
    for r in first..=last {
        load_row(app, r, 6);
    }
}

fn load_row(app: &Rc<App>, r: usize, upto: usize) {
    let wanted: Vec<(usize, String, u32, String)> = {
        let mut s = app.s.borrow_mut();
        let Some(shelf) = s.home.shelves.get_mut(r) else { return };
        let upto = upto.min(shelf.items.len());
        let from = shelf.loaded;
        if upto <= from {
            return;
        }
        shelf.loaded = upto;
        let wide = shelf.wide;
        (from..upto)
            .filter_map(|i| {
                let x = &shelf.items[i];
                let (path, size, max) = if wide {
                    (x.backdrop.clone().or_else(|| x.poster.clone())?, "w780", 660)
                } else {
                    (x.poster.clone()?, "w342", 342)
                };
                Some((i, tmdb::image(&path, size), max, x.key()))
            })
            .collect()
    };
    for (i, url, max, key) in wanted {
        app::load_card(url, max, strings(key), i, move |ui| ui.get_rows().row_data(r).map(|row| row.cards));
    }
}

/// Libère les affiches des rangées loin de l'écran.
fn drop_row(app: &Rc<App>, r: usize) {
    {
        let mut s = app.s.borrow_mut();
        match s.home.shelves.get_mut(r) {
            Some(shelf) if shelf.loaded > 0 => shelf.loaded = 0,
            _ => return,
        }
    }
    if let Some(row) = app.ui().get_rows().row_data(r) {
        for i in 0..row.cards.row_count() {
            if let Some(mut c) = row.cards.row_data(i)
                && c.has_image
            {
                c.image = Default::default();
                c.has_image = false;
                row.cards.set_row_data(i, c);
            }
        }
    }
}

pub fn scrolled(app: &Rc<App>, y: f32, height: f32) {
    let first = (((y - height * 0.7) / ROW_HEIGHT).floor().max(0.0)) as usize;
    let last = first + (height / ROW_HEIGHT).ceil() as usize + 1;
    let (count, before) = {
        let mut s = app.s.borrow_mut();
        let before = (s.home.first, s.home.last);
        s.home.first = first;
        s.home.last = last;
        (s.home.shelves.len(), before)
    };
    if before == (first, last) {
        return;
    }
    for r in first..=last.min(count.saturating_sub(1)) {
        load_row(app, r, 6);
    }
    for r in 0..count {
        if r + 4 < first || r > last + 4 {
            drop_row(app, r);
        }
    }
}

pub fn slid(app: &Rc<App>, row: usize, x: f32) {
    let step = if app.s.borrow().home.shelves.get(row).is_some_and(|s| s.wide) { 226.0 } else { 122.0 };
    load_row(app, row, (x / step).max(0.0) as usize + 7);
}

pub fn hero_play(app: &Rc<App>) {
    let Some(hero) = shown(app) else { return };
    if app.s.borrow().library.contains_key(&hero.key()) {
        title::play_item(app, hero);
    } else {
        title::open(app, hero.key());
    }
}

pub fn hero_list(app: &Rc<App>) {
    let Some(item) = shown(app) else { return };
    set_listed(app, item);
}

/// Ajoute ou retire de « Ma liste », partout où ça se voit.
pub fn set_listed(app: &Rc<App>, item: Item) {
    let on = {
        let mut s = app.s.borrow_mut();
        let key = item.key();
        let on = !s.data.listed(&key);
        s.data.list.retain(|x| x.key() != key);
        if on {
            s.data.list.insert(0, item.clone());
        }
        on
    };
    paint(app);
    paint_hero(app);
    title::paint_flags(app);
    app.toast(if on { "Ajouté à ta liste" } else { "Retiré de ta liste" });
    app::bg(
        move || net::get().post("/api/data/list", json!({ "item": item, "on": on })),
        |app, out| {
            if let Err(e) = out {
                app.fail(&e);
            }
        },
    );
}

/// Au retour du lecteur : la progression a changé.
pub fn refresh_data(_app: &Rc<App>) {
    app::bg(
        || (fetch_data(), fetch_library()),
        |app, (data, library)| {
            match data {
                Ok(d) => app.s.borrow_mut().data = d,
                Err(Error::Auth) => return app.show_login("Ta session a expiré, reconnecte-toi."),
                Err(_) => return,
            }
            if !library.is_empty() {
                app.s.borrow_mut().library = library;
                app::index_badges(app);
            }
            for s in app.s.borrow_mut().home.shelves.iter_mut() {
                s.loaded = 0;
            }
            paint(app);
            paint_hero(app);
            title::refresh(app);
        },
    );
}
