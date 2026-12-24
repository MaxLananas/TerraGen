//! Nuage de points le long d'une ligne, en texte : x y z classe. `nuage <largeur> <lat,lon> <lat,lon>...`
use std::io::Write;
use terragen::{cloud, ign::Bounds};

fn main() -> terragen::Result<()> {
    let mut args = std::env::args().skip(1);
    let reach = args.next().ok_or("largeur ?")?.parse::<f64>()? / 2.;
    let point = |a: String| Some(a.split_once(',').and_then(|(a, b)| Some([b.parse().ok()?, a.parse().ok()?]))?);
    let line: Vec<[f64; 2]> = args.filter_map(point).collect();
    let end = |k: usize, f: fn(f64, f64) -> f64, from: f64| line.iter().map(|p| p[k]).fold(from, f);
    let b = Bounds {
        lon0: end(0, f64::min, 999.) - 4e-4,
        lon1: end(0, f64::max, -999.) + 4e-4,
        lat0: end(1, f64::min, 999.) - 3e-4,
        lat1: end(1, f64::max, -999.) + 3e-4,
    };
    let track: Vec<[f64; 2]> = line.iter().map(|p| cloud::lambert(*p)).collect();
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    for p in cloud::points(b, &|p, r| cloud::distance(p, &track) < reach + r)? {
        writeln!(out, "{:.2} {:.2} {:.2} {}", p.x, p.y, p.z, p.class)?;
    }
    terragen::trace::take()
        .iter()
        .for_each(|(n, s)| eprintln!("{:.1}s {}x {:.0}Mo {n}", s.seconds, s.count, s.bytes as f64 / 1e6));
    Ok(())
}
