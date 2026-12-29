//! Opt-in cross-meeting identities. IDs stay local, never in meeting exports.
use super::{
    NameSource, SpeakerName, Speakers,
    diarize::seeds,
    model,
    voiceprints::{SessionVoiceCache, WavSpanReader, shared_embedder},
};
use crate::meeting::{MeetingSource, MeetingStatus, TranscriptEntry, query::Meeting};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use zeroize::Zeroize;
mod confirmed;
mod discovery;
mod indexing;
pub use confirmed::failed as label_sync_failed;
pub use indexing::{finished, reconcile, scan};
mod profiles;
mod quality;
pub use profiles::{
    Confirmation, Erasure, MoveTo, clear, confirm, delete_sample, dismiss_erasure, erasure,
    flush_edits, move_sample, pending_indices, save_failed, save_profile, saving,
};
pub use quality::Quality;
mod store;
pub(crate) use store::exists;

#[derive(Clone, Serialize, Deserialize)]
pub struct Sample {
    pub meeting: String,
    #[serde(default)]
    pub microphone: bool,
    pub start: u64,
    pub end: u64,
    pub voice: u64,
    pub confirmed: bool,
    #[serde(default)]
    review_only: bool,
    pub suggestion: Option<String>,
    // Only the authenticated storage codec writes fingerprint values.
    #[serde(default, skip_serializing)]
    vector: Vec<f32>,
    // The encrypted payload stores PCM separately. Older JSON contains arrays.
    #[serde(default, skip_serializing)]
    clip: Vec<i16>,
    pub candidate: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    history: Vec<Origin>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Origin {
    voice: u64,
    name: String,
    confirmed: bool,
    merged: bool,
}
impl Sample {
    pub fn previous(&self) -> Option<(u64, &str, bool)> {
        self.history
            .last()
            .map(|h| (h.voice, h.name.as_str(), h.merged))
    }
    fn remember(&mut self, name: &str, merged: bool) {
        self.history.push(Origin {
            voice: self.voice,
            name: name.into(),
            confirmed: self.confirmed,
            merged,
        });
    }
    fn restore(&mut self, names: &mut BTreeMap<u64, String>) {
        if let Some(h) = self.history.pop() {
            names.entry(h.voice).or_insert(h.name);
            self.voice = h.voice;
            self.confirmed = h.confirmed;
            self.candidate = None;
        }
    }
    pub fn saved(&self) -> bool {
        !self.clip.is_empty()
    }
}
impl Drop for Sample {
    fn drop(&mut self) {
        self.vector.zeroize();
        self.clip.zeroize();
    }
}
#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Book {
    pub names: BTreeMap<u64, String>,
    #[serde(skip)]
    pub quality: BTreeMap<u64, Quality>,
    #[serde(skip)]
    pub by_voice: BTreeMap<u64, Vec<usize>>,
    #[serde(skip)]
    by_meeting: BTreeMap<String, BTreeSet<u64>>,
    #[serde(default)]
    automatic: BTreeMap<u64, u16>,
    #[serde(default)]
    pub colours: BTreeMap<u64, u16>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rgb: BTreeMap<u64, [u8; 3]>,
    pub samples: Vec<Sample>,
    pub clips: bool,
    indexed: BTreeSet<String>,
    #[serde(default)]
    indexed_mic: BTreeSet<String>,
    #[serde(default)]
    discovered_mic: BTreeSet<String>,
    next: u64,
    model: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pending_labels: confirmed::Pending,
}
pub enum Edit {
    Rename(u64, String),
    Colour(u64, Option<([u8; 3], u16)>),
    Assign(usize, u64),
    Separate(usize),
    Merge(u64, u64),
    Restore(usize),
    Unmerge(u64, u64),
    Delete(usize),
    Forget(u64),
    Clips(bool),
}
impl Book {
    pub fn contains_meeting(&self, id: &str) -> bool {
        self.by_meeting.contains_key(id)
    }
    pub fn matches_name(&self, meeting: &str, query: &str) -> bool {
        self.by_meeting.get(meeting).is_some_and(|ids| {
            ids.iter().any(|id| {
                self.names
                    .get(id)
                    .is_some_and(|name| name.to_lowercase().contains(query))
            })
        })
    }
    fn processed(&self, id: &str, microphone: bool) -> bool {
        if microphone {
            self.discovered_mic.contains(id)
        } else {
            self.indexed.contains(id)
        }
    }
    fn create(&mut self) -> u64 {
        self.next += 1;
        let n = self.next;
        let color = [
            "Violet", "Blue", "Amber", "Green", "Silver", "Red", "Indigo",
        ];
        let animal = [
            "Fox", "Otter", "Finch", "Owl", "Hare", "Robin", "Lynx", "Wren", "Deer", "Seal", "Wolf",
        ];
        let i = n as usize - 1;
        let mut name = format!("{} {}", color[i % 7], animal[i % 11]);
        if i >= 77 {
            name.push_str(&format!(" {}", 1 + i / 77));
        }
        self.names.insert(n, name);
        n
    }
    // One strict seed can bootstrap a nickname until the user confirms it.
    // Short review-only windows cannot seed another meeting.
    fn rank(&self, v: &[f32]) -> (Option<u64>, Option<u64>) {
        let mut scores = BTreeMap::<u64, f32>::new();
        let mut seen: BTreeSet<_> = self
            .samples
            .iter()
            .filter(|s| s.confirmed)
            .map(|s| s.voice)
            .collect();
        for s in &self.samples {
            if !s.confirmed && (s.review_only || !seen.insert(s.voice)) {
                continue;
            }
            let score = s.vector.iter().zip(v).map(|(a, b)| a * b).sum::<f32>();
            scores
                .entry(s.voice)
                .and_modify(|x| *x = x.max(score))
                .or_insert(score);
        }
        let mut ranked: Vec<_> = scores.into_iter().collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        let Some(&(id, best)) = ranked.first() else {
            return (None, None);
        };
        if best >= 0.72 && best - ranked.get(1).map_or(0., |x| x.1) >= 0.09 {
            (Some(id), None)
        } else {
            (None, (best >= 0.52).then_some(id))
        }
    }
    // Revisit provisional assignments against independent human feedback.
    // A correction never moves a confirmed sample, even for identical vectors.
    fn reconsider(&mut self) {
        use tract_onnx::prelude::tract_ndarray::ArrayView2;
        use zeroize::Zeroizing;
        let Some(width) = self.samples.first().map(|s| s.vector.len()) else {
            return;
        };
        if width == 0 || self.samples.iter().any(|s| s.vector.len() != width) {
            return;
        }
        let mut ids = Vec::new();
        let mut vectors = Zeroizing::new(Vec::new());
        let mut pending = Vec::new();
        for (i, s) in self.samples.iter().enumerate() {
            if s.confirmed {
                ids.push(s.voice);
                vectors.extend_from_slice(&s.vector);
            } else {
                pending.push(i);
            }
        }
        if ids.is_empty() {
            return;
        }
        // Limit temporary scores to 32 rows, even for a very large library.
        let anchors = ArrayView2::from_shape((ids.len(), width), vectors.as_slice()).unwrap();
        for indices in pending.chunks(32) {
            let mut batch = Zeroizing::new(Vec::with_capacity(indices.len() * width));
            for &i in indices {
                batch.extend_from_slice(&self.samples[i].vector);
            }
            let rows = ArrayView2::from_shape((indices.len(), width), batch.as_slice()).unwrap();
            let scores = rows.dot(&anchors.t());
            for (&index, row) in indices.iter().zip(scores.rows()) {
                let sample = &mut self.samples[index];
                let mut best = (0u64, 0f32);
                let mut runner = 0f32;
                for (&id, &score) in ids.iter().zip(row) {
                    if score > best.1 {
                        if id != best.0 {
                            runner = best.1;
                        }
                        best = (id, score);
                    } else if id != best.0 {
                        runner = runner.max(score);
                    }
                }
                if best.1 >= 0.86 && best.1 - runner >= 0.12 {
                    sample.voice = best.0;
                    sample.candidate = None;
                } else if best.0 != sample.voice && best.1 >= 0.62 {
                    sample.candidate = Some(best.0);
                }
            }
        }
    }
    fn refresh_clips(&mut self, only: Option<&BTreeSet<u64>>) {
        let mut counts = BTreeMap::new();
        for s in &mut self.samples {
            if only.is_some_and(|ids| !ids.contains(&s.voice)) {
                continue;
            }
            let count = counts.entry(s.voice).or_insert(0);
            if !self.clips || *count >= 3 {
                s.clip.zeroize();
                continue;
            }
            if s.clip.is_empty()
                && enabled(s.microphone)
                && !profiles::closing()
                && let Some((pcm, true)) = audio(&s.meeting, s.microphone)
                    .and_then(|mut wav| wav.read_range_ms(s.start, s.end))
            {
                s.clip = pcm.into_iter().map(|x| (x * 32767.) as i16).collect();
            }
            if !s.clip.is_empty() {
                *count += 1
            }
        }
    }
    fn edit(&mut self, edit: Edit) {
        let feedback = matches!(edit, Edit::Assign(..) | Edit::Separate(_));
        self.apply_edit(edit);
        self.finish_edit(feedback);
    }
    // The save queue applies all moves before reconsidering provisional matches.
    fn apply_edit(&mut self, edit: Edit) {
        match edit {
            Edit::Colour(id, value) if self.names.contains_key(&id) => {
                if let Some((rgb, hue)) = value {
                    self.rgb.insert(id, rgb);
                    self.colours.insert(id, hue % 360);
                } else {
                    self.colours.remove(&id);
                    self.rgb.remove(&id);
                }
            }
            Edit::Rename(id, s) => {
                if let (Some(name), Some(slot)) = (SpeakerName::parse(&s), self.names.get_mut(&id))
                {
                    *slot = name.as_str().into()
                }
            }
            Edit::Assign(i, id) if self.names.contains_key(&id) => {
                if let Some(s) = self.samples.get_mut(i) {
                    if s.voice != id {
                        s.remember(&self.names[&s.voice], false);
                    }
                    s.voice = id;
                    s.confirmed = true;
                    s.candidate = None;
                }
            }
            Edit::Separate(i) if i < self.samples.len() => {
                let id = self.create();
                self.apply_edit(Edit::Assign(i, id));
            }
            Edit::Merge(from, to)
                if from != to && self.names.contains_key(&from) && self.names.contains_key(&to) =>
            {
                for s in &mut self.samples {
                    if s.voice == from {
                        s.remember(&self.names[&from], true);
                        s.voice = to;
                        s.candidate = None;
                    }
                    if s.candidate == Some(from) {
                        s.candidate = None;
                    }
                }
            }
            Edit::Restore(i) if i < self.samples.len() => self.samples[i].restore(&mut self.names),
            Edit::Unmerge(to, from) => {
                // Only restore clips still in this merge. Later moves take precedence.
                for s in &mut self.samples {
                    if s.voice == to
                        && s.previous()
                            .is_some_and(|(v, _, merged)| merged && v == from)
                    {
                        s.restore(&mut self.names);
                    }
                }
            }
            Edit::Forget(id) => {
                self.colours.remove(&id);
                self.rgb.remove(&id);
                self.automatic.remove(&id);
                self.samples.retain(|s| s.voice != id);
                for s in &mut self.samples {
                    s.history.retain(|h| h.voice != id);
                }
            }
            Edit::Delete(i) if i < self.samples.len() => {
                let id = self.samples.remove(i).voice;
                if !self.samples.iter().any(|s| s.voice == id) {
                    self.automatic.remove(&id);
                    self.colours.remove(&id);
                    self.rgb.remove(&id);
                }
            }
            Edit::Clips(on) => {
                self.clips = on;
                if !on {
                    for s in &mut self.samples {
                        s.clip.zeroize();
                    }
                }
            }
            _ => (),
        }
    }
    fn finish_edit(&mut self, feedback: bool) {
        if feedback {
            self.reconsider();
        }
        let used: BTreeSet<_> = self.samples.iter().map(|s| s.voice).collect();
        self.names.retain(|id, _| used.contains(id));
        for s in &mut self.samples {
            if s.candidate.is_some_and(|id| !used.contains(&id)) {
                s.candidate = None;
            }
        }
    }
}
static BOOK: LazyLock<Mutex<Option<Arc<Book>>>> = LazyLock::new(Default::default);
static WRITER: Mutex<()> = Mutex::new(());
static BUSY: AtomicBool = AtomicBool::new(false);
static REV: AtomicU64 = AtomicU64::new(0);
static ERROR: AtomicBool = AtomicBool::new(false);
pub fn revision() -> (bool, u64) {
    (
        crate::labs::voice_recognition(),
        REV.load(Ordering::Acquire),
    )
}
pub fn snapshot() -> Option<Arc<Book>> {
    let book = BOOK.lock().ok()?;
    if profiles::closing() {
        return None;
    }
    book.clone()
}
pub fn busy() -> bool {
    BUSY.load(Ordering::Relaxed)
}
pub fn failed() -> bool {
    ERROR.load(Ordering::Relaxed)
}
fn publish(mut book: Option<Book>) {
    if let Some(b) = book.as_mut() {
        b.allocate_colours();
        b.assess();
    }
    *PREVIEW.lock().unwrap() = None;
    *BOOK.lock().unwrap() = book.map(Arc::new);
    ERROR.store(false, Ordering::Relaxed);
    REV.fetch_add(1, Ordering::Release);
}
// Only the final replacement competes with changes to opt-in settings.
// No credential lookup, model work or encoding runs under this lock.
static COMMIT: Mutex<()> = Mutex::new(());
pub(crate) fn publish_settings(change: impl FnOnce() -> bool) {
    let _gate = COMMIT.lock().unwrap();
    if change() {
        profiles::SESSION.fetch_add(1, Ordering::AcqRel);
    }
}

