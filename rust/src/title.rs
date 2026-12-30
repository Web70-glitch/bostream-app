//! La fiche d'un film ou d'une série : lecture, épisodes, versions à télécharger.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::rc::Rc;
use std::time::Duration;

use serde_json::{Value, json};
use slint::{Model, ModelRc, VecModel};

use crate::app::{self, App, card, model, strings};
use crate::model::{Item, LibFile};
use crate::net::{self, Error};
use crate::{Card, Episode, Fact, Person, Season, TitlePage, Version, Video, home, hub, party, platform, player, tmdb, offline};

#[derive(Clone, Copy, Debug)]
pub enum Want {
    Movie,
    Episode(u32),
    Season,
}

#[derive(Default)]
pub struct State {
    pub stack: Vec<String>,
    pub item: Option<Item>,
    pub season: u32,
    episodes: Vec<Value>,
    run: u64,
    versions_run: u64,
    waiting_run: u64,
    versions: Vec<Value>,
    seasons: Vec<u32>,
    /// Le titre dont on vient de lancer le téléchargement, et le nombre de questions encore permises
    /// avant que le serveur le voie : sans ça, le suivi s'arrêterait à la première réponse « rien ».
    expected: Option<(String, u32)>,
}

fn split(key: &str) -> Option<(&str, u64)> {
    let (kind, id) = key.split_once('-')?;
    Some((kind, id.parse().ok()?))
}

fn minutes(total: u64) -> String {
    if total >= 60 { format!("{} h {:02}", total / 60, total % 60) } else { format!("{total} min") }
}

/// Le meilleur résumé des qualités disponibles pour ce titre.
fn best(app: &Rc<App>, key: &str) -> String {
    let s = app.s.borrow();
    let Some(entry) = s.library.get(key) else { return String::new() };
    let has = |wanted: &str| entry.files.iter().any(|f| f.res.as_deref() == Some(wanted));
    if has("2160p") { "4K".into() } else if has("1080p") { "1080p".into() } else if has("720p") { "720p".into() } else { "SD".into() }
}

pub fn open(app: &Rc<App>, key: String) {
    if split(&key).is_none() {
        return;
    }
    {
        let mut s = app.s.borrow_mut();
        if s.title.stack.last() != Some(&key) {
            s.title.stack.push(key.clone());
        }
    }
    app.ui().set_screen("title".into());
    load(app, key);
}

pub fn back(app: &Rc<App>) {
    let ui = app.ui();
    if ui.get_versions_open() {
        return close_versions(app);
    }
    let (previous, left) = {
        let mut s = app.s.borrow_mut();
        s.title.stack.pop();
        s.title.run += 1;
        s.title.waiting_run += 1;
        (s.title.stack.last().cloned(), s.title.stack.len())
    };
    // Ouverte depuis une plateforme ou une saga : on y retourne.
    if !ui.get_hub().is_empty() && hub::opened_titles(app, left) {
        return hub::show(app);
    }
    match previous {
        Some(key) => load(app, key),
        None => ui.set_screen("main".into()),
    }
}

/// Retour sur la fiche restée en dessous d'une page saga.
pub fn resume(app: &Rc<App>) {
    let key = app.s.borrow().title.stack.last().cloned();
    match key {
        Some(key) => {
            app.ui().set_screen("title".into());
            load(app, key);
        }
        None => app.ui().set_screen("main".into()),
    }
}

/// Ferme toutes les fiches (on part ailleurs).
pub fn close_all(app: &Rc<App>) {
    let mut s = app.s.borrow_mut();
    s.title.stack.clear();
    s.title.run += 1;
    s.title.waiting_run += 1;
}

fn load(app: &Rc<App>, key: String) {
    let Some((kind, id)) = split(&key) else { return };
    let kind = kind.to_string();
    let run = {
        let mut s = app.s.borrow_mut();
        s.title.run += 1;
        s.title.waiting_run += 1;
        s.title.item = None;
        s.title.episodes.clear();
        s.title.season = 0;
        s.title.run
    };
    let ui = app.ui();
    // Venu de la grande affiche : son image est déjà là, inutile de montrer du noir en attendant.
    let mut waiting = TitlePage { key: strings(&key), kind: strings(&kind), loading: true, ..Default::default() };
    if let Some(hero) = ui.get_heroes().iter().find(|h| h.key == key.as_str() && h.has_image) {
        waiting.backdrop = hero.image;
        waiting.has_backdrop = true;
    } else {
        // Sinon l'image de la carte touchée : large pour « Continuer », en affiche pour les autres.
        let rows = ui.get_rows();
        let lists = rows.iter().map(|r| (r.wide, r.cards)).chain([ui.get_my_list(), ui.get_grid(), ui.get_results(), ui.get_similar(), ui.get_follows()].map(|c| (false, c)));
        for (wide, cards) in lists {
            if let Some(card) = cards.iter().find(|c| c.key == key.as_str() && c.has_image) {
                if wide {
                    waiting.backdrop = card.image;
                    waiting.has_backdrop = true;
                } else {
                    waiting.poster = card.image;
                    waiting.has_poster = true;
                }
                break;
            }
        }
    }
    ui.set_page(waiting);
    ui.set_page_nonce(ui.get_page_nonce() + 1);
    ui.set_seasons(model(vec![]));
    ui.set_episodes(model(vec![]));
    ui.set_cast(model(vec![]));
    ui.set_similar(model(vec![]));
    ui.set_versions_open(false);
    ui.set_page_has_logo(false);
    ui.set_page_logo(Default::default());
    ui.set_page_badges(model(vec![]));
    ui.set_page_resume(Default::default());
    ui.set_page_people(Default::default());
    ui.set_page_tabs(model(vec![]));
    ui.set_page_tab(0);
    ui.set_page_facts(model(vec![]));
    ui.set_page_videos(model(vec![]));
    ui.set_page_saga(Default::default());
    ui.set_page_saga_has_art(false);
    ui.set_season_names(model(vec![]));
    app::bg(
        move || {
            let extra = if kind == "movie" { "release_dates" } else { "content_ratings" };
            let append = format!("credits,recommendations,similar,videos,images,{extra}");
            let params = [("append_to_response", append.as_str()), ("include_image_language", "fr,en,null"), ("include_video_language", "fr,en")];
            tmdb::get(&format!("/{kind}/{id}"), &params).map(|v| (v, kind))
        },
        move |app, out| {
            if app.s.borrow().title.run != run {
                return;
            }
            match out {
                Ok((details, kind)) => show(app, details, &kind),
                Err(e) => {
                    let ui = app.ui();
                    let mut page = ui.get_page();
                    page.loading = false;
                    page.title = "Fiche indisponible".into();
                    page.failed = true;
                    page.retry = true;
                    page.overview = strings(e.to_string());
                    ui.set_page(page);
                }
            }
        },
    );
}

