//! Parallélisation des boucles indépendantes, sans dépendance externe.
//!
//! `map` calcule `f(i)` pour chaque `i` de `0..n` sur tous les cœurs disponibles
//! et rend un `Vec` **dans le même ordre** que `(0..n).map(f).collect()`.
//! Le résultat est donc bit-pour-bit le même qu'en séquentiel : seule la vitesse
//! change. `f` doit être indépendant de l'indice (`i` ne lit que ses propres
//! entrées et écrit à sa propre case).

use std::thread;

/// Nombre de fils de calcul utiles, borné par le matériel disponible.
pub fn threads() -> usize {
    thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 32)
}

/// Calcule `f(i)` pour `0..n` en parallèle et rend les valeurs dans l'ordre.
///
/// `T` doit être `Send` et `Default` (valeur-tampon du tampon pré-alloué).
/// `f` doit être `Sync` et indépendant de `i`.
pub fn map<T, F>(n: usize, f: &F) -> Vec<T>
where
    T: Send + Default,
    F: Fn(usize) -> T + Sync,
{
    if n == 0 || threads() == 1 {
        return (0..n).map(|i| f(i)).collect();
    }
    let t = threads();
    let per = (n + t - 1) / t;
    let mut out = vec![T::default(); n];
    // `chunks_mut` donne à chaque fils une tranche distincte et contiguë :
    // il écrit donc uniquement aux cases qui lui reviennent, sans verrou.
    thread::scope(|s| {
        for (k, chunk) in out.chunks_mut(per).enumerate() {
            let start = k * per;
            s.spawn(move || {
                for (i, slot) in chunk.iter_mut().enumerate() {
                    *slot = f(start + i);
                }
            });
        }
    });
    out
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
    fn vide_et_petit() {
        assert!(map::<u32, _>(0, &|_| 0).is_empty());
        assert_eq!(map(3, &|i| i * 2), vec![0, 2, 4]);
    }
}