// False means a review edit won the race. Reuse the extracted embeddings
// but rank them again against the latest profile snapshot.
fn persist_with(
    old: &Arc<Book>,
    mut book: Book,
    session: u64,
    microphone: bool,
    prepare: impl FnOnce(&Book) -> color_eyre::eyre::Result<store::Prepared>,
) -> bool {
    if !indexing::current(session) || !enabled(microphone) {
        return true;
    }
    book.allocate_colours();
    book.assess();
    let staged = prepare(&book);
    // Erasure can hold WRITER while waiting for the stage lock. Never
    // wait for it while holding a stage, even when the session is stale.
    let Ok(_writer) = WRITER.try_lock() else {
        drop(staged);
        drop(WRITER.lock().unwrap());
        return !indexing::current(session);
    };
    let _gate = COMMIT.lock().unwrap();
    if !indexing::current(session) || !enabled(microphone) {
        return true;
    }
    if !snapshot().is_some_and(|latest| Arc::ptr_eq(old, &latest)) {
        return false;
    }
    if let Ok(outcome) = staged.and_then(store::Prepared::commit) {
        record_durability(outcome);
        *PREVIEW.lock().unwrap() = None;
        *BOOK.lock().unwrap() = Some(Arc::new(book));
        ERROR.store(false, Ordering::Release);
        REV.fetch_add(1, Ordering::Release);
    } else {
        ERROR.store(true, Ordering::Release);
    }
    true
}
static UNCERTAIN: AtomicBool = AtomicBool::new(false);
fn record_durability(outcome: store::Durability) {
    UNCERTAIN.store(outcome == store::Durability::Uncertain, Ordering::Release);
}
pub fn sync_uncertain() -> bool {
    UNCERTAIN.load(Ordering::Acquire)
}
fn track(microphone: bool) -> &'static str {
    if microphone {
        "microphone.wav"
    } else {
        "system.wav"
    }
}
fn enabled(microphone: bool) -> bool {
    crate::labs::voice_recognition()
        && (!microphone || crate::app_settings::meeting_voice_microphone())
}
fn audio(id: &str, microphone: bool) -> Option<WavSpanReader> {
    if Path::new(id).file_name()?.to_str()? != id {
        return None;
    }
    WavSpanReader::open(
        &crate::meeting::root()
            .ok()?
            .join(id)
            .join(track(microphone)),
    )
}
#[derive(Clone, Default, PartialEq, Eq)]
pub enum Progress {
    #[default]
    Idle,
    Loading,
    Model,
    Reading(String, bool),
    Unavailable(String),
}
static PROGRESS: Mutex<Progress> = Mutex::new(Progress::Idle);
static PENDING: AtomicU64 = AtomicU64::new(0);
static INDEXER: Mutex<()> = Mutex::new(());
pub fn progress() -> (Progress, u64) {
    (
        PROGRESS.lock().unwrap().clone(),
        PENDING.load(Ordering::Relaxed),
    )
}
fn report(stage: Progress) {
    *PROGRESS.lock().unwrap() = stage;
}

