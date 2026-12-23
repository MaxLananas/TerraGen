//! Données de l'IGN (Géoplateforme) et d'OpenStreetMap.

use crate::job::{self, CancelOnDrop, Token};
use crate::net::{self, Kind};
use crate::{Result, par, trace};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const EARTH: f64 = 6378137.0;
const PIXEL: f64 = 0.5;
/// Côté maximal d'une image demandée à l'IGN ; au-delà, l'emprise est découpée.
const TILE: usize = 4096;
/// Images demandées en même temps.
const PARALLEL: usize = 4;

/// Emprise géographique en degrés.
#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    pub lon0: f64,
    pub lat0: f64,
    pub lon1: f64,
    pub lat1: f64,
}

pub struct Raster {
    x0: f64,
    y1: f64,
    px: f64,
    width: usize,
    height: usize,
    data: Vec<f32>,
}

/// Contours d'un bâtiment (extérieurs et cours), en longitude / latitude.
pub struct Footprint {
    pub rings: Vec<Vec<[f64; 2]>>,
    pub props: Value,
}

fn mercator(lon: f64, lat: f64) -> [f64; 2] {
    [EARTH * lon.to_radians(), EARTH * lat.to_radians().tan().asinh()]
}

/// Serveurs Overpass publics, le principal d'abord.
const OVERPASS: [&str; 4] = [
    "https://overpass-api.de/api/interpreter",
    "https://overpass.kumi.systems/api/interpreter",
    "https://overpass.private.coffee/api/interpreter",
    "https://maps.mail.ru/osm/tools/overpass/api/interpreter",
];
/// Dernier échec de chaque serveur : ceux qui viennent de faillir passent après les autres.
static FAILED: Mutex<[Option<Instant>; 4]> = Mutex::new([None; 4]);

/// Ordre des demandes. Le serveur principal refuse celles trop rapprochées : on y revient entre les autres.
fn turns(failed: &[Option<Instant>; 4], now: Instant) -> [usize; 6] {
    let mut order = [0, 1, 2, 3];
    order.sort_by_key(|&k| failed[k].filter(|t| now.duration_since(*t) < Duration::from_secs(300)));
    let [a, b, c, d] = order;
    [a, b, c, 0, d, 0]
}

/// Requête OpenStreetMap : plusieurs serveurs se relaient, le premier qui répond l'emporte.
pub fn openstreetmap(query: &str) -> Result<Value> {
    /// Silence au bout duquel on interroge aussi le serveur suivant.
    const SILENCE: Duration = Duration::from_secs(4);
    // Les serveurs surchargés renvoient parfois une page d'erreur avec un code 200.
    let valid = |data: &[u8]| {
        serde_json::from_slice::<Value>(data).ok().filter(|v| v["elements"].is_array() && v["remark"].is_null())
    };
    let data = net::cached(query, &|d| valid(d).is_some(), || {
        let (sender, receiver) = std::sync::mpsc::channel();
        // Les demandes encore en route s'arrêtent dès qu'une réponse est bonne.
        let race = CancelOnDrop(Token::child());
        let ask = |k: usize| {
            let server = OVERPASS[k];
            let (sender, query, token) = (sender.clone(), query.to_string(), race.0.clone());
            std::thread::spawn(move || {
                if let job::Outcome::Completed(data) = job::run(token, || net::post(server, &query)) {
                    let _ = sender.send((k, Some(data)));
                } else {
                    let _ = sender.send((k, None));
                }
            });
        };
        let note = |k: usize, at: Option<Instant>| FAILED.lock().unwrap_or_else(PoisonError::into_inner)[k] = at;
        let start = Instant::now();
        let turns = turns(&FAILED.lock().unwrap_or_else(PoisonError::into_inner), start);
        let (mut asked, mut answered, mut next) = (0, 0, start);
        while answered < turns.len() && start.elapsed() < Duration::from_secs(70) {
            job::check();
            // Un refus fait passer tout de suite au serveur suivant.
            if asked < turns.len() && (Instant::now() >= next || asked == answered) {
                ask(turns[asked]);
                asked += 1;
                next = Instant::now() + SILENCE;
            }
            let Ok((k, answer)) = receiver.recv_timeout(Duration::from_millis(50)) else { continue };
            answered += 1;
            if let Some(data) = answer.filter(|d| valid(d).is_some()) {
                note(k, None);
                return Ok(data);
            }
            note(k, Some(Instant::now()));
        }
        Err("aucun serveur OpenStreetMap ne répond".into())
    })?;
    valid(&data).ok_or_else(|| "réponse OpenStreetMap illisible".into())
}

