//! Stable colours and ordered, optimistic saves for voice edits.
use super::*;

impl Book {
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
    Delete(Confirmation, bool),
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
    if CONFIRMING.lock().unwrap().insert(clip.clone()) {
        enqueue(Action::Confirm(clip), Box::new(wake));
    }
}
pub fn move_sample(clip: Confirmation, target: MoveTo, wake: impl Fn() + Send + 'static) {
    enqueue(Action::Move(clip, target), Box::new(wake));
}
pub fn delete_sample(i: usize, rev: u64, wake: impl Fn() + Send + 'static) {
    if let Some(book) = snapshot()
        && revision() == (true, rev)
        && let Some(s) = book.samples.get(i)
    {
        enqueue(
            Action::Delete(Confirmation::new(s), s.confirmed),
            Box::new(wake),
        );
    }
}
pub fn save_profile(edit: Edit, wake: impl Fn() + Send + 'static) {
    if matches!(edit, Edit::Colour(..) | Edit::Rename(..)) {
        enqueue(Action::Profile(edit), Box::new(wake));
    }
}

fn enqueue(action: Action, wake: Box<dyn Fn() + Send>) {
    let mut queue = REQUESTS.lock().unwrap();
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
        apply(&batch);
        for (action, _) in &batch {
            if let Action::Confirm(c) = action {
                CONFIRMING.lock().unwrap().remove(c);
            }
        }
        let done = {
            let queue = REQUESTS.lock().unwrap();
            if queue.is_empty() {
                SAVING.store(false, Ordering::Release);
                true
            } else {
                false
            }
        };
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
fn update(old: &Book, batch: &[Request]) -> Option<(Book, bool)> {
    let mut updated = old.clone();
    let mut changed = false;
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
            Action::Delete(c, confirmed) => {
                let Some(i) = updated
                    .samples
                    .iter()
                    .position(|s| c.matches(s) && s.confirmed == *confirmed)
                else {
                    continue;
                };
                labels |= *confirmed && !updated.samples[i].microphone;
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
        changed = true;
    }
    if feedback || batch.iter().any(|(a, _)| matches!(a, Action::Move(..))) {
        updated.finish_edit(feedback);
        updated.allocate_colours();
    }
    changed.then_some((updated, labels))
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
    let _lock = WRITER.lock().unwrap();
    let Some(old) = snapshot().filter(|_| crate::labs::voice_recognition()) else {
        return;
    };
    let Some((mut updated, labels)) = update(&old, batch) else {
        return;
    };
    if batch.iter().any(|(a, _)| {
        matches!(
            a,
            Action::Move(..) | Action::Confirm(_) | Action::Delete(..)
        )
    }) {
        if updated.samples.len() != old.samples.len() {
            *PREVIEW.lock().unwrap() = None;
        }
        prepare_samples(&old, &mut updated);
    }
    let updated = Arc::new(updated);
    *BOOK.lock().unwrap() = Some(updated.clone());
    REV.fetch_add(1, Ordering::Release);
    for (_, wake) in batch {
        wake();
    }
    if store::save(&updated).is_err() {
        if crate::labs::voice_recognition() {
            *BOOK.lock().unwrap() = Some(old);
            REV.fetch_add(1, Ordering::Release);
            FAILED.store(true, Ordering::Release);
        }
    } else if labels && crate::labs::voice_recognition() && confirmed::sync(&old, &updated).is_err()
    {
        ERROR.store(true, Ordering::Relaxed);
    }
}

#[test]
fn profile_hues_survive_rename_and_reload() {
    let mut b = review_fixture();
    b.allocate_colours();
    let original = [b.hue(1), b.hue(2)];
    b.edit(Edit::Rename(1, "New name".into()));
    b.edit(Edit::Colour(1, Some(120)));
    let mut b: Book = serde_json::from_slice(&serde_json::to_vec(&b).unwrap()).unwrap();
    assert_eq!([b.hue(1), b.hue(2)], [120, original[1]]);
    b.edit(Edit::Colour(1, None));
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
    let (updated, _) = update(&book, &batch).unwrap();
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
        (Action::Delete(first, false), Box::new(|| {})),
        (Action::Delete(second, false), Box::new(|| {})),
    ];
    let (empty, labels) = update(&b, &batch).unwrap();
    assert!(!labels && empty.samples.is_empty() && empty.names.is_empty());
    b.samples[0].confirmed = true;
    let (kept, _) = update(&b, &batch).unwrap();
    assert_eq!(kept.samples.len(), 1);
    assert!(kept.samples[0].confirmed);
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
    let (mut moved, labels) = update(&b, &batch).unwrap();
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
    let (restored, _) = update(&moved, &undo).unwrap();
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
        (Action::Delete(deleted, false), Box::new(|| {})),
        (
            Action::Move(clip.clone(), MoveTo::Existing(1)),
            Box::new(|| {}),
        ),
    ];
    let (moved, labels) = update(&b, &batch).unwrap();
    assert!(labels && moved.samples[1].confirmed);
    assert_eq!(clip.destination(&moved, MoveTo::Existing(1)), Some(1));
    assert!(update(&moved, &batch).is_none());
    b.edit(Edit::Forget(1));
    assert!(update(&b, &batch).is_none());
}