static LEVEL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub fn preview_level() -> f32 {
    f32::from_bits(LEVEL.load(Ordering::Relaxed))
}
static PLAYBACK: Mutex<()> = Mutex::new(());
static PREVIEW: Mutex<Option<(usize, u64)>> = Mutex::new(None);
static TOKEN: AtomicU64 = AtomicU64::new(0);
pub fn playing() -> Option<usize> {
    PREVIEW.lock().unwrap().map(|(i, _)| i)
}
pub fn play(index: usize, sample: &Sample, wake: impl Fn() + Send + 'static) {
    let token = TOKEN.fetch_add(1, Ordering::Relaxed);
    let mut active = PREVIEW.lock().unwrap();
    if active.take().is_some_and(|(i, _)| i == index) {
        return;
    }
    LEVEL.store(0, Ordering::Relaxed);
    *active = Some((index, token));
    drop(active);
    let sample = sample.clone();
    std::thread::spawn(move || {
        wake();
        preview(&sample, index, token);
        let mut active = PREVIEW.lock().unwrap();
        if *active == Some((index, token)) {
            *active = None;
        }
        drop(active);
        wake();
    });
}
fn preview(sample: &Sample, index: usize, token: u64) {
    let _output = PLAYBACK.lock().unwrap();
    let current =
        || *PREVIEW.lock().unwrap() == Some((index, token)) && crate::labs::voice_recognition();
    if !current() {
        return;
    }
    let samples = if !sample.clip.is_empty() {
        sample.clip.iter().map(|x| *x as f32 / 32768.).collect()
    } else if let Some((pcm, true)) = audio(&sample.meeting, sample.microphone)
        .and_then(|mut wav| wav.read_range_ms(sample.start, sample.end))
    {
        pcm
    } else {
        return;
    };
    if let Ok(mut sink) = crate::audio::open_default_output_sink() {
        sink.log_on_drop(false);
        let player = rodio::Player::connect_new(sink.mixer());
        // Forty milliseconds per meter reading, using the playback cursor.
        let levels: Vec<f32> = samples
            .chunks(640)
            .map(|chunk| (chunk.iter().map(|x| x * x).sum::<f32>() / chunk.len() as f32).sqrt())
            .collect();
        player.append(rodio::buffer::SamplesBuffer::new(
            1.try_into().unwrap(),
            16000.try_into().unwrap(),
            samples,
        ));
        while current() && !player.empty() {
            let pos = player.get_pos().as_millis() as usize / 40;
            LEVEL.store(
                levels.get(pos).copied().unwrap_or_default().to_bits(),
                Ordering::Relaxed,
            );
            std::thread::sleep(Duration::from_millis(16));
        }
        player.stop();
    }
}
pub fn apply(dir: &Path, speakers: &mut Speakers, entries: &mut [TranscriptEntry]) {
    // Predictions are a review overlay, never user-authored transcript data.
    if dir.parent() == crate::meeting::root().ok().as_deref() {
        confirmed::apply(dir, speakers, entries);
    }
}
#[cfg(test)]
pub(crate) fn review_fixture() -> Book {
    let mut b = Book::default();
    for vector in [vec![1., 0.], vec![0., 1.]] {
        let voice = b.create();
        b.samples.push(Sample {
            meeting: "example".into(),
            microphone: true,
            start: 1000,
            end: 2100,
            voice,
            confirmed: false,
            review_only: true,
            suggestion: None,
            vector,
            clip: vec![1],
            candidate: None,
            history: Vec::new(),
        });
    }
    b
}

