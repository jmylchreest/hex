//! Keep the common listening decisions on the clip. Changes affecting a
//! whole profile stay in Manage.
use super::*;

pub(super) fn card(
    ui: &Ui,
    p: Paint,
    layer: &mut Vec<El>,
    i: usize,
    book: &library::Book,
    rev: u64,
    queued: bool,
) -> El {
    let s = &book.samples[i];
    let id = s.voice;
    let active = library::playing() == Some(i);
    let mut controls = row()
        .key("controls")
        .center_y()
        .gap(4.)
        .child(play(ui, p, i))
        .child(
            text(sample_info(s))
                .key("range")
                .font(p.tabular(p.meta()))
                .color(p.muted())
                .grow(1.)
                .shrink()
                .wrap(),
        );
    controls = if queued {
        controls.child(Loader::new().build(p.k).key("saving-sample"))
    } else if s.confirmed {
        controls.child(
            rune::icon(p.k.glyph.check_small, 16.)
                .key("confirmed")
                .color(p.success())
                .label(tr("Confirmed")),
        )
    } else {
        let clip = library::Confirmation::new(s);
        controls.child(ld::quiet_action(
            p,
            "confirm-sample",
            p.k.glyph.check_small,
            None,
            tr("Confirm speaker"),
            None,
            move |ui, _| confirm(ui, clip.clone()),
        ))
    };
    let key = Menu::VoiceSample(i, rev);
    let open = ui.open == Some(key);
    let trigger = ld::quiet_action(
        p,
        "sample-more",
        &MORE_ICON,
        None,
        tr("More sample actions"),
        Some(open),
        move |ui, _| ui.open = (!open).then_some(key),
    );
    let mut menu = KitMenu::new(format!("voice-actions-{i}"))
        .placement(Placement::BottomEnd)
        .gutter(4.)
        .min_width(200.)
        .open(open)
        .on_close(|ui: &mut Ui| ui.open = None)
        .item(
            MenuItem::new(tr("Reassign…")).on_select(move |ui: &mut Ui| {
                ui.open = None;
                choose(ui, id, Some(i));
            }),
        )
        .item(
            MenuItem::new(tr("Move to new voice")).on_select(move |ui: &mut Ui| {
                ui.open = None;
                move_sample(ui, i, rev, MoveTo::New)
            }),
        );
    if let Some((previous, name, _)) = s.previous() {
        menu = menu.item(MenuItem::new(tr_fill("Move back to {}", name)).on_select(
            move |ui: &mut Ui| {
                ui.open = None;
                move_sample(ui, i, rev, MoveTo::Previous(previous))
            },
        ));
    }
    if let Some(name) = s.suggestion.clone() {
        menu = menu.item(
            MenuItem::new(tr_fill("Rename voice to {}", &name)).on_select(move |ui: &mut Ui| {
                ui.open = None;
                manage::save(ui, Edit::Rename(id, name.clone()))
            }),
        );
    }
    menu = menu
        .separator()
        .item(
            MenuItem::new(tr("Delete fingerprint…")).on_select(move |ui: &mut Ui| {
                ui.open = None;
                ui.meetings.voices.deleting = Some((i, rev));
            }),
        );
    controls = controls.child(menu.trigger(trigger).build(p.k, layer));
    if active && let Some(field) = &ui.meetings.voices.field {
        controls = col()
            .key("playback-header")
            .child(
                rune::el()
                    .key("playback-scope")
                    .absolute(0., 0.)
                    .w_full()
                    .h_full()
                    .a11y_hidden()
                    .pixels_fit(&field.pixels(p), rune::SurfaceFit::Fill),
            )
            .child(controls);
    }
    let mut block = crate::rune_ui::controls::card_surface(p, &format!("block-{i}"))
        .px(12.)
        .py(8.)
        .gap(6.)
        .child(controls);
    if ui.meetings.voices.deleting == Some((i, rev)) {
        let clip = library::Confirmation::new(s);
        let confirmed = s.confirmed;
        let prompt = if book.quality[&id].samples <= 1
            && book.samples.iter().filter(|s| s.voice == id).count() == 1
        {
            tr(
                "Delete this last fingerprint and its saved clip? This also removes the voice. The meeting recording stays.",
            )
        } else {
            tr("Delete this fingerprint and its saved clip? The meeting recording stays.")
        };
        block = block
            .child(
                text(prompt)
                    .key("delete-prompt")
                    .font(p.k.ty.small)
                    .color(p.text())
                    .wrap(),
            )
            .child(
                row()
                    .key("delete-actions")
                    .gap(8.)
                    .flex_wrap()
                    .child(action(p, "cancel-delete", tr("Cancel"), |ui| {
                        ui.meetings.voices.deleting = None
                    }))
                    .child(action(
                        p,
                        "delete-fingerprint",
                        tr("Delete fingerprint"),
                        move |ui| {
                            ui.meetings.voices.deleting = None;
                            let wake = ui.modes.waker.clone();
                            library::delete_sample(clip.clone(), confirmed, move || {
                                if let Some(w) = &wake {
                                    w()
                                }
                            });
                        },
                    )),
            );
    }
    if book.quality[&id].outliers.contains(&i) {
        block = block.child(
            text(tr("Possible outlier · Check this voice"))
                .key("outlier")
                .font(p.k.ty.small)
                .color(p.k.c.warning.fg)
                .wrap(),
        );
    }
    if active {
        block = block.border(p.hair, p.accent());
    }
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
    block
}