fn show(app: &Rc<App>, d: Value, kind: &str) {
    let Some(mut item) = Item::from_tmdb(&d, kind) else { return };
    let key = item.key();
    let kid = app.s.borrow().me.kid;
    let ui = app.ui();
    if kid && !item.for_kids() {
        ui.set_page(TitlePage { key: strings(&key), title: "Indisponible".into(), failed: true, overview: "Ce titre n’est pas pour un profil enfant.".into(), ..Default::default() });
        return;
    }
    item.genres.truncate(6);
    let mut meta = Vec::new();
    if !item.year.is_empty() {
        meta.push(item.year.clone());
    }
    if kind == "movie" {
        if let Some(m) = d["runtime"].as_u64().filter(|&m| m > 0) {
            meta.push(minutes(m));
        }
    } else if let Some(n) = d["number_of_seasons"].as_u64() {
        meta.push(format!("{n} saison{}", if n > 1 { "s" } else { "" }));
    }
    let age = cert(&d, kind);
    if !age.is_empty() {
        meta.push(age);
    }
    match d["status"].as_str().unwrap_or_default() {
        "Returning Series" => meta.push("En cours".into()),
        "Ended" if kind == "tv" => meta.push("Terminée".into()),
        "Canceled" if kind == "tv" => meta.push("Annulée".into()),
        _ => {}
    }
    if item.vote > 0.0 {
        meta.insert(0, format!("★ {}", format!("{:.1}", item.vote).replace('.', ",")));
    }
    let quality = best(app, &key);
    let before = ui.get_page();
    let kept = before.key == key.as_str() && before.has_backdrop;
    let kept_poster = before.key == key.as_str() && before.has_poster;
    let genres: Vec<String> = d["genres"].as_array().map(|a| a.iter().filter_map(|g| g["name"].as_str().map(String::from)).collect()).unwrap_or_default();
    ui.set_page(TitlePage {
        key: strings(&key),
        kind: strings(kind),
        title: strings(&item.title),
        overview: strings(&item.overview),
        tagline: strings(d["tagline"].as_str().unwrap_or_default()),
        meta: strings(meta.join("  ·  ")),
        genres: strings(genres.join(" · ")),
        quality: strings(quality),
        can_download: !kid,
        can_follow: kind == "tv" && !kid,
        backdrop: if kept { before.backdrop } else { Default::default() },
        has_backdrop: kept,
        poster: if kept_poster { before.poster } else { Default::default() },
        has_poster: kept_poster,
        ..Default::default()
    });
    if kind == "tv" && !kid {
        read_follow(app, item.id);
    }
    let people: Vec<(Person, Option<String>)> = d["credits"]["cast"]
        .as_array()
        .map(|a| {
            a.iter()
                .take(14)
                .map(|p| {
                    let person = Person { name: strings(p["name"].as_str().unwrap_or_default()), role: strings(p["character"].as_str().unwrap_or_default()), ..Default::default() };
                    (person, p["profile_path"].as_str().map(String::from))
                })
                .collect()
        })
        .unwrap_or_default();
    ui.set_cast(model(people.iter().map(|p| p.0.clone()).collect()));
    for (i, (_, path)) in people.iter().enumerate() {
        let Some(path) = path else { continue };
        let run = app.s.borrow().title.run;
        crate::img::load(tmdb::image(path, "w185"), 185, move |image| {
            app::with(|app| {
                if app.s.borrow().title.run != run {
                    return;
                }
                let cast = app.ui().get_cast();
                if let Some(mut p) = cast.row_data(i) {
                    p.image = image;
                    p.has_image = true;
                    cast.set_row_data(i, p);
                }
            });
        });
    }
    facts(app, &d, kind);
    videos(app, &d);
    logo(app, &d);
    saga(app, &d);
    let mut similar = tmdb::items(&d["recommendations"]["results"], kind);
    if similar.len() < 6 {
        similar.extend(tmdb::items(&d["similar"]["results"], kind));
    }
    let mut seen = std::collections::HashSet::new();
    let similar: Vec<Item> = home::allowed(similar, kid, &[]).into_iter().filter(|x| x.poster.is_some() && seen.insert(x.key())).take(18).collect();
    ui.set_similar(model(similar.iter().map(card).collect::<Vec<Card>>()));
    for (i, x) in similar.iter().enumerate() {
        if let Some(path) = &x.poster {
            app::load_card(tmdb::image(path, "w342"), 342, strings(x.key()), i, |ui| Some(ui.get_similar()));
        }
    }
    // Les grandes images.
    let run = app.s.borrow().title.run;
    if let Some(path) = &item.backdrop {
        // La petite d'abord, pour ne pas laisser un trou ; la grande la remplace. La file sert la dernière demande en premier.
        let sharp = Arc::new(AtomicBool::new(false));
        for (size, max, full) in [("w1280", 1080, true), ("w300", 300, false)] {
            let sharp = sharp.clone();
            crate::img::load(tmdb::image(path, size), max, move |image| {
                if full {
                    sharp.store(true, Ordering::Relaxed);
                } else if sharp.load(Ordering::Relaxed) {
                    return;
                }
                app::with(|app| {
                    if app.s.borrow().title.run == run {
                        let mut page = app.ui().get_page();
                        page.backdrop = image;
                        page.has_backdrop = true;
                        app.ui().set_page(page);
                    }
                });
            });
        }
    } else if let Some(path) = &item.poster {
        crate::img::load(tmdb::image(path, "w780"), 780, move |image| {
            app::with(|app| {
                if app.s.borrow().title.run == run {
                    let mut page = app.ui().get_page();
                    page.poster = image;
                    page.has_poster = true;
                    app.ui().set_page(page);
                }
            });
        });
    }
    app.s.borrow_mut().title.item = Some(item);
    tabs(app, kind);

    if kind == "tv" {
        let mut seasons: Vec<Season> = d["seasons"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|s| s["episode_count"].as_u64().unwrap_or(0) > 0)
                    .filter_map(|s| {
                        let n = s["season_number"].as_u64()? as i32;
                        let name = if n == 0 { "Bonus".to_string() } else { format!("Saison {n}") };
                        Some(Season { n, name: strings(name) })
                    })
                    .collect()
            })
            .unwrap_or_default();
        // Les bonus après les vraies saisons.
        seasons.sort_by_key(|s| (s.n == 0, s.n));
        // La saison à montrer : celle en cours, sinon la première qu'on a.
        let start = {
            let s = app.s.borrow();
            s.data
                .progress
                .get(&key)
                .and_then(|p| p.season)
                .or_else(|| s.library.get(&key).and_then(|e| e.files.iter().filter_map(|f| f.season).filter(|&n| n > 0).min()))
                .unwrap_or_else(|| seasons.iter().map(|x| x.n).find(|&n| n > 0).unwrap_or(1) as u32)
        };
        app.s.borrow_mut().title.seasons = seasons.iter().map(|x| x.n as u32).collect();
        ui.set_season_names(model(seasons.iter().map(|x| x.name.clone()).collect()));
        ui.set_seasons(model(seasons));
        season(app, start);
    }
    paint_flags(app);
}

