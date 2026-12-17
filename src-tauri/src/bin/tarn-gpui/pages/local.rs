//! "Local files": music from folders the user picked (`tarn_lib::local_files`).

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{div, prelude::*, px, AnyElement, Context, SharedString};
use rand::Rng;
use serde_json::json;
use tarn_lib::local_files::{self, is_local, Folder, Status};
use tarn_lib::models::Track;

use crate::app::Tarn;
use crate::filter::filter_tracks;
use crate::i18n::{tr, trf};
use crate::pages::library::play_table;
use crate::theme::Theme;
use crate::ui::{self, icon, BtnStyle};

/// Songs one click puts in the queue. The queue is copied on every player
/// update, so a library of many thousands does not go in whole.
const QUEUE_MAX: usize = 2000;

#[derive(Default)]
pub struct LocalUi {
    pub tracks: Arc<Vec<Track>>,
    pub status: Status,
    /// Search text and what it matched, kept until either changes.
    found: Option<(String, Arc<Vec<Track>>)>,
}

/// The part of a long list that goes into the queue when song `i` is played.
fn queue_window(len: usize, i: usize, max: usize) -> Range<usize> {
    let start = i.saturating_sub(max / 10).min(len.saturating_sub(max));
    start..(start + max).min(len)
}

impl Tarn {
    /// A local song plays without a connection; others need a saved copy.
    pub fn gone_offline(&self, id: &str) -> bool {
        self.off.offline && !is_local(id) && !self.off.playable.contains(id)
    }

    pub fn cur_is_local(&self) -> bool {
        self.player.track.as_ref().is_some_and(|t| is_local(&t.id))
    }

    /// True (and says why) when `id` is a local song and YouTube is needed.
    pub fn local_only(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        if is_local(id) {
            self.info(tr(local_files::YT_ONLY), 2200, cx);
        }
        is_local(id)
    }

    pub fn load_local(&mut self) {
        self.local.status = local_files::status();
        let tracks = local_files::tracks();
        if !Arc::ptr_eq(&tracks, &self.local.tracks) {
            self.local.tracks = tracks;
            self.local.found = None;
        }
    }

    fn local_found(&mut self) -> Arc<Vec<Track>> {
        let q = self.filter_q.trim().to_string();
        if q.is_empty() {
            return self.local.tracks.clone();
        }
        if let Some((_, l)) = self.local.found.as_ref().filter(|(had, _)| *had == q) {
            return l.clone();
        }
        let l = Arc::new(filter_tracks(&self.local.tracks, &q));
        self.local.found = Some((q, l.clone()));
        l
    }

