//! Mesures de la génération en cours : durée, volume et échecs de chaque source et de chaque calcul coûteux.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

#[derive(Clone, Copy, Default, Debug)]
pub struct Stat {
    pub count: usize,
    pub failed: usize,
    /// Cumul sur tous les fils : peut dépasser la durée réelle.
    pub seconds: f64,
    pub longest: f64,
    pub bytes: u64,
}

static STATS: Mutex<BTreeMap<String, Stat>> = Mutex::new(BTreeMap::new());

pub fn record(name: &str, seconds: f64, bytes: usize, ok: bool) {
    let mut stats = STATS.lock().unwrap_or_else(PoisonError::into_inner);
    let s = stats.entry(name.to_string()).or_default();
    s.count += 1;
    s.failed += !ok as usize;
    s.seconds += seconds;
    s.longest = s.longest.max(seconds);
    s.bytes += bytes as u64;
}

/// Exécute `work` en le chronométrant.
pub fn time<T>(name: &str, work: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = work();
    record(name, start.elapsed().as_secs_f64(), 0, true);
    result
}

/// Rend les mesures et repart de zéro.
pub fn take() -> BTreeMap<String, Stat> {
    std::mem::take(&mut STATS.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Source d'une adresse : serveur, et couche demandée.
pub fn source(url: &str) -> String {
    let host = url.split("://").nth(1).unwrap_or(url).split('/').next().unwrap_or("");
    let layer = ["LAYERS=", "TYPENAMES=", "datasets/"]
        .iter()
        .find_map(|k| url.split_once(k))
        .map_or("", |(_, rest)| rest.split(['&', '/']).next().unwrap_or(""));
    if layer.is_empty() { host.to_string() } else { format!("{host} {layer}") }
}
