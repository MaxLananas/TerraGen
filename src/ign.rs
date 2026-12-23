//! Téléchargement des données IGN (Géoplateforme), avec cache disque.

use crate::{Result, paths};
use serde_json::Value;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::Path;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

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

static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        // L'IGN laisse parfois une demande sans réponse : mieux vaut la refaire que l'attendre.
        .timeout_recv_response(Some(Duration::from_secs(30)))
        // Pas de durée totale : une connexion lente finit son fichier, une connexion muette est relancée.
        .timeout_per_read(Some(Duration::from_secs(30)))
        .build()
        .into()
});

/// Octets reçus depuis le lancement, et téléchargements en cours.
static RECEIVED: AtomicU64 = AtomicU64::new(0);
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

pub fn traffic() -> (u64, usize) {
    (RECEIVED.load(Ordering::Relaxed), ACTIVE.load(Ordering::Relaxed))
}

/// Compte un téléchargement tant qu'il existe, même s'il échoue.
struct Active;

impl Active {
    fn new() -> Self {
        ACTIVE.fetch_add(1, Ordering::Relaxed);
        Active
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

fn body(mut response: ureq::http::Response<ureq::Body>) -> std::result::Result<Vec<u8>, ureq::Error> {
    let mut reader = response.body_mut().with_config().limit(200 << 20).reader();
    let (mut data, mut part) = (Vec::new(), vec![0; 1 << 16]);
    loop {
        let n = reader.read(&mut part)?;
        if n == 0 {
            return Ok(data);
        }
        RECEIVED.fetch_add(n as u64, Ordering::Relaxed);
        data.extend_from_slice(&part[..n]);
    }
}

pub fn download(url: &str) -> Result<Vec<u8>> {
    let _active = Active::new();
    let mut last = None;
    for attempt in 0..3 {
        std::thread::sleep(Duration::from_secs(attempt));
        match AGENT.get(url).call().and_then(body) {
            Ok(data) => return Ok(data),
            // 429 : trop de demandes à la fois, on réessaie.
            Err(e @ ureq::Error::StatusCode(400..=428 | 430..=499)) => return Err(e.into()),
            Err(e) => last = Some(e),
        }
    }
    Err(format!("téléchargement impossible : {}", last.unwrap()).into())
}

/// Écrit un fichier d'un bloc, pour ne jamais en laisser un à moitié écrit.
pub fn save(path: &Path, data: &[u8]) -> Result<()> {
    std::fs::create_dir_all(path.parent().unwrap())?;
    let tmp = path.with_extension(format!("{:?}.tmp", std::thread::current().id()));
    std::fs::write(&tmp, data)?;
    Ok(std::fs::rename(&tmp, path)?)
}

/// Télécharge une ressource IGN, avec cache disque.
pub fn fetch(url: &str) -> Result<Vec<u8>> {
    cached(url, || {
        let data = download(url)?;
        // L'IGN renvoie certaines erreurs en XML avec un code 200.
        if data.starts_with(b"<") {
            return Err(format!("réponse IGN : {}", String::from_utf8_lossy(&data)).into());
        }
        Ok(data)
    })
}

fn cached(key: &str, load: impl FnOnce() -> Result<Vec<u8>>) -> Result<Vec<u8>> {
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    let path = paths::cache_dir().join(format!("{:016x}", hasher.finish()));
    if let Ok(data) = std::fs::read(&path) {
        return Ok(data);
    }
    let data = load()?;
    save(&path, &data)?;
    Ok(data)
}

/// Requête OpenStreetMap, essayée sur plusieurs serveurs Overpass publics.
pub fn openstreetmap(query: &str) -> Result<Value> {
    const MAIN: &str = "https://overpass-api.de/api/interpreter";
    // Le serveur principal refuse les demandes trop rapprochées : on y revient entre les autres.
    const SERVERS: [&str; 9] = [
        MAIN,
        "https://overpass.kumi.systems/api/interpreter",
        MAIN,
        "https://overpass.private.coffee/api/interpreter",
        MAIN,
        "https://maps.mail.ru/osm/tools/overpass/api/interpreter",
        MAIN,
        MAIN,
        MAIN,
    ];
    // Les serveurs surchargés renvoient parfois une page d'erreur avec un code 200.
    let valid = |data: &[u8]| {
        serde_json::from_slice::<Value>(data).ok().filter(|v| v["elements"].is_array() && v["remark"].is_null())
    };
    let data = cached(query, || {
        // Souvent saturés : une demande toutes les 4 s, la première réponse gagne.
        let (sender, receiver) = std::sync::mpsc::channel();
        let ask = |server: &'static str| {
            let (sender, query) = (sender.clone(), query.to_string());
            std::thread::spawn(move || {
                let _active = Active::new();
                let sent = AGENT
                    .post(server)
                    .config()
                    .timeout_global(Some(Duration::from_secs(25)))
                    .build()
                    .header("User-Agent", concat!("terragen/", env!("CARGO_PKG_VERSION")))
                    .send_form([("data", query)])
                    .and_then(body);
                let _ = sender.send(sent.ok());
            });
        };
        let (start, mut asked, mut answered) = (std::time::Instant::now(), 0, 0);
        while answered < SERVERS.len() && start.elapsed() < Duration::from_secs(70) {
            let next = Duration::from_secs(4 * asked as u64);
            if asked < SERVERS.len() && start.elapsed() >= next {
                ask(SERVERS[asked]);
                asked += 1;
                continue;
            }
            let wait = if asked < SERVERS.len() { next - start.elapsed().min(next) } else { Duration::from_secs(25) };
            let Ok(answer) = receiver.recv_timeout(wait) else { continue };
            answered += 1;
            if let Some(data) = answer.filter(|d| valid(d).is_some()) {
                return Ok(data);
            }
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
    let mut seen = std::collections::HashSet::new();
    let mut elements = Vec::new();
    for tile in tiles {
        let mut answer = openstreetmap(&query(tile))?;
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
    let mut response =
        AGENT.get("https://data.geopf.fr/geocodage/search").query("q", query).query("limit", "1").call()?;
    let json: Value = serde_json::from_slice(&response.body_mut().read_to_vec()?)?;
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
fn mosaic(
    request: &str,
    format: &str,
    [x0, y1]: [f64; 2],
    px: f64,
    [width, height]: [usize; 2],
    bytes: usize,
    decode: &(dyn Fn(Vec<u8>) -> Result<Vec<u8>> + Sync),
) -> Result<Vec<u8>> {
    let all = parts(width, height);
    let load = |p: &Part| -> Result<Vec<u8>> {
        let (left, top) = (x0 + p.x as f64 * px, y1 - p.y as f64 * px);
        let (right, bottom) = (left + p.w as f64 * px, top - p.h as f64 * px);
        let raw = decode(fetch(&format!(
            "{request}&BBOX={left},{bottom},{right},{top}&WIDTH={}&HEIGHT={}&FORMAT={format}",
            p.w, p.h
        ))?)?;
        if raw.len() != p.w * p.h * bytes {
            return Err("image IGN incomplète".into());
        }
        Ok(raw)
    };
    if let [only] = all[..] {
        return load(&only);
    }
    let mut out = vec![0; width * height * bytes];
    for group in all.chunks(PARALLEL) {
        let loaded: Vec<Result<Vec<u8>>> = std::thread::scope(|s| {
            let jobs: Vec<_> = group.iter().map(|p| s.spawn(|| load(p))).collect();
            jobs.into_iter().map(|j| j.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
        });
        for (p, raw) in group.iter().zip(loaded) {
            for (row, line) in raw?.chunks_exact(p.w * bytes).enumerate() {
                let at = ((p.y + row) * width + p.x) * bytes;
                out[at..at + line.len()].copy_from_slice(line);
            }
        }
    }
    Ok(out)
}

/// Grille LiDAR HD : `MNT` (sol) ou `MNS` (dessus de tout), à 50 cm, élargie de `margin` mètres.
pub fn lidar(kind: &str, b: Bounds, margin: f64) -> Result<Raster> {
    let [left, bottom] = mercator(b.lon0, b.lat0);
    let [right, top] = mercator(b.lon1, b.lat1);
    let px = PIXEL / ((b.lat0 + b.lat1) / 2.).to_radians().cos();
    // Un nombre entier de pixels : la grille du centre reste la même, avec ou sans marge.
    let more = (margin / PIXEL).ceil() as usize;
    let (x0, y1) = (left - more as f64 * px, top + more as f64 * px);
    let across = |span: f64| (span / px).ceil() as usize + 2 * more;
    let (width, height) = (across(right - left), across(top - bottom));
    let raw = mosaic(
        &format!(
            "https://data.geopf.fr/wms-r/wms?SERVICE=WMS&VERSION=1.3.0&REQUEST=GetMap\
             &LAYERS=IGNF_LIDAR-HD_{kind}_ELEVATION.ELEVATIONGRIDCOVERAGE.WGS84G&STYLES=&CRS=EPSG:3857"
        ),
        "image/x-bil;bits=32",
        [x0, y1],
        px,
        [width, height],
        4,
        &Ok,
    )
    .map_err(|e| format!("grille {kind} : {e}"))?;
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
    // La photo est quinze fois plus légère en JPEG ; une carte à légende doit garder ses couleurs exactes.
    let format = if layer.starts_with("ORTHOIMAGERY") { "image/jpeg" } else { "image/png" };
    let raw = mosaic(
        &format!(
            "https://data.geopf.fr/wms-r/wms?SERVICE=WMS&VERSION=1.3.0&REQUEST=GetMap&LAYERS={layer}&STYLES=\
             &CRS=EPSG:3857"
        ),
        format,
        [x0, y1],
        px,
        [width, height],
        3,
        &|data| Ok(image::load_from_memory(&data)?.to_rgb8().into_raw()),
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

/// Bâtiments d'une couche WFS dans l'emprise.
pub fn buildings(layer: &str, b: Bounds) -> Result<Vec<Footprint>> {
    const PAGE: usize = 5000;
    let mut features = Vec::new();
    for page in 0.. {
        let mut url = format!(
            "https://data.geopf.fr/wfs/ows?SERVICE=WFS&VERSION=2.0.0&REQUEST=GetFeature\
             &OUTPUTFORMAT=application/json&SRSNAME=EPSG:4326&COUNT={PAGE}&TYPENAMES={layer}\
             &BBOX={},{},{},{},urn:ogc:def:crs:EPSG::4326",
            b.lat0, b.lon0, b.lat1, b.lon1
        );
        // La première page garde son adresse, donc le cache déjà sur disque.
        if page > 0 {
            url += &format!("&STARTINDEX={}", page * PAGE);
        }
        let mut json: Value = serde_json::from_slice(&fetch(&url)?)?;
        let Some(Value::Array(found)) = json.get_mut("features").map(Value::take) else {
            return Err("réponse WFS inattendue".into());
        };
        let full = found.len() >= PAGE;
        features.extend(found);
        if !full {
            break;
        }
    }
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
