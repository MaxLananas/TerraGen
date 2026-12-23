//! Compression gzip au plus serré, sur tous les cœurs : les morceaux se compressent chacun de leur côté, puis se
//! suivent dans un seul flux, que tout lecteur gzip accepte.

use crate::{Result, par};
use flate2::{Compression, Crc};
use std::io::{Read, Write};
use zopfli::{BlockType, DeflateEncoder, Options};

/// Assez grand pour que repartir sans mémoire du morceau précédent ne coûte rien.
const PIECE: usize = 1 << 20;
/// Dernier bloc, vide.
const END: [u8; 2] = [3, 0];
/// Bloc vide qui ramène le flux au début d'un octet.
const ALIGN: [u8; 4] = [0, 0, 0xff, 0xff];

pub fn pack(data: &[u8], out: impl Write) -> Result<()> {
    pack_by(PIECE, data, out)
}

pub fn pack_by(piece: usize, data: &[u8], mut out: impl Write) -> Result<()> {
    let pieces: Vec<&[u8]> = data.chunks(piece).collect();
    let packed = par::each(pieces.len(), &|k| -> std::io::Result<(Vec<u8>, Crc)> {
        let mut crc = Crc::new();
        crc.update(pieces[k]);
        Ok((tight(pieces[k])?, crc))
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

/// Morceau de flux, terminé sur un octet entier et sans bloc final.
fn tight(data: &[u8]) -> std::io::Result<Vec<u8>> {
    let packed = open_ended(zopfli(data)?);
    // Le fichier part chez l'utilisateur : on le relit avant, et au moindre doute zlib prend le relais.
    match packed.filter(|p| unpack(p).is_ok_and(|d| d == data)) {
        Some(packed) => Ok(packed),
        None => {
            let mut plain = flate2::write::DeflateEncoder::new(Vec::new(), Compression::best());
            plain.write_all(data)?;
            plain.flush()?;
            Ok(plain.get_ref().clone())
        }
    }
}

fn zopfli(data: &[u8]) -> std::io::Result<Vec<u8>> {
    let options = Options { iteration_count: ROUNDS, ..Default::default() };
    let mut encoder = DeflateEncoder::new(options, BlockType::Dynamic, Vec::new());
    encoder.write_all(data)?;
    // Une écriture vide relègue le bloc final dans un bloc à part, toujours le même.
    let _ = encoder.write(&[])?;
    encoder.finish()
}

/// Au-delà, chaque passage ne gagne plus qu'un millième.
const ROUNDS: std::num::NonZeroU64 = std::num::NonZeroU64::new(3).unwrap();

/// Remplace le bloc final vide par un alignement, pour qu'un autre morceau puisse suivre.
fn open_ended(mut stream: Vec<u8>) -> Option<Vec<u8>> {
    // Bloc vide : bits 1, 1, puis des zéros jusqu'au bout. Il commence donc juste avant le dernier 1.
    let last = stream.iter().rposition(|b| *b != 0)?;
    let end = (last * 8 + 7 - stream[last].leading_zeros() as usize).checked_sub(1)?;
    if stream[end / 8] >> (end % 8) & 1 == 0 {
        return None;
    }
    stream.truncate(end.div_ceil(8));
    if end % 8 != 0 {
        stream[end / 8] &= (1 << (end % 8)) - 1;
    }
    // Trois bits à zéro ouvrent le bloc d'alignement ; ils tiennent dans l'octet entamé, ou en demandent un autre.
    if (end + 3).div_ceil(8) > stream.len() {
        stream.push(0);
    }
    stream.extend(ALIGN);
    Some(stream)
}

fn unpack(piece: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut data = Vec::with_capacity(PIECE);
    flate2::read::DeflateDecoder::new(piece.chain(&END[..])).read_to_end(&mut data)?;
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::hash;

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
        for n in [0, 1, 2, 77, 4096, PIECE - 1, PIECE, PIECE + 1, 2 * PIECE + 12_345] {
            let data = sample(n, 1);
            let mut file = Vec::new();
            pack(&data, &mut file).unwrap();
            let mut back = Vec::new();
            // Lecteur à un seul membre, comme celui de Java au premier abord : tout doit y tenir.
            flate2::read::GzDecoder::new(&file[..]).read_to_end(&mut back).unwrap();
            assert!(back == data, "{n} octets");
        }
    }

    #[test]
    fn chaque_fin_de_morceau_est_reprise() {
        // Longueurs successives : le flux finit sur chacun des huit bits possibles.
        for n in 1..200 {
            let data = sample(n, n as u64);
            let piece = open_ended(zopfli(&data).unwrap()).unwrap();
            assert!(unpack(&piece).unwrap() == data, "{n} octets");
        }
    }

    #[test]
    fn plus_leger_que_zlib_au_maximum() {
        let data = sample(300_000, 2);
        let mut zlib = flate2::write::GzEncoder::new(Vec::new(), Compression::best());
        zlib.write_all(&data).unwrap();
        let mut file = Vec::new();
        pack(&data, &mut file).unwrap();
        assert!(file.len() < zlib.finish().unwrap().len());
    }
}
