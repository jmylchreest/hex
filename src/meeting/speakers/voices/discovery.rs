//! Short microphone turns can be useful for review even when the two halves
//! of a turn are too short to establish speaker consistency.
use super::super::campplus::{CampPlus, Embedding};
use super::*;

pub(super) fn collect(
    entries: &[TranscriptEntry],
    seeds: &[seeds::Seed],
    engine: &CampPlus,
    wav: &mut WavSpanReader,
    cache: &mut SessionVoiceCache,
    deadline: Instant,
    active: impl Fn() -> bool,
) -> Vec<(u64, u64, Embedding)> {
    let mut clips = Vec::new();
    let mut attempted = 0;
    for e in entries {
        if !active()
            || attempted >= 120
            || Instant::now() >= deadline
            || crate::desktop::process_exit::quitting()
        {
            break;
        }
        let start = e.start_ms;
        let end = e.end_ms.min(start.saturating_add(5000));
        if e.source != MeetingSource::Microphone
            || e.text.trim().is_empty()
            || end.saturating_sub(start) < 800
            || seeds
                .iter()
                .any(|s| s.span.start_ms() < end && start < s.span.end_ms())
            || entries.iter().any(|other| {
                other.source == MeetingSource::System
                    && other.start_ms < end.saturating_add(150)
                    && start < other.end_ms.saturating_add(150)
            })
        {
            continue;
        }
        if !wav.window_available(end) {
            continue;
        }
        attempted += 1;
        if let Some((v, stats)) = cache.embed_span(engine, wav, start, end)
            && stats.rms >= 2e-4
            && stats.voiced_ratio >= 0.35
            && stats.peak < 0.995
        {
            clips.push((start, end, v));
        }
    }
    clips
}

// Compare only within this recording. Require support from the group as
// well as a close example so a single mixed turn cannot chain groups together.
pub(super) fn group(book: &Book, meeting: &str, vector: &[f32]) -> Option<u64> {
    let mut groups = BTreeMap::<u64, (f32, usize, f32)>::new();
    for s in book
        .samples
        .iter()
        .filter(|s| s.microphone && s.meeting == meeting)
    {
        let score = s.vector.iter().zip(vector).map(|(x, y)| x * y).sum::<f32>();
        let (sum, n, peak) = groups.entry(s.voice).or_default();
        *sum += score;
        *n += 1;
        *peak = peak.max(score);
    }
    groups
        .into_iter()
        .filter_map(|(id, (sum, n, peak))| {
            let mean = sum / n as f32;
            (peak >= 0.40 && (mean >= 0.35 || (mean >= 0.28 && peak >= 0.45))).then_some((id, mean))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(id, _)| id)
}
