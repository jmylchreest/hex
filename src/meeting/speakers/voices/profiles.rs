//! Stable colours and immediate feedback for profile-only edits.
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
        let mut by_name = BTreeMap::new();
        for (&id, name) in &self.names {
            let name = name.trim().to_lowercase();
            let hue = if self.automatic.contains_key(&id) {
                self.hue(id)
            } else {
                let hash = name.bytes().fold(2166136261u32, |h, b| {
                    (h ^ u32::from(b)).wrapping_mul(16777619)
                });
                let preferred = (hash % 360) as u16;
                let h = if let Some(&h) = by_name.get(&name) {
                    h
                } else if separation[preferred as usize] >= 55 {
                    preferred
                } else {
                    (0..360)
                        .map(|i| (preferred + i) % 360)
                        .max_by_key(|&h| separation[h as usize])
                        .unwrap_or(preferred)
                };
                self.automatic.insert(id, h);
                h
            };
            by_name.insert(name, hue);
            for (angle, gap) in separation.iter_mut().enumerate() {
                let d = hue.abs_diff(angle as u16);
                *gap = (*gap).min(d.min(360 - d));
            }
        }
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

type Request = (Edit, Box<dyn Fn() + Send>);
static REQUESTS: Mutex<std::collections::VecDeque<Request>> =
    Mutex::new(std::collections::VecDeque::new());

pub fn save_profile(edit: Edit, wake: impl Fn() + Send + 'static) {
    if !matches!(edit, Edit::Colour(..) | Edit::Rename(..)) {
        return;
    }
    let mut queue = REQUESTS.lock().unwrap();
    queue.push_back((edit, Box::new(wake)));
    if SAVING.swap(true, Ordering::AcqRel) {
        return;
    }
    FAILED.store(false, Ordering::Release);
    std::thread::spawn(drain);
}

fn drain() {
    loop {
        let (edit, wake) = REQUESTS.lock().unwrap().pop_front().unwrap();
        apply(edit, &wake);
        let done = {
            let queue = REQUESTS.lock().unwrap();
            if queue.is_empty() {
                SAVING.store(false, Ordering::Release);
                true
            } else {
                false
            }
        };
        wake();
        if done {
            break;
        }
    }
}

fn apply(edit: Edit, wake: &dyn Fn()) {
    let id = match &edit {
        Edit::Rename(id, _) | Edit::Colour(id, _) => *id,
        _ => return,
    };
    let _lock = WRITER.lock().unwrap();
    if let Some(old) =
        snapshot().filter(|b| crate::labs::voice_recognition() && b.names.contains_key(&id))
    {
        let rename = matches!(edit, Edit::Rename(..));
        let mut updated = (*old).clone();
        updated.edit(edit);
        let updated = Arc::new(updated);
        // The writer lock keeps indexing and later corrections behind this save.
        *BOOK.lock().unwrap() = Some(updated.clone());
        REV.fetch_add(1, Ordering::Release);
        wake();
        if store::save(&updated).is_err() {
            if crate::labs::voice_recognition() {
                *BOOK.lock().unwrap() = Some(old);
                REV.fetch_add(1, Ordering::Release);
                FAILED.store(true, Ordering::Release);
            }
        } else if rename
            && crate::labs::voice_recognition()
            && confirmed::sync(&old, &updated).is_err()
        {
            ERROR.store(true, Ordering::Relaxed);
        }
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
