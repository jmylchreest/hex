//! Stable colours and ordered, optimistic saves for voice edits.
use super::*;

impl Book {
    pub fn automatic_hue(&self, id: u64) -> u16 {
        self.automatic.get(&id).copied().unwrap_or_default() % 360
    }

    pub fn hue(&self, id: u64) -> u16 {
        self.colours
            .get(&id)
            .or_else(|| self.automatic.get(&id))
            .copied()
            .unwrap_or_default()
            % 360
    }

    // Freeze a voice's initial colour so renames never reshuffle other speakers.
    pub fn allocate_colours(&mut self) {
        if self.names.keys().all(|id| self.automatic.contains_key(id)) {
            return;
        }
        let mut separation = [360u16; 360];
        let reserve = |separation: &mut [u16; 360], hue: u16| {
            for (angle, gap) in separation.iter_mut().enumerate() {
                let d = hue.abs_diff(angle as u16);
                *gap = (*gap).min(d.min(360 - d));
            }
        };
        for &id in self
            .names
            .keys()
            .filter(|id| self.automatic.contains_key(id))
        {
            reserve(&mut separation, self.hue(id));
        }
        for (&id, name) in &self.names {
            if self.automatic.contains_key(&id) {
                continue;
            }
            let hue = next_hue(name, &separation);
            self.automatic.insert(id, hue);
            reserve(&mut separation, hue);
        }
    }
}

// Maximise the smallest angular separation. The name only breaks ties.
fn next_hue(name: &str, separation: &[u16; 360]) -> u16 {
    let hash = name
        .trim()
        .to_lowercase()
        .bytes()
        .fold(2166136261u32, |h, b| {
            (h ^ u32::from(b)).wrapping_mul(16777619)
        });
    let preferred = (hash % 360) as u16;
    (0..360)
        .rev()
        .map(|i| (preferred + i) % 360)
        .max_by_key(|&h| separation[h as usize])
        .unwrap_or(preferred)
}