/// Boutons et libellés qui dépendent de la bibliothèque et de la progression.
pub fn paint_flags(app: &Rc<App>) {
    let ui = app.ui();
    if ui.get_screen() != "title" {
        return;
    }
    let mut page = ui.get_page();
    let (item, season_now) = {
        let s = app.s.borrow();
        (s.title.item.clone(), s.title.season)
    };
    let Some(item) = item else { return };
    let key = item.key();
    let kid = app.s.borrow().me.kid;
    {
        let s = app.s.borrow();
        page.in_list = s.data.listed(&key);
        page.liked = s.data.liked(&key);
        let entry = s.library.get(&key);
        let progress = s.data.progress.get(&key);
        let ratio = progress.filter(|p| p.d > 0.0).map(|p| (p.t / p.d) as f32).unwrap_or(0.0);
        if item.kind == "movie" {
            page.available = entry.is_some_and(|e| !e.files.is_empty());
            page.action = strings(if page.available {
                if progress.is_some_and(|p| p.t > 30.0) { "Reprendre" } else { "Lecture" }
            } else if kid {
                ""
            } else {
                "Télécharger"
            });
            page.progress = if page.available { ratio } else { 0.0 };
        } else {
            let resume = progress.and_then(|p| p.season.zip(p.episode));
            let has = |se: u32, ep: u32| entry.is_some_and(|e| e.files.iter().any(|f| f.season == Some(se) && f.episode == Some(ep)));
            let first = entry.and_then(|e| e.files.iter().filter_map(|f| f.season.zip(f.episode)).filter(|x| x.0 > 0).min());
            let (label, available) = match resume {
                Some((se, ep)) if has(se, ep) => (format!("{} S{se} E{ep}", if progress.is_some_and(|p| p.t > 30.0) { "Reprendre" } else { "Lecture" }), true),
                _ => match first {
                    Some((se, ep)) => (format!("Lecture S{se} E{ep}"), true),
                    None if kid => (String::new(), false),
                    None => (format!("Télécharger la saison {}", season_now.max(1)), false),
                },
            };
            page.available = available;
            page.action = strings(label);
            page.progress = if available && resume.is_some() { ratio } else { 0.0 };
        }
    }
    page.loading = false;
    page.kept = if item.kind == "movie" { offline::kept(&key) } else { 0 };
    let available = page.available;
    let (badges, resume) = {
        let s = app.s.borrow();
        let badges = s.library.get(&key).map(|e| badges(&e.files)).unwrap_or_default();
        let resume = s.data.progress.get(&key).filter(|p| p.t > 30.0 && p.d > p.t).map(|p| {
            let left = minutes((((p.d - p.t) / 60.0).round() as u64).max(1));
            match (p.season, p.episode) {
                (Some(se), Some(ep)) if item.kind == "tv" => format!("Saison {se}, épisode {ep} : il reste {left}"),
                _ => format!("Il reste {left}"),
            }
        });
        (badges, resume.unwrap_or_default())
    };
    // Réglage « pastilles de qualité » du profil, partagé avec le site.
    let wanted = app.s.borrow().me.flag("badges", true);
    ui.set_page_badges(model(if wanted { badges.iter().map(strings).collect() } else { vec![] }));
    ui.set_page_resume(strings(resume));
    ui.set_page(page);
    if !available && !kid {
        watch_waiting(app);
    }
}

/// Comme le site : la définition, puis Dolby Vision, HDR et le son.
pub fn badges(files: &[LibFile]) -> Vec<String> {
    let has = |v: &Value, wanted: &str| v.as_str().is_some_and(|x| x.contains(wanted)) || v.as_array().is_some_and(|a| a.iter().any(|x| x.as_str() == Some(wanted)));
    let res = |r: &str| files.iter().any(|f| f.res.as_deref() == Some(r));
    let mut out = Vec::new();
    if res("2160p") {
        out.push("4K".to_string());
    } else if res("1080p") || res("720p") {
        out.push("HD".into());
    }
    if files.iter().any(|f| has(&f.hdr, "DV")) {
        out.push("Dolby Vision".into());
    }
    if files.iter().any(|f| has(&f.hdr, "HDR") || has(&f.hdr, "HDR10+")) {
        out.push("HDR".into());
    }
    if files.iter().any(|f| has(&f.audio, "Atmos")) {
        out.push("Atmos".into());
    } else if files.iter().any(|f| ["TrueHD", "DTS", "EAC3", "AC3"].iter().any(|c| has(&f.audio, c))) {
        out.push("Son 5.1".into());
    }
    out
}

/// L'âge conseillé, français d'abord (américain à défaut).
fn cert(d: &Value, kind: &str) -> String {
    let list = if kind == "movie" { &d["release_dates"]["results"] } else { &d["content_ratings"]["results"] };
    let of = |country: &str| -> Option<String> {
        let entry = list.as_array()?.iter().find(|x| x["iso_3166_1"] == country)?;
        if kind == "movie" {
            entry["release_dates"].as_array()?.iter().filter_map(|x| x["certification"].as_str()).find(|c| !c.is_empty()).map(String::from)
        } else {
            entry["rating"].as_str().filter(|c| !c.is_empty()).map(String::from)
        }
    };
    let Some(c) = of("FR").or_else(|| of("US")) else { return String::new() };
    if c.eq_ignore_ascii_case("U") || c.eq_ignore_ascii_case("TP") {
        "Tous publics".into()
    } else if c.chars().all(|x| x.is_ascii_digit()) {
        format!("{c}+")
    } else {
        c
    }
}

