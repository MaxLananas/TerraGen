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
/// `T` doit être `Send`. `f` doit être `Sync` et indépendant de `i`.
/// Chaque fil calcule un bloc contigu de `0..n` ; les blocs sont ensuite
/// concaténés dans l'ordre, sans verrou ni état partagé.
pub fn map<T, F>(n: usize, f: &F) -> Vec<T>
where
    T: Send,
    F: Fn(usize) -> T + Sync,
{
    let t = threads();
    if n == 0 || t == 1 {
        return (0..n).map(f).collect();
    }
    let per = n.div_ceil(t);
    thread::scope(|s| {
        let jobs: Vec<_> = (0..t)
            .map(|k| (k * per, ((k + 1) * per).min(n)))
            .filter(|(start, end)| start < end)
            .map(|(start, end)| s.spawn(move || (start..end).map(f).collect::<Vec<T>>()))
            .collect();
        let mut out = Vec::with_capacity(n);
        for job in jobs {
            out.extend(job.join().unwrap_or_else(|e| std::panic::resume_unwind(e)));
        }
        out
    })
}

/// En dessous, lancer des fils coûte plus que le calcul.
const SMALL: usize = 1 << 14;

/// Appelle `f(numéro, ligne)` sur chaque ligne de `data`, large de `width`, sur tous les cœurs.
pub fn rows<T: Send>(data: &mut [T], width: usize, f: &(dyn Fn(usize, &mut [T]) + Sync)) {
    let t = threads();
    if t == 1 || data.len() < SMALL {
        data.chunks_mut(width).enumerate().for_each(|(z, row)| f(z, row));
        return;
    }
    let per = (data.len() / width).div_ceil(t);
    thread::scope(|s| {
        for (k, block) in data.chunks_mut(per * width).enumerate() {
            s.spawn(move || block.chunks_mut(width).enumerate().for_each(|(z, row)| f(k * per + z, row)));
        }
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
    fn vide_et_petit() {
        assert!(map::<u32, _>(0, &|_| 0).is_empty());
        assert_eq!(map(3, &|i| i * 2), vec![0, 2, 4]);
    }
}
