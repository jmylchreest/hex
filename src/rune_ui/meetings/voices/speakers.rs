//! The key and transcript use the same library-wide assignment. Resolve
//! collisions in creation order so indexing another meeting preserves colours.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn hues(book: &library::Book) -> BTreeMap<u64, u16> {
    let mut used = BTreeMap::new();
    let mut separation = [360u16; 360];
    let mut by_name = BTreeMap::new();
    for (&id, name) in &book.names {
        let name = name.trim().to_lowercase();
        let hue = *by_name.entry(name.clone()).or_insert_with(|| {
            let hash = name.bytes().fold(2166136261u32, |h, b| {
                (h ^ u32::from(b)).wrapping_mul(16777619)
            });
            let preferred = (hash % 360) as u16;
            let hue = if separation[preferred as usize] >= 55 {
                preferred
            } else {
                (0..360)
                    .map(|i| (preferred + i) % 360)
                    .max_by_key(|&h| separation[h as usize])
                    .unwrap_or(preferred)
            };
            for (angle, gap) in separation.iter_mut().enumerate() {
                let d = hue.abs_diff(angle as u16);
                *gap = (*gap).min(d.min(360 - d));
            }
            hue
        });
        used.insert(id, hue);
    }
    used
}

pub(super) fn palette(p: Paint, book: &library::Book) -> BTreeMap<u64, rune::Color> {
    let [l, a, b, alpha] = p.k.c.text_accent.to_oklab();
    let chroma = a.hypot(b);
    hues(book)
        .into_iter()
        .map(|(id, h)| {
            let (sin, cos) = (h as f32).to_radians().sin_cos();
            (
                id,
                rune::Color::from_oklab_mapped([l, chroma * cos, chroma * sin, alpha]),
            )
        })
        .collect()
}

pub(super) fn speaker_button(
    p: Paint,
    key: &str,
    name: &str,
    colour: rune::Color,
    press: impl Fn(&mut Ui) + 'static,
) -> El {
    Button::new(name)
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Small)
        .leading(
            text("●")
                .key("dot")
                .color(colour)
                .font(p.k.ty.small)
                .a11y_hidden(),
        )
        .skin_with(move |mut skin| {
            skin.ink = colour;
            skin
        })
        .on_press(press)
        .build(p.k)
        .key(key.to_owned())
}

pub(in crate::rune_ui::meetings) struct Key {
    speakers: BTreeMap<u64, (String, rune::Color)>,
    rows: BTreeMap<usize, (u64, bool)>,
}
impl Key {
    pub(in crate::rune_ui::meetings) fn new(p: Paint, meeting: &Meeting) -> Option<Self> {
        let book = library::snapshot()?;
        let mut samples: Vec<_> = book
            .samples
            .iter()
            .filter(|s| s.meeting == meeting.id)
            .collect();
        if samples.is_empty() {
            return None;
        }
        samples.sort_by_key(|s| s.start);
        let colours = palette(p, &book);
        let mut rows = BTreeMap::new();
        let mut speakers = BTreeMap::new();
        for id in samples.iter().map(|s| s.voice).collect::<BTreeSet<_>>() {
            speakers.insert(id, (book.names.get(&id)?.clone(), colours[&id]));
        }
        let mut first = 0;
        for (i, t) in meeting.turns().iter().enumerate() {
            let Some(end) = t.entries.last().map(|e| e.end_ms) else {
                continue;
            };
            while first < samples.len() && samples[first].end <= t.start_ms {
                first += 1;
            }
            let mut hits = samples[first..]
                .iter()
                .take_while(|s| s.start < end)
                .filter(|s| s.microphone == t.mine && s.end > t.start_ms);
            let Some(hit) = hits.next() else { continue };
            let mut confirmed = hit.confirmed;
            if hits.all(|s| {
                confirmed &= s.confirmed;
                s.voice == hit.voice
            }) {
                // Keep a call app's explicit name until a human confirms a different match.
                if !confirmed
                    && t.name
                        .as_ref()
                        .is_some_and(|name| name.as_str() != speakers[&hit.voice].0)
                {
                    continue;
                }
                rows.insert(i, (hit.voice, confirmed));
            }
        }
        Some(Self { speakers, rows })
    }
    pub(in crate::rune_ui::meetings) fn label(&self, i: usize) -> Option<(String, rune::Color)> {
        let &(id, confirmed) = self.rows.get(&i)?;
        let (name, colour) = self.speakers.get(&id)?;
        Some((
            if confirmed {
                name.clone()
            } else {
                format!("{name} ?")
            },
            *colour,
        ))
    }
    pub(in crate::rune_ui::meetings) fn legend(&self, p: Paint) -> El {
        let mut bar = row()
            .key("speaker-key")
            .label(tr("Voices"))
            .gap(12.)
            .center_y()
            .flex_wrap();
        for (&id, (name, colour)) in &self.speakers {
            bar = bar.child(speaker_button(
                p,
                &format!("speaker-{id}"),
                name,
                *colour,
                move |ui| choose(ui, id, None),
            ));
        }
        if self.rows.values().any(|(_, confirmed)| !confirmed) {
            bar = bar.child(
                text(tr("? Unconfirmed"))
                    .key("hint")
                    .font(p.k.ty.small)
                    .color(p.muted()),
            );
        }
        bar
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn voice_recognition_colours_survive_additions() {
        let mut b = library::review_fixture();
        let initial = hues(&b);
        for id in 3..=7 {
            b.names.insert(id, format!("Guest {id}"));
        }
        let more = hues(&b);
        assert_eq!(initial[&1], more[&1]);
        for (&id, &h) in &more {
            for (_, other) in more.range(..id) {
                let d = h.abs_diff(*other);
                assert!(d.min(360 - d) >= 25);
            }
        }
    }
}