fn french_date(date: &str) -> String {
    const MONTHS: [&str; 12] = ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"];
    let mut parts = date.split('-');
    let (Some(y), Some(m), Some(d)) = (parts.next(), parts.next(), parts.next()) else { return String::new() };
    let Some(month) = m.parse::<usize>().ok().and_then(|m| MONTHS.get(m.wrapping_sub(1))) else { return String::new() };
    let day: u32 = d.parse().unwrap_or(0);
    if day == 1 { format!("1er {month} {y}") } else { format!("{day} {month} {y}") }
}

fn money(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{} milliard{} $", format!("{:.1}", n as f64 / 1e9).replace('.', ","), if n >= 2_000_000_000 { "s" } else { "" })
    } else if n >= 1_000_000 {
        format!("{} millions $", n / 1_000_000)
    } else {
        String::new()
    }
}

fn language(code: &str) -> &str {
    match code {
        "en" => "Anglais",
        "fr" => "Français",
        "ja" => "Japonais",
        "ko" => "Coréen",
        "es" => "Espagnol",
        "de" => "Allemand",
        "it" => "Italien",
        "zh" | "cn" => "Chinois",
        "pt" => "Portugais",
        "da" => "Danois",
        "sv" => "Suédois",
        "no" => "Norvégien",
        "hi" => "Hindi",
        "ru" => "Russe",
        "tr" => "Turc",
        other => other,
    }
}

fn country(code: &str) -> Option<&'static str> {
    Some(match code {
        "FR" => "France",
        "US" => "États-Unis",
        "GB" => "Royaume-Uni",
        "JP" => "Japon",
        "KR" => "Corée du Sud",
        "DE" => "Allemagne",
        "ES" => "Espagne",
        "IT" => "Italie",
        "CA" => "Canada",
        "BE" => "Belgique",
        "CH" => "Suisse",
        "CN" => "Chine",
        "HK" => "Hong Kong",
        "IN" => "Inde",
        "AU" => "Australie",
        "NZ" => "Nouvelle-Zélande",
        "IE" => "Irlande",
        "DK" => "Danemark",
        "SE" => "Suède",
        "NO" => "Norvège",
        "NL" => "Pays-Bas",
        "PL" => "Pologne",
        "MX" => "Mexique",
        "BR" => "Brésil",
        "AR" => "Argentine",
        "RU" => "Russie",
        "TR" => "Turquie",
        _ => return None,
    })
}

/// L'onglet « Détails » et la ligne « Avec … ».
fn facts(app: &Rc<App>, d: &Value, kind: &str) {
    let names = |list: &Value, filter: &dyn Fn(&Value) -> bool, max: usize| -> String {
        let mut out: Vec<&str> = list.as_array().map(|a| a.iter().filter(|x| filter(x)).filter_map(|x| x["name"].as_str()).collect()).unwrap_or_default();
        out.dedup();
        out.truncate(max);
        out.join(", ")
    };
    let crew = &d["credits"]["crew"];
    let mut facts: Vec<(&str, String)> = Vec::new();
    if kind == "movie" {
        facts.push(("Réalisation", names(crew, &|x| x["job"] == "Director", 3)));
        facts.push(("Scénario", names(crew, &|x| x["department"] == "Writing", 3)));
        facts.push(("Musique", names(crew, &|x| x["job"] == "Original Music Composer", 2)));
        facts.push(("Sortie", french_date(d["release_date"].as_str().unwrap_or_default())));
        facts.push(("Durée", d["runtime"].as_u64().filter(|&m| m > 0).map(minutes).unwrap_or_default()));
    } else {
        facts.push(("Création", names(&d["created_by"], &|_| true, 3)));
        facts.push(("Diffusée par", names(&d["networks"], &|_| true, 3)));
        facts.push(("Première", french_date(d["first_air_date"].as_str().unwrap_or_default())));
        facts.push(("Dernier épisode", french_date(d["last_air_date"].as_str().unwrap_or_default())));
        if let (Some(s), Some(e)) = (d["number_of_seasons"].as_u64(), d["number_of_episodes"].as_u64()) {
            facts.push(("Volume", format!("{s} saison{}, {e} épisodes", if s > 1 { "s" } else { "" })));
        }
    }
    let original = d["original_title"].as_str().or_else(|| d["original_name"].as_str()).unwrap_or_default();
    if original != d["title"].as_str().or_else(|| d["name"].as_str()).unwrap_or_default() {
        facts.push(("Titre original", original.to_string()));
    }
    facts.push(("Langue", language(d["original_language"].as_str().unwrap_or_default()).to_string()));
    let countries: Vec<&str> = d["production_countries"].as_array().map(|a| a.iter().take(3).filter_map(|x| country(x["iso_3166_1"].as_str().unwrap_or_default()).or_else(|| x["name"].as_str())).collect()).unwrap_or_default();
    facts.push(("Pays", countries.join(", ")));
    facts.push(("Studios", names(&d["production_companies"], &|_| true, 3)));
    if kind == "movie" {
        facts.push(("Budget", money(d["budget"].as_u64().unwrap_or(0))));
        facts.push(("Recettes", money(d["revenue"].as_u64().unwrap_or(0))));
    }
    let ui = app.ui();
    ui.set_page_facts(model(facts.into_iter().filter(|f| !f.1.is_empty()).map(|(l, v)| Fact { label: l.into(), value: strings(v) }).collect()));
    let cast = names(&d["credits"]["cast"], &|_| true, 3);
    ui.set_page_people(strings(if cast.is_empty() { String::new() } else { format!("Avec {cast}") }));
}

