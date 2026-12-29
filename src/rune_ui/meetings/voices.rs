//! Review persistent identities without modifying the original transcript.
use super::*;
mod clips;
mod directory;
mod field;
mod manage;
mod quality;
pub(super) mod speakers;
use crate::meeting::voices::{self as library, Edit, MoveTo};

#[derive(Default)]
pub(in crate::rune_ui) struct Review {
    voice: Option<u64>,
    pub(in crate::rune_ui) search: TextEdit,
    pub(in crate::rune_ui) target_search: TextEdit,
    target_page: Option<(String, usize)>,
    pending_only: bool,
    manage: bool,
    draft: TextEdit,
    hue: Option<u16>,
    save_state: (bool, bool, bool),
    selected: Option<usize>,
    moving: Option<(library::Confirmation, MoveTo)>,
    confirm: bool,
    deleting: Option<(usize, u64)>,
    details: bool,
    offset: usize,
    history: bool,
    history_offset: usize,
    rev: (bool, u64),
    failed: bool,
    activity: (library::Progress, u64),
    playing: Option<usize>,
    field: Option<Box<field::Field>>,
    reduced: std::cell::Cell<bool>,
}
impl Review {
    fn animate(
        &mut self,
        playing: Option<usize>,
        visible: bool,
        now: Instant,
        tx: &mut Tx,
    ) -> bool {
        if playing.is_some() && !self.reduced.get() && visible {
            if self.playing != playing {
                self.field = None;
            }
            let field = self
                .field
                .get_or_insert_with(|| Box::new(field::Field::new(now)));
            field.tick(now, tx, library::preview_level())
        } else {
            self.field = None;
            false
        }
    }

    fn reset_editor(&mut self) {
        self.target_search = TextEdit::default();
        self.target_page = None;
        self.manage = false;
        self.draft = TextEdit::default();
        self.hue = None;
        self.confirm = false;
        self.deleting = None;
    }
    fn editing(&self, id: u64) -> bool {
        self.manage && self.voice == Some(id)
    }
}
pub(super) fn poll(ui: &mut Ui, now: Instant, tx: &mut Tx) -> bool {
    if ui.meetings.view == View::Voices && !on(ui) {
        ui.meetings.view = View::Recordings;
        ui.meetings.voices = Review::default();
        return true;
    }
    let state = &mut ui.meetings.voices;
    if state.manage
        && !state.voice.is_some_and(|id| {
            library::snapshot().is_some_and(|book| {
                book.names.get(&id).is_some_and(|n| {
                    n.to_lowercase()
                        .contains(&state.search.text.trim().to_lowercase())
                })
            })
        })
    {
        state.reset_editor();
    }
    let rev = library::revision();
    let failed = library::failed();
    let activity = library::progress();
    let playing = library::playing();
    let animate = state.animate(playing, ui.meetings.view == View::Voices, now, tx);
    let saving = (
        library::saving(),
        library::save_failed(),
        library::label_sync_failed(),
    );
    let save_changed = state.save_state != saving;
    state.save_state = saving;
    if let Some((clip, target)) = &state.moving {
        if let Some(id) = library::snapshot().and_then(|b| clip.destination(&b, *target)) {
            state.reset_editor();
            state.search = TextEdit::default();
            state.voice = Some(id);
            state.pending_only = false;
            state.offset = 0;
            state.history_offset = 0;
            state.history = true;
            state.moving = None;
        } else if !saving.0 {
            state.moving = None;
        }
    }
    if saving.1 {
        state.hue = None;
    }
    if state.rev == rev && state.failed == failed {
        let changed = state.activity != activity || state.playing != playing;
        state.activity = activity;
        state.playing = playing;
        return animate || changed || save_changed;
    }
    if !rev.0 {
        *state = Review::default();
    }
    state.activity = activity;
    state.playing = playing;
    state.rev = rev;
    state.failed = failed;
    state.selected = None;
    state.deleting = None;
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
    available(ui) && crate::labs::Feature::VoiceRecognition.on(&ui.settings)
}
fn choose(ui: &mut Ui, id: u64, sample: Option<usize>) {
    let pending_only = ui.meetings.view == View::Voices && ui.meetings.voices.pending_only;
    let search = if ui.meetings.view == View::Voices {
        std::mem::take(&mut ui.meetings.voices.search)
    } else {
        TextEdit::default()
    };
    ui.meetings.view = View::Voices;
    ui.meetings.voices = Review {
        voice: Some(id),
        pending_only,
        reduced: ui.meetings.voices.reduced.clone(),
        search,
        selected: sample,
        rev: library::revision(),
        ..Default::default()
    };
}
fn status(ui: &Ui, p: Paint, book: &library::Book, queued: usize) -> El {
    use library::Progress;
    let (stage, remaining) = library::progress();
    let meeting = |id: &str| {
        ui.meetings
            .meeting(id)
            .map(|m| format!("{} · {}", m.day, m.clock))
            .unwrap_or_default()
    };
    let mut message = match stage {
        _ if library::label_sync_failed() => {
            tr("Transcript labels pending. Retry by reopening voice recognition.").to_owned()
        }
        _ if library::sync_uncertain() => tr("Changes applied. Disk sync failed.").to_owned(),
        _ if library::save_failed() => tr("Save failed. Try again.").to_owned(),
        _ if library::failed() => tr("Voice library unavailable").to_owned(),
        Progress::Loading => tr("Opening voice library…").to_owned(),
        Progress::Model => tr("Waiting for CAM++…").to_owned(),
        Progress::Reading(id, mic) => format!(
            "{} · {}",
            if mic {
                tr("Analysing microphone")
            } else {
                tr("Analysing system audio")
            },
            meeting(&id)
        ),
        Progress::Unavailable(id) => {
            format!("{} · {}", tr("Voice analysis unavailable"), meeting(&id))
        }
        Progress::Idle if library::snapshot().is_none() => tr("Checking recordings…").to_owned(),
        Progress::Idle if remaining > 0 => tr("Checking recordings…").to_owned(),
        Progress::Idle => tr_fill(
            "Up to date · {} to review",
            &book
                .quality
                .values()
                .map(|q| q.pending)
                .sum::<usize>()
                .saturating_sub(queued)
                .to_string(),
        ),
    };
    if remaining > 0 {
        message.push_str(&format!(
            " · {}",
            tr_fill("{} queued", &remaining.to_string())
        ));
    }
    text(message)
        .key("voice-progress")
        .font(p.k.ty.small)
        .color(p.muted())
        .wrap()
}

