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
    let plain = Zeroizing::new(serde_json::to_vec(book)?);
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
    Ok(serde_json::from_slice(&plain)?)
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
