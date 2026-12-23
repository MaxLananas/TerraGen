//! Banc d'essai sur les vraies données : temps, réseau, mémoire et empreinte du résultat, cache froid puis chaud.
//!
//! `cargo test --release --test mesures -- --ignored --nocapture`

use sha1::{Digest, Sha1};
use std::io::Write;
use std::sync::Mutex;
use std::time::Instant;
use terragen::{app, minecraft, trace};

const ZONES: [(&str, [[f64; 2]; 4]); 2] = [
    ("Montmartre", [[2.3385, 48.8862], [2.3405, 48.8862], [2.3405, 48.8874], [2.3385, 48.8874]]),
    ("Sacré-Cœur", [[2.3418, 48.8846], [2.3444, 48.8846], [2.3444, 48.8876], [2.3418, 48.8876]]),
];

/// Écrit même si la sortie des tests est capturée ; sur GitHub, devient une annotation.
fn tell(text: &str) {
    let text = if std::env::var_os("GITHUB_ACTIONS").is_some() {
        format!("\n::notice::{}\n", text.replace('%', "%25").replace('\n', "%0A"))
    } else {
        format!("{text}\n")
    };
    let _ = std::io::stdout().write_all(text.as_bytes());
}

/// Temps de calcul cumulé (s) et pic de mémoire (Mo) du programme, sous Linux.
fn usage() -> (f64, f64) {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let after = stat.rsplit(')').next().unwrap_or("").split_whitespace().collect::<Vec<_>>();
    let ticks = |k: usize| after.get(k).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.);
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let peak = status.lines().find_map(|l| l.strip_prefix("VmHWM:")?.split_whitespace().next()?.parse::<f64>().ok());
    ((ticks(11) + ticks(12)) / 100., peak.unwrap_or(0.) / 1024.)
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore)]
fn zones_de_reference() {
    if minecraft::find_jar().is_none() {
        minecraft::download_jar().unwrap();
    }
    let reg = minecraft::load_registry(&minecraft::find_jar().unwrap()).unwrap();
    let cores = std::thread::available_parallelism().map_or(0, |n| n.get());
    for (name, zone) in ZONES {
        for state in ["froid", "chaud"] {
            trace::take();
            // « Remet à zéro » le pic de mémoire.
            let _ = std::fs::write("/proc/self/clear_refs", "5");
            let steps: Mutex<Vec<(String, Instant)>> = Mutex::default();
            let report = |step: &str, _: &str| {
                let mut steps = steps.lock().unwrap();
                if steps.last().is_none_or(|s| s.0 != step) {
                    steps.push((step.to_string(), Instant::now()));
                }
            };
            let path = std::env::temp_dir().join(format!("mesure-{name}-{state}.schem"));
            let (cpu, start) = (usage().0, Instant::now());
            let result = app::generate(&zone, 0, Some(&reg), &path, true, &report);
            let (wall, (end, peak)) = (start.elapsed().as_secs_f64(), usage());
            let mut text = format!("{name}, cache {state}, {cores} cœurs : {wall:.2} s, CPU {:.2} s, {peak:.0} Mo", end - cpu);
            match result {
                Ok(g) => {
                    let mut raw = Vec::new();
                    let file = std::fs::read(&path).unwrap();
                    std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&file[..]), &mut raw).unwrap();
                    let hash: String = Sha1::digest(&raw).iter().take(6).map(|b| format!("{b:02x}")).collect();
                    text += &format!(
                        "\nempreinte {hash}, {:?} blocs, {} bâtiments, {} arbres\n{}",
                        g.size,
                        g.buildings.len(),
                        g.trees,
                        g.warnings.join(" | ")
                    );
                }
                Err(e) => text += &format!("\nÉCHEC : {e}"),
            }
            let steps = steps.into_inner().unwrap();
            for (k, (step, at)) in steps.iter().enumerate() {
                let next = steps.get(k + 1).map_or(start.elapsed().as_secs_f64(), |s| (s.1 - start).as_secs_f64());
                text += &format!("\n  [{:.2}] {step}", next - (*at - start).as_secs_f64());
            }
            for (what, s) in trace::take() {
                text += &format!(
                    "\n  {what} : {} fois, {} échecs, {:.2} s cumulées, max {:.2} s, {:.2} Mo",
                    s.count,
                    s.failed,
                    s.seconds,
                    s.longest,
                    s.bytes as f64 / 1e6
                );
            }
            tell(&text);
        }
    }
}