#[cfg(test)]
pub(crate) fn show_fixture(book: Option<Book>) {
    publish(book);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn microphone_index_is_independent_for_existing_libraries() {
        let b: Book = serde_json::from_str(
            r#"{"names":{},"samples":[],"clips":false,"indexed":["old"],"next":0,"model":""}"#,
        )
        .unwrap();
        assert!(b.processed("old", false));
        assert!(!b.processed("old", true));
        assert_eq!(track(true), "microphone.wav");
    }
    #[test]
    fn only_one_provisional_seed_per_voice_until_confirmation() {
        let mut b = review_fixture();
        for s in &mut b.samples {
            s.voice = 1;
            s.review_only = false;
        }
        assert_eq!(b.rank(&[1., 0.]), (Some(1), None));
        assert_eq!(b.rank(&[0., 1.]), (None, None));
        b.samples[1].confirmed = true;
        assert_eq!(b.rank(&[1., 0.]), (None, None));
        assert_eq!(b.rank(&[0., 1.]), (Some(1), None));
    }
    #[test]
    fn short_turns_group_locally_until_confirmed() {
        let mut b = review_fixture();
        assert_eq!(discovery::group(&b, "example", &[0.92, 0.2]), Some(1));
        assert_eq!(discovery::group(&b, "other", &[1., 0.]), None);
        assert_eq!(b.rank(&[1., 0.]), (None, None));
        b.edit(Edit::Assign(0, 1));
        assert_eq!(b.rank(&[1., 0.]), (Some(1), None));
        b.indexed_mic.insert("example".into());
        assert!(!b.processed("example", true));
        b.discovered_mic.insert("example".into());
        b.edit(Edit::Delete(1));
        assert!(b.processed("example", true));
    }
    #[test]
    fn merge_can_be_undone_after_reload_without_moving_later_corrections() {
        let mut b = review_fixture();
        b.samples[0].confirmed = true;
        b.samples.push(b.samples[0].clone());
        b.edit(Edit::Merge(1, 2));
        assert_eq!(b.names.len(), 1);
        let mut b: Book = serde_json::from_slice(&serde_json::to_vec(&b).unwrap()).unwrap();
        b.edit(Edit::Separate(2));
        b.edit(Edit::Unmerge(2, 1));
        assert_eq!(b.names[&1], "Violet Fox");
        assert!(b.samples[0].confirmed);
        assert_eq!(
            b.samples.iter().map(|s| s.voice).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        b.edit(Edit::Restore(2));
        assert_eq!(b.samples[2].voice, 2);
        b.edit(Edit::Restore(2));
        assert_eq!(b.samples[2].voice, 1);
    }
    #[test]
    fn matching_and_corrections() {
        let mut b = Book::default();
        for v in [vec![1., 0.], vec![0., 1.]] {
            let voice = b.create();
            b.samples.push(Sample {
                meeting: "a".into(),
                microphone: false,
                start: 0,
                end: 1800,
                voice,
                confirmed: false,
                review_only: false,
                suggestion: None,
                vector: v,
                clip: vec![1],
                candidate: None,
                history: Vec::new(),
            });
        }
        assert_eq!(b.names[&1], "Violet Fox");
        assert_eq!(b.rank(&[0.98, 0.1]), (Some(1), None));
        assert_eq!(b.rank(&[0.72, 0.69]), (None, Some(1)));
        let mut more = b.clone();
        more.samples.push(more.samples[1].clone());
        more.samples[2].meeting = "another".into();
        more.edit(Edit::Assign(1, 1));
        assert_eq!(more.samples[2].voice, 1);
        assert!(!more.samples[2].confirmed);
        b.edit(Edit::Assign(1, 1));
        assert_eq!(b.names.len(), 1);
        assert_eq!(b.rank(&[0., 1.]).0, Some(1));
        b.edit(Edit::Separate(1));
        assert_eq!(b.names.len(), 2);
        b.edit(Edit::Clips(false));
        assert!(b.samples.iter().all(|s| s.clip.is_empty()));
        b.edit(Edit::Forget(1));
        assert_eq!(b.samples.len(), 1);
    }
}

#[cfg(test)]
pub(crate) fn directory_fixture() -> Book {
    let mut book = scale_fixture();
    book.clips = true;
    for (i, s) in book.samples.iter_mut().enumerate() {
        if (15..18).contains(&(i % 20)) && s.voice != 6 {
            s.clip = vec![0; 16];
        }
    }
    book
}

#[cfg(test)]
pub(crate) fn scale_fixture() -> Book {
    let mut b = Book::default();
    let template = review_fixture().samples.remove(0);
    for person in 0..300 {
        let voice = b.create();
        for n in 0..20 {
            let mut s = template.clone();
            s.voice = voice;
            s.meeting = format!("meeting-{}", (person * 20 + n) % 500);
            s.start = 1000 + person as u64 * 3000;
            s.end = s.start + 2100;
            s.confirmed = n < 15 || person % 5 == 4;
            s.clip.clear();
            s.vector = (0..192)
                .map(|i| (((person * 13 + n + i * 17) % 97) as f32 - 48.) / 390.)
                .collect();
            b.samples.push(s);
        }
    }
    b.names.insert(1, "Sam Rivera".into());
    b.names.insert(
        2,
        "Alexandra Montgomery-Wilson of the Northern Office".into(),
    );
    b.names.insert(300, "Kai Rivera".into());
    b
}

#[test]
fn feedback_compares_distinct_voices_across_batches() {
    let mut book = review_fixture();
    book.samples[0].confirmed = true;
    book.samples[1].confirmed = true;
    book.samples.push(book.samples[0].clone());
    for i in 0..65 {
        let mut pending = book.samples[1].clone();
        pending.confirmed = false;
        pending.vector = if i % 2 == 0 {
            vec![1., 0.]
        } else {
            vec![0.87, 0.80]
        };
        book.samples.push(pending);
    }
    book.reconsider();
    for (i, s) in book.samples.iter().skip(3).enumerate() {
        assert_eq!(s.voice, if i % 2 == 0 { 1 } else { 2 });
        assert_eq!(s.candidate, if i % 2 == 0 { None } else { Some(1) });
    }
    book.assess();
    assert!(book.matches_name("example", "violet"));
    book.edit(Edit::Rename(1, "Rivera".into()));
    assert!(book.matches_name("example", "rivera"));
    assert!(!book.matches_name("example", "violet"));
    assert!(!book.matches_name("other", "rivera"));
}
