//! Avancement affiché pendant le calcul.

use std::sync::Mutex;

/// Reçoit l'étape en cours et son détail ; un nouveau titre termine l'étape précédente.
pub type Report<'a> = &'a (dyn Fn(&str, &str) + Sync);

/// Téléchargements simultanés d'une étape : affiche ceux qu'on attend encore.
pub struct Waiting<'a> {
    report: Report<'a>,
    step: &'static str,
    left: Mutex<Vec<&'static str>>,
}

impl<'a> Waiting<'a> {
    pub fn new(report: Report<'a>, step: &'static str, names: &[&'static str]) -> Self {
        report(step, &names.join(", "));
        Waiting { report, step, left: Mutex::new(names.to_vec()) }
    }

    pub fn done(&self, name: &str) {
        let mut left = self.left.lock().unwrap();
        left.retain(|n| *n != name);
        // Le verrou est gardé jusqu'à l'envoi : deux fins simultanées restent dans l'ordre.
        (self.report)(self.step, &left.join(", "));
    }

    /// Exécute `work`, puis raye `name` de la liste.
    pub fn track<T>(&self, name: &str, work: impl FnOnce() -> T) -> T {
        let result = work();
        self.done(name);
        result
    }
}
