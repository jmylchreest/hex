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
mod profiles;
mod quality;
pub use profiles::{
    Confirmation, MoveTo, confirm, delete_sample, move_sample, pending_indices, save_failed,
    save_profile, saving,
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
    #[serde(default)]
    automatic: BTreeMap<u64, u16>,
    #[serde(default)]
    pub colours: BTreeMap<u64, u16>,
    pub samples: Vec<Sample>,
    pub clips: bool,
    indexed: BTreeSet<String>,
    #[serde(default)]
    indexed_mic: BTreeSet<String>,
    #[serde(default)]
    discovered_mic: BTreeSet<String>,
    next: u64,
    model: String,
}
pub enum Edit {
    Rename(u64, String),
    Colour(u64, Option<u16>),
    Assign(usize, u64),
    Separate(usize),
    Merge(u64, u64),
    Restore(usize),
    Unmerge(u64, u64),
    Delete(usize),
    Forget(u64),
    Clips(bool),
    Clear,
}
impl Book {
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
    // Require a clear lead against the second distinct identity. Provisional
    // matches never become exemplars until explicitly confirmed.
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
        let anchors: Vec<_> = self
            .samples
            .iter()
            .filter(|s| s.confirmed)
            .map(|s| (s.voice, zeroize::Zeroizing::new(s.vector.clone())))
            .collect();
        if anchors.is_empty() {
            return;
        }
        for sample in self.samples.iter_mut().filter(|s| !s.confirmed) {
            let mut best = (0u64, 0f32);
            let mut scores = BTreeMap::<u64, f32>::new();
            for (id, v) in &anchors {
                let score = sample
                    .vector
                    .iter()
                    .zip(v.iter())
                    .map(|(a, b)| a * b)
                    .sum::<f32>();
                scores
                    .entry(*id)
                    .and_modify(|x| *x = x.max(score))
                    .or_insert(score);
                if score > best.1 {
                    best = (*id, score);
                }
            }
            scores.remove(&best.0);
            let runner = scores.values().copied().fold(0f32, f32::max);
            if best.1 >= 0.86 && best.1 - runner >= 0.12 {
                sample.voice = best.0;
                sample.candidate = None;
            } else if best.0 != sample.voice && best.1 >= 0.62 {
                sample.candidate = Some(best.0);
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
                if let Some(hue) = value {
                    self.colours.insert(id, hue % 360);
                } else {
                    self.colours.remove(&id);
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
    BOOK.lock().ok()?.clone()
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
fn persist(mut book: Book) {
    book.allocate_colours();
    if !crate::labs::voice_recognition() {
        return;
    }
    if store::save(&book).is_err() {
        ERROR.store(true, Ordering::Relaxed);
    } else if crate::labs::voice_recognition() {
        publish(Some(book));
    }
}
pub fn change(edit: Edit, expected: u64) {
    std::thread::spawn(move || {
        let _lock = WRITER.lock().unwrap();
        if matches!(edit, Edit::Clear) {
            if store::erase().is_ok() {
                publish(None)
            } else {
                ERROR.store(true, Ordering::Relaxed)
            }
            return;
        }
        if revision() != (true, expected) {
            return;
        }
        if let Some(book) = snapshot() {
            let mut copy = (*book).clone();
            let forget = matches!(edit, Edit::Forget(_));
            copy.edit(edit);
            if copy.clips {
                copy.refresh_clips(None);
            }
            if !forget && crate::labs::voice_recognition() && confirmed::sync(&book, &copy).is_err()
            {
                ERROR.store(true, Ordering::Relaxed);
                return;
            }
            persist(copy);
        }
    });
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
pub fn scan(root: &Path, meetings: &[Arc<Meeting>]) {
    if !crate::labs::voice_recognition() {
        if snapshot().is_some() {
            publish(None)
        }
        return;
    }
    if crate::meeting::root().ok().as_deref() != Some(root) || BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    let book = snapshot();
    let mut pending = meetings.iter().filter(|m| {
        !m.in_progress
            && m.status == MeetingStatus::Complete
            && !m.entries.is_empty()
            && [false, true].into_iter().any(|mic| {
                enabled(mic)
                    && book.as_ref().is_none_or(|b| !b.processed(&m.id, mic))
                    && root.join(&m.id).join(track(mic)).is_file()
            })
    });
    let next = pending.next().cloned();
    PENDING.store(pending.count() as u64, Ordering::Relaxed);
    if next.is_none() && book.is_some() {
        if let Ok(_idle) = INDEXER.try_lock() {
            report(Progress::Idle);
        }
        BUSY.store(false, Ordering::Release);
        return;
    }
    std::thread::spawn(move || {
        if snapshot().is_none() {
            report(Progress::Loading);
        }
        run(next);
        BUSY.store(false, Ordering::Release);
    });
}
pub fn reconcile(enabled: bool) {
    if !enabled && snapshot().is_some() {
        publish(None);
    }
}
pub fn finished(directory: &Path, speakers: &Speakers, entries: &[TranscriptEntry]) {
    if !crate::labs::voice_recognition()
        || directory.parent() != crate::meeting::root().ok().as_deref()
    {
        return;
    }
    let Some(id) = directory
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::to_owned)
    else {
        return;
    };
    let entries = entries.to_vec();
    let speakers = speakers.clone();
    std::thread::spawn(move || {
        if snapshot().is_none() {
            run(None);
        }
        index(&id, &speakers, &entries);
    });
}
fn run(next: Option<Arc<Meeting>>) {
    if snapshot().is_none() {
        let _lock = WRITER.lock().unwrap();
        if !crate::labs::voice_recognition() {
            return;
        }
        if snapshot().is_some() {
            return;
        }
        match store::load() {
            Ok(book) => {
                publish(Some(book));
                report(Progress::Idle);
            }
            Err(_) => {
                ERROR.store(true, Ordering::Relaxed);
                std::thread::sleep(Duration::from_secs(2));
                return;
            }
        }
        return;
    }
    let Some(m) = next else { return };
    index(&m.id, &m.manifest.speakers, &m.entries);
}
fn index(id: &str, speakers: &Speakers, entries: &[TranscriptEntry]) {
    let _index = INDEXER.lock().unwrap();
    for microphone in [false, true] {
        if enabled(microphone) && snapshot().is_some_and(|b| !b.processed(id, microphone)) {
            index_track(id, speakers, entries, microphone);
            let mut stage = PROGRESS.lock().unwrap();
            if matches!(*stage, Progress::Reading(..)) {
                *stage = Progress::Idle;
            }
            if matches!(*stage, Progress::Model | Progress::Unavailable(_)) {
                break;
            }
        }
    }
}
fn index_track(id: &str, speakers: &Speakers, entries: &[TranscriptEntry], microphone: bool) {
    if !crate::meeting::root().is_ok_and(|root| root.join(id).join(track(microphone)).is_file()) {
        return;
    }
    let Some(path) = model::installed_or_kick_background() else {
        report(Progress::Model);
        return;
    };
    report(Progress::Reading(id.to_owned(), microphone));
    let Some(engine) = shared_embedder(&path) else {
        report(Progress::Unavailable(id.to_owned()));
        return;
    };
    let Some(mut wav) = audio(id, microphone) else {
        report(Progress::Unavailable(id.to_owned()));
        return;
    };

    let mut cache = SessionVoiceCache::default();
    let deadline = Instant::now() + Duration::from_secs(90);
    let seeds = seeds::extract_seeds(entries, &[], &engine, &mut wav, &mut cache, deadline);
    let extra = if microphone {
        discovery::collect(entries, &seeds, &engine, &mut wav, &mut cache, deadline)
    } else {
        Vec::new()
    };
    let _lock = WRITER.lock().unwrap();
    if !enabled(microphone) || crate::desktop::process_exit::quitting() {
        return;
    }
    let Some(old) = snapshot() else { return };
    if old.processed(id, microphone) {
        return;
    }
    let mut book = (*old).clone();
    if !book.model.is_empty() && book.model != model::CAMPPLUS.sha256 {
        ERROR.store(true, Ordering::Relaxed);
        return;
    }
    book.model = model::CAMPPLUS.sha256.into();
    // Older libraries already processed the strict seeds. Never replay
    // those edits (including ignored samples) during the one-time upgrade.
    let add_seeds = if microphone {
        book.discovered_mic.insert(id.to_owned());
        book.indexed_mic.insert(id.to_owned())
    } else {
        book.indexed.insert(id.to_owned())
    };
    let strict = seeds
        .iter()
        .filter(|_| add_seeds)
        .map(|s| (s.span.start_ms(), s.span.end_ms(), &s.embedding, false));
    let review = extra.iter().map(|(a, b, v)| (*a, *b, v, true));
    for (start, end, embedding, review_only) in strict.chain(review) {
        if review_only
            && book
                .samples
                .iter()
                .any(|s| s.meeting == id && s.microphone && s.start < end && s.end > start)
        {
            continue;
        }
        let vector = embedding.as_slice().to_vec();
        let (matched, candidate) = if review_only {
            (discovery::group(&book, id, &vector), None)
        } else {
            book.rank(&vector)
        };
        let voice = matched.unwrap_or_else(|| book.create());
        let suggestion = entries
            .iter()
            .find(|e| {
                !microphone
                    && e.source == MeetingSource::System
                    && e.start_ms <= (start + (end - start) / 2)
                    && e.end_ms > (start + (end - start) / 2)
            })
            .and_then(|e| speakers.name(e.speaker.as_ref()?))
            .map(|n| n.as_str().to_owned());
        let mut clip = Vec::new();
        if book.clips
            && book
                .samples
                .iter()
                .filter(|s| s.voice == voice && !s.clip.is_empty())
                .count()
                < 3
            && let Some((pcm, true)) = wav.read_range_ms(start, end)
        {
            clip = pcm.into_iter().map(|x| (x * 32767.) as i16).collect();
        }
        book.samples.push(Sample {
            meeting: id.to_owned(),
            microphone,
            start,
            end,
            voice,
            confirmed: false,
            review_only,
            suggestion,
            vector,
            clip,
            candidate,
            history: Vec::new(),
        });
    }
    if enabled(microphone) {
        persist(book);
    }
}
pub fn apply(dir: &Path, speakers: &mut Speakers, entries: &mut [TranscriptEntry]) {
    if dir.parent() != crate::meeting::root().ok().as_deref() {
        return;
    }
    confirmed::apply(dir, speakers, entries);
    if !crate::labs::voice_recognition() {
        return;
    }
    let Some(book) = snapshot() else { return };
    let Some(id) = dir.file_name().and_then(|s| s.to_str()) else {
        return;
    };
    let samples: Vec<_> = book
        .samples
        .iter()
        .filter(|s| !s.microphone && s.meeting == id)
        .collect();
    let mut ids = BTreeMap::new();
    for e in entries
        .iter_mut()
        .filter(|e| e.source == MeetingSource::System)
    {
        let mut overlapping = samples
            .iter()
            .filter(|s| s.start < e.end_ms && s.end > e.start_ms);
        let Some(first) = overlapping.next() else {
            continue;
        };
        if overlapping.any(|s| s.voice != first.voice) {
            continue;
        }
        if !first.confirmed
            && e.speaker
                .as_ref()
                .and_then(|id| speakers.name(id))
                .is_some()
        {
            continue;
        }
        if let Some(name) = book
            .names
            .get(&first.voice)
            .and_then(|s| SpeakerName::parse(s))
        {
            e.speaker = Some(
                ids.entry(first.voice)
                    .or_insert_with(|| speakers.add(name, NameSource::User))
                    .clone(),
            );
        }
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
