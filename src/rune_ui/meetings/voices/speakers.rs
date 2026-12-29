//! The key and transcript use the same library-wide assignment. Resolve
//! collisions in creation order so indexing another meeting preserves colours.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn colour(p: Paint, hue: u16) -> rune::Color {
    let [l, a, b, alpha] = p.k.c.text_accent.to_oklab();
    let chroma = a.hypot(b);
    let (sin, cos) = (hue as f32).to_radians().sin_cos();
    rune::Color::from_oklab_mapped([l, chroma * cos, chroma * sin, alpha])
}

pub(super) fn swatch(p: Paint, book: &library::Book, id: u64) -> rune::Color {
    book.rgb.get(&id).map_or_else(
        || colour(p, book.hue(id)),
        |&rgb| rune_kit::Hsv::from_srgb8(rgb).to_color(),
    )
}

// Keep the stored swatch exact even when a theme change needs brighter or darker text.
pub(super) fn readable(p: Paint, colour: rune::Color) -> rune::Color {
    let bg = p.k.c.surface_base.luminance() + 0.05;
    for step in 0..10 {
        let ink = colour.mix(p.text(), step as f32 / 10.);
        let fg = ink.luminance() + 0.05;
        if fg.max(bg) / fg.min(bg) >= 4.5 {
            return ink;
        }
    }
    p.text()
}

pub(super) fn palette(p: Paint, book: &library::Book) -> BTreeMap<u64, rune::Color> {
    book.names
        .keys()
        .map(|&id| (id, readable(p, swatch(p, book, id))))
        .collect()
}

pub(super) fn speaker_button(
    p: Paint,
    key: &str,
    name: &str,
    colour: rune::Color,
    press: impl Fn(&mut Ui) + 'static,
) -> El {
    let title = name.to_owned();
    Button::new(name)
        .help(name)
        .label_with(move |font, ink| {
            text(title)
                .font(font)
                .color(ink)
                .max_w(180.)
                .shrink()
                .truncate()
        })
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
            let mut through = hit.end;
            let mut confirmed = hit.confirmed && hit.start <= t.start_ms;
            if hits.all(|s| {
                confirmed &= s.confirmed && s.start <= through;
                through = through.max(s.end);
                s.voice == hit.voice
            }) {
                confirmed &= through >= end;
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
        b.allocate_colours();
        let initial = b.hue(1);
        for id in 3..=7 {
            b.names.insert(id, format!("Guest {id}"));
        }
        b.allocate_colours();
        let more: BTreeMap<_, _> = b.names.keys().map(|&id| (id, b.hue(id))).collect();
        assert_eq!(initial, more[&1]);
        for (&id, &h) in &more {
            for (_, other) in more.range(..id) {
                let d = h.abs_diff(*other);
                assert!(d.min(360 - d) >= 25);
            }
        }
    }
}
