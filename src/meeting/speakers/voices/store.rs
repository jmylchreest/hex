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
fn present() -> Result<bool> {
    Ok(path()?.try_exists()?)
}
pub fn exists() -> bool {
    // Keep the erase control available even when metadata is inaccessible.
    present().unwrap_or(true)
}
pub(super) fn erase() -> Result<()> {
    erase_at(&path()?)
}
fn erase_at(p: &Path) -> Result<()> {
    match std::fs::remove_file(p) {
        Ok(()) => {
            if let Some(parent) = p.parent() {
                crate::durable::sync_directory(parent)?;
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}
fn key() -> Result<Aes256Gcm> {
    // Concurrent edit and index preparation must agree on the first key.
    static KEY: Mutex<()> = Mutex::new(());
    let _guard = KEY.lock().unwrap();
    let entry = keyring::Entry::new("anomaly.hex.voices", "library-v1")?;
    key_for(&entry, present()?)
}

fn key_for(entry: &keyring::Entry, existing: bool) -> Result<Aes256Gcm> {
    let secret = match entry.get_secret() {
        Ok(bytes) => Zeroizing::new(bytes),
        Err(keyring::Error::NoEntry) if !existing => {
            let bytes = Zeroizing::new(Aes256Gcm::generate_key(OsRng).to_vec());
            entry.set_secret(&bytes)?;
            bytes
        }
        Err(e) => return Err(e.into()),
    };
    Aes256Gcm::new_from_slice(&secret).map_err(|_| eyre!("Invalid voice key"))
}
pub(super) fn seal(cipher: &Aes256Gcm, book: &Book) -> Result<Vec<u8>> {
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    // Keep metadata, lossless vectors and PCM in one authenticated atomic write.
    let mut plain = Zeroizing::new(Vec::new());
    plain.extend_from_slice(b"PCM2");
    plain.extend_from_slice(&[0; 4]);
    serde_json::to_writer(&mut *plain, book)?;
    let len = u32::try_from(plain.len() - 8)?;
    plain[4..8].copy_from_slice(&len.to_le_bytes());
    plain.reserve(
        book.samples
            .iter()
            .map(|s| 8 + 4 * s.vector.len() + 2 * s.clip.len())
            .sum(),
    );
    for s in &book.samples {
        plain.extend_from_slice(&u32::try_from(s.vector.len())?.to_le_bytes());
        for value in &s.vector {
            plain.extend_from_slice(&value.to_le_bytes());
        }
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
pub(super) fn open(cipher: &Aes256Gcm, bytes: &[u8]) -> Result<Book> {
    let (nonce, data) = bytes
        .split_at_checked(12)
        .ok_or_else(|| eyre!("Invalid voice library"))?;
    let plain = Zeroizing::new(
        cipher
            .decrypt(nonce.into(), data)
            .map_err(|_| eyre!("Voice decryption failed"))?,
    );
    let binary = plain.starts_with(b"PCM2");
    let Some(mut data) = plain
        .strip_prefix(b"PCM2")
        .or_else(|| plain.strip_prefix(b"PCM1"))
    else {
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
        if binary {
            let count = u32::from_le_bytes(take(&mut data, 4)?.try_into()?) as usize;
            sample.vector = take(&mut data, count.saturating_mul(4))?
                .as_chunks::<4>()
                .0
                .iter()
                .copied()
                .map(f32::from_le_bytes)
                .collect();
        }
        let count = u32::from_le_bytes(take(&mut data, 4)?.try_into()?) as usize;
        sample.clip = take(&mut data, count.saturating_mul(2))?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
    }
    if !data.is_empty() {
        return Err(eyre!("Unexpected voice data"));
    }
    Ok(book)
}
pub(super) fn load() -> Result<Book> {
    if !present()? {
        return Ok(Book::default());
    }
    open(&key()?, &std::fs::read(path()?)?)
}
pub(super) fn save(book: &Book) -> Result<()> {
    prepare(book)?.commit()?;
    Ok(())
}
pub(super) fn prepare(book: &Book) -> Result<crate::durable::Staged> {
    Ok(crate::durable::stage_private(
        &path()?,
        &seal(&key()?, book)?,
    )?)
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
        assert_eq!(a.vector, b.vector);
    }
}

#[test]
fn legacy_audio_survives_next_save() {
    let cipher = Aes256Gcm::new(&Aes256Gcm::generate_key(OsRng));
    let mut old = serde_json::to_value(review_fixture()).unwrap();
    assert!(old["samples"][0].get("vector").is_none());
    for (i, s) in review_fixture().samples.iter().enumerate() {
        old["samples"][i]["vector"] = serde_json::json!(s.vector);
    }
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
    assert_eq!(restored.samples[0].vector, [1., 0.]);

    let metadata = serde_json::to_vec(&old).unwrap();
    let mut pcm = b"PCM1".to_vec();
    pcm.extend((metadata.len() as u32).to_le_bytes());
    pcm.extend(metadata);
    pcm.extend([1, 0, 0, 0, 42, 0, 0, 0, 0, 0]);
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let mut bytes = nonce.to_vec();
    bytes.extend(cipher.encrypt(&nonce, pcm.as_slice()).unwrap());
    let upgraded = open(
        &cipher,
        &seal(&cipher, &open(&cipher, &bytes).unwrap()).unwrap(),
    )
    .unwrap();
    assert_eq!(upgraded.samples[0].clip, [42]);
    assert_eq!(upgraded.samples[1].vector, [0., 1.]);
}

#[test]
fn credential_failure_never_replaces_a_missing_or_locked_library_key() {
    let entry =
        keyring::Entry::new_with_credential(Box::<keyring::mock::MockCredential>::default());
    assert!(key_for(&entry, true).is_err());
    assert!(matches!(entry.get_secret(), Err(keyring::Error::NoEntry)));
    let cipher = key_for(&entry, false).unwrap();
    let data = seal(&cipher, &review_fixture()).unwrap();
    let mock = entry
        .get_credential()
        .downcast_ref::<keyring::mock::MockCredential>()
        .unwrap();
    mock.set_error(keyring::Error::Invalid("access".into(), "denied".into()));
    assert!(key_for(&entry, true).is_err());
    assert_eq!(
        open(&key_for(&entry, true).unwrap(), &data)
            .unwrap()
            .samples
            .len(),
        2
    );
    entry.set_secret(&[1, 2]).unwrap();
    assert!(key_for(&entry, true).is_err());
    assert_eq!(entry.get_secret().unwrap(), [1, 2]);
}

#[test]
fn indexing_requires_current_opt_in_before_touching_storage() {
    let mut settings = crate::app_settings::LabsSettings::default();
    let session = || profiles::SESSION.load(Ordering::Acquire);
    let old = Arc::new(Book::default());
    let denied = |s, mic| {
        assert!(persist_with(&old, review_fixture(), s, mic, |_| panic!(
            "opened storage"
        )))
    };
    crate::app_settings::publish_meeting_access(true, false);
    crate::labs::apply(&settings);
    denied(session(), false);
    settings.voice_recognition = true;
    crate::labs::apply(&settings);
    flush_edits();
    denied(session(), true);
    let cipher = Aes256Gcm::new(&Aes256Gcm::generate_key(OsRng));
    let path = std::env::temp_dir().join(format!("index-{}", std::process::id()));
    std::fs::write(&path, seal(&cipher, &old).unwrap()).unwrap();
    for mode in 0..3 {
        crate::app_settings::publish_meeting_access(true, true);
        settings.voice_recognition = true;
        crate::labs::apply(&settings);
        flush_edits();
        *BOOK.lock().unwrap() = Some(old.clone());
        let before = session();
        assert!(persist_with(
            &old,
            review_fixture(),
            before,
            mode == 2,
            |b| {
                let staged = crate::durable::stage_private(&path, &seal(&cipher, b)?)?;
                match mode {
                    0 => {
                        settings.voice_recognition = false;
                        crate::labs::apply(&settings);
                    }
                    1 => crate::app_settings::publish_meeting_access(false, true),
                    _ => crate::app_settings::publish_meeting_access(true, false),
                }
                Ok(staged)
            }
        ));
        flush_edits();
        denied(session(), mode == 2);
        assert!(
            open(&cipher, &std::fs::read(&path).unwrap())
                .unwrap()
                .samples
                .is_empty()
        );
        crate::app_settings::publish_meeting_access(true, true);
        settings.voice_recognition = true;
        crate::labs::apply(&settings);
        denied(before, mode == 2);
    }
    *BOOK.lock().unwrap() = Some(old.clone());
    assert!(persist_with(
        &old,
        review_fixture(),
        session(),
        false,
        |b| Ok(crate::durable::stage_private(&path, &seal(&cipher, b)?)?)
    ));
    assert_eq!(
        open(&cipher, &std::fs::read(&path).unwrap())
            .unwrap()
            .samples
            .len(),
        2
    );
    std::fs::remove_file(path).unwrap();
    crate::labs::apply(&Default::default());
    flush_edits();
    assert!(snapshot().is_none());
}

#[test]
fn erase_distinguishes_missing_from_inaccessible() {
    let path = std::env::temp_dir().join(format!("erase-{}", std::process::id()));
    erase_at(&path).unwrap();
    std::fs::write(&path, "test").unwrap();
    assert!(erase_at(&path.join("child")).is_err());
    erase_at(&path).unwrap();
    assert!(!path.try_exists().unwrap());
}

#[test]
#[ignore = "synthetic timing probe, run explicitly with nextest --run-ignored only"]
fn voice_library_scale() {
    let mut b = scale_fixture();
    let start = Instant::now();
    b.assess();
    let assess = start.elapsed();
    let mut edited = b.clone();
    let start = Instant::now();
    edited.samples[19].confirmed = true;
    edited.finish_edit(true);
    let feedback = start.elapsed();
    let ids: Vec<_> = (0..500).map(|n| format!("meeting-{n}")).collect();
    let start = Instant::now();
    let before: Vec<_> = ids
        .iter()
        .map(|id| {
            b.samples
                .iter()
                .any(|s| &s.meeting == id && b.names[&s.voice].to_lowercase().contains("rivera"))
        })
        .collect();
    let linear = start.elapsed();
    let start = Instant::now();
    let after: Vec<_> = ids.iter().map(|id| b.matches_name(id, "rivera")).collect();
    let indexed = start.elapsed();
    assert_eq!(before, after);
    assert!(after.contains(&true));
    let cipher = Aes256Gcm::new(&Aes256Gcm::generate_key(OsRng));
    let start = Instant::now();
    let data = seal(&cipher, &b).unwrap();
    let encrypt = start.elapsed();
    let start = Instant::now();
    let restored = open(&cipher, &data).unwrap();
    assert_eq!(restored.samples.len(), b.samples.len());
    eprintln!(
        "voice-scale people={} meetings={} samples={} assess={assess:?} feedback={feedback:?} scan={linear:?} indexed={indexed:?} seal={encrypt:?} open={:?} bytes={}",
        b.names.len(),
        ids.len(),
        b.samples.len(),
        start.elapsed(),
        data.len()
    );
}
