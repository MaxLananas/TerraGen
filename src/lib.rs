pub mod app;
pub mod bays;
pub mod build;
pub mod estimate;
pub mod ground;
pub mod gzip;
pub mod house;
pub mod ign;
pub mod job;
/// Parallélisation des boucles indépendantes (sans dépendance externe).
pub mod par;
pub mod map;
pub mod minecraft;
pub mod net;
pub mod palette;
pub mod paths;
pub mod photo;
pub mod progress;
pub mod projection;
pub mod relief;
mod roof;
pub mod schem;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;
pub mod street;
pub mod trace;
pub mod trees;
pub mod water;
