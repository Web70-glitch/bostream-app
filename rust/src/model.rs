//! Les objets échangés avec le serveur et avec TMDB.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Item {
    pub id: u64,
    #[serde(rename = "type")]
    pub kind: String,
    pub title: String,
    pub overview: String,
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    pub date: String,
    pub year: String,
    pub vote: f64,
    pub votes: f64,
    pub genres: Vec<u64>,
    /// Langue d'origine, quand TMDB la donne.
    #[serde(deserialize_with = "text_or_empty")]
    pub lang: String,
}

/// Une valeur inattendue ne doit pas faire échouer toute une liste.
fn text_or_empty<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Value::deserialize(d)?.as_str().unwrap_or_default().to_string())
}

impl Item {
    pub fn key(&self) -> String {
        format!("{}-{}", self.kind, self.id)
    }

    /// Une fiche telle que TMDB la renvoie, ramenée à la forme du site.
    pub fn from_tmdb(v: &Value, fallback: &str) -> Option<Item> {
        let kind = v["media_type"].as_str().unwrap_or(fallback).to_string();
        if kind != "movie" && kind != "tv" {
            return None;
        }
        let id = v["id"].as_u64()?;
        let text = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        let date = text("release_date").or_else(|| text("first_air_date")).unwrap_or_default();
        let genres = match v["genre_ids"].as_array() {
            Some(a) => a.iter().filter_map(Value::as_u64).collect(),
            None => v["genres"].as_array().map(|a| a.iter().filter_map(|g| g["id"].as_u64()).collect()).unwrap_or_default(),
        };
        Some(Item {
            id,
            kind,
            title: text("title").or_else(|| text("name")).unwrap_or_default(),
            overview: text("overview").unwrap_or_default(),
            poster: text("poster_path"),
            backdrop: text("backdrop_path"),
            year: date.chars().take(4).collect(),
            date,
            vote: v["vote_average"].as_f64().unwrap_or(0.0),
            votes: v["vote_count"].as_f64().unwrap_or(0.0),
            genres,
            lang: text("original_language").unwrap_or_default(),
        })
    }

    /// Même règle que le site pour les profils enfant.
    pub fn for_kids(&self) -> bool {
        let has = |ids: &[u64]| self.genres.iter().any(|g| ids.contains(g));
        // Une série animée sans « Famille » ni « Jeunesse » vise en général les adultes (hors anime).
        let adult_cartoon = self.kind == "tv" && has(&[16]) && !has(&[10751, 10762]) && !self.lang.is_empty() && self.lang != "ja";
        has(&[16, 10751, 10762]) && !has(&[27, 53, 80, 10752, 10749]) && !adult_cartoon
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub avatar: Option<String>,
    pub kid: bool,
    pub locked: bool,
    pub prefs: Value,
}

impl Profile {
    pub fn pref(&self, key: &str) -> String {
        self.prefs[key].as_str().unwrap_or_default().to_string()
    }
    pub fn flag(&self, key: &str, fallback: bool) -> bool {
        self.prefs[key].as_bool().unwrap_or(fallback)
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Progress {
    pub item: Item,
    pub t: f64,
    pub d: f64,
    pub file: Option<String>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub at: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct UserData {
    pub list: Vec<Item>,
    pub likes: std::collections::HashMap<String, Value>,
    pub progress: std::collections::HashMap<String, Progress>,
    /// Ce qui a déjà été regardé, même retiré de « Continuer à regarder ».
    pub seen: std::collections::HashMap<String, Value>,
}

impl UserData {
    pub fn liked(&self, key: &str) -> bool {
        self.likes.get(key).and_then(Value::as_i64).unwrap_or(0) > 0
    }
    pub fn listed(&self, key: &str) -> bool {
        self.list.iter().any(|x| x.key() == key)
    }
    /// « Continuer à regarder », du plus récent au plus ancien.
    pub fn resume(&self) -> Vec<&Progress> {
        let mut all: Vec<&Progress> = self.progress.values().collect();
        all.sort_by(|a, b| b.at.total_cmp(&a.at));
        all.truncate(20);
        all
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct LibFile {
    pub file: String,
    pub name: String,
    pub res: Option<String>,
    pub hdr: Value,
    pub audio: Value,
    pub season: Option<u32>,
    pub episode: Option<u32>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct LibEntry {
    pub key: String,
    pub files: Vec<LibFile>,
}

impl LibEntry {
    /// Le fichier à lire : la qualité préférée d'abord, sinon la plus haute (comme le site).
    pub fn pick(&self, season: Option<u32>, episode: Option<u32>, prefer: &str) -> Option<&LibFile> {
        let rank = |f: &LibFile| {
            let res = f.res.as_deref().unwrap_or("");
            if !prefer.is_empty() && res == prefer {
                return 9;
            }
            match res {
                "2160p" => 4,
                "1080p" => 3,
                "720p" => 2,
                _ => 1,
            }
        };
        self.files
            .iter()
            .filter(|f| match (season, episode) {
                (Some(s), Some(e)) => f.season == Some(s) && f.episode == Some(e),
                _ => true,
            })
            .max_by_key(|f| rank(f))
    }
}