// Hide snapshots immediately on disable. Accepted edits finish in order,
// then the same writer drops the book before another session can load.
static CLOSING: AtomicBool = AtomicBool::new(false);
type EraseJob = Box<dyn FnOnce() -> bool + Send>;
static ERASE: Mutex<Option<EraseJob>> = Mutex::new(None);
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Erasure {
    Idle,
    Deleting,
    Deleted,
    Failed,
}
static ERASURE: Mutex<Erasure> = Mutex::new(Erasure::Idle);
pub fn erasure() -> Erasure {
    *ERASURE.lock().unwrap()
}
pub fn dismiss_erasure() {
    let mut state = ERASURE.lock().unwrap();
    if *state == Erasure::Deleted {
        *state = Erasure::Idle;
    }
}
pub(super) static SESSION: AtomicU64 = AtomicU64::new(0);
pub(super) fn closing() -> bool {
    CLOSING.load(Ordering::Acquire)
}
pub fn flush_edits() {
    while saving() {
        std::thread::sleep(Duration::from_millis(10));
    }
}
pub fn clear(wake: impl FnOnce() + Send + 'static) {
    queue_erase(|| store::erase().is_ok(), wake);
}
fn queue_erase(
    erase: impl FnOnce() -> bool + Send + 'static,
    wake: impl FnOnce() + Send + 'static,
) {
    close(Some(Box::new(move || {
        let ok = erase();
        if ok {
            record_durability(store::Durability::Synced);
        }
        *ERASURE.lock().unwrap() = if ok {
            Erasure::Deleted
        } else {
            Erasure::Failed
        };
        wake();
        ok
    })));
}
pub(super) fn close(erase: Option<EraseJob>) {
    let _queue = REQUESTS.lock().unwrap();
    publish_settings(|| true);
    if erase.is_none()
        && !saving()
        && BOOK.lock().unwrap().is_none()
        && !busy()
        && WRITER.try_lock().is_ok()
    {
        return;
    }
    if erase.is_some() {
        *ERASURE.lock().unwrap() = Erasure::Deleting;
        *ERASE.lock().unwrap() = erase;
    }
    CLOSING.store(true, Ordering::Release);
    if !SAVING.swap(true, Ordering::AcqRel) {
        std::thread::spawn(drain);
    }
}
static SAVING: AtomicBool = AtomicBool::new(false);
static FAILED: AtomicBool = AtomicBool::new(false);
pub fn saving() -> bool {
    SAVING.load(Ordering::Acquire)
}
pub fn save_failed() -> bool {
    FAILED.load(Ordering::Acquire)
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Confirmation {
    meeting: String,
    microphone: bool,
    start: u64,
    end: u64,
    voice: u64,
}
impl Confirmation {
    pub fn new(s: &Sample) -> Self {
        Self {
            meeting: s.meeting.clone(),
            microphone: s.microphone,
            start: s.start,
            end: s.end,
            voice: s.voice,
        }
    }
    pub fn destination(&self, book: &Book, target: MoveTo) -> Option<u64> {
        if book.names.contains_key(&self.voice) {
            return None;
        }
        book.samples
            .iter()
            .find(|s| {
                self.same_window(s)
                    && match target {
                        MoveTo::New => s.previous().is_some_and(|(id, _, _)| id == self.voice),
                        MoveTo::Existing(id) | MoveTo::Previous(id) => s.voice == id,
                    }
            })
            .map(|s| s.voice)
    }
    fn matches(&self, s: &Sample) -> bool {
        self.voice == s.voice && self.same_window(s)
    }
    fn same_window(&self, s: &Sample) -> bool {
        self.meeting == s.meeting
            && self.microphone == s.microphone
            && self.start == s.start
            && self.end == s.end
    }
}

#[derive(Clone, Copy)]
pub enum MoveTo {
    New,
    Existing(u64),
    Previous(u64),
}

enum Action {
    Move(Confirmation, MoveTo),
    Profile(Edit),
    Confirm(Confirmation),
    Delete(Confirmation),
}
type Request = (Action, Box<dyn Fn() + Send>);
static REQUESTS: Mutex<Vec<Request>> = Mutex::new(Vec::new());
static CONFIRMING: Mutex<BTreeSet<Confirmation>> = Mutex::new(BTreeSet::new());

pub fn pending_indices(book: &Book) -> BTreeSet<usize> {
    let pending = CONFIRMING.lock().unwrap();
    if pending.is_empty() {
        return BTreeSet::new();
    }
    book.samples
        .iter()
        .enumerate()
        .filter_map(|(i, s)| (!s.confirmed && pending.iter().any(|c| c.matches(s))).then_some(i))
        .collect()
}

pub fn confirm(clip: Confirmation, wake: impl Fn() + Send + 'static) {
    let inserted = CONFIRMING.lock().unwrap().insert(clip.clone());
    if inserted {
        enqueue(Action::Confirm(clip), Box::new(wake));
    }
}
pub fn move_sample(clip: Confirmation, target: MoveTo, wake: impl Fn() + Send + 'static) {
    enqueue(Action::Move(clip, target), Box::new(wake));
}
pub fn delete_sample(clip: Confirmation, wake: impl Fn() + Send + 'static) {
    enqueue(Action::Delete(clip), Box::new(wake));
}
pub fn save_profile(edit: Edit, wake: impl Fn() + Send + 'static) {
    if matches!(
        edit,
        Edit::Colour(..)
            | Edit::Rename(..)
            | Edit::Merge(..)
            | Edit::Unmerge(..)
            | Edit::Clips(_)
            | Edit::Forget(_)
    ) {
        enqueue(Action::Profile(edit), Box::new(wake));
    }
}

fn enqueue(action: Action, wake: Box<dyn Fn() + Send>) {
    let mut queue = REQUESTS.lock().unwrap();
    if closing() || !crate::labs::voice_recognition() || crate::desktop::process_exit::quitting() {
        if let Action::Confirm(c) = action {
            CONFIRMING.lock().unwrap().remove(&c);
        }
        FAILED.store(true, Ordering::Release);
        drop(queue);
        wake();
        return;
    }
    queue.push((action, wake));
    if SAVING.swap(true, Ordering::AcqRel) {
        return;
    }
    FAILED.store(false, Ordering::Release);
    std::thread::spawn(drain);
}

fn drain() {
    loop {
        let batch = std::mem::take(&mut *REQUESTS.lock().unwrap());
        if !batch.is_empty() {
            apply(&batch);
        }
        for (action, _) in &batch {
            if let Action::Confirm(c) = action {
                CONFIRMING.lock().unwrap().remove(c);
            }
        }
        let mut queue = REQUESTS.lock().unwrap();
        if queue.is_empty() && closing() {
            drop(queue);
            let _lock = WRITER.lock().unwrap();
            let erase = ERASE.lock().unwrap().take();
            let failed = erase.is_some_and(|run| !run());
            publish(None);
            if failed {
                ERROR.store(true, Ordering::Release);
            }
            queue = REQUESTS.lock().unwrap();
            if ERASE.lock().unwrap().is_none() {
                CLOSING.store(false, Ordering::Release);
            }
        }
        let done = queue.is_empty() && !closing();
        if done {
            SAVING.store(false, Ordering::Release);
        }
        drop(queue);
        for (_, wake) in batch {
            wake();
        }
        if done {
            break;
        }
    }
}

// Confirm the actual clip the user saw even if another save shifted indices.
// Apply all human choices before reconsidering any remaining provisional ones.
#[cfg(test)]
fn update(old: &Book, batch: &[Request]) -> Option<(Book, bool, usize)> {
    update_with(old, batch, |_| {})
}
fn update_with(
    old: &Book,
    batch: &[Request],
    preview: impl FnOnce(&Book),
) -> Option<(Book, bool, usize)> {
    let mut updated = old.clone();
    let mut applied = 0;
    let mut labels = false;
    let mut feedback = false;
    for (action, _) in batch {
        match action {
            Action::Profile(Edit::Rename(id, name)) if updated.names.contains_key(id) => {
                updated.edit(Edit::Rename(*id, name.clone()));
                labels = true;
            }
            Action::Profile(Edit::Colour(id, hue)) if updated.names.contains_key(id) => {
                updated.edit(Edit::Colour(*id, *hue));
            }
            Action::Profile(Edit::Forget(id)) if updated.names.contains_key(id) => {
                updated.edit(Edit::Forget(*id));
            }
            Action::Profile(Edit::Merge(from, to))
                if from != to
                    && updated.names.contains_key(from)
                    && updated.names.contains_key(to) =>
            {
                updated.edit(Edit::Merge(*from, *to));
                labels = true;
            }
            Action::Profile(Edit::Unmerge(to, from)) if updated.names.contains_key(to) => {
                updated.edit(Edit::Unmerge(*to, *from));
                labels = true;
            }
            Action::Profile(Edit::Clips(on)) => {
                updated.edit(Edit::Clips(*on));
                if *on {
                    updated.refresh_clips(None);
                }
            }
            Action::Move(c, target) => {
                let Some(i) = updated.samples.iter().position(|s| c.matches(s)) else {
                    continue;
                };
                let edit = match *target {
                    MoveTo::New => Edit::Separate(i),
                    MoveTo::Existing(id) if id != c.voice && updated.names.contains_key(&id) => {
                        Edit::Assign(i, id)
                    }
                    MoveTo::Previous(id)
                        if updated.samples[i]
                            .previous()
                            .is_some_and(|(v, _, _)| v == id) =>
                    {
                        Edit::Restore(i)
                    }
                    _ => continue,
                };
                labels |= !c.microphone;
                feedback |= !matches!(edit, Edit::Restore(_));
                updated.apply_edit(edit);
            }
            Action::Delete(c) => {
                let Some(i) = updated.samples.iter().position(|s| c.matches(s)) else {
                    continue;
                };
                labels |= updated.samples[i].confirmed && !updated.samples[i].microphone;
                updated.edit(Edit::Delete(i));
            }
            Action::Confirm(c) => {
                let Some(s) = updated.samples.iter_mut().find(|s| c.matches(s)) else {
                    continue;
                };
                if s.confirmed {
                    continue;
                }
                s.confirmed = true;
                s.candidate = None;
                feedback = true;
                labels = true;
            }
            _ => continue,
        }
        applied += 1;
    }
    if feedback || batch.iter().any(|(a, _)| matches!(a, Action::Move(..))) {
        updated.finish_edit(false);
        updated.allocate_colours();
        if feedback && updated.samples.iter().any(|s| !s.confirmed) {
            // Show the direct edit before matching every provisional sample
            // against the new anchors. Only the final snapshot goes to disk.
            preview(&updated);
            updated.finish_edit(true);
        }
    }
    (applied > 0).then_some((updated, labels, batch.len() - applied))
}

fn prepare_samples(old: &Book, updated: &mut Book) {
    if updated.clips {
        // Queue edits preserve order. Walk past deleted samples without
        // mistaking every subsequent sample for a change of speaker.
        let mut affected = BTreeSet::new();
        let mut remaining = updated.samples.iter().peekable();
        for before in &old.samples {
            if let Some(after) = remaining.next_if(|s| {
                s.meeting == before.meeting
                    && s.microphone == before.microphone
                    && s.start == before.start
                    && s.end == before.end
            }) {
                if before.voice != after.voice {
                    affected.extend([before.voice, after.voice]);
                }
            } else {
                affected.insert(before.voice);
            }
        }
        if !affected.is_empty() {
            updated.refresh_clips(Some(&affected));
        }
    }
    updated.assess();
}

fn apply(batch: &[Request]) {
    apply_with(batch, store::save);
}
fn apply_with(
    batch: &[Request],
    save: impl FnOnce(&Book) -> color_eyre::eyre::Result<store::Durability>,
) {
    let _lock = WRITER.lock().unwrap();
    let Some(old) = BOOK.lock().unwrap().clone() else {
        FAILED.store(true, Ordering::Release);
        return;
    };
    let mut previewed = false;
    let Some((mut updated, labels, rejected)) = update_with(&old, batch, |direct| {
        let mut preview = direct.clone();
        preview.assess();
        if preview.samples.len() != old.samples.len() {
            *PREVIEW.lock().unwrap() = None;
        }
        *BOOK.lock().unwrap() = Some(Arc::new(preview));
        REV.fetch_add(1, Ordering::Release);
        previewed = true;
        for (_, wake) in batch {
            wake();
        }
    }) else {
        FAILED.store(true, Ordering::Release);
        return;
    };
    if rejected > 0 {
        FAILED.store(true, Ordering::Release);
    }
    if batch.iter().any(|(a, _)| {
        matches!(
            a,
            Action::Move(..)
                | Action::Confirm(_)
                | Action::Delete(..)
                | Action::Profile(
                    Edit::Merge(..) | Edit::Unmerge(..) | Edit::Forget(_) | Edit::Clips(_)
                )
        )
    }) {
        if updated.samples.len() != old.samples.len() {
            *PREVIEW.lock().unwrap() = None;
        }
        prepare_samples(&old, &mut updated);
    }
    confirmed::retain_failed(&mut updated.pending_labels);
    if labels {
        let forgotten = batch
            .iter()
            .filter_map(|(a, _)| match a {
                Action::Profile(Edit::Forget(id)) => Some(*id),
                _ => None,
            })
            .collect();
        confirmed::stage(&old, &mut updated, &forgotten);
    }
    let updated = Arc::new(updated);
    *BOOK.lock().unwrap() = Some(updated.clone());
    REV.fetch_add(1, Ordering::Release);
    if !previewed {
        for (_, wake) in batch {
            wake();
        }
    }
    if let Ok(outcome) = save(&updated) {
        record_durability(outcome);
        confirmed::recover(&updated);
    } else {
        *BOOK.lock().unwrap() = Some(old);
        REV.fetch_add(1, Ordering::Release);
        FAILED.store(true, Ordering::Release);
    }
}

#[test]
fn profile_hues_survive_rename_and_reload() {
    let mut b = review_fixture();
    b.allocate_colours();
    let original = [b.hue(1), b.hue(2)];
    b.edit(Edit::Rename(1, "New name".into()));
    b.edit(Edit::Colour(1, Some(([17, 200, 75], 120))));
    assert_eq!(b.rgb[&1], [17, 200, 75]);
    let mut b: Book = serde_json::from_slice(&serde_json::to_vec(&b).unwrap()).unwrap();
    assert_eq!([b.hue(1), b.hue(2)], [120, original[1]]);
    b.edit(Edit::Colour(1, None));
    assert!(b.rgb.is_empty());
    assert_eq!([b.hue(1), b.hue(2)], original);
}

#[test]
fn colours_use_the_largest_gap_including_manual_choices() {
    let mut book = review_fixture();
    book.automatic.insert(1, 45);
    book.colours.insert(1, 10);
    book.allocate_colours();
    assert_eq!(book.hue(2), 190);
    let new = book.create();
    book.allocate_colours();
    assert!([100, 280].contains(&book.hue(new)));
}

#[test]
fn rapid_confirmations_follow_the_clip_and_precede_reconsideration() {
    let mut book = review_fixture();
    book.samples[1].start = 3000;
    book.samples[1].end = 4200;
    book.samples[1].vector = vec![1., 0.];
    let batch: Vec<Request> = book
        .samples
        .iter()
        .map(|s| {
            (
                Action::Confirm(Confirmation::new(s)),
                Box::new(|| {}) as Box<dyn Fn() + Send>,
            )
        })
        .collect();
    book.samples.reverse();
    let (updated, _, _) = update(&book, &batch).unwrap();
    assert!(updated.samples.iter().all(|s| s.confirmed));
    assert_eq!(updated.samples[0].voice, 2);
    assert_eq!(updated.samples[1].voice, 1);
    book.samples.remove(1);
    assert!(update(&book, &batch[..1]).is_none());
}

#[test]
fn queued_deletion_follows_the_sample_and_removes_empty_profiles() {
    let mut b = review_fixture();
    let first = Confirmation::new(&b.samples[0]);
    let second = Confirmation::new(&b.samples[1]);
    let batch: Vec<Request> = vec![
        (Action::Delete(first), Box::new(|| {})),
        (Action::Delete(second), Box::new(|| {})),
    ];
    let (empty, labels, _) = update(&b, &batch).unwrap();
    assert!(!labels && empty.samples.is_empty() && empty.names.is_empty());
    b.samples[0].voice = 2;
    let (kept, _, rejected) = update(&b, &batch).unwrap();
    assert_eq!(rejected, 1);
    assert_eq!(kept.samples.len(), 1);
}

#[test]
fn deletion_after_confirmation_follows_order_across_batches() {
    let mut b = review_fixture();
    b.samples[0].microphone = false;
    let clip = Confirmation::new(&b.samples[0]);
    let batch: Vec<Request> = vec![
        (Action::Confirm(clip.clone()), Box::new(|| {})),
        (
            Action::Profile(Edit::Rename(2, "Guest".into())),
            Box::new(|| {}),
        ),
        (Action::Delete(clip), Box::new(|| {})),
    ];
    let (confirmed, _, _) = update(&b, &batch[..1]).unwrap();
    for (book, start) in [(&b, 0), (&confirmed, 1)] {
        let (saved, labels, rejected) = update(book, &batch[start..]).unwrap();
        assert!(labels && rejected == 0 && saved.samples.len() == 1);
        assert_eq!(saved.names[&saved.samples[0].voice], "Guest");
    }
}

#[test]
fn moving_the_last_sample_publishes_the_destination_and_can_be_undone() {
    let mut b = review_fixture();
    b.clips = true;
    b.allocate_colours();
    for s in &mut b.samples {
        s.clip = vec![100; 48000];
    }
    let source = Confirmation::new(&b.samples[1]);
    let batch: Vec<Request> = vec![(Action::Move(source.clone(), MoveTo::New), Box::new(|| {}))];
    let start = Instant::now();
    let (mut moved, labels, _) = update(&b, &batch).unwrap();
    prepare_samples(&b, &mut moved);
    eprintln!("METRIC last_sample_ready_before_save={:?}", start.elapsed());
    assert!(!labels);
    assert_eq!(source.destination(&moved, MoveTo::New), Some(3));
    assert_eq!(moved.quality[&3].samples, 1);
    assert!(moved.automatic.contains_key(&3));
    assert!(!moved.names.contains_key(&2));
    assert_eq!(moved.samples[1].clip, b.samples[1].clip);
    let undo: Vec<Request> = vec![(
        Action::Move(Confirmation::new(&moved.samples[1]), MoveTo::Previous(2)),
        Box::new(|| {}),
    )];
    let (restored, _, _) = update(&moved, &undo).unwrap();
    assert_eq!(restored.names, b.names);
    assert!(!restored.samples[1].confirmed);
}

#[test]
fn queued_reassignment_survives_a_shifted_index_and_checks_the_target() {
    let mut b = review_fixture();
    b.samples[1].microphone = false;
    let mut extra = b.samples[0].clone();
    extra.start = 0;
    let deleted = Confirmation::new(&extra);
    b.samples.insert(0, extra);
    let clip = Confirmation::new(&b.samples[2]);
    let batch: Vec<Request> = vec![
        (Action::Delete(deleted), Box::new(|| {})),
        (
            Action::Move(clip.clone(), MoveTo::Existing(1)),
            Box::new(|| {}),
        ),
    ];
    let (moved, labels, _) = update(&b, &batch).unwrap();
    assert!(labels && moved.samples[1].confirmed);
    assert_eq!(clip.destination(&moved, MoveTo::Existing(1)), Some(1));
    assert!(update(&moved, &batch).is_none());
    b.edit(Edit::Forget(1));
    assert!(update(&b, &batch).is_none());
}

#[test]
fn retention_and_forget_apply_to_the_latest_book() {
    let mut b = review_fixture();
    b.clips = true;
    let mut indexed = b.samples[1].clone();
    indexed.start = 6000;
    b.samples.push(indexed);
    let batch: Vec<Request> = vec![
        (Action::Profile(Edit::Forget(1)), Box::new(|| {})),
        (Action::Profile(Edit::Clips(false)), Box::new(|| {})),
    ];
    let (saved, _, _) = update(&b, &batch).unwrap();
    assert!(!saved.clips && saved.samples.iter().all(|s| s.voice == 2 && !s.saved()));
    assert_eq!(saved.samples.len(), 2);
}

#[test]
fn closing_hides_the_library_before_the_writer_finishes() {
    let writer = WRITER.lock().unwrap();
    publish(Some(review_fixture()));
    let generation = SESSION.load(Ordering::Acquire);
    close(None);
    assert!(snapshot().is_none() && saving());
    assert_ne!(SESSION.load(Ordering::Acquire), generation);
    drop(writer);
    flush_edits();
    assert!(snapshot().is_none() && !closing());
}

#[test]
fn shutdown_waits_for_queued_erase_and_retry() {
    let writer = WRITER.lock().unwrap();
    queue_erase(|| false, || {});
    assert!(saving());
    assert!(erasure() == Erasure::Deleting);
    drop(writer);
    flush_edits();
    assert!(erasure() == Erasure::Failed);
    let path = std::env::temp_dir().join(format!("voice-drain-{}", std::process::id()));
    std::fs::write(&path, "fixture").unwrap();
    let file = path.clone();
    queue_erase(move || std::fs::remove_file(file).is_ok(), || {});
    flush_edits();
    assert!(erasure() == Erasure::Deleted && !path.try_exists().unwrap());
}

#[test]
#[ignore = "synthetic contention probe"]
fn voice_library_scale_contention() {
    use aes_gcm::{Aes256Gcm, KeyInit, aead::OsRng};
    let cipher = Aes256Gcm::new(&Aes256Gcm::generate_key(OsRng));
    let path = std::env::temp_dir().join(format!("voice-scale-{}", std::process::id()));
    crate::app_settings::publish_meeting_access(true, true);
    let mut labs = crate::app_settings::LabsSettings::default();
    labs.voice_recognition = true;
    crate::labs::apply(&labs);
    for operation in ["confirm", "rename", "last-move"] {
        let mut book = scale_fixture();
        let action = match operation {
            "confirm" => Action::Confirm(Confirmation::new(&book.samples[19])),
            "rename" => Action::Profile(Edit::Rename(1, "Edited".into())),
            _ => {
                book.samples.drain(1..20);
                Action::Move(Confirmation::new(&book.samples[0]), MoveTo::New)
            }
        };
        publish(Some(book));
        let old = snapshot().unwrap();
        let session = SESSION.load(Ordering::Acquire);
        std::thread::scope(|scope| {
            let (ready, start) = std::sync::mpsc::channel();
            let (done, wait) = std::sync::mpsc::channel();
            let (base, file, key) = (&old, &path, &cipher);
            let index = scope.spawn(move || {
                let _index = INDEXER.lock().unwrap();
                let indexed = (**base).clone();
                ready.send(()).unwrap();
                for s in indexed.samples.iter().take(280) {
                    std::hint::black_box(indexed.rank(&s.vector));
                }
                persist_with(base, indexed, session, false, |b| {
                    let staged = store::Prepared::stage(file, &store::seal(key, b)?, None)?;
                    wait.recv().unwrap();
                    Ok(staged)
                })
            });
            start.recv().unwrap();
            let click = Instant::now();
            let visible = std::cell::Cell::new(Duration::ZERO);
            let (show, shown) = std::sync::mpsc::channel();
            apply_with(
                &[(
                    action,
                    Box::new(move || show.send(click.elapsed()).unwrap()),
                )],
                |b| {
                    visible.set(shown.recv().unwrap());
                    crate::durable::write_private(&path, &store::seal(&cipher, b)?)?;
                    Ok(store::Durability::Synced)
                },
            );
            let durable = click.elapsed();
            done.send(()).unwrap();
            assert!(!index.join().unwrap());
            let restored = store::open(&cipher, &std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(restored.names, snapshot().unwrap().names);
            assert!(!Arc::ptr_eq(&old, &snapshot().unwrap()));
            eprintln!(
                "voice-contention {operation} visible={:?} durable={durable:?}",
                visible.get()
            );
        });
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn early_confirmation_is_visible_before_feedback_and_rolls_back_on_failure() {
    let mut b = review_fixture();
    b.samples[1].vector = vec![1., 0.];
    b.samples[1].start = 3000;
    b.samples[1].end = 4100;
    let clip = Confirmation::new(&b.samples[0]);
    publish(Some(b));
    let (tx, rx) = std::sync::mpsc::channel();
    apply_with(
        &[(
            Action::Confirm(clip),
            Box::new(move || {
                let view = snapshot().unwrap();
                assert!(view.samples[0].confirmed);
                assert_eq!(view.samples[1].voice, 2);
                tx.send(()).unwrap();
            }),
        )],
        |saved| {
            rx.try_recv().unwrap();
            assert_eq!(saved.samples[1].voice, 1);
            Err(color_eyre::eyre::eyre!("synthetic failure"))
        },
    );
    let final_view = snapshot().unwrap();
    assert!(!final_view.samples[0].confirmed && save_failed());
    assert_eq!(final_view.samples[1].voice, 2);
}

#[cfg(test)]
mod durability_tests {
    use super::*;
    #[test]
    fn late_sync_error_cannot_resurrect_a_deleted_sample() {
        use aes_gcm::{Aes256Gcm, KeyInit, aead::OsRng};
        let cipher = Aes256Gcm::new(&Aes256Gcm::generate_key(OsRng));
        let dir = std::env::temp_dir().join(format!("voice-late-sync-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("voices-v1.enc");
        let book = review_fixture();
        let clip = Confirmation::new(&book.samples[0]);
        let prepare = |b: &Book| store::Prepared::stage(&file, &store::seal(&cipher, b)?, None);
        prepare(&book).unwrap().commit().unwrap();
        publish(Some(book));
        apply_with(&[(Action::Delete(clip), Box::new(|| {}))], |b| {
            prepare(b)?.commit_with(|_| Err(std::io::Error::other("synthetic sync failure")))
        });
        assert!(sync_uncertain() && !save_failed());
        assert_eq!(snapshot().unwrap().samples.len(), 1);
        apply_with(
            &[(
                Action::Profile(Edit::Rename(2, "Updated".into())),
                Box::new(|| {}),
            )],
            |b| prepare(b)?.commit(),
        );
        assert!(!sync_uncertain());
        let restored = store::open(&cipher, &std::fs::read(file).unwrap()).unwrap();
        assert_eq!(restored.samples.len(), 1);
        assert_eq!(restored.names[&2], "Updated");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
