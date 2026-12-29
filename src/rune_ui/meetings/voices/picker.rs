use super::*;
use rune_kit::{ColorInputState, ColorPicker, Hsv};

pub(super) static ICON: rune::Icon = rune::Icon {
    name: "hex-voice-palette",
    view: 16.,
    body: r#"<path d="M8 1.5a6.5 6.5 0 1 0 0 13c1.5 0 2-1 1.2-2.2C8.3 10.9 9 10 10.4 10h1.8c1.6 0 2.3-1 2.3-2.6C14.5 4 11.6 1.5 8 1.5Z" fill="none" stroke="currentColor" stroke-width="1.2"/><g fill="currentColor"><circle cx="4.5" cy="7" r="1"/><circle cx="7.4" cy="4.8" r="1"/><circle cx="11" cy="5.8" r="1"/></g>"#,
};

pub(super) struct Picker {
    pub(super) hsv: Hsv,
    inputs: ColorInputState,
}

impl Default for Picker {
    fn default() -> Self {
        let hsv = Hsv::from_srgb8([0; 3]);
        Self {
            hsv,
            inputs: ColorInputState::new(hsv),
        }
    }
}

impl Picker {
    pub(super) fn set(&mut self, c: rune::Color) {
        self.hsv = Hsv::from_color(c);
        self.inputs.sync(self.hsv);
    }
}

pub(super) fn card(ui: &Ui, p: Paint, id: u64, book: &library::Book) -> El {
    let picker = &ui.meetings.voices.picker;
    let automatic = speakers::colour(p, book.automatic_hue(id));
    let control = ColorPicker::new(picker.hsv)
        .label(tr("Speaker colour"))
        .size((ld::detail_width(p) - 26.).max(144.), 80.)
        .inputs(&picker.inputs, |ui: &mut Ui| {
            &mut ui.meetings.voices.picker.inputs
        })
        .on_change(|ui: &mut Ui, hsv, _| ui.meetings.voices.picker.hsv = hsv)
        .on_commit(move |ui: &mut Ui, hsv, _| {
            let state = &mut ui.meetings.voices;
            if state.voice != Some(id) || state.panel != Some(manage::Panel::Colour) {
                return;
            }
            state.picker.hsv = hsv;
            // Reserve the same perceptual hue in the automatic palette.
            let [_, a, b, _] = hsv.to_color().to_oklab();
            let hue = b.atan2(a).to_degrees().rem_euclid(360.).round() as u16;
            manage::save(ui, Edit::Colour(id, Some((hsv.to_srgb8(), hue))));
        })
        .build(p.k)
        .key("voice-picker");
    crate::rune_ui::controls::card_surface(p, "colour-panel")
        .px(12.)
        .py(12.)
        .gap(8.)
        .child(control)
        .child(
            row()
                .key("colour-actions")
                .gap(8.)
                .center_y()
                .flex_wrap()
                .child(
                    text("●")
                        .key("swatch")
                        .color(picker.hsv.to_color())
                        .font(p.k.ty.body)
                        .a11y_hidden(),
                )
                .child(action(p, "reset-colour", tr("Automatic"), move |ui| {
                    ui.meetings.voices.picker.set(automatic);
                    manage::save(ui, Edit::Colour(id, None));
                }))
                .child(rune::el().key("space").grow(1.))
                .child(action(p, "close-picker", tr("Done"), |ui| {
                    ui.meetings.voices.reset_editor()
                })),
        )
}
