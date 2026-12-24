//! Annulation d'une génération, d'un bout à l'autre du calcul.
//!
//! Chaque fil connaît le jeton de sa tâche ; `check` déroule la pile jusqu'à `run` dès qu'il est levé. Rien n'est
//! rendu à moitié calculé, et un même `check` sert dans les fonctions qui ne renvoient pas de `Result`.

use crate::Result;
use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

#[derive(Clone, Default)]
pub struct Token(Arc<Flag>);

#[derive(Default)]
struct Flag {
    raised: AtomicBool,
    parent: Option<Token>,
}

impl Token {
    /// S'arrête avec la tâche en cours, ou seul.
    pub fn child() -> Token {
        Token(Arc::new(Flag { raised: AtomicBool::new(false), parent: current() }))
    }

    pub fn cancel(&self) {
        self.0.raised.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.0.raised.load(Ordering::Relaxed) || self.0.parent.as_ref().is_some_and(Token::cancelled)
    }
}

/// Lève le jeton en sortant de la portée, erreur comprise.
pub struct CancelOnDrop(pub Token);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

struct Cancelled;

pub enum Outcome<T> {
    Completed(T),
    Cancelled,
    Failed(String),
}

thread_local! {
    static CURRENT: RefCell<Option<Token>> = const { RefCell::new(None) };
}

/// Jeton de la tâche à laquelle appartient ce fil.
pub fn current() -> Option<Token> {
    CURRENT.with_borrow(Option::clone)
}

/// Abandonne la tâche si elle a été annulée. À ne pas appeler en tenant un verrou.
pub fn check() {
    if CURRENT.with_borrow(|t| t.as_ref().is_some_and(Token::cancelled)) {
        // Sans passer par `panic!` : aucun message d'erreur, ce n'en est pas une.
        resume_unwind(Box::new(Cancelled));
    }
}

/// Exécute `work` sous ce jeton, puis rend au fil celui qu'il avait.
pub fn within<T>(token: Option<Token>, work: impl FnOnce() -> T) -> T {
    struct Restore(Option<Token>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CURRENT.set(self.0.take());
        }
    }
    let _restore = Restore(CURRENT.replace(token));
    work()
}

/// Mène la tâche à son terme ; une erreur interne devient un échec, pas la fin du programme.
pub fn run<T>(token: Token, work: impl FnOnce() -> Result<T>) -> Outcome<T> {
    match catch_unwind(AssertUnwindSafe(|| within(Some(token.clone()), work))) {
        Ok(Ok(value)) => Outcome::Completed(value),
        // Une erreur survenue pendant l'arrêt n'en est que la conséquence.
        _ if token.cancelled() => Outcome::Cancelled,
        Ok(Err(e)) => Outcome::Failed(e.to_string()),
        Err(cause) => {
            let text = cause.downcast_ref::<String>().map(String::as_str).or(cause.downcast_ref::<&str>().copied());
            Outcome::Failed(format!("erreur interne : {}", text.unwrap_or("cause inconnue")))
        }
    }
}

/// Tâche menée à part, à recueillir plus tard.
pub type Task<T> = JoinHandle<Outcome<T>>;

pub fn apart<T: Send + 'static>(token: Token, work: impl FnOnce() -> Result<T> + Send + 'static) -> Task<T> {
    std::thread::spawn(move || run(token, work))
}

pub fn collect<T>(task: Task<T>) -> Result<T> {
    match task.join() {
        Ok(Outcome::Completed(value)) => Ok(value),
        Ok(Outcome::Failed(e)) => Err(e.into()),
        _ => {
            check();
            Err("interrompu".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::par;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn une_tache_se_termine_echoue_ou_s_annule() {
        assert!(matches!(run(Token::default(), || Ok(3)), Outcome::Completed(3)));
        assert!(matches!(run(Token::default(), || Err::<(), _>("non".into())), Outcome::Failed(e) if e == "non"));
        let token = Token::default();
        token.cancel();
        let work = || {
            check();
            Ok(())
        };
        assert!(matches!(run(token, work), Outcome::Cancelled));
        assert!(current().is_none());
    }

    /// L'annulation atteint les fils de calcul et les arrête avant la fin.
    #[test]
    fn l_annulation_traverse_les_fils() {
        let (token, done) = (Token::default(), AtomicUsize::new(0));
        let work = |k: usize| {
            if k == 20 {
                token.cancel();
            }
            std::thread::sleep(std::time::Duration::from_micros(200));
            done.fetch_add(1, Ordering::Relaxed);
        };
        assert!(matches!(run(token.clone(), || Ok(par::each(5000, &work))), Outcome::Cancelled));
        assert!(done.load(Ordering::Relaxed) < 1000);

        let token = Token::default();
        let slow = |k: usize| if k == 0 { token.cancel() };
        assert!(matches!(run(token.clone(), || Ok(par::map(1 << 20, &slow))), Outcome::Cancelled));
        let mut data = vec![0u8; 1 << 20];
        let row = |z: usize, _: &mut [u8]| if z == 0 { token.cancel() };
        assert!(matches!(run(token.clone(), || {
            par::rows(&mut data, 64, &row);
            Ok(())
        }), Outcome::Cancelled));
    }

    #[test]
    fn un_enfant_suit_son_parent_mais_pas_l_inverse() {
        let parent = Token::default();
        let child = within(Some(parent.clone()), Token::child);
        child.cancel();
        assert!(child.cancelled() && !parent.cancelled());
        let other = within(Some(parent.clone()), Token::child);
        parent.cancel();
        assert!(other.cancelled());
    }
}
