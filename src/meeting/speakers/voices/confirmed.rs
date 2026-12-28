//! User-confirmed labels belong to the transcript. Keep them separate from
//! biometric data so disabling recognition still shows confirmed names.
use super::*;
use color_eyre::eyre::Result;
const FILE: &str = "confirmed-speakers.json";
type Labels = Vec<(u64, u64, String)>;

fn labels(book: &Book) -> BTreeMap<&str, Labels> {
    let mut map: BTreeMap<&str, Labels> = BTreeMap::new();
    for s in book.samples.iter().filter(|s| s.confirmed && !s.microphone) {
        if let Some(name) = book.names.get(&s.voice) {
            map.entry(&s.meeting)
                .or_default()
                .push((s.start, s.end, name.clone()));
        }
    }
    map
}
pub(super) fn sync(before: &Book, after: &Book) -> Result<()> {
    let old = labels(before);
    let new = labels(after);
    let root = crate::meeting::root()?;
    for &id in old.keys().chain(new.keys()).collect::<BTreeSet<_>>() {
        if old.get(id) == new.get(id)
            || Path::new(id).file_name().and_then(|x| x.to_str()) != Some(id)
        {
            continue;
        }
        let dir = root.join(id);
        if dir.is_symlink() || !dir.join("manifest.json").is_file() {
            continue;
        }
        let data = new.get(id).map(Vec::as_slice).unwrap_or_default();
        crate::durable::write_private(&dir.join(FILE), &serde_json::to_vec(data)?)?;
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
