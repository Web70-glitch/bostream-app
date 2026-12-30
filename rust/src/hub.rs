//! Les plateformes et les sagas : les mêmes sources et les mêmes listes que le site.

use std::collections::HashSet;
use std::rc::Rc;

use serde_json::Value;
use slint::{Model, VecModel};

use crate::app::{self, App, card, model, strings};
use crate::model::Item;
use crate::net::Res;
use crate::{title, Brand, HubFilm, Row, SagaTile, home, tmdb};

/// (identifiant, nom affiché, noms chez TMDB en minuscules)
const PLATFORMS: [(&str, &str, &[&str]); 8] = [
    ("netflix", "Netflix", &["netflix"]),
    ("prime", "Prime Video", &["amazon prime video"]),
    ("disney", "Disney+", &["disney plus", "disney+"]),
    ("apple", "Apple TV+", &["apple tv plus", "apple tv+", "apple tv"]),
    ("max", "HBO Max", &["hbo max", "max"]),
    ("paramount", "Paramount+", &["paramount plus", "paramount+"]),
    ("canal", "Canal+", &["canal+", "canal plus"]),
    ("crunchyroll", "Crunchyroll", &["crunchyroll"]),
];

/// Des identifiants TMDB fixes : la recherche par nom tombait parfois sur une autre collection.
const UNIVERSES: [(&str, &[u64]); 5] = [
    ("Super-héros", &[86311, 131292, 131295, 131296, 284433, 556, 531241, 573436, 263, 448150, 748]),
    ("Science-fiction", &[10, 726871, 2344, 8091, 87096, 264, 528, 173710, 8650]),
    ("Fantasy et magie", &[1241, 119, 121938, 435259, 295]),
    ("Animation et famille", &[10194, 2150, 86066, 8354, 77816, 89137, 1434561, 720879, 87118, 468222]),
    ("Action et aventure", &[84, 328, 645, 87359, 9485, 404609, 131635, 1575, 553717, 8945, 31562, 1570, 391860]),
];
const FEATURED: [u64; 10] = [1241, 10, 119, 86311, 726871, 87359, 10194, 645, 295, 2344];
/// Au-delà, le film compte comme vu : le reste, c'est le générique.
const SEEN: f64 = 0.88;

#[derive(Clone, PartialEq)]
pub enum Page {
    Platform(String),
    Sagas,
    Saga(u64),
}

#[derive(Clone)]
struct Platform {
    slug: &'static str,
    name: &'static str,
    logo: String,
    ids: String,
}

#[derive(Default)]
pub struct State {
    /// Les pages ouvertes, avec l'endroit où l'on en était dans chacune.
    /// (page, défilement retenu, nombre de fiches ouvertes au moment où on l'a ouverte).
    stack: Vec<(Page, f32, usize)>,
    run: u64,
    platforms: Vec<Platform>,
    featured: bool,
}

struct Saga {
    id: u64,
    name: String,
    overview: String,
    backdrop: Option<String>,
    films: Vec<(Item, bool)>,
}

/// « Harry Potter - Saga » devient « Harry Potter ».
fn clean(name: &str) -> String {
    let mut s = name.trim().trim_end_matches([')', ']']);
    for word in ["saga", "collection"] {
        if s.len() >= word.len() && s.is_char_boundary(s.len() - word.len()) && s[s.len() - word.len()..].eq_ignore_ascii_case(word) {
            s = &s[..s.len() - word.len()];
            break;
        }
    }
    let s = s.trim_end_matches([' ', '-', '–', ':', '(', '[']);
    if s.is_empty() { name.to_string() } else { s.to_string() }
}

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