fn sample_info(s: &library::Sample) -> String {
    format!(
        "{} – {} · {}",
        crate::meeting::format_duration(s.start),
        crate::meeting::format_duration(s.end),
        if s.microphone {
            tr("Microphone")
        } else {
            tr("System audio")
        }
    )
}

fn excerpt(meeting: &Meeting, s: &library::Sample) -> Option<String> {
    let words = meeting
        .turns()
        .iter()
        .filter(|t| {
            t.mine == s.microphone
                && t.entries
                    .iter()
                    .any(|e| e.start_ms < s.end && e.end_ms > s.start)
        })
        .map(|t| t.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    (!words.is_empty()).then_some(words)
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
    } else {
        erase_control(ui, p)
    }
}
pub(super) fn erase_control(ui: &Ui, p: Paint) -> Option<El> {
    use library::Erasure;
    let state = library::erasure();
    if state == Erasure::Deleting {
        return Some(
            text(tr("Deleting voice library…"))
                .key("deleting-voices")
                .font(p.k.ty.small)
                .color(p.k.c.text_accent),
        );
    }
    if state == Erasure::Deleted && !library::exists() {
        return Some(action(
            p,
            "deleted-voices",
            tr("Voice library deleted"),
            |_| library::dismiss_erasure(),
        ));
    }
    if state == Erasure::Failed || library::exists() {
        let confirm = ui.meetings.voices.confirm;
        Some(action(
            p,
            "delete-voices",
            if confirm {
                tr("Confirm deletion")
            } else if state == Erasure::Failed {
                tr("Deletion failed. Retry")
            } else {
                tr("Delete voice library")
            },
            move |ui| {
                if confirm {
                    let wake = ui.modes.waker.clone();
                    library::clear(move || {
                        if let Some(w) = wake {
                            w()
                        }
                    })
                }
                ui.meetings.voices.confirm = !confirm;
            },
        ))
    } else {
        None
    }
}
fn move_sample(ui: &mut Ui, i: usize, rev: u64, target: MoveTo) {
    let Some(book) = library::snapshot() else {
        return;
    };
    let Some(sample) = book
        .samples
        .get(i)
        .filter(|_| library::revision() == (true, rev))
    else {
        return;
    };
    let clip = library::Confirmation::new(sample);
    ui.meetings.voices.selected = None;
    ui.meetings.voices.moving = Some((clip.clone(), target));
    let wake = ui.modes.waker.clone();
    library::move_sample(clip, target, move || {
        if let Some(w) = &wake {
            w()
        }
    });
}
fn confirm(ui: &mut Ui, clip: library::Confirmation) {
    let wake = ui.modes.waker.clone();
    ui.meetings.voices.selected = None;
    library::confirm(clip, move || {
        if let Some(w) = &wake {
            w()
        }
    });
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
    let playing = library::playing() == Some(index);
    ld::quiet_action(
        p,
        &format!("listen-{index}"),
        if playing {
            &rune_theme_opencode::icons::STOP
        } else {
            &crate::rune_ui::controls::PLAY
        },
        None,
        if playing { tr("Stop") } else { tr("Play") },
        None,
        move |ui, _| {
            if rev == library::revision()
                && let Some(book) = library::snapshot()
                && let Some(s) = book.samples.get(index)
            {
                let wake = ui.modes.waker.clone();
                library::play(index, s, move || {
                    if let Some(w) = &wake {
                        w()
                    }
                })
            }
        },
    )
}
pub(super) fn pane(ui: &Ui, p: Paint, layer: &mut Vec<El>) -> (Vec<El>, El) {
    let state = &ui.meetings.voices;
    let rev = library::revision().1;
    let mut actions = Vec::new();
    if p.refined {
        actions.push(action(p, "voice-back", tr("Back"), |ui| {
            ui.meetings.view = View::Recordings
        }));
    }
    actions.push(recording_action(ui, p));
    let search = TextInput::new(&state.search)
        .label(tr("Search voices"))
        .placeholder(tr("Search voices"))
        .width(None)
        .leading_icon(p.k.glyph.search)
        .on_edit(|ui: &mut Ui| &mut ui.meetings.voices.search)
        .build(p.k)
        .key("voice-search");
    let mut list = col().key("voice-list").label(tr("Voices"));
    let book = library::snapshot().unwrap_or_default();
    let queued = library::pending_indices(&book);
    let mut colours = speakers::palette(p, &book);
    if state.manage
        && let (Some(id), Some(h)) = (state.voice, state.hue)
    {
        colours.insert(id, speakers::colour(p, h));
    }
    let query = state.search.text.trim().to_lowercase();
    let grouped = &book.by_voice;
    let visible: Vec<_> = book
        .names
        .iter()
        .filter(|(id, name)| {
            (!state.pending_only || book.quality.get(id).is_some_and(|q| q.pending > 0))
                && (query.is_empty() || name.to_lowercase().contains(&query))
        })
        .collect();
    let chosen = state
        .voice
        .filter(|id| visible.iter().any(|(v, _)| *v == id))
        .or_else(|| visible.first().map(|(v, _)| **v));
    let (rail, start) = directory::rail(ui, p, &book, &visible, chosen, queued.len());
    for (position, &(&id, name)) in visible.iter().enumerate().skip(start).take(directory::PAGE) {
        let Some(indices) = grouped.get(&id) else {
            continue;
        };
        let q = &book.quality[&id];
        let pending = indices
            .iter()
            .filter(|&&i| !book.samples[i].confirmed && !queued.contains(&i))
            .count();
        let meta = quality::subtitle(q, pending);
        list = list.child(
            ld::item_with_title_colour(
                p,
                Item {
                    key: format!("voice-{id}"),
                    title: name.clone(),
                    meta,
                    meta_ink: None,
                    time: quality::bars(q).into(),
                    hover: Vec::new(),
                    selected: chosen == Some(id),
                },
                Some(&super::super::icons::MIC),
                colours[&id],
                move |ui: &mut Ui| choose(ui, id, None),
            )
            .position_in_set(position + 1, visible.len()),
        );
    }
    let column = ld::list_column_with_rail(p, search, Some(rail), "voice-list-scroll", list);
    let render = |detail| (actions, ld::body(p, "voice-library", column, detail));
    if library::failed() {
        return render(ld::empty_state(
            p,
            "voice-error",
            ld::HISTORY_ICON,
            tr("Voice library unavailable"),
            Some(tr("Check your system keyring and disk space.")),
        ));
    }
    let Some(id) = chosen else {
        let (title, help) = if !query.is_empty() || state.pending_only {
            (tr("No matching voices"), None)
        } else if library::busy() {
            (tr("Analysing recordings…"), None)
        } else if ui.meetings.meetings.is_empty() {
            (
                tr("No voices yet"),
                Some(tr("Record a meeting to discover voices.")),
            )
        } else {
            (
                tr("No voice samples yet"),
                Some(tr(
                    "Check microphone recognition in Settings or try a longer recording with clear speech.",
                )),
            )
        };
        return render(ld::empty_state(
            p,
            "voice-empty",
            ld::HISTORY_ICON,
            title,
            help,
        ));
    };
    let name = &book.names[&id];
    let mut body = col()
        .key("voice-body")
        .gap(16.)
        .pt(4.)
        .pb(16.)
        .child(ld::card_title(p, name).color(colours[&id]));
    let selected = state
        .selected
        .filter(|&i| book.samples.get(i).is_some_and(|s| s.voice == id));
    let mut tools = vec![];
    if selected.is_some() {
        tools.push(action(p, "close-review", tr("Back"), move |ui| {
            choose(ui, id, None)
        }));
    } else {
        let current = name.clone();
        tools.push(action(
            p,
            "manage-voice",
            if state.editing(id) {
                tr("Done")
            } else {
                tr("Manage")
            },
            move |ui| {
                let editing = ui.meetings.voices.editing(id);
                if editing {
                    if crate::meeting::SpeakerName::parse(&ui.meetings.voices.draft.text).is_none()
                    {
                        return;
                    }
                    manage::rename(ui, id);
                }
                let state = &mut ui.meetings.voices;
                state.voice = Some(id);
                state.reset_editor();
                state.manage = !editing;
                state.confirm = false;
                state.draft = TextEdit::new(current.clone());
                state.hue = None;
            },
        ));
    }
    let total = grouped.get(&id).map_or(0, Vec::len);
    let sample_count = if total == 1 {
        tr("1 sample").to_owned()
    } else {
        tr_fill("{} samples", &total.to_string())
    };
    let confirmed = grouped[&id]
        .iter()
        .filter(|&&i| book.samples[i].confirmed || queued.contains(&i))
        .count();
    let mut meta = vec![ld::meta_text(
        p,
        &format!(
            "{} · {}",
            sample_count,
            tr_fill("{} confirmed", &confirmed.to_string())
        ),
    )];
    if library::saving() {
        meta.push(
            text(tr("Saving…"))
                .key("saving")
                .font(p.k.ty.small)
                .color(p.muted()),
        );
    } else if library::save_failed() {
        meta.push(
            text(tr("Save failed. Try again."))
                .key("save-failed")
                .font(p.k.ty.small)
                .color(p.danger()),
        );
    }
    let line = |key: &str| row().key(key.to_owned()).gap(8.).flex_wrap().center_y();
    if let Some(i) = selected {
        let s = &book.samples[i];
        if let Some(meeting) = ui.meetings.meeting(&s.meeting) {
            body = body.child(
                text(format!("{} · {}", meeting.title, sample_info(s)))
                    .key("meeting")
                    .font(p.k.ty.small)
                    .color(p.muted())
                    .wrap(),
            );
            if let Some(words) = excerpt(meeting, s) {
                body = body.child(
                    text(words)
                        .key("excerpt")
                        .font(p.k.ty.body)
                        .color(p.text())
                        .wrap(),
                );
            }
        }
        let clip = library::Confirmation::new(s);
        body =
            body.child(
                line("compare")
                    .child(play(ui, p, i))
                    .children((!s.confirmed && !queued.contains(&i)).then(|| {
                        action(p, "yes", tr("Confirm"), move |ui| confirm(ui, clip.clone()))
                    }))
                    .child(action(p, "new", tr("New voice"), move |ui| {
                        move_sample(ui, i, rev, MoveTo::New)
                    })),
            );
        body = body.child(body_heading(
            p,
            "assign",
            tr("Compare and move this sample"),
        ));
        body = body.child(manage::targets(ui, p, id, &book, &colours, Some((i, rev))));
    } else {
        if !state.manage || state.voice != Some(id) {
            body = body.child(quality::card(ui, p, &book, id, colours[&id]));
        }
        if state.manage && state.voice == Some(id) {
            body = body.child(manage::editor(ui, p, id, &book));
            let origins = book
                .samples
                .iter()
                .filter(|s| s.voice == id)
                .filter_map(|s| s.previous())
                .filter(|(_, _, merged)| *merged)
                .map(|(from, name, _)| (from, name))
                .collect::<std::collections::BTreeMap<_, _>>();
            for (from, name) in origins {
                body = body.child(action(
                    p,
                    &format!("unmerge-{from}"),
                    &tr_fill("Unmerge {}", name),
                    move |ui| manage::save(ui, Edit::Unmerge(id, from)),
                ));
            }
            if book.names.len() > 1 {
                body = body.child(body_heading(p, "merge-title", tr("Merge this voice into")));
                if book.clips && book.samples.iter().any(|s| s.voice == id && s.saved()) {
                    body=body.child(text(tr("Merging keeps up to three clips. Unmerging cannot recover discarded clips.")).key("merge-warning").font(p.k.ty.small).color(p.muted()).wrap());
                }
                body = body.child(manage::targets(ui, p, id, &book, &colours, None));
            }
        }
        let (mut history, mut review): (Vec<_>, Vec<_>) = grouped[&id]
            .iter()
            .copied()
            .partition(|i| book.samples[*i].confirmed || queued.contains(i));
        for archived in [false, true] {
            let rows = if archived { &mut history } else { &mut review };
            if rows.is_empty() {
                continue;
            }
            let mut section = col()
                .key(if archived {
                    "history-section"
                } else {
                    "review-section"
                })
                .gap(12.);
            if archived {
                let expanded = state.voice == Some(id) && state.history;
                let title = if expanded {
                    tr("Hide history")
                } else {
                    tr("History")
                };
                section = section.child(
                    Button::new(format!("{} ({})", title, rows.len()))
                        .variant(ButtonVariant::GhostMuted)
                        .control_size(ControlSize::Small)
                        .expanded(expanded)
                        .on_press(move |ui: &mut Ui| {
                            let state = &mut ui.meetings.voices;
                            state.voice = Some(id);
                            state.history = !expanded;
                        })
                        .build(p.k)
                        .key("voice-history"),
                );
                if !expanded {
                    body = body.child(section);
                    continue;
                }
            }
            let q = &book.quality[&id];
            rows.sort_by_key(|&i| {
                let s = &book.samples[i];
                (
                    !q.outliers.contains(&i),
                    std::cmp::Reverse(&s.meeting),
                    s.start,
                )
            });
            let offset = if state.voice != Some(id) {
                0
            } else if archived {
                state.history_offset
            } else {
                state.offset
            };
            let offset = offset.min((rows.len() - 1) / 20 * 20);
            let mut previous = None;
            for &i in rows.iter().skip(offset).take(20) {
                let s = &book.samples[i];
                if previous != Some(&s.meeting) {
                    previous = Some(&s.meeting);
                    if let Some(m) = ui.meetings.meeting(&s.meeting) {
                        let meeting_id = s.meeting.clone();
                        section = section.child(
                            line(&format!("meeting-{i}"))
                                .child(action(p, "open", &m.title, move |ui| {
                                    ui.meetings.search = TextEdit::default();
                                    ui.meetings.select(meeting_id.clone());
                                    ui.meetings.view = View::Recordings;
                                }))
                                .child(ld::meta_text(p, &m.day)),
                        );
                    } else {
                        section =
                            section.child(body_heading(p, &format!("past-{i}"), tr("Saved clips")));
                    }
                }
                section = section.child(clips::card(
                    ui,
                    p,
                    layer,
                    i,
                    &book,
                    rev,
                    queued.contains(&i),
                ));
            }
            for (key, title, next) in [
                ("prev", tr("Previous"), offset.checked_sub(20)),
                (
                    "more",
                    tr("Next"),
                    (rows.len() > offset + 20).then_some(offset + 20),
                ),
            ] {
                if let Some(next) = next {
                    section = section.child(action(p, key, title, move |ui| {
                        let state = &mut ui.meetings.voices;
                        state.voice = Some(id);
                        if archived {
                            state.history_offset = next;
                        } else {
                            state.offset = next;
                        }
                    }));
                }
            }
            body = body.child(section);
        }
    }
    render(
        col()
            .key("voice-detail")
            .grow(1.)
            .shrink()
            .child(ld::utility_bar(meta, tools))
            .child(ld::card_scroll(p, "voice-scroll", body)),
    )
}

pub(super) fn set_reduced(ui: &Ui, reduced: bool) {
    ui.meetings.voices.reduced.set(reduced);
}

#[test]
fn a_draft_and_confirmation_belong_to_only_one_voice() {
    let mut state = Review {
        voice: Some(1),
        manage: true,
        confirm: true,
        hue: Some(120),
        draft: TextEdit::new("Edited"),
        ..Review::default()
    };
    assert!(!state.editing(2));
    state.reset_editor();
    assert!(
        !state.editing(1) && !state.confirm && state.hue.is_none() && state.draft.text.is_empty()
    );
}

#[test]
fn reduced_motion_drops_the_playback_field() {
    let mut review = Review::default();
    let now = Instant::now();
    let mut tx = Tx::default();
    review.animate(Some(1), true, now, &mut tx);
    assert!(review.field.is_some());
    review.reduced.set(true);
    assert!(!review.animate(Some(1), true, now, &mut tx));
    assert!(review.field.is_none());
}