/// Côté, en degrés, au-delà duquel un serveur Overpass n'a plus le temps de répondre.
const OSM_TILE: f64 = 0.03;

fn tiles(b: Bounds) -> Vec<Bounds> {
    let count = |span: f64| (span / OSM_TILE).ceil().max(1.) as usize;
    let (nx, ny) = (count(b.lon1 - b.lon0), count(b.lat1 - b.lat0));
    let (w, h) = ((b.lon1 - b.lon0) / nx as f64, (b.lat1 - b.lat0) / ny as f64);
    (0..ny)
        .flat_map(|j| (0..nx).map(move |i| (i as f64, j as f64)))
        .map(|(i, j)| Bounds {
            lon0: b.lon0 + i * w,
            lat0: b.lat0 + j * h,
            lon1: b.lon0 + (i + 1.) * w,
            lat1: b.lat0 + (j + 1.) * h,
        })
        .collect()
}

/// Requête OpenStreetMap sur une grande emprise, morceau par morceau ; chaque objet n'apparaît qu'une fois.
pub fn openstreetmap_tiles(b: Bounds, query: &dyn Fn(Bounds) -> String) -> Result<Value> {
    let tiles = tiles(b);
    if let [only] = tiles[..] {
        return openstreetmap(&query(only));
    }
    let queries: Vec<String> = tiles.iter().map(|t| query(*t)).collect();
    let mut seen = std::collections::HashSet::new();
    let mut elements = Vec::new();
    // Deux à la fois, ce qu'admet le serveur principal ; après un échec, les autres morceaux ne serviraient à rien.
    let failed = AtomicBool::new(false);
    let answers = par::each_on(2, tiles.len(), &|k| {
        if failed.load(Ordering::Relaxed) {
            return Err("aucun serveur OpenStreetMap ne répond".into());
        }
        let answer = openstreetmap(&queries[k]);
        failed.fetch_or(answer.is_err(), Ordering::Relaxed);
        answer
    });
    for answer in answers {
        let mut answer: Value = answer?;
        if let Some(Value::Array(found)) = answer.get_mut("elements").map(Value::take) {
            let new = |e: &Value| seen.insert((e["type"].as_str().map(str::to_string), e["id"].as_u64()));
            elements.extend(found.into_iter().filter(new));
        }
    }
    Ok(serde_json::json!({ "elements": elements }))
}

/// Position d'une adresse ou d'un couple « lat, lon », en longitude / latitude.
pub fn locate(query: &str) -> Result<[f64; 2]> {
    if let Some(at) = coordinates(query) {
        return Ok(at);
    }
    let url = format!("https://data.geopf.fr/geocodage/search?q={}&limit=1", net::escape(query));
    let json: Value = serde_json::from_slice(&net::download(&url, Kind::Json)?)?;
    let c = &json["features"][0]["geometry"]["coordinates"];
    Ok([c[0].as_f64().ok_or("adresse introuvable")?, c[1].as_f64().ok_or("adresse introuvable")?])
}

/// « lat, lon » et rien d'autre : « 10 rue Lepic 75018 » reste une adresse.
fn coordinates(query: &str) -> Option<[f64; 2]> {
    let words = query.split([',', ' ']).filter(|s| !s.is_empty());
    let numbers: Vec<f64> = words.map(str::parse).collect::<std::result::Result<_, _>>().ok()?;
    match numbers[..] {
        [lat, lon] if (-90. ..=90.).contains(&lat) && (-180. ..=180.).contains(&lon) => Some([lon, lat]),
        _ => None,
    }
}

/// Morceau d'une grande image : position et taille en pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Part {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