    fn local_add_folder(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: true, prompt: None });
        cx.spawn(async move |this, cx| {
            let Ok(res) = rx.await else { return };
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(Some(paths)) if local_files::add_folders(&paths) == 0 => this.info(tr("This folder is already added"), 2400, cx),
                    Ok(_) => {}
                    Err(e) => this.fail(&e.to_string(), "Couldn't open the folder picker", cx),
                }
                this.load_local();
                cx.notify();
            });
        })
        .detach();
    }

    fn local_play(&mut self, list: &[Track], i: usize, cx: &mut Context<Self>) {
        let r = queue_window(list.len(), i, QUEUE_MAX);
        self.play_tracks(&list[r.clone()], i - r.start, None, cx);
    }

    fn local_shuffle(&mut self, list: &[Track], cx: &mut Context<Self>) {
        if list.is_empty() {
            return;
        }
        let mut rng = rand::thread_rng();
        let mut pick = rand::seq::index::sample(&mut rng, list.len(), list.len().min(QUEUE_MAX)).into_vec();
        pick.sort_unstable();
        let some: Vec<Track> = pick.into_iter().map(|i| list[i].clone()).collect();
        self.play_tracks(&some, rng.gen_range(0..some.len()), None, cx);
        self.send("set_shuffle", json!({ "on": true }), cx);
    }

    pub fn render_local(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let st = self.local.status.clone();
        let total = self.local.tracks.len();
        let mut col = div().flex().flex_col().w_full().child(self.page_title(tr("Local files"), cx));
        if st.folders.is_empty() {
            return col.child(self.local_empty(&t, cx)).into_any_element();
        }
        let found = self.local_found();

        // ---- what is here, or how far the scan got
        let line = if st.scanning && st.total == 0 {
            tr("Looking for music files…")
        } else if st.scanning {
            trf("Scanning… {done} of {total}", &[("done", &st.done.to_string()), ("total", &st.total.to_string())])
        } else {
            let mut s = trf("{n} songs", &[("n", &total.to_string())]);
            if st.skipped > 0 {
                s.push_str(" · ");
                s.push_str(&trf("Unreadable files: {n}", &[("n", &st.skipped.to_string())]));
            }
            s
        };
        let mut sub = div().flex().items_center().gap(px(10.)).mt(px(-6.)).mb(px(16.));
        if st.scanning {
            sub = sub.child(ui::spinner(14., 2., t.text_2));
        }
        col = col.child(sub.child(ui::txt(14., 20., 400., t.text_2).child(line)));

        // ---- buttons
        let mut acts = div().flex().flex_wrap().items_center().gap(px(10.)).mb(px(18.));
        if !found.is_empty() {
            let (a, b, c) = (found.clone(), found.clone(), found.clone());
            acts = acts
                .child(
                    ui::text_btn_ex("loc-play", Some("PlayIcon"), tr("Play"), BtnStyle::Primary, false, &t)
                        .on_click(cx.listener(move |this, _, _, cx| this.local_play(&a, 0, cx))),
                )
                .child(
                    ui::text_btn_ex("loc-shuffle", Some("ShuffleIcon"), tr("Shuffle"), BtnStyle::Ghost, false, &t)
                        .on_click(cx.listener(move |this, _, _, cx| this.local_shuffle(&b, cx))),
                )
                .child(ui::text_btn_ex("loc-queue", Some("Queue02Icon"), tr("Add to queue"), BtnStyle::Ghost, false, &t).on_click(cx.listener(
                    move |this, _, _, cx| {
                        let some = c[..c.len().min(QUEUE_MAX)].to_vec();
                        let msg = trf("Added {n} songs to the queue", &[("n", &some.len().to_string())]);
                        this.queue_add_msg(some, false, msg, cx);
                    },
                )));
        }
        acts = acts
            .child(
                ui::text_btn_ex("loc-add", Some("Add01Icon"), tr("Add folder"), BtnStyle::Ghost, false, &t)
                    .on_click(cx.listener(|this, _, _, cx| this.local_add_folder(cx))),
            )
            .when(!st.scanning, |d| {
                d.child(ui::text_btn("loc-scan", tr("Rescan"), BtnStyle::Ghost, false, &t).on_click(cx.listener(|this, _, _, cx| {
                    local_files::rescan();
                    this.load_local();
                    cx.notify();
                })))
            });
        col = col.child(acts);

        // ---- folders
        let mut list = div().flex().flex_col().max_w(px(640.)).mb(px(22.)).px(px(6.)).py(px(6.)).rounded(px(14.)).bg(t.bg_elev);
        for (i, f) in st.folders.iter().enumerate() {
            list = list.child(self.local_folder(i, f, &t, cx));
        }
        col = col.child(list);

        // ---- songs
        if total > 0 {
            let count = trf("{n} of {total}", &[("n", &found.len().to_string()), ("total", &total.to_string())]);
            col = col.child(self.page_filter_el(tr("Search local files  (Ctrl+F)"), count, cx));
            if found.is_empty() {
                let none = trf("No local files match “{q}”", &[("q", &self.filter_q)]);
                col = col.child(ui::txt(14., 20., 400., t.text_2).py(px(28.)).px(px(4.)).child(none));
            }
            let mut o = play_table("local");
            o.sortable = true;
            o.on_play = Rc::new(|this: &mut Tarn, i, list: Vec<Track>, cx| this.local_play(&list, i, cx));
            col = col.child(self.render_tracks_shared(found, o, cx));
        } else if !st.scanning {
            let none = tr("No music found in these folders. Tarn plays MP3, M4A, AAC, FLAC, OGG and WAV files.");
            col = col.child(ui::para(none, 14., 20., 400., t.text_2).py(px(12.)).px(px(4.)));
        }
        col.into_any_element()
    }

    fn local_folder(&mut self, i: usize, f: &Folder, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (hb, ht) = (t.bg_hover, t.text);
        let path = f.path.clone();
        let note = if f.missing { tr("Can't be reached right now") } else { trf("{n} songs", &[("n", &f.songs.to_string())]) };
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(10.))
            .py(px(6.))
            .child(div().flex_none().text_color(t.text_2).child(icon("FolderMusicIcon", 20.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(ui::one_line(ui::txt(14., 20., 500., t.text)).child(f.path.clone()))
                    .child(ui::txt(12., 16., 400., t.text_3).child(note)),
            )
            .child(
                div()
                    .id(SharedString::from(format!("loc-rm{i}")))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(32.))
                    .rounded(px(10.))
                    .text_color(t.text_3)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hb).text_color(ht))
                    .tooltip(ui::tooltip(tr("Remove from Tarn. The files stay where they are")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        local_files::remove_folder(&path);
                        this.load_local();
                        this.info(tr("Folder removed. Its files were not touched"), 2800, cx);
                    }))
                    .child(icon("Cancel01Icon", 16.)),
            )
            .into_any_element()
    }

    fn local_empty(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let text = tr("Add a folder with music to play it here. The files stay where they are and are not uploaded.");
        let add = ui::text_btn_ex("loc-first", Some("Add01Icon"), tr("Add folder"), BtnStyle::Primary, false, t)
            .on_click(cx.listener(|this, _, _, cx| this.local_add_folder(cx)));
        self.page_empty("FolderMusicIcon", tr("No local files yet"), text, div().child(add), t, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_list_is_queued_around_the_song() {
        assert_eq!(queue_window(30, 4, 100), 0..30);
        assert_eq!(queue_window(1000, 0, 100), 0..100);
        assert_eq!(queue_window(1000, 500, 100), 490..590);
        assert_eq!(queue_window(1000, 999, 100), 900..1000);
        assert_eq!(queue_window(0, 0, 100), 0..0);
        for i in 0..1000 {
            assert!(queue_window(1000, i, 100).contains(&i));
        }
    }
}