fn saga(id: u64, kid: bool) -> Res<Saga> {
    let v = tmdb::get(&format!("/collection/{id}"), &[])?;
    let now = today();
    let mut parts: Vec<(Item, String)> = v["parts"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    let item = Item::from_tmdb(x, "movie")?;
                    let date = x["release_date"].as_str().filter(|d| !d.is_empty()).unwrap_or("9999").to_string();
                    (item.poster.is_some() && (!kid || item.for_kids())).then_some((item, date))
                })
                .collect()
        })
        .unwrap_or_default();
    parts.sort_by(|a, b| a.1.cmp(&b.1));
    let films: Vec<(Item, bool)> = parts.into_iter().map(|(item, date)| (item, date <= now)).collect();
    let backdrop = v["backdrop_path"]
        .as_str()
        .map(str::to_string)
        .or_else(|| films.iter().rev().filter(|f| f.1).find_map(|f| f.0.backdrop.clone()));
    Ok(Saga { id, name: clean(v["name"].as_str().unwrap_or_default()), overview: v["overview"].as_str().unwrap_or_default().to_string(), backdrop, films })
}

/// Plusieurs sagas demandées en même temps, rendues dans l'ordre demandé.
fn sagas(ids: &[u64], kid: bool) -> Vec<Saga> {
    std::thread::scope(|scope| {
        let jobs: Vec<_> = ids.iter().map(|&id| scope.spawn(move || saga(id, kid))).collect();
        jobs.into_iter().filter_map(|j| j.join().ok().and_then(Result::ok)).filter(|s| s.films.iter().any(|f| f.1)).collect()
    })
}

/* ---------- Ce qu'on voit dans Explorer ---------- */

/// À la première visite d'Explorer : les logos des plateformes et les sagas à l'honneur.
pub fn explore(app: &Rc<App>) {
    let (missing_brands, missing_sagas, kid) = {
        let s = app.s.borrow();
        (s.hub.platforms.is_empty(), !s.hub.featured, s.me.kid)
    };
    if missing_brands {
        app::bg(providers, |app, found| {
            let brands: Vec<Brand> = found.iter().map(|p| Brand { slug: p.slug.into(), name: p.name.into(), ..Default::default() }).collect();
            app.ui().set_brands(model(brands));
            for (i, p) in found.iter().enumerate() {
                let slug = p.slug;
                crate::img::load(tmdb::image(&p.logo, "w154"), 154, move |image| {
                    app::with(|app| {
                        let brands = app.ui().get_brands();
                        if let Some(mut b) = brands.row_data(i)
                            && b.slug == slug
                        {
                            b.logo = image;
                            b.has_logo = true;
                            brands.set_row_data(i, b);
                        }
                    });
                });
            }
            app.s.borrow_mut().hub.platforms = found;
        });
    }
    if missing_sagas {
        app.s.borrow_mut().hub.featured = true;
        app::bg(
            move || sagas(&FEATURED, kid),
            |app, found| {
                if found.is_empty() {
                    // Hors ligne : on réessaiera à la prochaine visite.
                    app.s.borrow_mut().hub.featured = false;
                    return;
                }
                let tiles: Vec<SagaTile> = found.iter().map(|s| SagaTile { key: format!("saga-{}", s.id).into(), name: strings(&s.name), ..Default::default() }).collect();
                app.ui().set_saga_tiles(model(tiles));
                for (i, s) in found.iter().enumerate() {
                    let Some(backdrop) = &s.backdrop else { continue };
                    let key = format!("saga-{}", s.id);
                    crate::img::load(tmdb::image(backdrop, "w300"), 300, move |image| {
                        app::with(|app| {
                            let tiles = app.ui().get_saga_tiles();
                            if let Some(mut t) = tiles.row_data(i)
                                && t.key == key.as_str()
                            {
                                t.art = image;
                                t.has_art = true;
                                tiles.set_row_data(i, t);
                            }
                        });
                    });
                }
            },
        );
    }
}

