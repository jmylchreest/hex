//! Derived on publication, never serialized. Durations describe fingerprint
//! windows, even when playback audio is no longer available.
use super::*;
use zeroize::Zeroizing;

#[derive(Clone, Default)]
pub struct Quality {
    pub confirmed_ms: u64,
    pub pending_ms: u64,
    pub saved_ms: u64,
    pub samples: usize,
    pub pending: usize,
    pub meetings: usize,
    pub consistency: Option<f32>,
    pub nearest: Option<(u64, f32)>,
    pub outliers: BTreeSet<usize>,
    pub score: u8,
    pub stage: u8,
    pub latest: Option<String>,
}

fn duration<'a>(samples: impl Iterator<Item = &'a Sample>) -> u64 {
    // Both tracks can contain the same speech. Count the union per meeting.
    let mut ranges: Vec<_> = samples.map(|s| (&s.meeting, s.start, s.end)).collect();
    ranges.sort_unstable();
    let mut last = None;
    let mut through = 0;
    let mut total = 0u64;
    for (meeting, start, end) in ranges {
        if last != Some(meeting) {
            through = 0;
            last = Some(meeting);
        }
        total = total.saturating_add(end.saturating_sub(start.max(through)));
        through = through.max(end);
    }
    total
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn weight(s: &Sample) -> f32 {
    // Cap long windows so a single recording cannot dominate by length.
    (s.end.saturating_sub(s.start) as f32 / 2500.).clamp(0.3, 1.)
}

fn summary(book: &Book, indices: &[usize]) -> (Quality, Zeroizing<Vec<f32>>) {
    let all = || indices.iter().map(|&i| &book.samples[i]);
    let confirmed = || all().filter(|s| s.confirmed);
    let mut q = Quality::default();
    q.confirmed_ms = duration(confirmed());
    q.pending_ms = duration(all()).saturating_sub(q.confirmed_ms);
    q.saved_ms = duration(all().filter(|s| s.saved()));
    q.samples = confirmed().count();
    q.pending = indices.len() - q.samples;
    q.meetings = confirmed()
        .map(|s| &s.meeting)
        .collect::<BTreeSet<_>>()
        .len();
    q.latest = all().map(|s| &s.meeting).max().cloned();
    let mut sum = Zeroizing::new(vec![0.; confirmed().next().map_or(0, |s| s.vector.len())]);
    for s in confirmed() {
        let w = weight(s);
        for (x, v) in sum.iter_mut().zip(&s.vector) {
            *x += w * v;
        }
    }
    let norm = dot(&sum, &sum);
    if q.samples >= 2 {
        let mut scores = Vec::new();
        for &i in indices {
            let s = &book.samples[i];
            if !s.confirmed {
                continue;
            }
            // Leave this example out of its own reference. CAM++ vectors are unit length.
            let w = weight(s);
            let projection = dot(&sum, &s.vector);
            let other = (norm - 2. * w * projection + w * w).max(0.).sqrt();
            let similarity = if other > 1e-5 {
                ((projection - w) / other).clamp(-1., 1.)
            } else {
                0.
            };
            scores.push((i, similarity));
        }
        scores.sort_by(|a, b| a.1.total_cmp(&b.1));
        let median = scores[scores.len() / 2].1;
        q.consistency = Some(scores.iter().map(|(_, v)| v).sum::<f32>() / scores.len() as f32);
        if scores.len() >= 3 {
            for (i, v) in scores {
                if v < 0.40 && median - v > 0.20 {
                    q.outliers.insert(i);
                }
            }
        }
    }
    if norm > 1e-8 {
        for v in sum.iter_mut() {
            *v /= norm.sqrt();
        }
    } else {
        sum.clear();
    }
    (q, sum)
}

impl Quality {
    fn rate(&mut self) {
        if self.samples == 0 {
            return;
        }
        // Heuristic milestones, not calibrated identification probabilities.
        let seconds = self.confirmed_ms as f32 / 1000.;
        let agreement = self.consistency.unwrap_or(0.);
        let separation = self.nearest.map(|(_, v)| agreement - v);
        let mut level = 1;
        for (duration, meetings) in [(15., 2), (30., 3), (60., 5), (180., 10)] {
            if seconds >= duration && self.meetings >= meetings {
                level += 1;
            }
        }
        if agreement < 0.40 || separation.is_some_and(|d| d < 0.09) || !self.outliers.is_empty() {
            level = level.min(2);
        } else if agreement < 0.60 || separation.is_some_and(|d| d < 0.18) {
            level = level.min(3);
        }
        let coverage = 35. * (seconds / 180.).sqrt().min(1.);
        let diversity = 20. * (self.meetings as f32 / 10.).min(1.);
        let consistency = 30. * (agreement / 0.80).clamp(0., 1.);
        let (distinct, possible) =
            separation.map_or((0., 85.), |d| (15. * (d / 0.4).clamp(0., 1.), 100.));
        self.score = (((coverage + diversity + consistency + distinct) * 100. / possible).round()
            as u8)
            .clamp(1, [0, 19, 39, 59, 79, 100][level]);
        self.stage = (level as u8).min(1 + self.score / 20);
    }
}

impl Book {
    pub(super) fn assess(&mut self) {
        self.by_voice.clear();
        self.by_meeting.clear();
        for (i, s) in self.samples.iter().enumerate() {
            self.by_meeting
                .entry(s.meeting.clone())
                .or_default()
                .insert(s.voice);
            self.by_voice.entry(s.voice).or_default().push(i);
        }
        let mut centres = Vec::new();
        self.quality.clear();
        for (&id, indices) in &self.by_voice {
            let (q, centre) = summary(self, indices);
            self.quality.insert(id, q);
            if !centre.is_empty() {
                centres.push((id, centre, None::<(u64, f32)>));
            }
        }
        // Similarity is symmetric. Evaluate each pair once and preserve
        // the highest-ID tie break used by max_by on the ordered map.
        for i in 0..centres.len() {
            let (left, rest) = centres.split_at_mut(i);
            let (id, mine, nearest) = &mut rest[0];
            for (other, v, theirs) in left {
                let score = dot(mine, v);
                if nearest.is_none_or(|(_, best)| score.total_cmp(&best).is_ge()) {
                    *nearest = Some((*other, score));
                }
                if theirs.is_none_or(|(_, best)| score.total_cmp(&best).is_ge()) {
                    *theirs = Some((*id, score));
                }
            }
        }
        for (id, _, nearest) in centres {
            self.quality.get_mut(&id).unwrap().nearest = nearest;
        }
        for q in self.quality.values_mut() {
            q.rate();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duration_counts_unique_time_and_excludes_pending() {
        let mut b = review_fixture();
        b.samples[0].confirmed = true;
        let mut extra = b.samples[0].clone();
        extra.microphone = false;
        extra.start = 1800;
        extra.end = 3100;
        b.samples.push(extra.clone());
        extra.confirmed = false;
        extra.end = 4100;
        b.samples.push(extra);
        b.assess();
        let q = &b.quality[&1];
        assert_eq!(
            (q.confirmed_ms, q.pending_ms, q.saved_ms, q.meetings),
            (2100, 1000, 3100, 1)
        );
        assert_eq!(b.quality[&2].score, 0);
        assert!(!serde_json::to_string(&b).unwrap().contains("quality"));
    }
    #[test]
    fn flags_outliers_and_limits_ambiguous_profiles() {
        let mut b = review_fixture();
        b.samples[0].confirmed = true;
        for i in 0..60 {
            let mut s = b.samples[0].clone();
            s.meeting = format!("meeting-{i}");
            s.end = 4100;
            b.samples.push(s);
        }
        b.assess();
        assert_eq!(b.quality[&1].stage, 5);
        b.samples[1].confirmed = true;
        b.samples[1].vector = vec![1., 0.];
        b.assess();
        assert!(b.quality[&1].stage <= 2);
        b.samples[1].voice = 1;
        b.samples[1].vector = vec![0., 1.];
        b.assess();
        assert!(b.quality[&1].outliers.contains(&1));
        assert_eq!(b.quality[&1].nearest, None);
    }
}
