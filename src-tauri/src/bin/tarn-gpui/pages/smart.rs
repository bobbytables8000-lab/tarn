//! Smart playlists page: starter cards, the rule editor and the matching songs.

use std::rc::Rc;

use gpui::{div, prelude::*, px, AnyElement, Context, Entity, MouseButton, SharedString, Window};
use serde_json::json;
use tarn_lib::models::Track;

use crate::app::{Tarn, View};
use crate::i18n::{tr, trf};
use crate::input::{InputEvent, TextInput};
use crate::pages::library::play_table;
use crate::pages::stats::Listen;
use crate::smart::{self, Playlist, Pool, Rules, Sort, Source};
use crate::store;
use crate::theme::Theme;
use crate::ui::{self, BtnStyle};

const SOURCES: [(Source, &str); 3] = [(Source::Liked, "Liked songs"), (Source::History, "Played before"), (Source::Downloads, "Downloads")];
const DAYS: [(u32, &str); 5] = [(7, "Last 7 days"), (30, "Last 30 days"), (90, "Last 90 days"), (365, "Last year"), (0, "All time")];
const SORTS: [(Sort, &str); 6] = [
    (Sort::Plays, "Most played"),
    (Sort::Recent, "Recently played"),
    (Sort::BpmAsc, "BPM, slow to fast"),
    (Sort::BpmDesc, "BPM, fast to slow"),
    (Sort::Title, "Title"),
    (Sort::Random, "Random"),
];

/// Text fields of the editor, in `Editor::fields` order.
const NAME: usize = 0;
const MIN_PLAYS: usize = 1;
const QUIET: usize = 2;
const BPM_MIN: usize = 3;
const BPM_MAX: usize = 4;
const ARTIST: usize = 5;
const MIN_LEN: usize = 6;
const MAX_LEN: usize = 7;
const LIMIT: usize = 8;

pub struct Editor {
    id: String,
    /// Toggles live here; the typed fields are read from the inputs.
    rules: Rules,
    fields: Vec<Entity<TextInput>>,
    _subs: Vec<gpui::Subscription>,
}

/// The songs for one rule set, rebuilt only when the rules or the pool change.
type Cached = Option<(Rules, u64, Rc<Vec<Track>>)>;

#[derive(Default)]
pub struct SmartState {
    lists: Vec<Playlist>,
    selected: Option<String>,
    edit: Option<Editor>,
    confirm_delete: bool,
    pool: Pool,
    version: u64,
    loading: bool,
    listens_failed: bool,
    seed: u64,
    shown: Cached,
    preview: Cached,
}