fn providers() -> Vec<Platform> {
    let mut all = Vec::new();
    for kind in ["movie", "tv"] {
        if let Ok(v) = tmdb::get(&format!("/watch/providers/{kind}"), &[("watch_region", "FR")]) {
            all.extend(v["results"].as_array().cloned().unwrap_or_default());
        }
    }
    PLATFORMS
        .iter()
        .filter_map(|&(slug, name, wanted)| {
            let hits: Vec<&Value> = all.iter().filter(|x| wanted.contains(&x["provider_name"].as_str().unwrap_or_default().to_lowercase().as_str())).collect();
            let logo = hits.first()?["logo_path"].as_str()?.to_string();
            let mut seen = HashSet::new();
            let ids: Vec<String> = hits.iter().filter_map(|x| x["provider_id"].as_u64()).filter(|id| seen.insert(*id)).map(|id| id.to_string()).collect();
            Some(Platform { slug, name, logo, ids: ids.join("|") })
        })
        .collect()
}

/* ---------- Navigation ---------- */

pub fn reset(app: &Rc<App>) {
    {
        let mut s = app.s.borrow_mut();
        let run = s.hub.run + 1;
        s.hub = State { run, ..Default::default() };
    }
    let ui = app.ui();
    ui.set_hub(Default::default());
    ui.set_brands(model(vec![]));
    ui.set_saga_tiles(model(vec![]));
}

pub fn open(app: &Rc<App>, page: Page) {
    let titles = app.s.borrow().title.stack.len();
    {
        let mut s = app.s.borrow_mut();
        match s.hub.stack.last().map(|p| (p.0 == page, p.2)) {
            // Déjà juste en dessous (saga → film → « voir la saga ») : on y revient, sans les fiches ouvertes depuis.
            Some((true, depth)) => s.title.stack.truncate(depth),
            _ => s.hub.stack.push((page, 0.0, titles)),
        }
    }
    show(app);
}

/// La fiche qu'on vient de fermer avait-elle été ouverte depuis une plateforme ou une saga ?
pub fn opened_titles(app: &Rc<App>, left: usize) -> bool {
    app.s.borrow().hub.stack.last().is_some_and(|p| p.2 == left)
}

pub fn back(app: &Rc<App>) {
    let (depth, below) = {
        let mut s = app.s.borrow_mut();
        let depth = s.hub.stack.pop().map(|p| p.2).unwrap_or(0);
        (depth, s.hub.stack.last().map(|p| p.2))
    };
    // Cette page avait été ouverte depuis une fiche : on revient à la fiche.
    let from_title = depth > 0 && below.is_none_or(|d| d < depth);
    if below.is_none() {
        app.s.borrow_mut().hub.run += 1;
        app.ui().set_hub(Default::default());
    }
    if from_title {
        title::resume(app);
    } else if below.is_some() {
        show(app);
    } else {
        app.ui().set_screen("main".into());
    }
}

pub fn scrolled(app: &Rc<App>, y: f32) {
    let mut s = app.s.borrow_mut();
    // Pendant le chargement, la page est vide : on garde l'endroit retenu.
    if app.ui().get_hub_loading() {
        return;
    }
    if let Some(top) = s.hub.stack.last_mut() {
        top.1 = y;
    }
}

/// Remet la page où on l'avait laissée.
fn place(app: &Rc<App>) {
    let y = app.s.borrow().hub.stack.last().map(|p| p.1).unwrap_or(0.0);
    let ui = app.ui();
    ui.set_hub_scroll(y);
    ui.set_hub_nonce(ui.get_hub_nonce() + 1);
}