fn parts(width: usize, height: usize) -> Vec<Part> {
    let mut out = Vec::new();
    for y in (0..height).step_by(TILE) {
        for x in (0..width).step_by(TILE) {
            out.push(Part { x, y, w: TILE.min(width - x), h: TILE.min(height - y) });
        }
    }
    out
}

/// Demande une image WMS morceau par morceau et remet chaque pixel à sa place.
/// `decode` rend les octets bruts d'un morceau, `bytes` octets par pixel.
#[allow(clippy::too_many_arguments)]
fn mosaic(
    request: &str,
    format: &str,
    [x0, y1]: [f64; 2],
    px: f64,
    [width, height]: [usize; 2],
    kind: fn(usize) -> Kind,
    bytes: usize,
    decode: &(dyn Fn(Vec<u8>) -> Result<Vec<u8>> + Sync),
) -> Result<Vec<u8>> {
    let all = parts(width, height);
    let load = |p: &Part| -> Result<Vec<u8>> {
        let (left, top) = (x0 + p.x as f64 * px, y1 - p.y as f64 * px);
        let (right, bottom) = (left + p.w as f64 * px, top - p.h as f64 * px);
        let url = format!(
            "{request}&BBOX={left},{bottom},{right},{top}&WIDTH={}&HEIGHT={}&FORMAT={format}",
            p.w, p.h
        );
        let raw = decode(net::fetch(&url, kind(p.w * p.h))?)?;
        if raw.len() != p.w * p.h * bytes {
            return Err("image IGN incomplète".into());
        }
        Ok(raw)
    };
    if let [only] = all[..] {
        return load(&only);
    }
    // Chaque morceau est rangé dès son arrivée : un seul en retard ne retient pas les suivants.
    let out = Mutex::new(vec![0; width * height * bytes]);
    let (next, failed) = (AtomicUsize::new(0), AtomicBool::new(false));
    let work = || -> std::result::Result<(), String> {
        while !failed.load(Ordering::Relaxed) {
            let Some(p) = all.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
            let raw = load(p).map_err(|e| {
                failed.store(true, Ordering::Relaxed);
                e.to_string()
            })?;
            let mut out = out.lock().unwrap_or_else(PoisonError::into_inner);
            for (row, line) in raw.chunks_exact(p.w * bytes).enumerate() {
                let at = ((p.y + row) * width + p.x) * bytes;
                out[at..at + line.len()].copy_from_slice(line);
            }
        }
        Ok(())
    };
    std::thread::scope(|s| {
        let jobs: Vec<_> = (0..PARALLEL.min(all.len())).map(|_| par::spawn(s, work)).collect();
        jobs.into_iter().map(par::join).collect::<std::result::Result<Vec<()>, _>>()
    })?;
    Ok(out.into_inner().unwrap_or_else(PoisonError::into_inner))
}

/// Grille LiDAR HD : `MNT` (sol) ou `MNS` (dessus de tout), à 50 cm.
pub fn lidar(kind: &str, b: Bounds) -> Result<Raster> {
    grid(&format!("IGNF_LIDAR-HD_{kind}_ELEVATION.ELEVATIONGRIDCOVERAGE.WGS84G"), b)
        .map_err(|e| format!("grille {kind} : {e}").into())
}

/// Même grille d'après les relevés précédents, moins précis, pour les endroits que le LiDAR HD n'a pas encore.
pub fn older(kind: &str, b: Bounds) -> Result<Raster> {
    let layer = if kind == "MNS" { ".MNS" } else { "" };
    grid(&format!("ELEVATION.ELEVATIONGRIDCOVERAGE.HIGHRES{layer}"), b)
        .map_err(|e| format!("ancien {kind} : {e}").into())
}

