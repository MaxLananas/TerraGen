//! Nuage de points LiDAR HD : le seul relevé qui voie sous les ponts et sur leurs côtés.
//!
//! Une dalle d'un kilomètre pèse cent mégaoctets, mais elle est rangée en arbre (format COPC) : on ne lit que les
//! morceaux qui touchent l'emprise demandée.

use crate::ign::{self, Bounds};
use crate::net;
use crate::{Result, par};
use laz::LazVlr;
use laz::record::{LayeredPointRecordDecompressor, RecordDecompressor};
use std::io::Cursor;

#[derive(Clone, Copy, Debug)]
pub struct Point {
    /// Lambert 93, en mètres.
    pub x: f64,
    pub y: f64,
    /// Altitude.
    pub z: f64,
    pub class: u8,
}

/// Classes de l'IGN.
pub const WATER: u8 = 9;
pub const DECK: u8 = 17;

/// Longitude / latitude → Lambert 93.
pub fn lambert([lon, lat]: [f64; 2]) -> [f64; 2] {
    const E: f64 = 0.081_819_191_042_815_8;
    const N: f64 = 0.725_607_765_053_267_1;
    const C: f64 = 11_754_255.426_096;
    let phi = lat.to_radians().sin();
    let iso = phi.atanh() - E * (E * phi).atanh();
    let (r, a) = (C * (-N * iso).exp(), N * (lon - 3.).to_radians());
    [700_000. + r * a.sin(), 12_655_612.049_876 - r * a.cos()]
}

/// L'inverse de `lambert`.
pub fn geo([x, y]: [f64; 2]) -> [f64; 2] {
    const E: f64 = 0.081_819_191_042_815_8;
    const N: f64 = 0.725_607_765_053_267_1;
    const C: f64 = 11_754_255.426_096;
    let (dx, dy) = (x - 700_000., 12_655_612.049_876 - y);
    let iso = -(dx.hypot(dy) / C).ln() / N;
    let phi = (0..6).fold(iso.tanh(), |phi, _| (iso + E * (E * phi).atanh()).tanh());
    [3. + (dx.atan2(dy) / N).to_degrees(), phi.asin().to_degrees()]
}

fn number<const K: usize>(data: &[u8], at: usize) -> Result<[u8; K]> {
    Ok(data.get(at..at + K).ok_or("nuage de points illisible")?.try_into()?)
}

fn real(data: &[u8], at: usize) -> Result<f64> {
    Ok(f64::from_le_bytes(number(data, at)?))
}

/// Vrai si un lieu, en Lambert 93, est à moins de cette distance de ce qu'on cherche.
pub type Near<'a> = &'a (dyn Fn([f64; 2], f64) -> bool + Sync);