/// (Re)dessine la page du dessus.
pub fn show(app: &Rc<App>) {
    let Some((page, ..)) = app.s.borrow().hub.stack.last().cloned() else { return };
    let run = {
        let mut s = app.s.borrow_mut();
        s.hub.run += 1;
        s.hub.run
    };
    let ui = app.ui();
    ui.set_hub_loading(true);
    ui.set_hub_error(Default::default());
    ui.set_hub_rows(model(vec![]));
    ui.set_hub_films(model(vec![]));
    ui.set_hub_overview(Default::default());
    ui.set_hub_action(Default::default());
    ui.set_hub_has_art(false);
    ui.set_hub_has_logo(false);
    ui.set_hub_sub(Default::default());
    match &page {
        Page::Platform(slug) => platform(app, run, slug),
        Page::Sagas => all_sagas(app, run),
        Page::Saga(id) => one_saga(app, run, *id),
    }
    ui.set_screen("hub".into());
}

fn art(run: u64, path: &str) {
    crate::img::load(tmdb::image(path, "w780"), 780, move |image| {
        app::with(|app| {
            if app.s.borrow().hub.run == run {
                app.ui().set_hub_art(image);
                app.ui().set_hub_has_art(true);
            }
        });
    });
}

/// Pose les affiches d'une rangée de la page, à mesure qu'elles arrivent.
fn posters(app: &Rc<App>, row: usize, urls: Vec<(String, u32)>) {
    let rows = app.ui().get_hub_rows();
    let Some(r) = rows.row_data(row) else { return };
    for (i, (url, size)) in urls.into_iter().enumerate() {
        if url.is_empty() {
            continue;
        }
        let Some(key) = r.cards.row_data(i).map(|c| c.key) else { continue };
        // La carte est vérifiée par sa clé : une autre page ne reçoit pas une mauvaise affiche.
        app::load_card(url, size, key, i, move |ui| ui.get_hub_rows().row_data(row).map(|r| r.cards));
    }
}

/* ---------- Une plateforme ---------- */

fn platform(app: &Rc<App>, run: u64, slug: &str) {
    let Some(p) = app.s.borrow().hub.platforms.iter().find(|p| p.slug == slug).cloned() else {
        app.ui().set_hub_loading(false);
        app.ui().set_hub_error("Cette plateforme n’est pas proposée.".into());
        return;
    };
    let ui = app.ui();
    ui.set_hub("platform".into());
    ui.set_hub_title(p.name.into());
    ui.set_hub_sub("Disponibilités fournies par JustWatch".into());
    crate::img::load(tmdb::image(&p.logo, "w154"), 154, move |image| {
        app::with(|app| {
            if app.s.borrow().hub.run == run {
                app.ui().set_hub_logo(image);
                app.ui().set_hub_has_logo(true);
            }
        });
    });
    let kid = app.s.borrow().me.kid;
    let ids = p.ids;
    app::bg(
        move || {
            let day = today();
            // (titre, films ou séries, paramètres en plus, affiches larges, classement)
            let lists: [(&str, &str, Vec<(&str, &str)>, bool, bool); 6] = [
                ("Les séries du moment", "tv", vec![], true, false),
                ("Top 10 des films", "movie", vec![], false, true),
                ("Films récents", "movie", vec![("sort_by", "primary_release_date.desc"), ("primary_release_date.lte", day.as_str()), ("vote_count.gte", "30")], false, false),
                ("Les mieux notés", "tv", vec![("sort_by", "vote_average.desc"), ("vote_count.gte", "500")], true, false),
                ("Films populaires", "movie", vec![], false, false),
                ("Animation", "tv", vec![("with_genres", "16")], false, false),
            ];
            std::thread::scope(|scope| {
                let ids = ids.as_str();
                let jobs: Vec<_> = lists
                    .iter()
                    .map(|(title, kind, extra, wide, ranked)| {
                        scope.spawn(move || {
                            let mut params = vec![("with_watch_providers", ids), ("watch_region", "FR")];
                            if !extra.iter().any(|x| x.0 == "sort_by") {
                                params.push(("sort_by", "popularity.desc"));
                            }
                            params.extend(extra.iter().copied());
                            let mut items = home::allowed(tmdb::list(&format!("/discover/{kind}"), &params, kind)?, kid, &[]);
                            if *ranked {
                                items.truncate(10);
                            }
                            Ok((*title, items, *wide, *ranked))
                        })
                    })
                    .collect();
                jobs.into_iter().map(|j| j.join().unwrap_or_else(|_| Ok(("", vec![], false, false)))).collect::<Vec<Res<_>>>()
            })
        },
        move |app, lists| {
            if app.s.borrow().hub.run != run {
                return;
            }
            app.ui().set_hub_loading(false);
            let error = lists.iter().find_map(|l| l.as_ref().err().map(|e| e.to_string()));
            let lists: Vec<_> = lists.into_iter().filter_map(Result::ok).filter(|l| !l.1.is_empty()).collect();
            if lists.is_empty() {
                app.ui().set_hub_error(strings(error.unwrap_or_else(|| "Rien à montrer ici pour le moment.".into())));
                return;
            }
            let rows: Vec<Row> = lists
                .iter()
                .map(|(title, items, wide, ranked)| Row { title: (*title).into(), cards: model(items.iter().map(card).collect()), wide: *wide, ranked: *ranked, ..Default::default() })
                .collect();
            app.ui().set_hub_rows(model(rows));
            for (i, (_, items, wide, _)) in lists.iter().enumerate() {
                let urls = items
                    .iter()
                    .map(|x| {
                        let (path, size) = if *wide && x.backdrop.is_some() { (&x.backdrop, ("w500", 500)) } else { (&x.poster, ("w342", 342)) };
                        (path.as_ref().map(|p| tmdb::image(p, size.0)).unwrap_or_default(), size.1)
                    })
                    .collect();
                posters(app, i, urls);
            }
            if let Some(back) = lists[0].1.iter().find_map(|x| x.backdrop.clone()) {
                art(run, &back);
            }
            place(app);
        },
    );
}