fn matching(cache: &mut Cached, rules: &Rules, s_version: u64, pool: &Pool, seed: u64) -> Rc<Vec<Track>> {
    if let Some((r, v, t)) = cache {
        if r == rules && *v == s_version {
            return t.clone();
        }
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let t = Rc::new(smart::evaluate(rules, pool, now, seed));
    *cache = Some((rules.clone(), s_version, t.clone()));
    t
}

/// A click must not take focus, or Space would press the control again
/// instead of pausing. Tab still reaches it.
fn keyboard_focus_only(d: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    d.on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
}

/// `.chip` toggle that Tab reaches and Enter / Space press.
fn chip(id: impl Into<gpui::ElementId>, label: String, on: bool, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let (hover, ring) = (t.bg_active, t.text);
    keyboard_focus_only(div().id(id))
        .flex_none()
        .px(px(14.))
        .py(px(6.))
        .rounded(px(20.))
        .border_2()
        .border_color(gpui::transparent_black())
        .bg(if on { t.accent } else { t.bg_hover })
        .text_color(if on { t.accent_fg } else { t.text })
        .text_size(px(13.))
        .line_height(px(18.))
        .cursor_pointer()
        .tab_index(0)
        .focus_visible(move |s| s.border_color(ring))
        .when(!on, |d| d.hover(move |s| s.bg(hover)))
        .child(SharedString::from(label))
}

fn button(id: &'static str, label: String, style: BtnStyle, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let ring = t.accent;
    keyboard_focus_only(ui::text_btn(id, label, style, true, t)).tab_index(0).focus_visible(move |s| s.border_2().border_color(ring))
}

fn label(text: String, t: &Theme) -> gpui::Div {
    ui::txt(13., 18., 600., t.text_2).child(text)
}

fn row() -> gpui::Div {
    div().flex().flex_wrap().items_center().gap(px(8.))
}

impl Tarn {
    pub fn open_smart(&mut self, cx: &mut Context<Self>) {
        let s = &mut self.smart;
        s.lists = store::get(smart::KEY).unwrap_or_default();
        if !s.lists.iter().any(|p| Some(&p.id) == s.selected.as_ref()) {
            s.selected = s.lists.first().map(|p| p.id.clone());
        }
        s.seed = rand::random();
        s.loading = true;
        s.confirm_delete = false;
        self.load_library(None, Some(0), cx);
        self.call::<Vec<Listen>>("get_listens", json!({ "since": 0 }), cx, |this, r, cx| {
            this.smart.listens_failed = r.is_err();
            this.smart.pool.listens = r.unwrap_or_default();
            // Signed out or offline: the other sources still work.
            this.call::<Vec<Track>>("get_history", json!({}), cx, |this, r, cx| {
                this.smart.pool.history = r.unwrap_or_default();
                this.call::<Vec<Track>>("offline_tracks", json!({}), cx, |this, r, cx| {
                    this.smart.pool.downloads = r.unwrap_or_default();
                    this.smart.loading = false;
                    this.smart.version += 1;
                    this.smart_bpms(cx);
                });
            });
        });
    }

    fn smart_bpms(&mut self, cx: &mut Context<Self>) {
        let p = &self.smart.pool;
        let ids: std::collections::HashSet<&str> = p
            .liked
            .iter()
            .chain(&p.history)
            .chain(&p.downloads)
            .chain(p.listens.iter().map(|l| &l.track))
            .map(|t| t.id.as_str())
            .collect();
        let ids: Vec<&str> = ids.into_iter().collect();
        self.call::<std::collections::HashMap<String, f64>>("track_bpms", json!({ "ids": ids }), cx, |this, r, _| {
            if let Ok(b) = r {
                this.smart.pool.bpms = b;
                this.smart.version += 1;
            }
        });
    }

    fn smart_save_lists(&mut self) {
        store::set(smart::KEY, &self.smart.lists);
    }

    fn smart_edit(&mut self, id: Option<String>, name: String, rules: Rules, cx: &mut Context<Self>) {
        let num = |n: Option<f64>| n.map(|n| n.to_string()).unwrap_or_default();
        let initial = [
            name,
            rules.min_plays.to_string(),
            rules.not_played_days.to_string(),
            num(rules.bpm_min),
            num(rules.bpm_max),
            rules.artist.clone(),
            num(rules.min_minutes),
            num(rules.max_minutes),
            rules.limit.to_string(),
        ];
        let t = ui::theme(cx);
        let mut subs = vec![];
        let fields = initial
            .iter()
            .map(|v| {
                let e = cx.new(|cx| {
                    let mut i = TextInput::new("", cx);
                    i.tab_stop();
                    i.color = t.text;
                    i.cursor_color = t.text;
                    i.placeholder_color = t.text_3;
                    i.set_value(v, cx);
                    i
                });
                subs.push(cx.subscribe(&e, |this: &mut Self, _, ev: &InputEvent, cx| match ev {
                    InputEvent::Submit => this.smart_commit(cx),
                    InputEvent::Escape => {
                        this.smart.edit = None;
                        cx.notify();
                    }
                    InputEvent::Changed(_) => cx.notify(),
                    _ => {}
                }));
                e
            })
            .collect();
        let id = id.unwrap_or_else(|| format!("sp_{:x}", rand::random::<u64>()));
        self.smart.edit = Some(Editor { id, rules, fields, _subs: subs });
        cx.notify();
    }

    /// The editor's toggles plus whatever is typed right now.
    fn smart_draft(&self, cx: &Context<Self>) -> Option<(String, Rules)> {
        let e = self.smart.edit.as_ref()?;
        let text = |i: usize| e.fields[i].read(cx).value().trim().to_string();
        let count = |i: usize| text(i).parse::<u32>().unwrap_or(0);
        let num = |i: usize| text(i).replace(',', ".").parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.);
        let rules = Rules {
            min_plays: count(MIN_PLAYS),
            not_played_days: count(QUIET),
            bpm_min: num(BPM_MIN),
            bpm_max: num(BPM_MAX),
            artist: text(ARTIST),
            min_minutes: num(MIN_LEN),
            max_minutes: num(MAX_LEN),
            limit: count(LIMIT),
            ..e.rules.clone()
        };
        Some((text(NAME), rules))
    }

    fn smart_commit(&mut self, cx: &mut Context<Self>) {
        let Some((name, rules)) = self.smart_draft(cx) else { return };
        let Some(e) = self.smart.edit.take() else { return };
        let name = if name.is_empty() { tr("Smart playlist") } else { name };
        let p = Playlist { id: e.id.clone(), name, rules };
        match self.smart.lists.iter_mut().find(|x| x.id == p.id) {
            Some(x) => *x = p,
            None => self.smart.lists.push(p),
        }
        self.smart.selected = Some(e.id);
        self.smart_save_lists();
        cx.notify();
    }

    fn smart_delete(&mut self, cx: &mut Context<Self>) {
        if !self.smart.confirm_delete {
            self.smart.confirm_delete = true;
            self.after(3000, cx, |this, cx| {
                this.smart.confirm_delete = false;
                cx.notify();
            });
        } else {
            let id = self.smart.selected.take();
            self.smart.lists.retain(|p| Some(&p.id) != id.as_ref());
            self.smart.selected = self.smart.lists.first().map(|p| p.id.clone());
            self.smart.confirm_delete = false;
            self.smart_save_lists();
        }
        cx.notify();
    }

    fn smart_field(&self, i: usize, title: String, width: f32, t: &Theme, window: &Window, cx: &Context<Self>) -> gpui::Div {
        let Some(e) = self.smart.edit.as_ref() else { return div() };
        let input = e.fields[i].clone();
        let border = if input.read(cx).is_focused(window) { t.accent } else { t.line_2 };
        div().flex().flex_col().gap(px(6.)).w(px(width)).child(ui::txt(12., 16., 400., t.text_2).child(title)).child(
            div().px(px(10.)).py(px(8.)).rounded(px(8.)).border_1().border_color(border).child(input),
        )
    }

    fn smart_editor(&mut self, t: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some((_, draft)) = self.smart_draft(cx) else { return div().into_any_element() };
        let found = matching(&mut self.smart.preview, &draft, self.smart.version, &self.smart.pool, self.smart.seed).len();
        let section = |title: String, t: &Theme| div().flex().flex_col().gap(px(10.)).child(label(title, t));

        let mut sources = row();
        for (i, (src, name)) in SOURCES.into_iter().enumerate() {
            let on = draft.sources.contains(&src);
            sources = sources.child(chip(("smart-src", i), tr(name), on, t).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(e) = this.smart.edit.as_mut() {
                    if on {
                        e.rules.sources.retain(|s| *s != src);
                    } else {
                        e.rules.sources.push(src);
                        e.rules.sources.sort_by_key(|s| SOURCES.iter().position(|x| x.0 == *s));
                    }
                }
                cx.notify();
            })));
        }
        let mut days = row();
        for (d, name) in DAYS {
            days = days.child(chip(("smart-days", d as usize), tr(name), draft.plays_days == d, t).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(e) = this.smart.edit.as_mut() {
                    e.rules.plays_days = d;
                }
                cx.notify();
            })));
        }
        let mut order = row();
        for (i, (sort, name)) in SORTS.into_iter().enumerate() {
            order = order.child(chip(("smart-sort", i), tr(name), draft.sort == sort, t).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(e) = this.smart.edit.as_mut() {
                    e.rules.sort = sort;
                }
                cx.notify();
            })));
        }
        let never = chip("smart-never", tr("Only never played"), draft.never_played, t).on_click(cx.listener(|this, _, _, cx| {
            if let Some(e) = this.smart.edit.as_mut() {
                e.rules.never_played = !e.rules.never_played;
            }
            cx.notify();
        }));
        let fold = chip("smart-fold", tr("Also match half / double time"), draft.bpm_fold, t).on_click(cx.listener(|this, _, _, cx| {
            if let Some(e) = this.smart.edit.as_mut() {
                e.rules.bpm_fold = !e.rules.bpm_fold;
            }
            cx.notify();
        }));

        let needs_bpm = draft.bpm_min.is_some() || draft.bpm_max.is_some();
        let known = self.smart.pool.bpms.len();
        let tempo_note = if needs_bpm && known == 0 {
            Some(tr("No tempo data yet. Play songs with BPM matching, volume normalization or Auto-DJ on, and Tarn measures them as they play."))
        } else if known > 0 {
            Some(trf("Tempo known for {n} songs.", &[("n", &known.to_string())]))
        } else {
            None
        };

        let mut tempo = section(tr("Tempo"), t).child(
            row()
                .items_end()
                .gap(px(12.))
                .child(self.smart_field(BPM_MIN, tr("BPM from"), 100., t, window, cx))
                .child(self.smart_field(BPM_MAX, tr("BPM to"), 100., t, window, cx))
                .child(fold),
        );
        if let Some(n) = tempo_note {
            tempo = tempo.child(ui::txt(12., 16., 400., t.text_2).child(n));
        }

        let count = if self.smart.loading { tr("Loading") } else { trf("{n} songs match", &[("n", &found.to_string())]) };
        let mut panel = div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .mb(px(24.))
            .p(px(16.))
            .rounded(px(14.))
            .bg(t.bg_elev)
            .child(self.smart_field(NAME, tr("Name"), 320., t, window, cx))
            .child(section(tr("Include songs from"), t).child(sources))
            .child(
                section(tr("Listening"), t)
                    .child(
                        row()
                            .items_end()
                            .gap(px(12.))
                            .child(self.smart_field(MIN_PLAYS, tr("Minimum plays"), 120., t, window, cx))
                            .child(self.smart_field(QUIET, tr("Quiet for at least (days)"), 180., t, window, cx))
                            .child(never),
                    )
                    .child(days),
            )
            .child(tempo)
            .child(
                section(tr("More filters"), t).child(
                    row()
                        .gap(px(12.))
                        .child(self.smart_field(ARTIST, tr("Artist contains"), 220., t, window, cx))
                        .child(self.smart_field(MIN_LEN, tr("Min length (min)"), 130., t, window, cx))
                        .child(self.smart_field(MAX_LEN, tr("Max length (min)"), 130., t, window, cx))
                        .child(self.smart_field(LIMIT, tr("Limit (0 = all)"), 110., t, window, cx)),
                ),
            )
            .child(section(tr("Order"), t).child(order))
            .child(
                row()
                    .child(ui::txt(13., 18., 400., t.text_2).flex_1().child(count))
                    .child(button("smart-cancel", tr("Cancel"), BtnStyle::Ghost, t).on_click(cx.listener(|this, _, _, cx| {
                        this.smart.edit = None;
                        cx.notify();
                    })))
                    .child(button("smart-save", tr("Save playlist"), BtnStyle::Primary, t).on_click(cx.listener(|this, _, _, cx| this.smart_commit(cx)))),
            );
        if !self.settings.listening_stats {
            panel = panel.child(ui::txt(12., 16., 400., t.text_2).child(tr("Listening stats are off, so play-count filters only see older history.")));
        }
        panel.into_any_element()
    }

    pub fn render_smart(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        // The library loads on its own schedule; follow it.
        let liked_len = self.library.as_ref().map_or(0, |l| l.liked.len());
        if liked_len != self.smart.pool.liked.len() {
            self.smart.pool.liked = self.library.as_ref().map(|l| l.liked.clone()).unwrap_or_default();
            self.smart.version += 1;
            if !self.smart.loading {
                self.smart_bpms(cx);
            }
        }

        let new_label = if self.smart.lists.is_empty() { tr("Build your own") } else { tr("New playlist") };
        let mut col = div().flex().flex_col().w_full().child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap(px(12.))
                .child(self.page_title(tr("Smart playlists"), cx))
                .child(button("smart-new", new_label, BtnStyle::Ghost, &t).on_click(cx.listener(|this, _, _, cx| {
                    this.smart_edit(None, tr("New playlist"), Rules::default(), cx)
                }))),
        );
        col = col.child(
            ui::txt(13., 18., 400., t.text_2)
                .max_w(px(520.))
                .mb(px(18.))
                .child(tr("Playlists that fill themselves from your likes, downloads and listening history.")),
        );
        if self.smart.listens_failed {
            col = col.child(ui::txt(13., 18., 400., t.danger).mb(px(12.)).child(tr("Couldn't read your listening history")));
        }
        if self.smart.edit.is_some() {
            col = col.child(self.smart_editor(&t, window, cx));
        }

        if self.smart.lists.is_empty() {
            if self.smart.edit.is_none() {
                let mut cards = div().flex().flex_col().max_w(px(560.)).gap(px(8.)).child(label(tr("Pick a starter"), &t));
                for (i, (name, blurb, rules)) in smart::presets().into_iter().enumerate() {
                    let (hover, ring) = (t.bg_active, t.accent);
                    cards = cards.child(
                        keyboard_focus_only(div().id(("smart-preset", i)))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .p(px(14.))
                            .rounded(px(12.))
                            .border_2()
                            .border_color(gpui::transparent_black())
                            .bg(t.bg_elev)
                            .cursor_pointer()
                            .tab_index(0)
                            .hover(move |s| s.bg(hover))
                            .focus_visible(move |s| s.border_color(ring))
                            .child(ui::txt(14., 20., 650., t.text).child(tr(name)))
                            .child(ui::txt(12., 16., 400., t.text_2).child(tr(blurb)))
                            .on_click(cx.listener(move |this, _, _, cx| this.smart_edit(None, tr(name), rules.clone(), cx))),
                    );
                }
                col = col.child(cards);
            }
            return col.into_any_element();
        }

        let mut tabs = row().mb(px(16.));
        for (i, p) in self.smart.lists.iter().enumerate() {
            let id = p.id.clone();
            let on = self.smart.selected.as_ref() == Some(&p.id);
            tabs = tabs.child(chip(("smart-tab", i), p.name.clone(), on, &t).on_click(cx.listener(move |this, _, _, cx| {
                this.smart.selected = Some(id.clone());
                this.smart.confirm_delete = false;
                cx.notify();
            })));
        }
        col = col.child(tabs);

        let Some(sel) = self.smart.lists.iter().find(|p| Some(&p.id) == self.smart.selected.as_ref()).cloned() else {
            return col.into_any_element();
        };
        let tracks = matching(&mut self.smart.shown, &sel.rules, self.smart.version, &self.smart.pool, self.smart.seed);
        let summary = format!("{} · {}", smart::describe(&sel.rules), trf("{n} songs", &[("n", &tracks.len().to_string())]));
        let mut bar = row().mb(px(14.)).child(
            div()
                .flex_1()
                .min_w(px(200.))
                .child(ui::txt(20., 26., 700., t.text).child(sel.name.clone()))
                .child(ui::txt(12., 16., 400., t.text_2).child(summary)),
        );
        if !tracks.is_empty() {
            let (a, b) = (tracks.clone(), tracks.clone());
            bar = bar
                .child(button("smart-play", tr("Play"), BtnStyle::Primary, &t).on_click(cx.listener(move |this, _, _, cx| this.play_tracks(&a, 0, None, cx))))
                .child(button("smart-shuffle", tr("Shuffle"), BtnStyle::Ghost, &t).on_click(cx.listener(move |this, _, _, cx| {
                    let mut mixed = (*b).clone();
                    rand::seq::SliceRandom::shuffle(&mut mixed[..], &mut rand::thread_rng());
                    this.play_tracks(&mixed, 0, None, cx);
                })));
        }
        let edit = sel.clone();
        let delete = if self.smart.confirm_delete { tr("Click again to delete") } else { tr("Delete") };
        bar = bar
            .child(button("smart-edit", tr("Edit playlist"), BtnStyle::Ghost, &t).on_click(cx.listener(move |this, _, _, cx| {
                this.smart_edit(Some(edit.id.clone()), edit.name.clone(), edit.rules.clone(), cx)
            })))
            .child(button("smart-delete", delete, BtnStyle::Ghost, &t).on_click(cx.listener(|this, _, _, cx| this.smart_delete(cx))));
        col = col.child(bar);

        if self.smart.loading {
            col = col.child(ui::txt(13., 18., 400., t.text_2).child(tr("Loading")));
        } else if tracks.is_empty() {
            col = col.child(ui::txt(13., 18., 400., t.text_2).child(tr("Nothing matches yet. Loosen the filters, or play more so Tarn has history to work with.")));
        } else if self.view == View::Smart {
            let mut o = play_table("smart");
            o.sort_id = format!("smart:{}", sel.id);
            let all = tracks.clone();
            o.on_play = Rc::new(move |this: &mut Tarn, i, _, cx| this.play_tracks(&all, i, None, cx));
            col = col.child(self.render_tracks(&tracks, o, cx));
        }
        col.into_any_element()
    }
}
