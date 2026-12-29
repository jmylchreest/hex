//! Estimates based on existing references. No audio reads during rendering.
use super::*;
use library::Quality;

fn stage(q: &Quality) -> &'static str {
    match q.stage {
        0 => tr("New"),
        1 => tr("Learning"),
        2 => tr("Developing"),
        3 => tr("Good"),
        4 => tr("Strong"),
        _ => tr("Established"),
    }
}
fn duration(ms: u64) -> String {
    if ms > 0 && ms < 1000 {
        return tr("<1s").into();
    }
    let seconds = ms / 1000;
    if seconds < 60 {
        tr_fill("{}s", &seconds.to_string())
    } else {
        tr_named(
            "{minutes}m {seconds}s",
            &[
                ("minutes", &(seconds / 60).to_string()),
                ("seconds", &format!("{:02}", seconds % 60)),
            ],
        )
    }
}

pub(super) fn bars(q: &Quality) -> &'static str {
    match q.stage {
        0 => "",
        1 => "▂",
        2 => "▂▄",
        3 => "▂▄▆",
        _ => "▂▄▆█",
    }
}
pub(super) fn subtitle(q: &Quality, pending: usize) -> String {
    let mut line = format!("{} · {}", stage(q), duration(q.confirmed_ms));
    if pending > 0 {
        line.push_str(&format!(
            " · {}",
            tr_fill("{} to review", &pending.to_string())
        ));
    }
    line
}

fn hint(q: &Quality) -> &'static str {
    if !q.outliers.is_empty() {
        tr("Review unusual samples in History.")
    } else if q.samples == 0 {
        tr("Confirm a clear sample to start this profile.")
    } else if q.samples < 2 {
        tr("Confirm another sample to check consistency.")
    } else if q.consistency.is_some_and(|v| v < 0.4) {
        tr("Check that the confirmed clips belong to one speaker.")
    } else if q
        .nearest
        .is_some_and(|(_, v)| q.consistency.unwrap_or_default() - v < 0.09)
    {
        tr("Similar to another profile. Compare the voices before merging.")
    } else if q.meetings < 3 {
        tr("Confirm samples from another meeting.")
    } else if q.stage < 4 {
        tr("Confirm more clear speech across meetings.")
    } else {
        tr("Keep checking uncertain matches.")
    }
}

pub(super) fn card(ui: &Ui, p: Paint, book: &library::Book, id: u64, ink: rune::Color) -> El {
    let q = &book.quality[&id];
    let state = &ui.meetings.voices;
    let expanded = state.voice == Some(id) && state.details;
    let line = |key: &str, left: &str, right: String| {
        col()
            .key(key.to_owned())
            .child(rune::el().key("rule").h(p.hair).fill(p.k.c.border_muted))
            .child(
                row()
                    .key("pair")
                    .py(7.)
                    .px(2.)
                    .gap(8.)
                    .center_y()
                    .child(
                        text(left.to_owned())
                            .key("term")
                            .font(p.k.ty.small)
                            .color(p.muted())
                            .grow(1.)
                            .shrink()
                            .wrap(),
                    )
                    .child(
                        text(right)
                            .key("value")
                            .font(p.k.ty.small_medium)
                            .color(p.text())
                            .shrink()
                            .wrap(),
                    ),
            )
    };
    let mut panel = crate::rune_ui::controls::card_surface(p, "profile-quality")
        .px(12.)
        .py(12.)
        .gap(8.)
        .child(
            row()
                .key("summary")
                .center_y()
                .gap(8.)
                .child(
                    text(tr("Voice profile"))
                        .key("title")
                        .font(p.k.ty.small_medium)
                        .color(p.text())
                        .grow(1.)
                        .shrink()
                        .wrap(),
                )
                .child(
                    text(format!("{} · {}%", stage(q), q.score))
                        .key("stage")
                        .font(p.k.ty.small_medium)
                        .color(ink),
                ),
        )
        .child(
            rune_kit::Progress::new(Some(q.score as f32 / 100.))
                .build(p.k)
                .key("quality-meter")
                .a11y_hidden(),
        );
    let stats = [
        ("duration", tr("Confirmed audio"), duration(q.confirmed_ms)),
        ("samples", tr("Samples"), q.samples.to_string()),
        ("meetings", tr("Meetings"), q.meetings.to_string()),
    ];
    panel = panel.child(
        row()
            .key("metrics")
            .gap(12.)
            .flex_wrap()
            .children(stats.into_iter().map(|(key, caption, value)| {
                col()
                    .key(key)
                    .gap(2.)
                    .grow(1.)
                    .child(text(value).key("value").font(p.k.ty.body).color(p.text()))
                    .child(
                        text(caption)
                            .key("caption")
                            .font(p.k.ty.small)
                            .color(p.muted()),
                    )
            })),
    );
    let arrow = if expanded {
        &rune_kit::glyphs::CHEVRON_UP
    } else {
        &rune_kit::glyphs::CHEVRON_DOWN
    };
    let label = tr("Details");
    panel = panel
        .child(
            text(hint(q))
                .key("hint")
                .font(p.k.ty.small)
                .color(p.muted())
                .wrap(),
        )
        .child(rune::el().key("rule").h(p.hair).fill(p.k.c.border_muted))
        .child(
            Button::new(label)
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .expanded(expanded)
                .label_with(move |font, ink| {
                    let chevron = || rune::icon(arrow, 14.).color(ink).a11y_hidden();
                    row()
                        .gap(8.)
                        .center_y()
                        .child(chevron().key("left"))
                        .child(text(label).key("caption").font(font).color(ink))
                        .child(chevron().key("right"))
                })
                .on_press(move |ui: &mut Ui| {
                    let state = &mut ui.meetings.voices;
                    state.voice = Some(id);
                    state.details = !expanded;
                })
                .build(p.k)
                .key("quality-details"),
        );
    if !expanded {
        return panel;
    }
    let consistency = match q.consistency {
        None => tr("Need more samples"),
        Some(v) if v >= 0.60 => tr("High"),
        Some(v) if v >= 0.40 => tr("Moderate"),
        _ => tr("Low"),
    };
    let mut table = col()
        .key("quality-table")
        .child(line("consistency", tr("Consistency"), consistency.into()))
        .child(line(
            "pending",
            tr("Unconfirmed audio"),
            duration(q.pending_ms),
        ))
        .child(line("saved", tr("Saved clips"), duration(q.saved_ms)))
        .child(line(
            "outliers",
            tr("Possible outliers"),
            q.outliers.len().to_string(),
        ));
    if let Some((other, score)) = q.nearest
        && let Some(name) = book.names.get(&other)
    {
        let similarity = if score >= 0.72 {
            tr("High")
        } else if score >= 0.52 {
            tr("Moderate")
        } else {
            tr("Low")
        };
        table = table.child(line(
            "nearest",
            tr("Closest voice"),
            format!("{name} · {similarity}"),
        ));
    }
    if let Some(m) = q.latest.as_ref().and_then(|key| ui.meetings.meeting(key)) {
        table = table.child(line(
            "last",
            tr("Latest sample"),
            format!("{} · {}", m.day, m.clock),
        ));
    }
    panel.child(table).child(
        text(tr(
            "The score reflects sample quality and variety. Matches can still be wrong.",
        ))
        .key("method")
        .font(p.k.ty.small)
        .color(p.muted())
        .wrap(),
    )
}