fn grid(layer: &str, b: Bounds) -> Result<Raster> {
    let [x0, y0] = mercator(b.lon0, b.lat0);
    let [x1, y1] = mercator(b.lon1, b.lat1);
    let px = PIXEL / ((b.lat0 + b.lat1) / 2.).to_radians().cos();
    let (width, height) = (((x1 - x0) / px).ceil() as usize, ((y1 - y0) / px).ceil() as usize);
    let raw = mosaic(
        &format!(
            "https://data.geopf.fr/wms-r/wms?SERVICE=WMS&VERSION=1.3.0&REQUEST=GetMap\
             &LAYERS={layer}&STYLES=&CRS=EPSG:3857"
        ),
        "image/x-bil;bits=32",
        [x0, y1],
        px,
        [width, height],
        |pixels| Kind::Raw(4 * pixels),
        4,
        &Ok,
    )?;
    let data = raw.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
    Ok(Raster { x0, y1, px, width, height, data })
}

/// Image géoréférencée (photo aérienne, carte de couverture du sol).
pub struct Picture {
    x0: f64,
    y1: f64,
    px: f64,
    image: image::RgbImage,
}

/// Couche image de l'IGN dans l'emprise, à `size` mètres par pixel.
pub fn picture(layer: &str, b: Bounds, size: f64) -> Result<Picture> {
    let [x0, y0] = mercator(b.lon0, b.lat0);
    let [x1, y1] = mercator(b.lon1, b.lat1);
    let px = size / ((b.lat0 + b.lat1) / 2.).to_radians().cos();
    let (width, height) = (((x1 - x0) / px).ceil(), ((y1 - y0) / px).ceil());
    let (width, height) = (width as usize, height as usize);
    let raw = mosaic(
        &format!(
            "https://data.geopf.fr/wms-r/wms?SERVICE=WMS&VERSION=1.3.0&REQUEST=GetMap&LAYERS={layer}&STYLES=\
             &CRS=EPSG:3857"
        ),
        "image/png",
        [x0, y1],
        px,
        [width, height],
        |_| Kind::Image,
        3,
        &|data| Ok(trace::time("décodage PNG", || image::load_from_memory(&data))?.to_rgb8().into_raw()),
    )?;
    let image = image::RgbImage::from_raw(width as u32, height as u32, raw).ok_or("image IGN incomplète")?;
    Ok(Picture { x0, y1, px, image })
}

impl Picture {
    pub fn sample(&self, lon: f64, lat: f64) -> Option<[u8; 3]> {
        let [mx, my] = mercator(lon, lat);
        let (x, y) = ((mx - self.x0) / self.px, (self.y1 - my) / self.px);
        (x >= 0. && y >= 0.).then(|| self.image.get_pixel_checked(x as u32, y as u32).map(|p| p.0))?
    }
}

impl Raster {
    /// Altitude interpolée, `None` hors de la grille ou sans donnée.
    pub fn sample(&self, lon: f64, lat: f64) -> Option<f64> {
        let [mx, my] = mercator(lon, lat);
        let (x, y) = ((mx - self.x0) / self.px - 0.5, (self.y1 - my) / self.px - 0.5);
        if x < 0. || y < 0. || x >= (self.width - 1) as f64 || y >= (self.height - 1) as f64 {
            return None;
        }
        let (i, j) = (x as usize, y as usize);
        let (fx, fy) = (x.fract(), y.fract());
        let at = |i: usize, j: usize| {
            let v = self.data[j * self.width + i] as f64;
            (-500. ..9000.).contains(&v).then_some(v)
        };
        let top = at(i, j)? * (1. - fx) + at(i + 1, j)? * fx;
        let bottom = at(i, j + 1)? * (1. - fx) + at(i + 1, j + 1)? * fx;
        Some(top * (1. - fy) + bottom * fy)
    }
}

