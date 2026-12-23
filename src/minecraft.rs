//! Textures et modèles du jeu, et maillage 3D du schematic, avec les modules de mc-exporter.

use crate::progress::Report;
use crate::{Result, ign, paths};
use mc_exporter::mesh::{ExportOptions, Progress, Selection, build_mesh};
use mc_exporter::preview::PreviewMesh;
use mc_exporter::{assets, registry::Registry, schem, world::Source};
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const MANIFEST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";

fn own_jar() -> PathBuf {
    paths::cache_dir().join("minecraft.jar")
}

/// Jar du jeu : celui du launcher officiel, sinon celui téléchargé par l'application.
pub fn find_jar() -> Option<PathBuf> {
    let jars = assets::list_jars(&assets::minecraft_dir());
    assets::pick_jar(&jars, None).map(|j| j.path).or_else(|| Some(own_jar()).filter(|p| p.is_file()))
}

/// Télécharge la dernière version du jeu depuis les serveurs de Mojang.
pub fn download_jar() -> Result<PathBuf> {
    let manifest: Value = serde_json::from_slice(&ign::download(MANIFEST)?)?;
    let release = &manifest["latest"]["release"];
    let versions = manifest["versions"].as_array().ok_or("liste des versions illisible")?;
    let version = versions.iter().find(|v| &v["id"] == release).ok_or("version introuvable")?;
    let details: Value = serde_json::from_slice(&ign::download(version["url"].as_str().ok_or("URL manquante")?)?)?;
    let client = &details["downloads"]["client"];
    let data = ign::download(client["url"].as_str().ok_or("URL manquante")?)?;
    let hash: String = Sha1::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    if client["sha1"] != hash.as_str() {
        return Err("le jar téléchargé est corrompu, réessaie".into());
    }
    ign::save(&own_jar(), &data)?;
    Ok(own_jar())
}

pub fn load_registry(jar: &Path) -> Result<Arc<Registry>> {
    Ok(Arc::new(Registry::new(Arc::new(assets::Assets::load(jar, &[])?))))
}

/// Relit le `.schem` exporté et le maille avec les vrais modèles de blocs.
pub fn mesh(reg: &Registry, path: &Path, report: Report) -> Result<Arc<PreviewMesh>> {
    const STEP: &str = "Aperçu 3D";
    report(STEP, "relecture du .schem");
    let s = schem::load(path, reg)?;
    let sel = Selection { x0: 0, y0: 0, z0: 0, x1: s.size[0] - 1, y1: s.size[1] - 1, z1: s.size[2] - 1 };
    let opts = ExportOptions {
        excluded: vec!["minecraft:structure_void".into()],
        clouds: false,
        render_entities: false,
        download_skins: false,
        ambient_occlusion: true,
        ..Default::default()
    };
    let (progress, finished) = (Progress::new(), AtomicBool::new(false));
    // mc-exporter compte son avancement sans prévenir : on le relève régulièrement.
    let mesh = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !finished.load(Ordering::Relaxed) {
                report(STEP, &format!("assemblage des blocs, {:.0} %", 100. * progress.fraction().min(1.)));
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let mesh = build_mesh(reg, &Source::Mem(Arc::new(s.world)), sel, &opts, &progress);
        finished.store(true, Ordering::Relaxed);
        mesh
    })?;
    report(STEP, "envoi à la carte graphique");
    Ok(Arc::new(PreviewMesh::build(reg, &mesh)))
}
