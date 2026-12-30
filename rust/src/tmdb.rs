//! TMDB, interrogé comme le fait le site. La clé est lue sur le serveur, jamais écrite dans l'application.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::model::Item;
use crate::net::{self, Error, Res, enc};

static KEY: Mutex<String> = Mutex::new(String::new());
static CACHE: Mutex<Option<HashMap<String, (Instant, Value)>>> = Mutex::new(None);

fn key() -> Res<String> {
    let known = KEY.lock().unwrap().clone();
    if !known.is_empty() {
        return Ok(known);
    }
    let (status, bytes) = net::get().raw("GET", "/js/config.js", None)?;
    let text = String::from_utf8_lossy(&bytes);
    let found = text
        .split_once("apiKey:")
        .and_then(|(_, rest)| rest.split_once('\''))
        .and_then(|(_, rest)| rest.split_once('\''))
        .map(|(k, _)| k.to_string());
    match found {
        Some(k) if status == 200 && !k.is_empty() => {
            *KEY.lock().unwrap() = k.clone();
            Ok(k)
        }
        _ => Err(Error::Server(status, "Le catalogue est indisponible".into())),
    }
}

/// Oublie la clé et le cache (changement de serveur).
pub fn reset() {
    KEY.lock().unwrap().clear();
    *CACHE.lock().unwrap() = None;
}

pub fn get(path: &str, params: &[(&str, &str)]) -> Res<Value> {
    let mut query = String::from("language=fr-FR&region=FR");
    for (k, v) in params {
        query.push_str(&format!("&{k}={}", enc(v)));
    }
    let id = format!("{path}?{query}");
    if let Some((at, v)) = CACHE.lock().unwrap().get_or_insert_default().get(&id)
        && at.elapsed() < Duration::from_secs(900)
    {
        return Ok(v.clone());
    }
    let url = format!("https://api.themoviedb.org/3{path}?api_key={}&{query}", key()?);
    let value = net::get().get_json(&url)?;
    let mut cache = CACHE.lock().unwrap();
    let cache = cache.get_or_insert_default();
    if cache.len() > 200 {
        cache.clear();
    }
    cache.insert(id, (Instant::now(), value.clone()));
    Ok(value)
}

pub fn list(path: &str, params: &[(&str, &str)], kind: &str) -> Res<Vec<Item>> {
    let v = get(path, params)?;
    Ok(items(&v["results"], kind))
}

pub fn items(array: &Value, kind: &str) -> Vec<Item> {
    array.as_array().map(|a| a.iter().filter_map(|x| Item::from_tmdb(x, kind)).filter(|x| !x.title.is_empty()).collect()).unwrap_or_default()
}

/// L'adresse d'une image TMDB.
pub fn image(path: &str, size: &str) -> String {
    format!("https://image.tmdb.org/t/p/{size}{path}")
}