/// Le serveur rend au plus `PAGE` objets, sans ordre garanti d'une page à l'autre : une emprise trop riche est
/// coupée en quatre plutôt que feuilletée, pour n'en perdre aucun.
fn features(layer: &str, b: Bounds, depth: usize) -> Result<Vec<Value>> {
    const PAGE: usize = 5000;
    let url = format!(
        "https://data.geopf.fr/wfs/ows?SERVICE=WFS&VERSION=2.0.0&REQUEST=GetFeature\
         &OUTPUTFORMAT=application/json&SRSNAME=EPSG:4326&COUNT={PAGE}&TYPENAMES={layer}\
         &BBOX={},{},{},{},urn:ogc:def:crs:EPSG::4326",
        b.lat0, b.lon0, b.lat1, b.lon1
    );
    let mut json: Value = serde_json::from_slice(&net::fetch(&url, Kind::Json)?)?;
    let Some(Value::Array(found)) = json.get_mut("features").map(Value::take) else {
        return Err("réponse WFS inattendue".into());
    };
    if found.len() < PAGE {
        return Ok(found);
    }
    if depth == 8 {
        return Err(format!("trop d'objets au même endroit dans {layer}").into());
    }
    let quarters = quarters(b);
    let parts = par::each_on(2, 4, &|k| features(layer, quarters[k], depth + 1).map_err(|e| e.to_string()));
    Ok(parts.into_iter().collect::<std::result::Result<Vec<_>, _>>()?.concat())
}

fn quarters(b: Bounds) -> [Bounds; 4] {
    let (lon, lat) = ((b.lon0 + b.lon1) / 2., (b.lat0 + b.lat1) / 2.);
    [(b.lon0, lon, b.lat0, lat), (lon, b.lon1, b.lat0, lat), (b.lon0, lon, lat, b.lat1), (lon, b.lon1, lat, b.lat1)]
        .map(|(lon0, lon1, lat0, lat1)| Bounds { lon0, lat0, lon1, lat1 })
}

