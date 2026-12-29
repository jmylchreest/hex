//! Schedule each track independently. A damaged WAV must not monopolize
//! every scan, and a partial pass must never mark a recording complete.
use super::*;

#[derive(Default)]
struct Retries(BTreeMap<(String, bool), (Instant, Duration)>);
static RETRIES: LazyLock<Mutex<Retries>> = LazyLock::new(Default::default);

impl Retries {
    fn budget(&self, id: &str, mic: bool, now: Instant) -> Option<Duration> {
        match self.0.get(&(id.to_owned(), mic)) {
            Some((retry, _)) if now < *retry => None,
            Some((_, budget)) => Some(*budget),
            None => Some(Duration::from_secs(90)),
        }
    }
    fn defer(&mut self, id: &str, mic: bool, budget: Duration, now: Instant) {
        self.0.insert(
            (id.to_owned(), mic),
            (now + Duration::from_secs(60), budget),
        );
    }
}
pub(super) fn current(session: u64) -> bool {
    profiles::SESSION.load(Ordering::Acquire) == session
        && !profiles::closing()
        && crate::labs::voice_recognition()
        && !crate::desktop::process_exit::quitting()
}

pub fn scan(root: &Path, meetings: &[Arc<Meeting>]) {
    if !crate::labs::voice_recognition() || profiles::closing() {
        return;
    }
    if crate::meeting::root().ok().as_deref() != Some(root) || BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    let session = profiles::SESSION.load(Ordering::Acquire);
    let book = snapshot();
    let now = Instant::now();
    let mut deferred = None;
    let mut pending = meetings.iter().filter(|m| {
        !m.in_progress
            && m.status == MeetingStatus::Complete
            && !m.entries.is_empty()
            && [false, true].into_iter().any(|mic| {
                enabled(mic)
                    && book.as_ref().is_none_or(|b| !b.processed(&m.id, mic))
                    && root.join(&m.id).join(track(mic)).is_file()
                    && {
                        let ready = RETRIES.lock().unwrap().budget(&m.id, mic, now).is_some();
                        if !ready {
                            deferred = Some(m.id.clone());
                        }
                        ready
                    }
            })
    });
    let next = pending.next().cloned();
    PENDING.store(pending.count() as u64, Ordering::Relaxed);
    if next.is_none() && book.is_some() {
        if let Ok(_idle) = INDEXER.try_lock() {
            report(deferred.map_or(Progress::Idle, Progress::Unavailable));
        }
        BUSY.store(false, Ordering::Release);
        return;
    }
    std::thread::spawn(move || {
        if snapshot().is_none() {
            report(Progress::Loading);
        }
        run(next, session);
        BUSY.store(false, Ordering::Release);
    });
}
pub fn reconcile(enabled: bool) {
    if !enabled {
        profiles::close(None);
        RETRIES.lock().unwrap().0.clear();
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
    let session = profiles::SESSION.load(Ordering::Acquire);
    let entries = entries.to_vec();
    let speakers = speakers.clone();
    std::thread::spawn(move || {
        if snapshot().is_none() {
            run(None, session);
        }
        index(&id, &speakers, &entries, session);
    });
}
fn run(next: Option<Arc<Meeting>>, session: u64) {
    if snapshot().is_none() {
        let _lock = WRITER.lock().unwrap();
        if !current(session) {
            return;
        }
        if snapshot().is_some() {
            return;
        }
        match store::load() {
            Ok(book) => {
                if !current(session) {
                    return;
                }
                confirmed::recover(&book);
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
    index(&m.id, &m.manifest.speakers, &m.entries, session);
}
fn index(id: &str, speakers: &Speakers, entries: &[TranscriptEntry], session: u64) {
    let _index = INDEXER.lock().unwrap();
    for microphone in [false, true] {
        if !current(session) {
            return;
        }
        let Some(budget) = RETRIES
            .lock()
            .unwrap()
            .budget(id, microphone, Instant::now())
        else {
            continue;
        };
        if enabled(microphone) && snapshot().is_some_and(|b| !b.processed(id, microphone)) {
            index_track(id, speakers, entries, microphone, budget, session);
            let mut stage = PROGRESS.lock().unwrap();
            if matches!(*stage, Progress::Reading(..)) {
                *stage = Progress::Idle;
            }
            if matches!(*stage, Progress::Model) {
                break;
            }
        }
    }
}
fn defer_incomplete(id: &str, microphone: bool, budget: Duration) {
    RETRIES
        .lock()
        .unwrap()
        .defer(id, microphone, budget, Instant::now());
    report(Progress::Unavailable(id.to_owned()));
}
fn index_track(
    id: &str,
    speakers: &Speakers,
    entries: &[TranscriptEntry],
    microphone: bool,
    budget: Duration,
    session: u64,
) {
    if !crate::meeting::root().is_ok_and(|root| root.join(id).join(track(microphone)).is_file()) {
        return;
    }
    let Some(path) = model::installed_or_kick_background() else {
        report(Progress::Model);
        return;
    };
    report(Progress::Reading(id.to_owned(), microphone));
    let Some(engine) = shared_embedder(&path) else {
        defer_incomplete(id, microphone, budget);
        return;
    };
    let Some(mut wav) = audio(id, microphone) else {
        defer_incomplete(id, microphone, budget);
        return;
    };

    let active = || current(session) && enabled(microphone);
    if !active() {
        return;
    }
    let mut cache = SessionVoiceCache::default();
    let deadline = Instant::now() + budget;
    let seeds = seeds::extract_while(
        entries,
        &[],
        &engine,
        &mut wav,
        &mut cache,
        deadline,
        active,
    );
    if !active() {
        return;
    }
    let extra = if microphone {
        discovery::collect(
            entries, &seeds, &engine, &mut wav, &mut cache, deadline, active,
        )
    } else {
        Vec::new()
    };
    if !current(session) {
        return;
    }
    if wav.incomplete() {
        defer_incomplete(id, microphone, budget);
        return;
    }
    if Instant::now() >= deadline {
        RETRIES.lock().unwrap().defer(
            id,
            microphone,
            (budget * 2).min(Duration::from_secs(3600)),
            Instant::now(),
        );
        report(Progress::Unavailable(id.to_owned()));
        return;
    }
    RETRIES
        .lock()
        .unwrap()
        .0
        .remove(&(id.to_owned(), microphone));
    while enabled(microphone) && current(session) {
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
            if !current(session) {
                return;
            }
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
        if wav.incomplete() {
            defer_incomplete(id, microphone, budget);
            return;
        }
        if persist_with(&old, book, session, microphone, |b| {
            store::prepare(b, Some(session))
        }) {
            return;
        }
    }
}

#[test]
fn retry_is_scoped_to_one_track_and_preserves_the_longer_budget() {
    let mut retries = Retries::default();
    let now = Instant::now();
    retries.defer("new", false, Duration::from_secs(180), now);
    assert_eq!(retries.budget("new", false, now), None);
    assert!(retries.budget("new", true, now).is_some());
    assert!(retries.budget("older", false, now).is_some());
    assert_eq!(
        retries.budget("new", false, now + Duration::from_secs(61)),
        Some(Duration::from_secs(180))
    );
}
