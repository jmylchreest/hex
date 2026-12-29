//! User-confirmed labels belong to the transcript. Keep them separate from
//! biometric data so disabling recognition still shows confirmed names.
use super::*;
use color_eyre::eyre::Result;
const FILE: &str = "confirmed-speakers.json";
type Labels = Vec<(u64, u64, String)>;

// Journal only changed intervals in the same encrypted transaction as
// the fingerprints. Replaying a patch after a crash is idempotent.
pub(super) type Pending = BTreeMap<String, Vec<(u64, u64, Option<String>)>>;
static FAILED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
pub fn failed() -> bool {
    !FAILED.lock().unwrap().is_empty()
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
    let pending = &book.pending_labels;
    let failed = if pending.is_empty() {
        BTreeSet::new()
    } else {
        crate::meeting::root().map_or_else(
            |_| pending.keys().cloned().collect(),
            |root| sync(&root, pending),
        )
    };
    *FAILED.lock().unwrap() = failed;
}
pub(super) fn retain_failed(pending: &mut Pending) {
    let failed = FAILED.lock().unwrap();
    pending.retain(|id, _| failed.contains(id));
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
fn sync(root: &Path, pending: &Pending) -> BTreeSet<String> {
    pending
        .iter()
        .filter_map(|(id, edits)| sync_one(root, id, edits).err().map(|_| id.clone()))
        .collect()
}
fn sync_one(root: &Path, id: &str, edits: &[(u64, u64, Option<String>)]) -> Result<()> {
    if Path::new(id).file_name().and_then(|s| s.to_str()) != Some(id) {
        return Ok(());
    }
    let dir = root.join(id);
    if dir.is_symlink() || !dir.join("manifest.json").try_exists()? {
        return Ok(());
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
    let Ok(mut labels) = serde_json::from_slice::<Labels>(&bytes) else {
        return;
    };
    labels.sort_by_key(|l| l.0);
    let mut ids = BTreeMap::new();
    for e in entries
        .iter_mut()
        .filter(|e| e.source == MeetingSource::System)
    {
        let Some(name) = covered_name(&labels, e.start_ms, e.end_ms) else {
            continue;
        };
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
    let mut pending = Pending::from([("example".into(), vec![(0, 1000, Some("Guest".into()))])]);
    let other = root.join("later");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("manifest.json"), "{}").unwrap();
    pending.insert("later".into(), pending["example"].clone());
    assert_eq!(
        sync(&root, &pending),
        BTreeSet::from(["example".to_owned()])
    );
    let healthy: Labels =
        serde_json::from_slice(&std::fs::read(other.join(FILE)).unwrap()).unwrap();
    assert_eq!(healthy, vec![(0, 1000, "Guest".into())]);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "incomplete");
    std::fs::write(&file, "[]").unwrap();
    assert!(sync(&root, &pending).is_empty());
    assert!(sync(&root, &pending).is_empty());
    let saved: Labels = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    assert_eq!(saved, vec![(0, 1000, "Guest".into())]);
    std::fs::remove_dir_all(root).unwrap();
}

fn covered_name(labels: &Labels, start: u64, end: u64) -> Option<&str> {
    let mut through = start;
    let mut name = None;
    for (a, b, n) in labels.iter().take_while(|l| l.0 < end) {
        if *b <= start || a >= b {
            continue;
        }
        if *a > through || name.is_some_and(|old| old != n.as_str()) {
            return None;
        }
        through = through.max(*b);
        name = Some(n.as_str());
    }
    name.filter(|_| start < end && through >= end)
}

#[test]
fn attribution_requires_complete_unambiguous_coverage() {
    for (a, b) in [(0, 3), (3, 12), (0, 11)] {
        assert_eq!(covered_name(&vec![(a, b, "A".into())], 0, 12), None);
    }
    for (a, b, n, want) in [
        (4, 12, "A", None),
        (3, 12, "B", None),
        (1, 2, "B", None),
        (3, 12, "A", Some("A")),
    ] {
        let labels = vec![
            (0, if b == 2 { 12 } else { 3 }, "A".into()),
            (a, b, n.into()),
        ];
        assert_eq!(covered_name(&labels, 0, 12), want);
    }
}

#[test]
fn reload_preserves_existing_speaker_until_all_windows_agree() {
    let dir = std::env::temp_dir().join(format!("attribution-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (labels, expected) in [
        (vec![(0, 3, "A")], "Original"),
        (vec![(3, 12, "B"), (0, 3, "A")], "Original"),
        (vec![(0, 3, "A"), (4, 12, "A")], "Original"),
        (vec![(3, 12, "A"), (0, 3, "A")], "A"),
    ] {
        std::fs::write(dir.join(FILE), serde_json::to_vec(&labels).unwrap()).unwrap();
        let mut speakers = Speakers::default();
        let mut entry = TranscriptEntry::new(MeetingSource::System, 0, 12, "example");
        entry.speaker =
            Some(speakers.add(SpeakerName::parse("Original").unwrap(), NameSource::User));
        apply(&dir, &mut speakers, std::slice::from_mut(&mut entry));
        assert_eq!(
            speakers
                .name(entry.speaker.as_ref().unwrap())
                .unwrap()
                .as_str(),
            expected
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}
