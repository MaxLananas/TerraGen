//! Durée probable d'une génération, d'après la zone et les générations déjà faites sur cet ordinateur.

use crate::{Result, net, paths};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Mètres couverts par une image de l'IGN, à 50 cm et à 20 cm par pixel.
const COARSE: f64 = 2048.;
const FINE: f64 = 819.;
/// Photos de rue par hectare dans Paris ; aucune dans bien des villages.
const DENSE: f64 = 100.;
const REMEMBERED: usize = 500;

/// Ce qui a été mesuré ici.
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct History {
    /// Secondes de calcul par hectare.
    compute: Option<f64>,
    /// Secondes d'attente des cartes et du relief, sans cache.
    network: Option<f64>,
    /// Photos de rue téléchargées par seconde.
    rate: Option<f64>,
    /// Zones déjà générées, donc en cache, et leur durée une fois en cache si elle est connue.
    zones: BTreeMap<String, Option<f64>>,
}

/// Mesures d'une génération terminée.
pub struct Run {
    pub seconds: f64,
    /// Attente des cartes et du relief.
    pub network: f64,
    /// Durée de l'étape des photos, et photos téléchargées pendant ce temps.
    pub photos: Option<(f64, usize)>,
    /// Rien n'a été téléchargé.
    pub warm: bool,
    /// Des photos manquent encore dans le cache.
    pub partial: bool,
}

pub struct Estimate {
    pub hectares: f64,
    pub images: usize,
    pub warm: bool,
    /// Secondes, au mieux et au pire.
    pub range: (f64, f64),
}

fn file() -> PathBuf {
    paths::cache_dir().join("mesures.json")
}

/// Largeur, hauteur et surface, en mètres.
fn measure(zone: &[[f64; 2]]) -> (f64, f64, f64) {
    let lat = zone.iter().map(|p| p[1]).sum::<f64>() / zone.len().max(1) as f64;
    let flat: Vec<[f64; 2]> =
        zone.iter().map(|p| [p[0] * 111_320. * lat.to_radians().cos(), p[1] * 111_200.]).collect();
    let span = |k: usize| {
        let (lo, hi) = flat.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p[k]), hi.max(p[k])));
        (hi - lo).max(0.)
    };
    // Depuis le premier sommet : les coordonnées, de l'ordre du million de mètres, mangeraient la précision.
    let from = flat.first().copied().unwrap_or_default();
    let turn = |a: [f64; 2], b: [f64; 2]| (a[0] - from[0]) * (b[1] - from[1]) - (b[0] - from[0]) * (a[1] - from[1]);
    let area = (0..flat.len()).map(|i| turn(flat[i], flat[(i + 1) % flat.len()])).sum::<f64>().abs() / 2.;
    (span(0), span(1), area)
}

fn key(zone: &[[f64; 2]]) -> String {
    zone.iter().map(|p| format!("{:.5},{:.5}", p[1], p[0])).collect::<Vec<_>>().join(" ")
}

impl History {
    pub fn load() -> History {
        std::fs::read(file()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        net::save(&file(), &serde_json::to_vec(self)?)
    }

    /// Retient une génération ; les plus récentes comptent davantage.
    pub fn learn(&mut self, zone: &[[f64; 2]], run: &Run) {
        let hectares = (measure(zone).2 / 1e4).max(0.05);
        let blend = |old: &mut Option<f64>, new: f64| {
            if new.is_finite() && new > 0. {
                *old = Some(old.map_or(new, |o| (o + new) / 2.));
            }
        };
        if run.warm {
            blend(&mut self.compute, run.seconds / hectares);
        } else {
            blend(&mut self.network, run.network);
            if let Some((seconds, count)) = run.photos.filter(|p| p.1 >= 20) {
                blend(&mut self.rate, count as f64 / seconds.max(0.1));
            }
        }
        if !run.partial {
            if self.zones.len() >= REMEMBERED {
                self.zones.pop_first();
            }
            let known = self.zones.entry(key(zone)).or_default();
            *known = if run.warm { Some(run.seconds) } else { *known };
        }
    }

    pub fn estimate(&self, zone: &[[f64; 2]]) -> Option<Estimate> {
        if zone.len() < 3 {
            return None;
        }
        let (w, h, area) = measure(zone);
        let hectares = area / 1e4;
        let tiles = |side: f64| ((w / side).ceil().max(1.) * (h / side).ceil().max(1.)) as usize;
        // Sol et dessus, deux fois : la zone, puis ses abords pour les photos ; couverture du sol et photo aérienne.
        let images = 5 * tiles(COARSE) + tiles(FINE);
        let work = |default: f64| self.compute.unwrap_or(default) * hectares + 1.;
        let known = self.zones.get(&key(zone));
        let range = match known {
            Some(Some(seconds)) => (0.8 * seconds, 1.4 * seconds),
            Some(None) => (0.6 * work(1.), 2. * work(4.)),
            None => {
                let network = |default: f64, slack: f64| self.network.map_or(default, |n| n * slack);
                let photos = DENSE * hectares / self.rate.unwrap_or(1.5);
                let many = (images as f64 / 12.).max(1.);
                (0.7 * work(1.) + network(4., 0.5) * many, 1.5 * work(4.) + network(90., 2.) * many + photos)
            }
        };
        Some(Estimate { hectares, images, warm: known.is_some(), range })
    }
}

impl std::fmt::Display for Estimate {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let source = if self.warm { "déjà en cache".into() } else { format!("{} images IGN à charger", self.images) };
        let (lo, hi) = (self.range.0.ceil(), self.range.1.ceil());
        let time = if hi < 90. {
            format!("{lo:.0} à {hi:.0} s")
        } else {
            format!("{} à {:.0} min", crate::progress::duration(lo).replace(" min", ""), (hi / 60.).ceil())
        };
        write!(f, "{:.1} ha, {source} : environ {time}", self.hectares)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZONE: [[f64; 2]; 4] = [[2.3385, 48.8862], [2.3405, 48.8862], [2.3405, 48.8874], [2.3385, 48.8874]];

    #[test]
    fn surface_et_fourchette() {
        let e = History::default().estimate(&ZONE).unwrap();
        assert!((e.hectares - 1.95).abs() < 0.05, "{}", e.hectares);
        assert!(e.images == 6 && !e.warm && e.range.0 < e.range.1);
        assert!(History::default().estimate(&ZONE[..2]).is_none());
    }

    /// La fourchette se resserre sur ce qui a été mesuré, et une zone en cache est annoncée bien plus courte.
    #[test]
    fn les_mesures_affinent_la_suite() {
        let mut past = History::default();
        let before = past.estimate(&ZONE).unwrap().range;
        let cold = Run { seconds: 80., network: 6., photos: Some((60., 180)), warm: false, partial: false };
        past.learn(&ZONE, &cold);
        assert!(past.estimate(&ZONE).unwrap().warm);
        past.learn(&ZONE, &Run { seconds: 4., network: 0., photos: None, warm: true, partial: false });
        assert_eq!(past.estimate(&ZONE).unwrap().range, (3.2, 5.6));
        let near = ZONE.map(|p| [p[0] + 0.01, p[1]]);
        let after = past.estimate(&near).unwrap().range;
        assert!(after.1 - after.0 < before.1 - before.0);
    }
}