/// Bâtiments d'une couche WFS dans l'emprise.
pub fn buildings(layer: &str, b: Bounds) -> Result<Vec<Footprint>> {
    let mut features = features(layer, b, 0)?;
    // Un objet à cheval sur deux morceaux est rendu deux fois.
    let mut seen = std::collections::HashSet::new();
    features.retain(|f| seen.insert(f["geometry"].to_string()));
    let ring = |r: &Value| -> Vec<[f64; 2]> {
        r.as_array().into_iter().flatten().filter_map(|c| Some([c[0].as_f64()?, c[1].as_f64()?])).collect()
    };
    Ok(features
        .iter()
        .map(|f| {
            let coords = &f["geometry"]["coordinates"];
            let kind = f["geometry"]["type"].as_str().unwrap_or("");
            // Une ligne simple n'a qu'un niveau de listes, contre deux pour un polygone.
            if kind == "LineString" {
                return Footprint { rings: vec![ring(coords)], props: f["properties"].clone() };
            }
            let polygons: Vec<&Value> = match kind {
                "MultiPolygon" => coords.as_array().into_iter().flatten().collect(),
                _ => vec![coords],
            };
            Footprint {
                rings: polygons.iter().flat_map(|p| p.as_array().into_iter().flatten().map(ring)).collect(),
                props: f["properties"].clone(),
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn une_adresse_n_est_pas_une_position() {
        assert_eq!(coordinates("48.8862, 2.3385"), Some([2.3385, 48.8862]));
        assert_eq!(coordinates("48.8862 2.3385"), Some([2.3385, 48.8862]));
        assert_eq!(coordinates("10 rue Lepic 75018"), None);
        assert_eq!(coordinates("10 75001"), None);
    }

    #[test]
    fn un_serveur_en_panne_passe_apres_les_autres() {
        let now = Instant::now();
        assert_eq!(turns(&[None; 4], now), [0, 1, 2, 0, 3, 0]);
        let before = now.checked_sub(Duration::from_secs(20)).unwrap_or(now);
        assert_eq!(turns(&[Some(before), Some(now), None, None], now), [2, 3, 0, 0, 1, 0]);
        // Une panne ancienne est oubliée.
        assert_eq!(turns(&[Some(before), None, None, None], before + Duration::from_secs(301)), [0, 1, 2, 0, 3, 0]);
    }

    #[test]
    fn quatre_quarts_couvrent_l_emprise() {
        let b = Bounds { lon0: 2., lat0: 48., lon1: 4., lat1: 49. };
        let area = |b: &Bounds| (b.lon1 - b.lon0) * (b.lat1 - b.lat0);
        assert!((quarters(b).iter().map(area).sum::<f64>() - area(&b)).abs() < 1e-12);
        assert!(quarters(b).iter().all(|q| (area(q) - 0.5).abs() < 1e-12));
    }

    #[test]
    fn openstreetmap_est_decoupe_sans_trou() {
        let small = Bounds { lon0: 2.33, lat0: 48.88, lon1: 2.35, lat1: 48.89 };
        assert_eq!(tiles(small).len(), 1);
        let large = Bounds { lon0: 2.30, lat0: 48.85, lon1: 2.40, lat1: 48.92 };
        let all = tiles(large);
        assert_eq!(all.len(), 4 * 3);
        assert!((all[0].lon0 - large.lon0).abs() < 1e-9 && (all[11].lat1 - large.lat1).abs() < 1e-9);
        assert!((all[0].lon1 - all[1].lon0).abs() < 1e-9);
    }

    #[test]
    fn les_morceaux_couvrent_toute_l_image() {
        assert_eq!(parts(800, 600), [Part { x: 0, y: 0, w: 800, h: 600 }]);
        let all = parts(2 * TILE + 5, TILE + 1);
        assert_eq!(all.len(), 6);
        assert_eq!(all.iter().map(|p| p.w * p.h).sum::<usize>(), (2 * TILE + 5) * (TILE + 1));
    }
}

#[cfg(test)]
mod sonde {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn mer() {
        let mut out = String::new();
        for (name, lat, lon) in [
            ("Nice", 43.69422, 7.26881),
            ("Bonifacio", 41.38656, 9.15672),
            ("large Nice", 43.688, 7.268),
            ("Port-Vendres", 42.5190, 3.1065),
            ("Pilat", 44.588, -1.2145),
            ("Etretat", 49.7085, 0.1995),
            ("Tours", 47.39836, 0.68711),
            ("Avignon", 43.95197, 4.80730),
        ] {
            let b = Bounds { lon0: lon - 0.0004, lat0: lat - 0.0003, lon1: lon + 0.0004, lat1: lat + 0.0003 };
            out += &format!("== {name}\n");
            for years in ["2024-2026", "2021-2023"] {
                match picture(&format!("IGNF_COSIA_{years}"), b, 0.5) {
                    Ok(p) => {
                        let mut c = std::collections::HashMap::new();
                        p.image.pixels().for_each(|p| *c.entry(p.0).or_insert(0) += 1);
                        let mut c: Vec<_> = c.into_iter().collect();
                        c.sort_by_key(|c| -c.1);
                        let all: i32 = c.iter().map(|c| c.1).sum();
                        out += &format!("cosia {years} {:?}\n", c.iter().take(4).map(|c| (c.0, 100 * c.1 / all)).collect::<Vec<_>>());
                    }
                    Err(e) => out += &format!("cosia {years} {}\n", e.to_string().chars().take(100).collect::<String>()),
                }
            }
            for (kind, r) in [("hd", lidar("MNT", b)), ("mns", lidar("MNS", b)), ("ancien", older("MNT", b))] {
                if let Ok(r) = r {
                    let mut v = r.data.clone();
                    v.sort_by(f32::total_cmp);
                    let at = |q: usize| v[(v.len() - 1) * q / 10];
                    out += &format!("{kind} {:.2} {:.2} {:.2} {:.2} {:.2}\n", at(0), at(1), at(5), at(9), at(10));
                }
            }
            for layer in ["surface_hydrographique", "plan_d_eau", "limite_terre_mer", "zone_d_estran"] {
                match buildings(&format!("BDTOPO_V3:{layer}"), b) {
                    Ok(f) => {
                        let say = |f: &Footprint| format!("{}/{}/{}", f.props["nature"], f.props["type_de_limite"], f.rings.iter().map(Vec::len).sum::<usize>());
                        out += &format!("{layer} {:?}\n", f.iter().map(say).collect::<Vec<_>>());
                    }
                    Err(e) => out += &format!("{layer} {}\n", e.to_string().chars().take(60).collect::<String>()),
                }
            }
        }
        let _ = std::io::stdout().write_all(format!("\n::notice::{}\n", out.replace('%', "%25").replace('\n', "%0A")).as_bytes());
    }
}