/// Distance d'un point à une ligne brisée.
pub fn distance(p: [f64; 2], line: &[[f64; 2]]) -> f64 {
    let to = |a: [f64; 2], b: [f64; 2]| {
        let (d, e) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
        let t = ((d[0] * e[0] + d[1] * e[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-9)).clamp(0., 1.);
        (e[0] - t * d[0]).hypot(e[1] - t * d[1])
    };
    line.windows(2).map(|s| to(s[0], s[1])).fold(f64::MAX, f64::min)
}

/// Points de l'emprise, au plus près de ce que `near` désigne.
pub fn points(b: Bounds, near: Near) -> Result<Vec<Point>> {
    let mut out = Vec::new();
    for tile in ign::buildings("IGNF_LIDAR-HD_METADONNEE:metadata", b)? {
        if let Some(url) = tile.props["url_npl"].as_str() {
            out.extend(read(url, b, near)?);
        }
    }
    Ok(out)
}

/// Écart toléré entre deux morceaux demandés ensemble, et taille maximale d'une demande.
const GAP: u64 = 100_000;
const BUNCH: u64 = 4_000_000;

struct Node {
    offset: u64,
    size: usize,
    count: usize,
}

fn read(url: &str, b: Bounds, near: Near) -> Result<Vec<Point>> {
    let corners = [[b.lon0, b.lat0], [b.lon0, b.lat1], [b.lon1, b.lat0], [b.lon1, b.lat1]].map(lambert);
    let side = |k: usize| corners.iter().fold((f64::MAX, f64::MIN), |(lo, hi), c| (lo.min(c[k]), hi.max(c[k])));
    let (xs, ys) = (side(0), side(1));

    let head = net::part(url, 0, 4096)?;
    if head.get(..4) != Some(b"LASF") || head.get(377..381) != Some(b"copc") {
        return Err("nuage de points sans index".into());
    }
    let record = u16::from_le_bytes(number(&head, 105)?) as usize;
    let (scale, shift) = (
        [real(&head, 131)?, real(&head, 139)?, real(&head, 147)?],
        [real(&head, 155)?, real(&head, 163)?, real(&head, 171)?],
    );
    let info = 375 + 54;
    let (cx, cy, half) = (real(&head, info)?, real(&head, info + 8)?, real(&head, info + 24)?);
    let root = (u64::from_le_bytes(number(&head, info + 40)?), u64::from_le_bytes(number(&head, info + 48)?));
    // Description de la compression, parmi les en-têtes.
    let (mut at, vlrs) = (375, u32::from_le_bytes(number(&head, 100)?));
    let mut packing = None;
    for _ in 0..vlrs {
        let (id, size) = (u16::from_le_bytes(number(&head, at + 18)?), u16::from_le_bytes(number(&head, at + 20)?));
        if id == 22204 {
            packing = LazVlr::from_buffer(head.get(at + 54..at + 54 + size as usize).ok_or("en-tête trop long")?).ok();
        }
        at += 54 + size as usize;
    }
    let packing = packing.ok_or("compression inconnue")?;

    let mut nodes = Vec::new();
    let mut pages = vec![root];
    while let Some((offset, size)) = pages.pop() {
        let page = net::part(url, offset, size as usize)?;
        for e in page.chunks_exact(32) {
            let int = |k: usize| i32::from_le_bytes([e[k], e[k + 1], e[k + 2], e[k + 3]]);
            let (level, x, y) = (int(0), int(4) as f64, int(8) as f64);
            let width = 2. * half / 2f64.powi(level);
            let (x, y) = (cx - half + x * width, cy - half + y * width);
            if x > xs.1
                || x + width < xs.0
                || y > ys.1
                || y + width < ys.0
                || !near([x + width / 2., y + width / 2.], width * 0.7072)
            {
                continue;
            }
            let (offset, size, count) = (u64::from_le_bytes(e[16..24].try_into()?), int(24), int(28));
            match count {
                -1 => pages.push((offset, size as u64)),
                0 => {}
                _ => nodes.push(Node { offset, size: size as usize, count: count as usize }),
            }
        }
    }
    // Le serveur freine les demandes nombreuses : les morceaux presque voisins dans le fichier partent ensemble.
    nodes.sort_unstable_by_key(|n| n.offset);
    let mut groups: Vec<std::ops::Range<usize>> = Vec::new();
    for k in 0..nodes.len() {
        let end = nodes[k].offset + nodes[k].size as u64;
        match groups.last_mut() {
            Some(g)
                if nodes[k].offset <= nodes[k - 1].offset + nodes[k - 1].size as u64 + GAP
                    && end - nodes[g.start].offset <= BUNCH =>
            {
                g.end = k + 1;
            }
            _ => groups.push(k..k + 1),
        }
    }
    let unpack = |node: &Node, data: &[u8]| -> std::result::Result<Vec<Point>, String> {
        let mut stream = LayeredPointRecordDecompressor::new(Cursor::new(data));
        stream.set_fields_from(packing.items()).map_err(|e| e.to_string())?;
        let mut raw = vec![0; record];
        let mut out = Vec::new();
        for _ in 0..node.count {
            stream.decompress_next(&mut raw).map_err(|e| e.to_string())?;
            let v = |k: usize| {
                i32::from_le_bytes([raw[4 * k], raw[4 * k + 1], raw[4 * k + 2], raw[4 * k + 3]]) as f64 * scale[k]
                    + shift[k]
            };
            let p = Point { x: v(0), y: v(1), z: v(2), class: raw[16] };
            if p.x >= xs.0 && p.x <= xs.1 && p.y >= ys.0 && p.y <= ys.1 && near([p.x, p.y], 0.) {
                out.push(p);
            }
        }
        Ok(out)
    };
    let read = |k: usize| -> std::result::Result<Vec<Point>, String> {
        let group = &nodes[groups[k].clone()];
        let (from, last) = (group[0].offset, &group[group.len() - 1]);
        let data = net::part(url, from, (last.offset - from) as usize + last.size).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for node in group {
            let at = (node.offset - from) as usize;
            out.extend(unpack(node, data.get(at..at + node.size).ok_or("morceaux mal rangés")?)?);
        }
        Ok(out)
    };
    let found = par::each_on(6, groups.len(), &read);
    Ok(found.into_iter().collect::<std::result::Result<Vec<_>, _>>()?.concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_lambert() {
        // Origine de la projection, puis la tour Eiffel.
        let [x, y] = lambert([3., 46.5]);
        assert!((x - 700_000.).abs() < 0.01 && (y - 6_600_000.).abs() < 0.01, "{x} {y}");
        let [x, y] = lambert([2.294_481, 48.858_37]);
        assert!((x - 648_237.).abs() < 2. && (y - 6_862_271.).abs() < 3., "{x} {y}");
        let [lon, lat] = geo([x, y]);
        assert!((lon - 2.294_481).abs() < 1e-8 && (lat - 48.858_37).abs() < 1e-8, "{lon} {lat}");
    }
}