/// Les bandes-annonces YouTube : françaises et officielles d'abord.
fn videos(app: &Rc<App>, d: &Value) {
    let mut found: Vec<&Value> = d["videos"]["results"]
        .as_array()
        .map(|a| a.iter().filter(|v| v["site"] == "YouTube" && v["key"].as_str().is_some_and(valid_video)).collect())
        .unwrap_or_default();
    let rank = |v: &Value| {
        let mut s = 0;
        if v["type"] == "Trailer" {
            s += 8;
        } else if v["type"] == "Teaser" {
            s += 4;
        }
        if v["iso_639_1"] == "fr" {
            s += 3;
        }
        if v["official"] == true {
            s += 1;
        }
        s
    };
    found.sort_by_key(|v| std::cmp::Reverse(rank(v)));
    found.truncate(8);
    let rows: Vec<Video> = found
        .iter()
        .map(|v| {
            // TMDB classe une version sous-titrée en « français » : seul son nom dit si elle est doublée.
            let upper = v["name"].as_str().unwrap_or_default().to_uppercase();
            let voice = if upper.contains("VOST") {
                " · VOSTFR"
            } else if upper.split(|c: char| !c.is_alphanumeric()).any(|w| w == "VF") {
                " · VF"
            } else {
                ""
            };
            let kind = match v["type"].as_str().unwrap_or_default() {
                "Trailer" => "Bande-annonce",
                "Teaser" => "Teaser",
                "Clip" => "Extrait",
                "Featurette" => "Coulisses",
                "Behind the Scenes" => "Coulisses",
                _ => "Vidéo",
            };
            Video {
                key: strings(v["key"].as_str().unwrap_or_default()),
                name: strings(v["name"].as_str().unwrap_or_default()),
                kind: strings(format!("{kind}{voice}")),
                ..Default::default()
            }
        })
        .collect();
    let keys: Vec<slint::SharedString> = rows.iter().map(|r| r.key.clone()).collect();
    app.ui().set_page_videos(model(rows));
    let run = app.s.borrow().title.run;
    for (i, key) in keys.into_iter().enumerate() {
        crate::img::load(format!("https://i.ytimg.com/vi/{key}/mqdefault.jpg"), 640, move |image| {
            app::with(|app| {
                if app.s.borrow().title.run != run {
                    return;
                }
                let list = app.ui().get_page_videos();
                if let Some(mut v) = list.row_data(i)
                    && v.key == key
                {
                    v.image = image;
                    v.has_image = true;
                    list.set_row_data(i, v);
                }
            });
        });
    }
}

