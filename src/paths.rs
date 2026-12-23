use std::path::PathBuf;

/// Dossier de l'application : données IGN, tuiles, jar du jeu et dernier résultat.
pub fn cache_dir() -> PathBuf {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    var(if cfg!(windows) { "LOCALAPPDATA" } else { "XDG_CACHE_HOME" })
        .or_else(|| var("HOME").map(|h| h.join(".cache")))
        .unwrap_or_else(std::env::temp_dir)
        .join("terragen")
}
