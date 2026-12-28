//! Review persistent identities without modifying the original transcript.
use super::*;
pub(super) mod speakers;
use crate::meeting::voices::{self as library, Edit};

#[derive(Default)]
pub(super) struct Review {
    voice: Option<u64>,
    search: TextEdit,
    manage: bool,
    draft: TextEdit,
    selected: Option<usize>,
    confirm: bool,
    offset: usize,
    rev: (bool, u64),
    failed: bool,
    activity: (library::Progress, u64),
    playing: Option<usize>,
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
    let activity = library::progress();
    let playing = library::playing();
    if state.rev == rev && state.failed == failed {
        let changed = state.activity != activity || state.playing != playing;
        state.activity = activity;
        state.playing = playing;
        return changed;
    }
    if !rev.0 {
        *state = Review::default();
    }
    state.activity = activity;
    state.playing = playing;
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
    let search = if ui.meetings.view == View::Voices {
        std::mem::take(&mut ui.meetings.voices.search)
    } else {
        TextEdit::default()
    };
    ui.meetings.view = View::Voices;
    ui.meetings.voices = Review {
        voice: Some(id),
        search,
        selected: sample,
        rev: library::revision(),
        ..Default::default()
    };
}
fn status(ui: &Ui, p: Paint, book: &library::Book) -> El {
    use library::Progress;
    let (stage, remaining) = library::progress();
    let meeting = |id: &str| {
        ui.meetings
            .meeting(id)
            .map(|m| format!("{} · {}", m.day, m.clock))
            .unwrap_or_default()
    };
    let mut message = match stage {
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
                .samples
                .iter()
                .filter(|s| !s.confirmed)
                .count()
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
    action(
        p,
        &format!("listen-{index}"),
        if library::playing() == Some(index) {
            tr("Stop")
        } else {
            tr("Play")
        },
        move |_| {
            if rev == library::revision()
                && let Some(book) = library::snapshot()
                && let Some(s) = book.samples.get(index)
            {
                library::play(index, s)
            }
        },
    )
}
pub(super) fn pane(ui: &Ui, p: Paint) -> (Vec<El>, El) {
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
    let colours = speakers::palette(p, &book);
    let query = state.search.text.trim().to_lowercase();
    let mut grouped = std::collections::BTreeMap::<u64, Vec<usize>>::new();
    for (i, s) in book.samples.iter().enumerate() {
        grouped.entry(s.voice).or_default().push(i);
    }
    let visible: Vec<_> = book
        .names
        .iter()
        .filter(|(_, name)| name.to_lowercase().contains(&query))
        .collect();
    let chosen = state
        .voice
        .filter(|id| visible.iter().any(|(v, _)| *v == id))
        .or_else(|| visible.first().map(|(v, _)| **v));
    for (position, &(&id, name)) in visible.iter().enumerate() {
        let Some(indices) = grouped.get(&id) else {
            continue;
        };
        let count = indices
            .iter()
            .map(|&i| &book.samples[i].meeting)
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        let pending = indices
            .iter()
            .filter(|&&i| !book.samples[i].confirmed)
            .count();
        let meta = if pending > 0 {
            format!(
                "{} · {} {}",
                if count == 1 {
                    tr("1 meeting").to_owned()
                } else {
                    tr_fill("{} meetings", &count.to_string())
                },
                pending,
                tr("to review")
            )
        } else {
            tr("Confirmed").to_owned()
        };
        list = list.child(
            ld::item_with_title_colour(
                p,
                Item {
                    key: format!("voice-{id}"),
                    title: name.clone(),
                    meta,
                    meta_ink: None,
                    time: String::new(),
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
    let column = ld::list_column_with_rail(
        p,
        search,
        Some(status(ui, p, &book)),
        "voice-list-scroll",
        list,
    );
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
        let (title, help) = if !query.is_empty() {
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
        tools.push(action(
            p,
            "manage-voice",
            if state.manage {
                tr("Done")
            } else {
                tr("Manage")
            },
            move |ui| {
                let state = &mut ui.meetings.voices;
                state.voice = Some(id);
                state.manage = !state.manage;
                state.confirm = false;
                state.draft = TextEdit::default();
            },
        ));
    }
    let total = grouped.get(&id).map_or(0, Vec::len);
    let sample_count = if total == 1 {
        tr("1 sample").to_owned()
    } else {
        tr_fill("{} samples", &total.to_string())
    };
    let meta = vec![ld::meta_text(p, &sample_count)];
    let line = |key: &str| row().key(key.to_owned()).gap(8.).flex_wrap().center_y();
    let label = |s: String| {
        text(s)
            .key("label")
            .font(p.k.ty.body)
            .color(p.text())
            .wrap()
    };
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
                .child(label(n.clone()).color(colours[&other]));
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
        if state.manage && state.voice == Some(id) {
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
            if book.names.len() > 1 {
                body = body.child(body_heading(p, "merge-title", tr("Merge this voice into")));
                for (&other, n) in &book.names {
                    if other != id {
                        body = body.child(speakers::speaker_button(
                            p,
                            &format!("merge-{other}"),
                            n,
                            colours[&other],
                            move |ui| {
                                library::change(Edit::Merge(id, other), rev);
                                choose(ui, other, None)
                            },
                        ));
                    }
                }
            }
        }
        let samples: Vec<_> = book
            .samples
            .iter()
            .enumerate()
            .filter(|(_, s)| s.voice == id)
            .collect();
        let mut previous = None;
        let mut rows = samples;
        rows.sort_by_key(|(_, s)| (std::cmp::Reverse(&s.meeting), s.start));
        let offset = if state.voice == Some(id) {
            state.offset
        } else {
            0
        };
        for &(i, s) in rows.iter().skip(offset).take(20) {
            let title = ui
                .meetings
                .meeting(&s.meeting)
                .map_or(s.meeting.as_str(), |m| m.title.as_str());
            if previous != Some(&s.meeting) {
                previous = Some(&s.meeting);
                if let Some(m) = ui.meetings.meeting(&s.meeting) {
                    let meeting_id = s.meeting.clone();
                    body = body.child(
                        line(&format!("meeting-{i}"))
                            .child(action(p, "open", title, move |ui| {
                                ui.meetings.search = TextEdit::default();
                                ui.meetings.select(meeting_id.clone());
                                ui.meetings.view = View::Recordings;
                            }))
                            .child(ld::meta_text(p, &m.day)),
                    );
                } else {
                    body = body.child(body_heading(p, &format!("past-{i}"), tr("Saved clips")));
                }
            }
            let mut r = line(&format!("sample-{i}"))
                .child(play(ui, p, i))
                .child(action(
                    p,
                    "review",
                    if s.confirmed {
                        tr("Change")
                    } else {
                        tr("Review")
                    },
                    move |ui| choose(ui, id, Some(i)),
                ))
                .child(ld::meta_text(p, &sample_info(s)));
            if s.confirmed {
                r = r.child(
                    text(tr("Confirmed"))
                        .key("confirmed")
                        .font(p.k.ty.small)
                        .color(p.muted()),
                );
            } else {
                r = r.child(action(p, "confirm-sample", tr("Confirm"), move |_| {
                    library::change(Edit::Assign(i, id), rev)
                }));
            }
            if let Some(suggestion) = s.suggestion.clone() {
                r = r.child(action(p, "suggestion", &suggestion.clone(), move |_| {
                    library::change(Edit::Rename(id, suggestion.clone()), rev)
                }));
            }
            let mut block = col().key(format!("block-{i}")).gap(6.).child(r);
            if let Some(m) = ui.meetings.meeting(&s.meeting)
                && let Some(words) = excerpt(m, s)
            {
                block = block.child(
                    text(words)
                        .font(p.k.ty.body)
                        .color(p.text())
                        .wrap()
                        .key("preview"),
                );
            }
            body = body.child(block);
        }
        if rows.len() > offset + 20 {
            body = body.child(action(p, "more", tr("Next"), move |ui| {
                ui.meetings.voices.voice = Some(id);
                ui.meetings.voices.offset += 20
            }));
        }
        if offset > 0 {
            body = body.child(action(p, "prev", tr("Previous"), |ui| {
                ui.meetings.voices.offset -= 20
            }));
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