/* ---------- Toutes les sagas ---------- */

fn all_sagas(app: &Rc<App>, run: u64) {
    let ui = app.ui();
    ui.set_hub("sagas".into());
    ui.set_hub_title("Les sagas".into());
    ui.set_hub_sub("Tous les films d’un même univers, dans l’ordre de sortie.".into());
    let kid = app.s.borrow().me.kid;
    app::bg(
        move || UNIVERSES.iter().map(|(name, ids)| (*name, sagas(ids, kid))).filter(|u| !u.1.is_empty()).collect::<Vec<_>>(),
        move |app, universes| {
            if app.s.borrow().hub.run != run {
                return;
            }
            app.ui().set_hub_loading(false);
            if universes.is_empty() {
                app.ui().set_hub_error("Les sagas sont introuvables pour le moment.".into());
                return;
            }
            let rows: Vec<Row> = universes
                .iter()
                .map(|(name, list)| {
                    let cards = list
                        .iter()
                        .map(|s| {
                            let n = s.films.iter().filter(|f| f.1).count();
                            crate::Card { key: format!("saga-{}", s.id).into(), title: strings(&s.name), sub: strings(format!("{n} film{}", if n > 1 { "s" } else { "" })), ..Default::default() }
                        })
                        .collect();
                    Row { title: (*name).into(), cards: model(cards), wide: true, caption: true, ..Default::default() }
                })
                .collect();
            app.ui().set_hub_rows(model(rows));
            for (i, (_, list)) in universes.iter().enumerate() {
                let urls = list.iter().map(|s| (s.backdrop.as_ref().map(|p| tmdb::image(p, "w500")).unwrap_or_default(), 500)).collect();
                posters(app, i, urls);
            }
            place(app);
        },
    );
}

/* ---------- Une saga ---------- */

