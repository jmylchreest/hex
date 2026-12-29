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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Panel {
    Rename,
    Delete,
    Merge,
    Colour,
}

fn open(ui: &mut Ui, id: u64, panel: Panel) {
    ui.open = None;
    let state = &mut ui.meetings.voices;
    state.reset_editor();
    state.voice = Some(id);
    state.panel = Some(panel);
}

pub(super) fn tools(
    ui: &Ui,
    p: Paint,
    id: u64,
    book: &library::Book,
    layer: &mut Vec<El>,
) -> Vec<El> {
    let state = &ui.meetings.voices;
    let mut tools = Vec::new();
    if state.editing(id) && state.panel == Some(Panel::Merge) {
        tools.push(action(p, "close-merge", tr("Done"), |ui| {
            ui.meetings.voices.reset_editor()
        }));
    }
    let picking = state.editing(id) && state.panel == Some(Panel::Colour);
    let colour = speakers::swatch(p, book, id);
    tools.push(ld::quiet_action(
        p,
        "voice-colour",
        &picker::ICON,
        None,
        tr("Speaker colour"),
        Some(picking),
        move |ui, _| {
            if picking {
                ui.meetings.voices.reset_editor();
            } else {
                open(ui, id, Panel::Colour);
                ui.meetings.voices.picker.set(colour);
            }
        },
    ));
    let key = Menu::VoiceProfile(id);
    let shown = ui.open == Some(key);
    let trigger = ld::quiet_action(
        p,
        "voice-more",
        &MORE_ICON,
        None,
        tr("More"),
        Some(shown),
        move |ui, _| ui.open = (!shown).then_some(key),
    );
    let name = book.names[&id].clone();
    let mut menu = KitMenu::new("voice-profile-actions")
        .placement(Placement::BottomEnd)
        .gutter(4.)
        .min_width(200.)
        .open(shown)
        .on_close(|ui: &mut Ui| ui.open = None)
        .item(MenuItem::new(tr("Rename…")).on_select(move |ui: &mut Ui| {
            open(ui, id, Panel::Rename);
            ui.meetings.voices.draft = TextEdit::new(name.clone());
        }));
    if book.names.len() > 1
        || book.by_voice[&id].iter().any(|&i| {
            book.samples[i]
                .previous()
                .is_some_and(|(_, _, merged)| merged)
        })
    {
        menu = menu.item(
            MenuItem::new(tr("Merge")).on_select(move |ui: &mut Ui| open(ui, id, Panel::Merge)),
        );
    }
    tools.push(
        menu.separator()
            .item(
                MenuItem::new(tr("Delete…"))
                    .on_select(move |ui: &mut Ui| open(ui, id, Panel::Delete)),
            )
            .trigger(trigger)
            .build(p.k, layer),
    );
    tools
}

fn rename(ui: &mut Ui, id: u64) {
    if !ui.meetings.voices.editing(id) || ui.meetings.voices.panel != Some(Panel::Rename) {
        return;
    }
    let Some(name) = crate::meeting::SpeakerName::parse(&ui.meetings.voices.draft.text) else {
        return;
    };
    let name = name.as_str().to_owned();
    ui.meetings.voices.reset_editor();
    if library::snapshot().is_some_and(|b| b.names.get(&id) == Some(&name)) {
        return;
    }
    let state = &mut ui.meetings.voices;
    state.search = TextEdit::default();

    save(ui, Edit::Rename(id, name));
}

pub(super) fn editor(ui: &Ui, p: Paint, id: u64) -> El {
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
    let mut panel = col().key("profile-editor").gap(8.).child(
        row()
            .key("rename-row")
            .gap(8.)
            .center_y()
            .child(field)
            .child(action(p, "cancel-rename", tr("Cancel"), |ui| {
                ui.meetings.voices.reset_editor()
            })),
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
    panel
}

pub(super) fn delete(p: Paint, id: u64) -> El {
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
            ui.meetings.voices.reset_editor()
        }))
        .child(action(
            p,
            "delete",
            tr("Forget voice and samples"),
            move |ui| {
                if !ui.meetings.voices.editing(id)
                    || ui.meetings.voices.panel != Some(Panel::Delete)
                {
                    return;
                }
                save(ui, Edit::Forget(id));
                ui.meetings.voices = Review::default();
            },
        ))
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
