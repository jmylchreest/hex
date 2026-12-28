//! The only persistent biometric boundary. No plaintext fallback.
use super::*;
use aes_gcm::{
    Aes256Gcm, KeyInit,
    aead::{Aead, AeadCore, OsRng},
};
use color_eyre::eyre::{Result, eyre};
use zeroize::Zeroizing;

fn path() -> Result<PathBuf> {
    Ok(crate::app_paths::support_dir()?.join("voices-v1.enc"))
}
pub fn exists() -> bool {
    path().is_ok_and(|p| p.exists())
}
pub(super) fn erase() -> Result<()> {
    let p = path()?;
    if p.exists() {
        std::fs::remove_file(p)?;
    }
    Ok(())
}
fn key() -> Result<Aes256Gcm> {
    let entry = keyring::Entry::new("anomaly.hex.voices", "library-v1")?;
    let secret = match entry.get_secret() {
        Ok(bytes) => Zeroizing::new(bytes),
        Err(keyring::Error::NoEntry) if !exists() => {
            let bytes = Zeroizing::new(Aes256Gcm::generate_key(OsRng).to_vec());
            entry.set_secret(&bytes)?;
            bytes
        }
        Err(e) => return Err(e.into()),
    };
    Aes256Gcm::new_from_slice(&secret).map_err(|_| eyre!("Invalid voice key"))
}
fn seal(cipher: &Aes256Gcm, book: &Book) -> Result<Vec<u8>> {
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    // Keep metadata and lossless PCM in one authenticated atomic write.
    let mut plain = Zeroizing::new(Vec::new());
    plain.extend_from_slice(b"PCM1");
    plain.extend_from_slice(&[0; 4]);
    serde_json::to_writer(&mut *plain, book)?;
    let len = u32::try_from(plain.len() - 8)?;
    plain[4..8].copy_from_slice(&len.to_le_bytes());
    plain.reserve(book.samples.iter().map(|s| 4 + 2 * s.clip.len()).sum());
    for s in &book.samples {
        plain.extend_from_slice(&u32::try_from(s.clip.len())?.to_le_bytes());
        plain.extend(s.clip.iter().flat_map(|x| x.to_le_bytes()));
    }
    let mut bytes = nonce.to_vec();
    bytes.extend(
        cipher
            .encrypt(&nonce, plain.as_slice())
            .map_err(|_| eyre!("Voice encryption failed"))?,
    );
    Ok(bytes)
}
fn open(cipher: &Aes256Gcm, bytes: &[u8]) -> Result<Book> {
    let (nonce, data) = bytes
        .split_at_checked(12)
        .ok_or_else(|| eyre!("Invalid voice library"))?;
    let plain = Zeroizing::new(
        cipher
            .decrypt(nonce.into(), data)
            .map_err(|_| eyre!("Voice decryption failed"))?,
    );
    let Some(mut data) = plain.strip_prefix(b"PCM1") else {
        return Ok(serde_json::from_slice(&plain)?);
    };
    fn take<'a>(data: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
        let (head, rest) = data
            .split_at_checked(n)
            .ok_or_else(|| eyre!("Incomplete voice data"))?;
        *data = rest;
        Ok(head)
    }
    let len = u32::from_le_bytes(take(&mut data, 4)?.try_into()?) as usize;
    let mut book: Book = serde_json::from_slice(take(&mut data, len)?)?;
    for sample in &mut book.samples {
        let count = u32::from_le_bytes(take(&mut data, 4)?.try_into()?) as usize;
        sample.clip = take(&mut data, count.saturating_mul(2))?
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
    }
    if !data.is_empty() {
        return Err(eyre!("Unexpected voice data"));
    }
    Ok(book)
}
pub(super) fn load() -> Result<Book> {
    if !exists() {
        return Ok(Book::default());
    }
    open(&key()?, &std::fs::read(path()?)?)
}
pub(super) fn save(book: &Book) -> Result<()> {
    let bytes = seal(&key()?, book)?;
    if crate::labs::voice_recognition() {
        crate::durable::write_private(&path()?, &bytes)?;
    }
    Ok(())
}
#[test]
fn encrypted_round_trip_rejects_tampering() {
    let cipher = Aes256Gcm::new(&Aes256Gcm::generate_key(OsRng));
    let mut book = Book::default();
    book.names.insert(4, "sample name".into());
    let mut bytes = seal(&cipher, &book).unwrap();
    assert!(!bytes.windows(11).any(|w| w == b"sample name"));
    assert_eq!(open(&cipher, &bytes).unwrap().names[&4], "sample name");
    bytes[15] ^= 1;
    assert!(open(&cipher, &bytes).is_err());
}

#[test]
fn audio_storage_round_trip() {
    let cipher = Aes256Gcm::new(&Aes256Gcm::generate_key(OsRng));
    let mut book = review_fixture();
    book.clips = true;
    for s in &mut book.samples {
        s.clip = (0..48000)
            .map(|i| ((i * 137) % 8001 - 4000) as i16)
            .collect();
    }
    let start = std::time::Instant::now();
    let bytes = seal(&cipher, &book).unwrap();
    let write = start.elapsed();
    let start = std::time::Instant::now();
    let restored = open(&cipher, &bytes).unwrap();
    eprintln!(
        "METRIC voice_storage bytes={} seal={write:?} open={:?}",
        bytes.len(),
        start.elapsed()
    );
    assert_eq!(restored.samples.len(), book.samples.len());
    for (a, b) in restored.samples.iter().zip(&book.samples) {
        assert_eq!(a.clip, b.clip);
    }
}

#[test]
fn legacy_audio_survives_next_save() {
    let cipher = Aes256Gcm::new(&Aes256Gcm::generate_key(OsRng));
    let mut old = serde_json::to_value(review_fixture()).unwrap();
    old["samples"][0]["clip"] = serde_json::json!([-32768, 0, 32767]);
    old["samples"][1]["clip"] = serde_json::json!([]);
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let mut bytes = nonce.to_vec();
    bytes.extend(
        cipher
            .encrypt(&nonce, serde_json::to_vec(&old).unwrap().as_slice())
            .unwrap(),
    );
    let book = open(&cipher, &bytes).unwrap();
    let compact = seal(&cipher, &book).unwrap();
    let restored = open(&cipher, &compact).unwrap();
    assert_eq!(restored.samples[0].clip, [-32768, 0, 32767]);
    assert!(restored.samples[1].clip.is_empty());
}
