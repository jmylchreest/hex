//! Profile edits and playback never merge a voice. Only the explicit Merge
//! action beside the destination moves all samples.
use super::*;

pub(super) fn save(ui: &Ui, edit: Edit) {
    let waker = ui.modes.waker.clone();
    library::save_profile(edit, move || {
        if let Some(w) = &waker {
            w()
        }
    });
}

pub(super) fn rename(ui: &mut Ui, id: u64) {
    if !ui.meetings.voices.editing(id) {
        return;
    }
    let Some(name) = crate::meeting::SpeakerName::parse(&ui.meetings.voices.draft.text) else {
        return;
    };
    let name = name.as_str().to_owned();
    if library::snapshot().is_some_and(|b| b.names.get(&id) == Some(&name)) {
        return;
    }
    let state = &mut ui.meetings.voices;
    state.search = TextEdit::default();
    state.draft = TextEdit::new(name.clone());
    save(ui, Edit::Rename(id, name));
}

pub(super) fn editor(ui: &Ui, p: Paint, id: u64, book: &library::Book) -> El {
    let state = &ui.meetings.voices;
    let valid = crate::meeting::SpeakerName::parse(&state.draft.text).is_some();
    let edit = ld::quiet_action(
        p,
        "rename",
        ld::EDIT_ICON,
        None,
        tr("Save name"),
        None,
        move |ui, _| rename(ui, id),
    );
    let field = TextInput::new(&state.draft)
        .label(tr("Voice name"))
        .placeholder(tr("Voice name"))
        .width(None)
        .max_len(64)
        .trailing(edit)
        .on_edit(|ui: &mut Ui| &mut ui.meetings.voices.draft)
        .on_submit(move |ui: &mut Ui, _| rename(ui, id))
        .build(p.k)
        .key("nickname")
        .grow(1.)
        .min_w(0.)
        .shrink();
    let delete = ld::quiet_action(
        p,
        "forget",
        &rune_theme_opencode::icons::TRASH,
        None,
        tr("Forget voice"),
        None,
        |ui, _| ui.meetings.voices.confirm = !ui.meetings.voices.confirm,
    );
    let mut panel = col().key("profile-editor").gap(8.).child(
        row()
            .key("rename-row")
            .gap(8.)
            .center_y()
            .child(field)
            .child(delete),
    );
    if !valid {
        panel = panel.child(
            text(tr(
                "Enter a name of up to 64 characters. Reserved speaker labels cannot be used.",
            ))
            .key("name-error")
            .font(p.k.ty.small)
            .color(p.danger())
            .wrap(),
        );
    }
    if state.confirm {
        panel = panel.child(
            row()
                .key("delete-confirm")
                .child(
                    text(tr("Confirmed names stay in the transcript."))
                        .key("forget-warning")
                        .font(p.k.ty.small)
                        .color(p.muted())
                        .wrap(),
                )
                .flex_wrap()
                .center_y()
                .gap(8.)
                .child(action(p, "cancel", tr("Cancel"), |ui| {
                    ui.meetings.voices.confirm = false
                }))
                .child(action(
                    p,
                    "delete",
                    tr("Forget voice and samples"),
                    move |ui| {
                        if !ui.meetings.voices.editing(id) {
                            return;
                        }
                        save(ui, Edit::Forget(id));
                        ui.meetings.voices = Review::default();
                    },
                )),
        );
    }
    let hue = state.hue.unwrap_or_else(|| book.hue(id));
    let swatch = text("●")
        .key("swatch")
        .color(speakers::colour(p, hue))
        .font(p.k.ty.body)
        .a11y_hidden();
    let slider = rune_kit::Slider::new("voice-hue", hue as f32)
        .range(0.0..=359.0)
        .label(tr("Speaker colour"))
        .hide_label()
        .value_text(format!("{hue}°"))
        .width(144.)
        .on_change(move |ui: &mut Ui, value, done| {
            let value = value.round() as u16;
            ui.meetings.voices.hue = Some(value);
            if done {
                save(ui, Edit::Colour(id, Some(value)));
            }
        })
        .build(p.k);
    panel.child(
        row()
            .key("colour-row")
            .center_y()
            .flex_wrap()
            .gap(8.)
            .child(
                text(tr("Colour"))
                    .key("colour-label")
                    .font(p.k.ty.small)
                    .color(p.muted()),
            )
            .child(swatch)
            .child(slider)
            .child(action(p, "reset-colour", tr("Automatic"), move |ui| {
                ui.meetings.voices.hue = None;
                save(ui, Edit::Colour(id, None));
            })),
    )
}

pub(super) fn targets(
    ui: &Ui,
    p: Paint,
    id: u64,
    book: &library::Book,
    colours: &std::collections::BTreeMap<u64, rune::Color>,
    sample: Option<(usize, u64)>,
) -> El {
    let rows = crate::rune_ui::controls::card_surface(p, "merge-list")
        .px(12.)
        .py(8.)
        .gap(8.);
    let (mut rows, ids) = directory::targets(ui, p, book, id, sample.map(|x| x.0), rows);
    for other in ids {
        let name = &book.names[&other];
        let Some(index) = book.by_voice[&other]
            .iter()
            .copied()
            .filter(|i| Some(*i) != sample.map(|x| x.0))
            .max_by_key(|&i| {
                let s = &book.samples[i];
                let available = s.saved()
                    || ui
                        .meetings
                        .meeting(&s.meeting)
                        .is_some_and(|m| m.has_saved_audio);
                (
                    available,
                    s.confirmed,
                    s.saved(),
                    s.end.saturating_sub(s.start),
                )
            })
        else {
            continue;
        };
        let target = text(name.clone())
            .key("name")
            .font(p.k.ty.body)
            .color(colours[&other])
            .wrap()
            .min_w(0.)
            .grow(1.)
            .shrink();
        let mut r = row()
            .key(format!("target-{other}"))
            .center_y()
            .gap(8.)
            .child(play(ui, p, index))
            .child(target);
        if let Some((i, rev)) = sample {
            if other != id {
                r = r.child(action(p, "assign", tr("Move here"), move |ui| {
                    move_sample(ui, i, rev, MoveTo::Existing(other))
                }));
                if book.samples[i].candidate == Some(other) {
                    r = r.child(text(tr("Suggested")).key("hint").wrap());
                }
            }
        } else {
            r = r.child(
                action(p, &format!("merge-{other}"), tr("Merge"), move |ui| {
                    save(ui, Edit::Merge(id, other));
                    ui.meetings.voices.search = TextEdit::default();
                    ui.meetings.voices.pending_only = false;
                    choose(ui, other, None)
                })
                .label(tr_fill("Merge this voice into {}", name)),
            );
        }
        rows = rows.child(r);
    }
    rows
}
