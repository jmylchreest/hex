//! Use the recording indicator's dot model, with one translucent texture
//! so the card doesn't need a layout node for every dot.
use super::*;
use crate::dictation::indicator::{DictationIndicatorEvent as Event, DotFrame, IndicatorModel};
use crate::rune_hud::dot_scope::Tuning;

const STEP: Duration = Duration::from_millis(40);
pub(super) struct Field {
    model: IndicatorModel,
    last: Instant,
    frame: DotFrame,
}
impl Field {
    pub(super) fn new(now: Instant) -> Self {
        let mut model = IndicatorModel::new(
            Tuning {
                width: 240.,
                columns: 80.,
                rows: 5.,
                ..Tuning::default()
            },
            now,
        );
        model.handle(Event::Started, now, true);
        Self {
            frame: model.frame(),
            model,
            last: now,
        }
    }
    pub(super) fn tick(&mut self, now: Instant, tx: &mut Tx, level: f32) -> bool {
        let dt = now.saturating_duration_since(self.last);
        if dt < STEP {
            tx.wake_after(STEP - dt);
            return false;
        }
        tx.wake_after(STEP);
        self.last = now;
        self.model.handle(
            Event::Meter {
                average: level,
                peak: level,
            },
            now,
            false,
        );
        self.frame = self.model.step(now, dt.as_secs_f32().min(0.1), false);
        true
    }
    pub(super) fn pixels(&self, p: Paint) -> rune::Pixels {
        let [r, g, b, _] = p.accent().premul_srgb(1.).map(|c| (c * 255.) as u8);
        let f = &self.frame;
        let w = f.columns * 6;
        let h = f.rows * 6;
        let mut rgba = vec![0; w * h * 4];
        for (i, dot) in f.dots.iter().enumerate() {
            let alpha = (dot[0] as f32 * 0.30 / 257.) as u8;
            let x = (i % f.columns) * 6;
            let y = (i / f.columns) * 6;
            for dy in 1..5 {
                for dx in 1..5 {
                    let at = ((y + dy) * w + x + dx) * 4;
                    let corner = (dy == 1 || dy == 4) && (dx == 1 || dx == 4);
                    rgba[at..at + 4].copy_from_slice(&[
                        r,
                        g,
                        b,
                        if corner { alpha / 3 } else { alpha },
                    ]);
                }
            }
        }
        rune::Pixels::from_rgba(w as u32, h as u32, rgba)
    }
}

#[test]
fn playback_meter_draws_the_recording_field() {
    let now = Instant::now();
    let mut field = Field::new(now);
    let mut tx = Tx::default();
    assert!(!field.tick(now, &mut tx, 0.));
    for i in 1..=12 {
        assert!(field.tick(now + STEP * i, &mut tx, 0.1));
    }
    assert_eq!(
        field.frame.dots.len(),
        field.frame.columns * field.frame.rows
    );
    assert!(field.frame.dots.iter().any(|d| d[0] > 0));
}
