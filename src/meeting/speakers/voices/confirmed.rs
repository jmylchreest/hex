//! User-confirmed labels belong to the transcript. Keep them separate from
//! biometric data so disabling recognition still shows confirmed names.
use super::*;
use color_eyre::eyre::Result;
const FILE: &str = "confirmed-speakers.json";
type Labels = Vec<(u64, u64, String)>;

// Journal only changed intervals in the same encrypted transaction as
// the fingerprints. Replaying a patch after a crash is idempotent.
pub(super) type Pending = BTreeMap<String, Vec<(u64, u64, Option<String>)>>;
static FAILED: AtomicBool = AtomicBool::new(false);
pub fn failed() -> bool {
    FAILED.load(Ordering::Acquire)
}

fn labels(book: &Book) -> BTreeMap<(String, u64, u64), (u64, String)> {
    book.samples
        .iter()
        .filter(|s| s.confirmed && !s.microphone)
        .filter_map(|s| {
            Some((
                (s.meeting.clone(), s.start, s.end),
                (s.voice, book.names.get(&s.voice)?.clone()),
            ))
        })
        .collect()
}
pub(super) fn stage(before: &Book, after: &mut Book, forgotten: &BTreeSet<u64>) {
    let old = labels(before);
    let new = labels(after);
    for key in old.keys().chain(new.keys()).collect::<BTreeSet<_>>() {
        if old.get(key) == new.get(key)
            || (!new.contains_key(key)
                && old.get(key).is_some_and(|(id, _)| forgotten.contains(id)))
        {
            continue;
        }
        let (id, start, end) = key;
        let edits = after.pending_labels.entry(id.clone()).or_default();
        edits.retain(|(a, b, _)| (*a, *b) != (*start, *end));
        edits.push((*start, *end, new.get(key).map(|(_, n)| n.clone())));
    }
}
pub(super) fn recover(book: &Book) {
    let failed = !book.pending_labels.is_empty()
        && crate::meeting::root()
            .and_then(|root| sync(&root, &book.pending_labels))
            .is_err();
    FAILED.store(failed, Ordering::Release);
}
fn patch(labels: &mut Labels, edits: &[(u64, u64, Option<String>)]) {
    for (start, end, name) in edits {
        labels.retain(|(a, b, _)| (*a, *b) != (*start, *end));
        if let Some(name) = name {
            labels.push((*start, *end, name.clone()));
        }
    }
    labels.sort();
}
fn sync(root: &Path, pending: &Pending) -> Result<()> {
    for (id, edits) in pending {
        if Path::new(id).file_name().and_then(|s| s.to_str()) != Some(id) {
            continue;
        }
        let dir = root.join(id);
        if dir.is_symlink() || !dir.join("manifest.json").try_exists()? {
            continue;
        }
        let file = dir.join(FILE);
        if file.is_symlink() {
            return Err(color_eyre::eyre::eyre!("Unexpected speaker label link"));
        }
        let mut labels: Labels = if file.try_exists()? {
            serde_json::from_slice(&std::fs::read(&file)?)?
        } else {
            Vec::new()
        };
        let before = labels.clone();
        patch(&mut labels, edits);
        if before != labels {
            crate::durable::write_private(&file, &serde_json::to_vec(&labels)?)?;
        }
    }
    Ok(())
}
pub(super) fn apply(dir: &Path, speakers: &mut Speakers, entries: &mut [TranscriptEntry]) {
    let file = dir.join(FILE);
    if file.is_symlink() {
        return;
    }
    let Ok(bytes) = std::fs::read(file) else {
        return;
    };
    let Ok(labels) = serde_json::from_slice::<Labels>(&bytes) else {
        return;
    };
    let mut ids = BTreeMap::new();
    for e in entries
        .iter_mut()
        .filter(|e| e.source == MeetingSource::System)
    {
        let mut hits = labels
            .iter()
            .filter(|(start, end, _)| *start < e.end_ms && *end > e.start_ms);
        let Some((_, _, name)) = hits.next() else {
            continue;
        };
        if hits.any(|(_, _, other)| other != name) {
            continue;
        }
        if let Some(clean) = SpeakerName::parse(name) {
            e.speaker = Some(
                ids.entry(name)
                    .or_insert_with(|| speakers.add(clean, NameSource::User))
                    .clone(),
            );
        }
    }
}

#[test]
fn forgetting_then_renaming_preserves_unrelated_labels_across_replay() {
    let mut old = review_fixture();
    old.samples[1].start = 3000;
    old.samples[1].end = 4200;
    for s in &mut old.samples {
        s.confirmed = true;
        s.microphone = false;
    }
    let mut next = old.clone();
    next.edit(Edit::Forget(1));
    next.edit(Edit::Rename(2, "Guest".into()));
    stage(&old, &mut next, &BTreeSet::from([1]));
    let mut saved = vec![
        (1000, 2100, old.names[&1].clone()),
        (3000, 4200, old.names[&2].clone()),
    ];
    for _ in 0..2 {
        patch(&mut saved, &next.pending_labels["example"]);
    }
    assert_eq!(
        saved,
        vec![
            (1000, 2100, old.names[&1].clone()),
            (3000, 4200, "Guest".into())
        ]
    );
    let mut deleted = next.clone();
    deleted.edit(Edit::Delete(0));
    stage(&next, &mut deleted, &BTreeSet::new());
    patch(&mut saved, &deleted.pending_labels["example"]);
    assert_eq!(saved, vec![(1000, 2100, old.names[&1].clone())]);
}

#[test]
fn failed_label_write_recovers_without_overwriting_unreadable_data() {
    let root = std::env::temp_dir().join(format!("voice-labels-{}", std::process::id()));
    let dir = root.join("example");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("manifest.json"), "{}").unwrap();
    let file = dir.join(FILE);
    std::fs::write(&file, "incomplete").unwrap();
    let pending = Pending::from([("example".into(), vec![(0, 1000, Some("Guest".into()))])]);
    assert!(sync(&root, &pending).is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "incomplete");
    std::fs::write(&file, "[]").unwrap();
    sync(&root, &pending).unwrap();
    sync(&root, &pending).unwrap();
    let saved: Labels = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    assert_eq!(saved, vec![(0, 1000, "Guest".into())]);
    std::fs::remove_dir_all(root).unwrap();
}