fn valid_video(key: &str) -> bool {
    (6..=20).contains(&key.len()) && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn play_video(app: &Rc<App>, key: String) {
    if valid_video(&key) {
        platform::open_url(&format!("https://www.youtube.com/watch?v={key}"));
    } else {
        app.toast("Vidéo illisible.");
    }
}

/// Le logo du titre à la place du texte, quand TMDB en a un.
fn logo(app: &Rc<App>, d: &Value) {
    let Some(list) = d["images"]["logos"].as_array() else { return };
    let pick = ["fr", "en"].iter().find_map(|lang| list.iter().find(|x| x["iso_639_1"] == *lang && x["file_path"].as_str().is_some_and(|p| p.ends_with(".png"))));
    let Some(path) = pick.and_then(|x| x["file_path"].as_str()) else { return };
    let run = app.s.borrow().title.run;
    crate::img::load(tmdb::image(path, "w500"), 640, move |image| {
        app::with(|app| {
            if app.s.borrow().title.run == run {
                app.ui().set_page_logo(image);
                app.ui().set_page_has_logo(true);
            }
        });
    });
}

/// Un film qui fait partie d'une saga : on propose la page de la saga.
fn saga(app: &Rc<App>, d: &Value) {
    let collection = &d["belongs_to_collection"];
    let (Some(id), Some(name)) = (collection["id"].as_u64(), collection["name"].as_str()) else { return };
    let ui = app.ui();
    ui.set_page_saga(strings(name.trim_end_matches(" - Saga").trim_end_matches(" Collection")));
    ui.set_page_saga_key(strings(format!("saga-{id}")));
    let Some(path) = collection["backdrop_path"].as_str() else { return };
    let run = app.s.borrow().title.run;
    crate::img::load(tmdb::image(path, "w780"), 780, move |image| {
        app::with(|app| {
            if app.s.borrow().title.run == run {
                app.ui().set_page_saga_art(image);
                app.ui().set_page_saga_has_art(true);
            }
        });
    });
}

/// Les onglets qui ont quelque chose à montrer.
fn tabs(app: &Rc<App>, kind: &str) {
    let ui = app.ui();
    let similar = ui.get_similar().row_count() > 0;
    let videos = ui.get_page_videos().row_count() > 0;
    let mut tabs: Vec<&str> = Vec::new();
    if kind == "tv" {
        tabs.push("Épisodes");
    } else if similar {
        tabs.push("Similaires");
    }
    tabs.push("Détails");
    if videos {
        tabs.push("Bandes-annonces");
    }
    if kind == "tv" && similar {
        tabs.push("Similaires");
    }
    ui.set_page_tab(0);
    ui.set_page_tabs(model(tabs.into_iter().map(strings).collect()));
}

pub fn pick_tab(app: &Rc<App>, tab: i32) {
    app.ui().set_page_tab(tab);
}

pub fn season_at(app: &Rc<App>, index: usize) {
    let n = app.s.borrow().title.seasons.get(index).copied();
    if let Some(n) = n {
        season(app, n);
    }
}

/// Affiche l'avancée d'un téléchargement en cours pour ce titre.
fn watch_waiting(app: &Rc<App>) {
    let run = {
        let mut s = app.s.borrow_mut();
        s.title.waiting_run += 1;
        s.title.waiting_run
    };
    poll_waiting(app, run);
}

fn poll_waiting(app: &Rc<App>, run: u64) {
    let Some(item) = app.s.borrow().title.item.clone() else { return };
    let season = app.s.borrow().title.season;
    let mut query = format!("/api/waiting?type={}&id={}", item.kind, item.id);
    if item.kind == "tv" {
        query.push_str(&format!("&season={}&episode=1", season.max(1)));
    }
    let key = item.key();
    app::bg(
        move || net::get().get_json(&query),
        move |app, out| {
            if app.s.borrow().title.waiting_run != run {
                return;
            }
            let ui = app.ui();
            let mut page = ui.get_page();
            // Coupure passagère : on redemandera, tant qu'on attend quelque chose.
            let Ok(v) = out else {
                if !page.waiting.is_empty() || app.s.borrow().title.expected.as_ref().is_some_and(|x| x.0 == key) {
                    again(run);
                }
                return;
            };
            if v["ready"].is_string() {
                app.s.borrow_mut().title.expected = None;
                page.waiting = Default::default();
                ui.set_page(page);
                return home::refresh_data(app);
            }
            let Some(percent) = v["percent"].as_f64() else {
                // « Rien » juste après le lancement : le serveur ne l'a pas encore vu.
                let hold = match app.s.borrow_mut().title.expected.as_mut() {
                    Some((k, left)) if *k == key && *left > 0 => {
                        *left -= 1;
                        true
                    }
                    _ => false,
                };
                page.waiting = if hold { "En route vers la seedbox…".into() } else { Default::default() };
                page.waiting_progress = 0.0;
                ui.set_page(page);
                if hold {
                    again(run);
                }
                return;
            };
            app.s.borrow_mut().title.expected = None;
            let down = v["down"].as_f64().unwrap_or(0.0);
            let text = if v["finishing"].as_bool() == Some(true) {
                "Préparation de la lecture…".to_string()
            } else if v["paused"].as_bool() == Some(true) {
                format!("Téléchargement en pause ({percent:.0} %)")
            } else {
                format!("Téléchargement en cours : {percent:.0} % · {} Mo/s", format!("{:.1}", down / 1e6).replace('.', ","))
            };
            page.waiting = strings(text);
            page.waiting_progress = (percent / 100.0).clamp(0.0, 1.0) as f32;
            ui.set_page(page);
            again(run);
        },
    );
}

/// La même question dans cinq secondes, si la fiche n'a pas changé entre-temps.
fn again(run: u64) {
    slint::Timer::single_shot(Duration::from_secs(5), move || {
        app::with(|app| {
            if app.s.borrow().title.waiting_run == run {
                poll_waiting(app, run);
            }
        });
    });
}

/// Après le lecteur : progression et disponibilité à jour.
pub fn refresh(app: &Rc<App>) {
    paint_flags(app);
    if app.ui().get_screen() == "title" && !app.ui().get_episodes().iter().next().is_none() {
        paint_episodes(app);
    }
}

pub fn season(app: &Rc<App>, n: u32) {
    let Some(item) = app.s.borrow().title.item.clone() else { return };
    let run = {
        let mut s = app.s.borrow_mut();
        s.title.season = n;
        s.title.run
    };
    app.ui().set_season(n as i32);
    let at = app.s.borrow().title.seasons.iter().position(|&x| x == n).unwrap_or(0);
    app.ui().set_season_index(at as i32);
    app.ui().set_episodes(model(vec![]));
    app::bg(
        move || tmdb::get(&format!("/tv/{}/season/{n}", item.id), &[]),
        move |app, out| {
            {
                let s = app.s.borrow();
                if s.title.run != run || s.title.season != n {
                    return;
                }
            }
            match out {
                Ok(v) => {
                    app.s.borrow_mut().title.episodes = v["episodes"].as_array().cloned().unwrap_or_default();
                    paint_episodes(app);
                    paint_flags(app);
                }
                Err(e) => app.fail(&e),
            }
        },
    );
}

fn paint_episodes(app: &Rc<App>) {
    let rows: Vec<(Episode, Option<String>)> = {
        let s = app.s.borrow();
        let Some(item) = &s.title.item else { return };
        let key = item.key();
        let entry = s.library.get(&key);
        let progress = s.data.progress.get(&key);
        let season = s.title.season;
        s.title
            .episodes
            .iter()
            .filter_map(|e| {
                let n = e["episode_number"].as_u64()? as u32;
                let available = entry.is_some_and(|x| x.files.iter().any(|f| f.season == Some(season) && f.episode == Some(n)));
                let current = progress.is_some_and(|p| p.season == Some(season) && p.episode == Some(n));
                let ratio = progress.filter(|p| current && p.d > 0.0).map(|p| (p.t / p.d) as f32).unwrap_or(0.0);
                let mut meta = Vec::new();
                if let Some(m) = e["runtime"].as_u64().filter(|&m| m > 0) {
                    meta.push(minutes(m));
                }
                let aired = e["air_date"].as_str().unwrap_or_default();
                if !aired.is_empty() {
                    let mut parts = aired.split('-');
                    if let (Some(y), Some(m), Some(d)) = (parts.next(), parts.next(), parts.next()) {
                        meta.push(format!("{d}/{m}/{y}"));
                    }
                }
                if !available {
                    meta.push("à télécharger".into());
                }
                let episode = Episode {
                    n: n as i32,
                    title: strings(format!("{n}. {}", e["name"].as_str().unwrap_or("Épisode"))),
                    overview: strings(e["overview"].as_str().unwrap_or_default()),
                    meta: strings(meta.join(" · ")),
                    available,
                    progress: ratio,
                    current,
                    ..Default::default()
                };
                Some((episode, e["still_path"].as_str().map(String::from)))
            })
            .collect()
    };
    let ui = app.ui();
    ui.set_episodes(model(rows.iter().map(|r| r.0.clone()).collect()));
    paint_kept(app);
    let (run, season) = {
        let s = app.s.borrow();
        (s.title.run, s.title.season)
    };
    for (i, (_, path)) in rows.iter().enumerate() {
        let Some(path) = path else { continue };
        crate::img::load(tmdb::image(path, "w300"), 420, move |image| {
            app::with(|app| {
                {
                    let s = app.s.borrow();
                    if s.title.run != run || s.title.season != season {
                        return;
                    }
                }
                let list: ModelRc<Episode> = app.ui().get_episodes();
                if let Some(mut e) = list.row_data(i) {
                    e.image = image;
                    e.has_image = true;
                    list.set_row_data(i, e);
                }
            });
        });
    }
}

/// Le fichier à lire pour un titre : la reprise d'abord.
pub fn file_for(app: &Rc<App>, item: &Item, episode: Option<(u32, u32)>) -> Option<(LibFile, Option<u32>, Option<u32>)> {
    let s = app.s.borrow();
    let entry = s.library.get(&item.key())?;
    let prefer = s.me.pref("quality");
    let prefer = if prefer == "auto" { String::new() } else { prefer };
    let wanted = if item.kind == "tv" {
        episode
            .or_else(|| s.data.progress.get(&item.key()).and_then(|p| p.season.zip(p.episode)).filter(|&(se, ep)| entry.pick(Some(se), Some(ep), &prefer).is_some()))
            .or_else(|| entry.files.iter().filter_map(|f| f.season.zip(f.episode)).filter(|x| x.0 > 0).min())
    } else {
        None
    };
    let (season, ep) = match wanted {
        Some((se, ep)) => (Some(se), Some(ep)),
        None => (None, None),
    };
    entry.pick(season, ep, &prefer).map(|f| (f.clone(), season, ep))
}

pub fn play_item(app: &Rc<App>, item: Item) {
    match file_for(app, &item, None) {
        Some((file, season, episode)) => player::open(app, item, file.file, season, episode, None),
        None => open(app, item.key()),
    }
}

pub fn play(app: &Rc<App>) {
    let Some(item) = app.s.borrow().title.item.clone() else { return };
    play_item(app, item);
}

pub fn play_episode(app: &Rc<App>, n: u32) {
    let Some(item) = app.s.borrow().title.item.clone() else { return };
    let season = app.s.borrow().title.season;
    match file_for(app, &item, Some((season, n))) {
        Some((file, se, ep)) => player::open(app, item, file.file, se, ep, None),
        None => ask_download(app, Some(Want::Episode(n))),
    }
}

/// Ce qu'on proposerait de garder pour un film ou un épisode de la fiche.
fn wanted(app: &Rc<App>, item: &Item, episode: Option<(u32, u32)>) -> Option<offline::Want> {
    let (file, season, number) = file_for(app, item, episode)?;
    // Demander un épisode précis ne doit pas en donner un autre.
    if episode.is_some() && season.zip(number) != episode {
        return None;
    }
    let label = match season.zip(number) {
        Some((s, e)) => {
            let s2 = app.s.borrow();
            let name = s2.title.episodes.iter().find(|x| x["episode_number"].as_u64() == Some(e as u64)).and_then(|x| x["name"].as_str()).filter(|_| s2.title.season == s).unwrap_or("");
            if name.is_empty() { format!("S{s} E{e}") } else { format!("S{s} E{e} · {name}") }
        }
        None => String::new(),
    };
    Some(offline::Want { item: item.clone(), season, episode: number, label, file: file.file })
}

/// Le bouton « Hors ligne » d'un film.
pub fn keep(app: &Rc<App>) {
    let Some(item) = app.s.borrow().title.item.clone() else { return };
    if offline::kept(&item.key()) > 0 {
        return offline::open(app);
    }
    if let Some(want) = wanted(app, &item, None) {
        offline::ask(app, vec![want]);
    }
}

pub fn keep_episode(app: &Rc<App>, n: u32) {
    let Some(item) = app.s.borrow().title.item.clone() else { return };
    let season = app.s.borrow().title.season;
    if offline::kept(&offline::id_of(&item, Some(season), Some(n))) > 0 {
        return offline::open(app);
    }
    if let Some(want) = wanted(app, &item, Some((season, n))) {
        offline::ask(app, vec![want]);
    }
}

pub fn keep_season(app: &Rc<App>) {
    let Some(item) = app.s.borrow().title.item.clone() else { return };
    let (season, numbers) = {
        let s = app.s.borrow();
        (s.title.season, s.title.episodes.iter().filter_map(|e| e["episode_number"].as_u64()).map(|n| n as u32).collect::<Vec<_>>())
    };
    let wants: Vec<offline::Want> = numbers
        .into_iter()
        .filter(|&n| offline::kept(&offline::id_of(&item, Some(season), Some(n))) == 0)
        .filter_map(|n| wanted(app, &item, Some((season, n))))
        .collect();
    if wants.is_empty() {
        return offline::open(app);
    }
    offline::ask(app, wants);
}

/// Met à jour les marques « gardé » de la fiche ouverte.
pub fn paint_kept(app: &Rc<App>) {
    let ui = app.ui();
    if ui.get_screen() != "title" {
        return;
    }
    let (item, season) = {
        let s = app.s.borrow();
        (s.title.item.clone(), s.title.season)
    };
    let Some(item) = item else { return };
    let mut page = ui.get_page();
    let state = if item.kind == "movie" { offline::kept(&item.key()) } else { 0 };
    if page.kept != state {
        page.kept = state;
        ui.set_page(page);
    }
    let episodes = ui.get_episodes();
    for i in 0..episodes.row_count() {
        let Some(mut e) = episodes.row_data(i) else { continue };
        let state = offline::kept(&offline::id_of(&item, Some(season), Some(e.n as u32)));
        if e.kept != state {
            e.kept = state;
            episodes.set_row_data(i, e);
        }
    }
}

pub fn toggle_list(app: &Rc<App>) {
    let Some(item) = app.s.borrow().title.item.clone() else { return };
    home::set_listed(app, item);
}

pub fn toggle_like(app: &Rc<App>) {
    let Some(item) = app.s.borrow().title.item.clone() else { return };
    let key = item.key();
    let on = !app.s.borrow().data.liked(&key);
    {
        let mut s = app.s.borrow_mut();
        if on {
            s.data.likes.insert(key.clone(), json!(1));
        } else {
            s.data.likes.remove(&key);
        }
    }
    paint_flags(app);
    app::bg(
        move || net::get().post("/api/data/like", json!({ "key": key, "on": on })),
        |app, out| {
            if let Err(e) = out {
                app.fail(&e);
            }
        },
    );
}

fn read_follow(app: &Rc<App>, id: u64) {
    let run = app.s.borrow().title.run;
    app::bg(
        || net::get().get_json("/api/follows"),
        move |app, out| {
            if app.s.borrow().title.run != run {
                return;
            }
            let Ok(list) = out else { return };
            let ui = app.ui();
            let mut page = ui.get_page();
            page.followed = list.as_array().is_some_and(|a| a.iter().any(|x| x["id"].as_u64() == Some(id)));
            ui.set_page(page);
        },
    );
}

/// « Suivre » : le serveur télécharge tout seul les épisodes qui sortent à partir de maintenant.
pub fn toggle_follow(app: &Rc<App>) {
    let Some(item) = app.s.borrow().title.item.clone() else { return };
    let ui = app.ui();
    let mut page = ui.get_page();
    let on = !page.followed;
    page.followed = on;
    ui.set_page(page);
    let run = app.s.borrow().title.run;
    let id = item.id;
    app::bg(
        move || {
            if on {
                net::get().post("/api/follows", json!({ "item": { "id": item.id, "type": "tv", "title": item.title, "poster": item.poster, "genres": item.genres } }))
            } else {
                net::get().delete(&format!("/api/follows/{id}"))
            }
        },
        move |app, out| match out {
            Ok(_) => app.toast(if on { "Série suivie : les nouveaux épisodes arriveront tout seuls." } else { "Suivi arrêté." }),
            Err(e) => {
                if app.s.borrow().title.run == run {
                    let ui = app.ui();
                    let mut page = ui.get_page();
                    page.followed = !on;
                    ui.set_page(page);
                }
                app.fail(&e);
            }
        },
    );
}

/// « Ensemble » : on ouvre un salon sur ce qu'on allait lire.
pub fn together(app: &Rc<App>) {
    let Some(item) = app.s.borrow().title.item.clone() else { return };
    let Some((file, season, episode)) = file_for(app, &item, None) else {
        return app.toast("Ce titre doit d’abord être téléchargé.");
    };
    party::create(app, item, file.file, season, episode);
}

/* ---------- Versions à télécharger ---------- */

pub fn close_versions(app: &Rc<App>) {
    app.s.borrow_mut().title.versions_run += 1;
    app.ui().set_versions_open(false);
}

pub fn ask_download(app: &Rc<App>, want: Option<Want>) {
    let Some(item) = app.s.borrow().title.item.clone() else { return };
    if app.s.borrow().me.kid {
        return app.toast("Indisponible sur un profil enfant.");
    }
    let season = app.s.borrow().title.season.max(1);
    let want = want.unwrap_or(if item.kind == "movie" { Want::Movie } else { Want::Season });
    let (scope, extra, label) = match want {
        Want::Movie => ("movie", String::new(), item.title.clone()),
        Want::Episode(n) => ("episode", format!("&season={season}&episode={n}"), format!("{} · S{season} E{n}", item.title)),
        Want::Season => ("season", format!("&season={season}"), format!("{} · saison {season}", item.title)),
    };
    let run = {
        let mut s = app.s.borrow_mut();
        s.title.versions_run += 1;
        s.title.versions.clear();
        s.title.versions_run
    };
    let ui = app.ui();
    ui.set_versions(model(vec![]));
    ui.set_versions_title(strings(label));
    ui.set_versions_note("Recherche sur les indexeurs…".into());
    ui.set_versions_open(true);
    let query = format!("type={}&id={}&scope={scope}{extra}", item.kind, item.id);
    app::bg(
        || net::get().get_json("/api/indexers"),
        move |app, out| {
            if app.s.borrow().title.versions_run != run {
                return;
            }
            let indexers: Vec<u64> = match out {
                Ok(v) => v.as_array().map(|a| a.iter().filter(|x| x["enabled"].as_bool() != Some(false)).filter_map(|x| x["id"].as_u64()).collect()).unwrap_or_default(),
                Err(e) => {
                    app.ui().set_versions_note(strings(e.to_string()));
                    return;
                }
            };
            if indexers.is_empty() {
                app.ui().set_versions_note("Aucun indexeur n’est activé.".into());
                return;
            }
            let left = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(indexers.len()));
            for id in indexers {
                let query = format!("/api/sources?{query}&indexer={id}");
                let left = left.clone();
                app::bg(
                    move || net::get().get_json(&query),
                    move |app, out| {
                        let remaining = left.fetch_sub(1, std::sync::atomic::Ordering::SeqCst) - 1;
                        if app.s.borrow().title.versions_run != run {
                            return;
                        }
                        let failure = match out {
                            Ok(v) => {
                                if let Some(found) = v.as_array() {
                                    app.s.borrow_mut().title.versions.extend(found.iter().cloned());
                                }
                                None
                            }
                            Err(e) => Some(e),
                        };
                        paint_versions(app, remaining, failure);
                    },
                );
            }
        },
    );
}