/// (vu en entier, part déjà regardée)
fn watched(app: &Rc<App>, key: &str) -> (bool, f32) {
    let s = app.s.borrow();
    let at = s.data.progress.get(key).filter(|p| p.d > 0.0).map(|p| p.t / p.d).unwrap_or(0.0);
    let before = s.data.seen.get(key).and_then(|v| v["r"].as_f64()).unwrap_or(0.0);
    // Un film repris depuis le début redevient « en cours ».
    let going = at > 0.02 && at < SEEN;
    (!going && (before >= SEEN || at >= SEEN), if going { at as f32 } else { 0.0 })
}

fn one_saga(app: &Rc<App>, run: u64, id: u64) {
    let ui = app.ui();
    ui.set_hub("saga".into());
    ui.set_hub_title(Default::default());
    let kid = app.s.borrow().me.kid;
    app::bg(
        move || saga(id, kid),
        move |app, found| {
            if app.s.borrow().hub.run != run {
                return;
            }
            let ui = app.ui();
            ui.set_hub_loading(false);
            let s = match found {
                Ok(s) if !s.films.is_empty() => s,
                Ok(_) => return ui.set_hub_error("Cette saga est introuvable.".into()),
                Err(e) => return ui.set_hub_error(strings(e.to_string())),
            };
            ui.set_hub_title(strings(&s.name));
            ui.set_hub_overview(strings(&s.overview));
            let out: Vec<&Item> = s.films.iter().filter(|f| f.1).map(|f| &f.0).collect();
            let states: Vec<(bool, f32)> = out.iter().map(|x| watched(app, &x.key())).collect();
            let done = states.iter().filter(|x| x.0).count();
            let mut sub = format!("{} film{}", out.len(), if out.len() > 1 { "s" } else { "" });
            if done > 0 {
                sub.push_str(&format!(" · {done} vu{}", if done > 1 { "s" } else { "" }));
            }
            ui.set_hub_sub(strings(sub));
            // Le bouton mène au premier film pas encore vu.
            let started = done > 0 || states.iter().any(|x| x.1 > 0.0);
            let next = states.iter().position(|x| !x.0);
            if let Some(film) = out.get(next.unwrap_or(0)) {
                let label = match (next, started) {
                    (None, _) => "Revoir la saga".to_string(),
                    (_, true) => format!("Continuer : {}", short(&film.title)),
                    _ => "Commencer la saga".to_string(),
                };
                ui.set_hub_action(strings(label));
                ui.set_hub_action_key(strings(film.key()));
            }
            let films: Vec<HubFilm> = s
                .films
                .iter()
                .map(|(x, released)| {
                    let (done, progress) = watched(app, &x.key());
                    let mut meta = vec![x.year.clone()];
                    if !released {
                        meta.push("pas encore sorti".into());
                    } else if x.vote > 0.0 {
                        meta.push(format!("★ {}", format!("{:.1}", x.vote).replace('.', ",")));
                    }
                    meta.retain(|m| !m.is_empty());
                    HubFilm { key: strings(x.key()), title: strings(&x.title), meta: strings(meta.join(" · ")), done, progress, ..Default::default() }
                })
                .collect();
            ui.set_hub_films(Rc::new(VecModel::from(films)).into());
            for (i, (x, _)) in s.films.iter().enumerate() {
                let Some(poster) = &x.poster else { continue };
                let key = x.key();
                crate::img::load(tmdb::image(poster, "w185"), 185, move |image| {
                    app::with(|app| {
                        if app.s.borrow().hub.run != run {
                            return;
                        }
                        let films = app.ui().get_hub_films();
                        if let Some(mut f) = films.row_data(i)
                            && f.key == key.as_str()
                        {
                            f.image = image;
                            f.has_image = true;
                            films.set_row_data(i, f);
                        }
                    });
                });
            }
            if let Some(back) = &s.backdrop {
                art(run, back);
            }
            place(app);
        },
    );
}

/// Un titre trop long ne tient pas sur un bouton.
fn short(title: &str) -> String {
    if title.chars().count() <= 24 {
        title.to_string()
    } else {
        format!("{}…", title.chars().take(23).collect::<String>().trim_end())
    }
}
