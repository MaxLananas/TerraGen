//! Parallélisation des boucles indépendantes, sans rien d'autre que la bibliothèque standard.
//!
//! `map` calcule `f(i)` pour chaque `i` de `0..n` sur tous les cœurs disponibles
//! et rend un `Vec` **dans le même ordre** que `(0..n).map(f).collect()`.
//! Le résultat est donc bit-pour-bit le même qu'en séquentiel : seule la vitesse
//! change. `f` doit être indépendant de l'indice (`i` ne lit que ses propres
//! entrées et écrit à sa propre case).

use crate::job;
use std::panic::resume_unwind;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::thread::{self, Scope, ScopedJoinHandle};

/// Éléments calculés entre deux vérifications d'annulation.
const PATCH: usize = 1 << 10;

/// Lance un fil de la tâche en cours : il s'arrête avec elle.
pub fn spawn<'scope, T: Send + 'scope>(
    s: &'scope Scope<'scope, '_>,
    work: impl FnOnce() -> T + Send + 'scope,
) -> ScopedJoinHandle<'scope, T> {
    let token = job::current();
    s.spawn(move || job::within(token, work))
}

/// Résultat d'un fil ; son erreur, ou l'annulation, continue ici telle quelle.
pub fn join<T>(job: ScopedJoinHandle<T>) -> T {
    job.join().unwrap_or_else(|e| resume_unwind(e))
}

/// Nombre de fils de calcul utiles, borné par le matériel disponible.
pub fn threads() -> usize {
    thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 32)
}

/// Places de calcul, quand plus de fils que de cœurs attendent le réseau.
pub struct Gate(Mutex<usize>, Condvar);

impl Gate {
    pub fn new(places: usize) -> Gate {
        Gate(Mutex::new(places.max(1)), Condvar::new())
    }

    /// Exécute `work` dès qu'une place se libère. `work` ne doit pas en redemander une.
    pub fn pass<T>(&self, work: impl FnOnce() -> T) -> T {
        struct Place<'a>(&'a Gate);
        impl Drop for Place<'_> {
            fn drop(&mut self) {
                *self.0.0.lock().unwrap_or_else(PoisonError::into_inner) += 1;
                self.0.1.notify_one();
            }
        }
        let free = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut free = self.1.wait_while(free, |n| *n == 0).unwrap_or_else(PoisonError::into_inner);
        *free -= 1;
        drop(free);
        let _place = Place(self);
        job::check();
        work()
    }
}

/// Calcule `f(i)` pour `0..n` en parallèle et rend les valeurs dans l'ordre.
///
/// `T` doit être `Send`. `f` doit être `Sync` et indépendant de `i`.
/// Chaque fil calcule un bloc contigu de `0..n` ; les blocs sont ensuite
/// concaténés dans l'ordre, sans verrou ni état partagé.
pub fn map<T, F>(n: usize, f: &F) -> Vec<T>
where
    T: Send,
    F: Fn(usize) -> T + Sync,
{
    let t = threads();
    let one = |i: usize| {
        if i.is_multiple_of(PATCH) {
            job::check();
        }
        f(i)
    };
    if n == 0 || t == 1 {
        return (0..n).map(one).collect();
    }
    let per = n.div_ceil(t);
    thread::scope(|s| {
        let jobs: Vec<_> = (0..t)
            .map(|k| (k * per, ((k + 1) * per).min(n)))
            .filter(|(start, end)| start < end)
            .map(|(start, end)| spawn(s, move || (start..end).map(one).collect::<Vec<T>>()))
            .collect();
        let mut out = Vec::with_capacity(n);
        for job in jobs {
            out.extend(join(job));
        }
        out
    })
}

/// Comme `map`, pour des tâches peu nombreuses et de durées très inégales : chaque fil
/// prend la suivante dès qu'il a fini.
pub fn each<T: Send>(n: usize, f: &(dyn Fn(usize) -> T + Sync)) -> Vec<T> {
    each_on(usize::MAX, n, f)
}

/// `each` avec au plus `limit` fils.
pub fn each_on<T: Send>(limit: usize, n: usize, f: &(dyn Fn(usize) -> T + Sync)) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let mut done: Vec<(usize, T)> = thread::scope(|s| {
        let work = || {
            let mut out = Vec::new();
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= n {
                    return out;
                }
                job::check();
                out.push((i, f(i)));
            }
        };
        let jobs: Vec<_> = (0..threads().min(n).min(limit.max(1))).map(|_| spawn(s, work)).collect();
        jobs.into_iter().flat_map(join).collect()
    });
    done.sort_by_key(|d| d.0);
    done.into_iter().map(|d| d.1).collect()
}

/// En dessous, lancer des fils coûte plus que le calcul.
const SMALL: usize = 1 << 14;

/// Appelle `f(numéro, ligne)` sur chaque ligne de `data`, large de `width`, sur tous les cœurs.
pub fn rows<T: Send>(data: &mut [T], width: usize, f: &(dyn Fn(usize, &mut [T]) + Sync)) {
    let t = threads();
    let one = |z: usize, row: &mut [T]| {
        job::check();
        f(z, row);
    };
    if t == 1 || data.len() < SMALL {
        data.chunks_mut(width).enumerate().for_each(|(z, row)| one(z, row));
        return;
    }
    let per = (data.len() / width).div_ceil(t);
    thread::scope(|s| {
        let one = &one;
        let jobs: Vec<_> = data
            .chunks_mut(per * width)
            .enumerate()
            .map(|(k, block)| {
                spawn(s, move || block.chunks_mut(width).enumerate().for_each(|(z, row)| one(k * per + z, row)))
            })
            .collect();
        jobs.into_iter().for_each(join);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordre_et_determinisme() {
        let seq: Vec<u64> = (0..997u64).map(|i| i.wrapping_mul(i).wrapping_add(1)).collect();
        let par = map(997, &|i| (i as u64).wrapping_mul(i as u64).wrapping_add(1));
        assert_eq!(seq, par);
    }

    #[test]
    fn chacun_dans_l_ordre() {
        assert_eq!(each(100, &|i| i * 3), (0..100).map(|i| i * 3).collect::<Vec<_>>());
        assert!(each(0, &|i| i).is_empty());
    }

    #[test]
    fn jamais_plus_de_calculs_que_de_places() {
        let (gate, busy, most) = (Gate::new(2), AtomicUsize::new(0), AtomicUsize::new(0));
        thread::scope(|s| {
            for k in 0..12 {
                let (gate, busy, most) = (&gate, &busy, &most);
                s.spawn(move || {
                    let work = || {
                        most.fetch_max(busy.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                        thread::sleep(std::time::Duration::from_millis(5));
                        busy.fetch_sub(1, Ordering::SeqCst);
                        // Une place se rend aussi quand le calcul s'interrompt.
                        if k == 3 {
                            resume_unwind(Box::new(()));
                        }
                    };
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| gate.pass(work)));
                });
            }
        });
        assert_eq!((most.into_inner(), *gate.0.lock().unwrap()), (2, 2));
    }

    #[test]
    fn vide_et_petit() {
        assert!(map::<u32, _>(0, &|_| 0).is_empty());
        assert_eq!(map(3, &|i| i * 2), vec![0, 2, 4]);
    }
}
