//! Bound the number of Rune controls regardless of library size. The selected
//! identity anchors the page even when arriving from a transcript.
use super::*;
pub(super) const PAGE: usize = 24;
const TARGETS: usize = 6;

fn pager(
    p: Paint,
    key: &str,
    total: usize,
    start: usize,
    size: usize,
    jump: impl Fn(&mut Ui, usize) + Copy + 'static,
) -> El {
    let mut bar = row().key(key.to_owned()).center_y().gap(8.).flex_wrap();
    if start > 0 {
        bar = bar.child(action(p, "prev-page", tr("Previous"), move |ui| {
            jump(ui, start - size)
        }));
    }
    bar = bar.child(
        text(format!(
            "{}–{} / {}",
            start + 1,
            total.min(start + size),
            total
        ))
        .key("range")
        .font(p.tabular(p.meta()))
        .color(p.muted()),
    );
    if start + size < total {
        bar = bar.child(action(p, "next-page", tr("Next"), move |ui| {
            jump(ui, start + size)
        }));
    }
    bar
}

pub(super) fn rail(
    ui: &Ui,
    p: Paint,
    book: &library::Book,
    visible: &[(&u64, &String)],
    chosen: Option<u64>,
    queued: usize,
) -> (El, usize) {
    let state = &ui.meetings.voices;
    let start = visible
        .iter()
        .position(|(id, _)| Some(**id) == chosen)
        .unwrap_or_default()
        / PAGE
        * PAGE;
    let mut rail = col()
        .key("directory")
        .gap(4.)
        .child(status(ui, p, book, queued));
    if book.names.len() > PAGE || state.pending_only {
        let pending = book.quality.values().filter(|q| q.pending > 0).count();
        let label = if state.pending_only {
            format!("{} ({})", tr("All"), book.names.len())
        } else {
            format!("{} ({pending})", tr("Needs review"))
        };
        rail = rail.child(action(p, "filter-voices", &label, |ui| {
            let state = &mut ui.meetings.voices;
            state.reset_editor();
            state.selected = None;
            state.pending_only = !state.pending_only;
        }));
    }
    if visible.len() > PAGE {
        let ids: Vec<_> = visible.iter().step_by(PAGE).map(|(id, _)| **id).collect();
        let page = start / PAGE;
        let prev = ids[page.saturating_sub(1)];
        let next = ids.get(page + 1).copied().unwrap_or(prev);
        rail = rail.child(pager(
            p,
            "directory-pages",
            visible.len(),
            start,
            PAGE,
            move |ui, to| choose(ui, if to > start { next } else { prev }, None),
        ));
    }
    (rail, start)
}

pub(super) fn targets(
    ui: &Ui,
    p: Paint,
    book: &library::Book,
    id: u64,
    sample: Option<usize>,
    mut rows: El,
) -> (El, Vec<u64>) {
    let state = &ui.meetings.voices;
    let query = state.target_search.text.trim().to_lowercase();
    let suggestion = sample.and_then(|i| book.samples[i].candidate);
    let mut ids: Vec<_> = book
        .names
        .iter()
        .filter(|(other, n)| {
            (**other != id || sample.is_some() && book.by_voice[&id].len() > 1)
                && (query.is_empty() || n.to_lowercase().contains(&query))
        })
        .map(|(&id, _)| id)
        .collect();
    ids.sort_by_key(|&other| (Some(other) != suggestion, other != id));
    if book.names.len() > TARGETS || !query.is_empty() {
        rows = rows.child(
            TextInput::new(&state.target_search)
                .label(tr("Search voices"))
                .placeholder(tr("Search voices"))
                .width(None)
                .leading_icon(p.k.glyph.search)
                .on_edit(|ui: &mut Ui| &mut ui.meetings.voices.target_search)
                .build(p.k)
                .key("target-search"),
        );
    }
    if ids.is_empty() {
        rows = rows.child(
            text(tr("No matching voices"))
                .key("empty-targets")
                .color(p.muted())
                .wrap(),
        );
    }
    let start = state
        .target_page
        .as_ref()
        .filter(|(q, i)| q == &query && *i < ids.len())
        .map_or(0, |(_, i)| *i);
    if ids.len() > TARGETS {
        rows = rows.child(pager(
            p,
            "target-pages",
            ids.len(),
            start,
            TARGETS,
            |ui, to| {
                let state = &mut ui.meetings.voices;
                state.target_page = Some((state.target_search.text.trim().to_lowercase(), to));
            },
        ));
    }
    (rows, ids.into_iter().skip(start).take(TARGETS).collect())
}