fn score(v: &Value) -> f64 {
    let text = |k: &str| v[k].as_str().unwrap_or_default();
    let seeders = v["seeders"].as_f64().unwrap_or(0.0);
    let langs: Vec<&str> = v["lang"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let mut s = (1.0 + seeders).log2() * 12.0;
    s += match text("res") {
        "1080p" => 40.0,
        "2160p" => 8.0,
        "720p" => 4.0,
        _ => 0.0,
    };
    if langs.contains(&"MULTI") {
        s += 26.0;
    } else if langs.iter().any(|l| l.contains("VF")) {
        s += 14.0;
    }
    match text("source") {
        "WEB" | "BluRay" => s += 10.0,
        "CAM" => s -= 80.0,
        _ => {}
    }
    if seeders == 0.0 {
        s -= 60.0;
    }
    s
}

pub fn size(bytes: f64) -> String {
    if bytes >= 1e9 { format!("{} Go", format!("{:.1}", bytes / 1e9).replace('.', ",")) } else { format!("{:.0} Mo", bytes / 1e6) }
}

fn paint_versions(app: &Rc<App>, remaining: usize, failure: Option<Error>) {
    let ui = app.ui();
    let mut all = app.s.borrow().title.versions.clone();
    all.sort_by(|a, b| score(b).total_cmp(&score(a)));
    let rows: Vec<Version> = all
        .iter()
        .take(40)
        .map(|v| {
            let seeders = v["seeders"].as_u64().unwrap_or(0);
            let mut detail = vec![size(v["size"].as_f64().unwrap_or(0.0)), format!("{seeders} source{}", if seeders > 1 { "s" } else { "" })];
            let list = |k: &str| v[k].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")).unwrap_or_default();
            for extra in [list("lang"), list("hdr")] {
                if !extra.is_empty() {
                    detail.push(extra);
                }
            }
            Version {
                token: strings(v["token"].as_str().unwrap_or_default()),
                name: strings(v["title"].as_str().unwrap_or_default()),
                detail: strings(detail.join(" · ")),
                badge: strings(v["res"].as_str().unwrap_or_default()),
                safe: seeders > 0,
            }
        })
        .collect();
    let count = rows.len();
    let list = ui.get_versions();
    if let Some(list) = list.as_any().downcast_ref::<VecModel<Version>>() {
        list.set_vec(rows);
    }
    ui.set_versions_note(strings(if remaining > 0 {
        format!("{count} version{} · encore {remaining} indexeur{} à interroger…", if count > 1 { "s" } else { "" }, if remaining > 1 { "s" } else { "" })
    } else if count == 0 {
        failure.map(|e| e.to_string()).unwrap_or_else(|| "Rien trouvé pour l’instant.".into())
    } else {
        format!("{count} version{}, la mieux notée en premier", if count > 1 { "s" } else { "" })
    }));
}

pub fn pick_version(app: &Rc<App>, token: String) {
    close_versions(app);
    app.toast("Envoi à la seedbox…");
    let key = app.s.borrow().title.item.as_ref().map(|i| i.key()).unwrap_or_default();
    app::bg(
        move || net::get().post("/api/download", json!({ "token": token })),
        move |app, out| match out {
            Ok(v) => {
                app.s.borrow_mut().title.expected = Some((key, 12));
                app.toast(if v["already"].as_bool() == Some(true) { "Déjà en route : regarde l’avancée ici." } else { "C’est parti. La lecture sera prête dans un moment." });
                watch_waiting(app);
            }
            Err(e) => app.fail(&e),
        },
    );
}
