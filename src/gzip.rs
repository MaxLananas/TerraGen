//! Compression gzip sur tous les cœurs : les morceaux se compressent chacun de leur côté, puis se suivent dans un
//! seul flux, que tout lecteur gzip accepte.
//!
//! Zopfli gagnait un sixième du poids, mais prenait à lui seul les quatre cinquièmes d'une génération.

use crate::{Result, par};
use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};
use std::io::Write;

/// Assez grand pour que repartir sans mémoire du morceau précédent ne coûte rien.
const PIECE: usize = 1 << 20;
/// Dernier bloc, vide.
const END: [u8; 2] = [3, 0];

pub fn pack(data: &[u8], mut out: impl Write) -> Result<()> {
    let pieces: Vec<&[u8]> = data.chunks(PIECE).collect();
    let packed = par::each(pieces.len(), &|k| -> std::io::Result<(Vec<u8>, Crc)> {
        let mut crc = Crc::new();
        crc.update(pieces[k]);
        // `flush` termine le morceau sur un octet entier, sans bloc final : un autre peut suivre.
        let mut piece = DeflateEncoder::new(Vec::new(), Compression::best());
        piece.write_all(pieces[k])?;
        piece.flush()?;
        Ok((piece.get_ref().clone(), crc))
    });
    // Sans date ni nom : même zone, même fichier.
    out.write_all(&[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 2, 255])?;
    let mut total = Crc::new();
    for piece in packed {
        let (bytes, crc) = piece?;
        out.write_all(&bytes)?;
        total.combine(&crc);
    }
    out.write_all(&END)?;
    out.write_all(&total.sum().to_le_bytes())?;
    out.write_all(&total.amount().to_le_bytes())?;
    Ok(out.flush()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::hash;
    use std::io::Read;

    /// Suites de longueurs variées, comme les rangées de blocs d'une couche.
    fn sample(n: usize, seed: u64) -> Vec<u8> {
        let mut data = Vec::new();
        for k in 0.. {
            let value = (hash(k, 0, seed) * 40.) as u8;
            data.extend(std::iter::repeat_n(value, 1 + (hash(k, 1, seed) * 30.) as usize));
            if data.len() >= n {
                break;
            }
        }
        data.truncate(n);
        data
    }

    #[test]
    fn se_relit_a_l_octet_pres() {
        for n in (0..200).chain([4096, PIECE - 1, PIECE, PIECE + 1, 2 * PIECE + 12_345]) {
            let data = sample(n, n as u64);
            let mut file = Vec::new();
            pack(&data, &mut file).unwrap();
            let mut back = Vec::new();
            // Lecteur à un seul membre, comme celui de Java au premier abord : tout doit y tenir.
            flate2::read::GzDecoder::new(&file[..]).read_to_end(&mut back).unwrap();
            assert!(back == data, "{n} octets");
        }
    }
}
