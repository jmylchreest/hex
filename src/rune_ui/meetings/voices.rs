//! Review persistent identities without modifying the original transcript.
use super::*;
use crate::meeting::voices::{self as library, Edit};

#[derive(Default)]
pub(super) struct Review {
    voice: Option<u64>,
    draft: TextEdit,
    selected: Option<usize>,
    confirm: bool,
    offset: usize,
    rev: (bool, u64),
    failed: bool,
}
pub(super) fn poll(ui: &mut Ui) -> bool {
    if ui.meetings.view == View::Voices && !on(ui) {
        ui.meetings.view = View::Recordings;
        ui.meetings.voices = Review::default();
        return true;
    }
    let state = &mut ui.meetings.voices;
    let rev = library::revision();
    let failed = library::failed();
    if state.rev == rev && state.failed == failed {
        return false;
    }
    if !rev.0 {
        *state = Review::default();
    }
    state.rev = rev;
    state.failed = failed;
    state.selected = None;
    true
}
fn action(p: Paint, key: &str, label: &str, press: impl Fn(&mut Ui) + 'static) -> El {
    Button::new(label)
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Small)
        .on_press(press)
        .build(p.k)
        .key(key.to_owned())
}
pub(super) fn on(ui: &Ui) -> bool {
    crate::labs::Feature::VoiceRecognition.on(&ui.settings)
}
fn choose(ui: &mut Ui, id: u64, sample: Option<usize>) {
    ui.meetings.view = View::Voices;
    ui.meetings.voices = Review {
        voice: Some(id),
        selected: sample,
        rev: library::revision(),
        ..Default::default()
    };
}
pub(super) fn review(p: Paint, id: &str, turn: &Turn) -> Option<El> {
    let book = library::snapshot()?;
    let end = turn.entries.last()?.end_ms;
    let (i, s) = book.samples.iter().enumerate().find(|(_, s)| {
        s.microphone == turn.mine && s.meeting == id && s.start < end && s.end > turn.start_ms
    })?;
    let voice = s.voice;
    Some(action(p, "review-voice", tr("Review voice"), move |ui| {
        choose(ui, voice, Some(i))
    }))
}
pub(super) fn header(ui: &Ui, p: Paint) -> Option<El> {
    if on(ui) {
        p.refined.then(|| {
            Button::new(tr("Voices"))
                .variant(ButtonVariant::Neutral)
                .on_press(|ui: &mut Ui, tx: &mut Tx| select_view(ui, View::Voices, tx))
                .build_push(p.k)
                .key("voices")
        })
    } else if library::exists() {
        let confirm = ui.meetings.voices.confirm;
        Some(action(
            p,
            "delete-voices",
            if confirm {
                tr("Confirm deletion")
            } else {
                tr("Delete voice library")
            },
            move |ui| {
                if confirm {
                    library::change(Edit::Clear, 0)
                }
                ui.meetings.voices.confirm = !confirm;
            },
        ))
    } else {
        None
    }
}
fn play(ui: &Ui, p: Paint, index: usize) -> El {
    if let Some(book) = library::snapshot()
        && let Some(s) = book.samples.get(index)
        && !s.saved()
        && !ui
            .meetings
            .meeting(&s.meeting)
            .is_some_and(|m| m.has_saved_audio)
    {
        return text(tr("Audio unavailable"))
            .key(format!("missing-{index}"))
            .font(p.k.ty.small)
            .color(p.muted());
    }
    let rev = library::revision();
    action(p, &format!("listen-{index}"), tr("Play"), move |_| {
        if rev == library::revision()
            && let Some(book) = library::snapshot()
            && let Some(s) = book.samples.get(index)
        {
            library::play(s)
        }
    })
}
pub(super) fn pane(ui: &Ui, p: Paint) -> (Vec<El>, El) {
    let state = &ui.meetings.voices;
    let rev = library::revision().1;
    let mut body = page(p, "voice-library").child(body_heading(p, "title", tr("Voices")));
    let back = action(p, "voice-back", tr("Back"), |ui| {
        let state = &mut ui.meetings.voices;
        if state.selected.take().is_none() && state.voice.take().is_none() {
            ui.meetings.view = View::Recordings;
        }
        state.offset = 0;
        state.confirm = false;
    });
    let render = |body| {
        (
            (p.refined || state.voice.is_some())
                .then_some(back)
                .into_iter()
                .collect(),
            super::super::settings_body(p, "voice-scroll", body),
        )
    };
    if library::failed() {
        body = body.child(
            text(tr(
                "Voice library unavailable. Check your system keyring and disk space.",
            ))
            .key("error")
            .wrap(),
        );
    }
    let Some(book) = library::snapshot() else {
        return render(body);
    };
    let line = |key: &str| row().key(key.to_owned()).gap(8.);
    let label = |s: String| {
        text(s)
            .key("label")
            .font(p.k.ty.body)
            .color(p.text())
            .wrap()
    };
    if let Some(id) = state.voice
        && let Some(name) = book.names.get(&id)
    {
        body = body.child(label(name.clone()));
        if let Some(i) = state.selected
            && let Some(s) = book.samples.get(i)
        {
            if let Some(meeting) = ui.meetings.meeting(&s.meeting) {
                body = body.child(
                    text(format!("{} · {}", meeting.title, length(s.start)))
                        .key("meeting")
                        .font(p.k.ty.small)
                        .color(p.muted())
                        .wrap(),
                );
                if let Some(turn) = meeting.turns().iter().find(|turn| {
                    turn.mine == s.microphone
                        && turn
                            .entries
                            .iter()
                            .any(|e| e.start_ms < s.end && e.end_ms > s.start)
                }) {
                    body = body.child(
                        text(turn.text.clone())
                            .key("excerpt")
                            .font(p.k.ty.body)
                            .color(p.text())
                            .wrap(),
                    );
                }
            }
            body = body.child(
                line("compare")
                    .child(play(ui, p, i))
                    .child(action(p, "yes", tr("Confirm"), move |_| {
                        library::change(Edit::Assign(i, id), rev)
                    }))
                    .child(action(p, "new", tr("New voice"), move |_| {
                        library::change(Edit::Separate(i), rev)
                    }))
                    .child(action(p, "ignore", tr("Ignore overlap"), move |_| {
                        library::change(Edit::Ignore(i), rev)
                    })),
            );
            body = body.child(body_heading(p, "assign", tr("Compare and reassign")));
            for (&other, n) in &book.names {
                let example = book
                    .samples
                    .iter()
                    .enumerate()
                    .find(|(j, x)| *j != i && x.voice == other);
                let Some((j, _)) = example else { continue };
                let mut r = line(&format!("compare-{other}"))
                    .child(play(ui, p, j))
                    .child(label(n.clone()));
                if other != id {
                    r = r.child(action(p, "assign", tr("Assign"), move |_| {
                        library::change(Edit::Assign(i, other), rev)
                    }));
                    if s.candidate == Some(other) {
                        r = r.child(text(tr("Suggested")).key("hint"));
                    }
                }
                body = body.child(r);
            }
        } else {
            body = body.child(
                line("rename")
                    .child(
                        TextInput::new(&state.draft)
                            .label(tr("Nickname"))
                            .placeholder(tr("Nickname"))
                            .width(Some(180.))
                            .on_edit(|ui: &mut Ui| &mut ui.meetings.voices.draft)
                            .build(p.k)
                            .key("nickname"),
                    )
                    .child(action(p, "rename", tr("Rename"), move |ui| {
                        library::change(
                            Edit::Rename(id, ui.meetings.voices.draft.text.clone()),
                            rev,
                        )
                    }))
                    .child(action(
                        p,
                        "forget",
                        if state.confirm {
                            tr("Confirm deletion")
                        } else {
                            tr("Forget voice")
                        },
                        move |ui| {
                            if ui.meetings.voices.confirm {
                                library::change(Edit::Forget(id), rev);
                                ui.meetings.voices.voice = None;
                            }
                            ui.meetings.voices.confirm = !ui.meetings.voices.confirm;
                        },
                    )),
            );
            let samples: Vec<_> = book
                .samples
                .iter()
                .enumerate()
                .filter(|(_, s)| s.voice == id)
                .collect();
            for &(i, s) in samples.iter().skip(state.offset).take(20) {
                let title = ui
                    .meetings
                    .meeting(&s.meeting)
                    .map_or(s.meeting.as_str(), |m| m.title.as_str());
                let mut r = line(&format!("sample-{i}"))
                    .child(play(ui, p, i))
                    .child(action(
                        p,
                        "review",
                        if s.confirmed {
                            tr("Confirmed")
                        } else {
                            tr("Review")
                        },
                        move |ui| choose(ui, id, Some(i)),
                    ))
                    .child(label(format!(
                        "{} · {} · {}",
                        length(s.start),
                        if s.microphone {
                            tr("Microphone")
                        } else {
                            tr("System audio")
                        },
                        title
                    )));
                if let Some(suggestion) = s.suggestion.clone() {
                    r = r.child(action(p, "suggestion", &suggestion.clone(), move |_| {
                        library::change(Edit::Rename(id, suggestion.clone()), rev)
                    }));
                }
                body = body.child(r);
            }
            if samples.len() > state.offset + 20 {
                body = body.child(action(p, "more", tr("Next"), |ui| {
                    ui.meetings.voices.offset += 20
                }));
            }
            if state.offset > 0 {
                body = body.child(action(p, "prev", tr("Previous"), |ui| {
                    ui.meetings.voices.offset -= 20
                }));
            }
            if book.names.len() > 1 {
                body = body.child(body_heading(p, "merge-title", tr("Merge this voice into")));
                for (&other, n) in &book.names {
                    if other != id {
                        body = body.child(action(p, &format!("merge-{other}"), n, move |ui| {
                            library::change(Edit::Merge(id, other), rev);
                            choose(ui, other, None)
                        }));
                    }
                }
            }
        }
    } else {
        let clips = book.clips;
        body = body.child(action(
            p,
            "samples",
            if clips {
                tr("Stop saving and erase voice clips")
            } else {
                tr("Keep up to three clips per voice after audio expires")
            },
            move |_| library::change(Edit::Clips(!clips), rev),
        ));
        body=body.child(text(tr("Play uses the meeting recording or a saved clip. Turn off Voice recognition to delete the library.")).key("help").wrap());
        if book.names.is_empty() {
            body = body
                .child(text(tr("Waiting for clear speech in finished meetings…")).key("waiting"));
        }
        for (&id, n) in &book.names {
            let samples: Vec<_> = book
                .samples
                .iter()
                .enumerate()
                .filter(|(_, s)| s.voice == id)
                .collect();
            let Some(&(i, _)) = samples.first() else {
                continue;
            };
            let count = samples.iter().filter(|(_, s)| !s.confirmed).count();
            body = body.child(
                line(&format!("voice-{id}"))
                    .child(play(ui, p, i))
                    .child(action(p, "select", n, move |ui| choose(ui, id, None)))
                    .child(label(format!(
                        "{} · {} {}",
                        samples.len(),
                        count,
                        tr("to review")
                    ))),
            );
        }
    }
    render(body)
}
