//! Easter egg: type "iamasecurityengineer" anywhere for BLĂNESCU BOMBESCU
//! MODE. Typing it again, Esc or the Stop button ends it.

use std::time::{Duration, Instant};

use gpui::{div, hsla, prelude::*, px, AnyElement, Context, Keystroke, SharedString, Subscription, Window};

use crate::app::Tarn;
use crate::bridge::Bridge;
use crate::desktop::Desktop;
use crate::ui::{self, cover_box, BtnStyle};

const CODE: &str = "iamasecurityengineer";
/// How long each volume step and each shake / still phase lasts.
const BEAT_MS: u128 = 400;
/// Volume as a share of the slider, one step per beat (capped at 100%).
const PUMP: [f32; 8] = [0.15, 1.4, 0.3, 1.4, 0.15, 0.8, 1.4, 0.5];
const SLOGANS: [&str; 4] = ["BLĂNESCU BOMBESCU MODE", "SUPER SHITTEN MODE", "FI ATENT BLANĂ BOMBĂ", "DFI ATENT AICI UAI"];

#[derive(Default)]
pub struct PartyState {
    typed: String,
    since: Option<Instant>,
    /// Bumped on every start and stop so an old frame loop quits.
    run: u64,
    _keys: Option<Subscription>,
}

/// A point bouncing between 0 and `span`.
fn bounce(distance: f32, span: f32) -> f32 {
    if span <= 0. {
        return 0.;
    }
    let p = distance.rem_euclid(span * 2.);
    span - (p - span).abs()
}

impl Tarn {
    /// An interceptor, so the code is seen even while a text field has focus.
    pub fn watch_party_code(&mut self, cx: &mut Context<Self>) {
        let me = cx.weak_entity();
        self.party._keys = Some(cx.intercept_keystrokes(move |e, _, cx| {
            let _ = me.update(cx, |this, cx| {
                if this.party_key(&e.keystroke, cx) {
                    cx.stop_propagation();
                }
            });
        }));
    }

    fn party_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        if self.party.since.is_some() && k.key == "escape" {
            self.stop_party(cx);
            return true;
        }
        let m = &k.modifiers;
        if m.control || m.alt || m.platform || k.key.chars().count() != 1 {
            return false;
        }
        self.party.typed.push_str(&k.key.to_lowercase());
        let extra = self.party.typed.chars().count().saturating_sub(CODE.len());
        self.party.typed = self.party.typed.chars().skip(extra).collect();
        if self.party.typed == CODE {
            self.party.typed.clear();
            if self.party.since.is_some() {
                self.stop_party(cx);
            } else {
                self.start_party(cx);
            }
        }
        false
    }

    fn start_party(&mut self, cx: &mut Context<Self>) {
        self.party.since = Some(Instant::now());
        self.party.run += 1;
        let run = self.party.run;
        self.info("BLĂNESCU BOMBESCU MODE. Esc ca să scapi.", 3200, cx);
        // With reduced motion only the colors and the volume change.
        let frame = Duration::from_millis(if cx.reduce_motion() { 200 } else { 33 });
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(frame).await;
            let on = this.update(cx, |this, cx| this.party_frame(run, cx)).unwrap_or(false);
            if !on {
                break;
            }
        })
        .detach();
        cx.notify();
    }

    fn party_frame(&mut self, run: u64, cx: &mut Context<Self>) -> bool {
        let Some(since) = self.party.since.filter(|_| self.party.run == run) else { return false };
        // Hidden to the tray there is no Esc to press.
        if cx.try_global::<Desktop>().is_some_and(|d| d.main.is_none()) {
            self.stop_party(cx);
            return false;
        }
        let beat = (since.elapsed().as_millis() / BEAT_MS) as usize;
        self.party_trim(PUMP[beat % PUMP.len()], cx);
        self.apply_theme(cx);
        cx.notify();
        true
    }

    fn party_trim(&self, mult: f32, cx: &mut Context<Self>) {
        if let Some(be) = &cx.global::<Bridge>().be {
            be.set_trim(mult);
        }
    }

    pub fn stop_party(&mut self, cx: &mut Context<Self>) {
        self.party.since = None;
        self.party.run += 1;
        self.party_trim(1., cx);
        self.apply_theme(cx);
        self.info("Gata, înapoi la normal", 1800, cx);
        cx.notify();
    }

    /// The accent while the party runs: a full hue turn every four seconds.
    pub fn party_accent(&self) -> Option<[u8; 3]> {
        let t = self.party.since?.elapsed().as_secs_f32();
        let c: gpui::Rgba = hsla((t / 4.).fract(), 0.9, 0.6, 1.).into();
        Some([(c.r * 255.) as u8, (c.g * 255.) as u8, (c.b * 255.) as u8])
    }

    /// Window offset for this frame: shakes on every other beat.
    pub fn party_shake(&self, cx: &gpui::App) -> Option<(f32, f32)> {
        let since = self.party.since.filter(|_| !cx.reduce_motion())?;
        let t = since.elapsed().as_secs_f32();
        let loud = (since.elapsed().as_millis() / BEAT_MS) % 2 == 1;
        loud.then(|| ((t * 61.).sin() * 5., (t * 47.).cos() * 4.))
    }

    pub fn render_party(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.party.since?.elapsed().as_secs_f32();
        let vp = window.viewport_size();
        let (w, h) = (f32::from(vp.width), f32::from(vp.height));
        let moving = !cx.reduce_motion();
        let hue = |shift: f32| (t / 4. + shift).rem_euclid(1.);
        let theme = ui::theme(cx);

        // No handlers on the layer, so the app under it stays clickable.
        let mut layer = div().absolute().top_0().left_0().w(px(w)).h(px(h)).overflow_hidden().bg(hsla(hue(0.), 0.9, 0.55, 0.1));

        if moving {
            for i in 0..60 {
                let f = i as f32;
                let x = (f * 0.618).fract() * w;
                let y = (t * (90. + (f * 37.) % 190.) + f * 53.).rem_euclid(h + 30.) - 30.;
                let s = 6. + (f * 5.) % 9.;
                let round = if i % 3 == 0 { s / 2. } else { 2. };
                let wobble = (t * 3. + f).sin() * 14.;
                layer = layer.child(div().absolute().left(px(x + wobble)).top(px(y)).w(px(s)).h(px(s)).rounded(px(round)).bg(hsla(hue(f * 0.13), 0.9, 0.62, 0.9)));
            }
            let bars = 40;
            let bw = w / bars as f32;
            for i in 0..bars {
                let f = i as f32;
                let level = ((t * 7. + f * 0.7).sin() * (t * 3.3 + f * 1.9).sin()).abs();
                let bh = 8. + level * 90.;
                layer = layer.child(div().absolute().left(px(f * bw + 2.)).top(px(h - bh)).w(px(bw - 4.)).h(px(bh)).rounded(px(3.)).bg(hsla(hue(f / bars as f32), 0.9, 0.6, 0.55)));
            }
            let side = 150.;
            let art = self.player.track.as_ref().and_then(|t| t.cover.clone());
            layer = layer.child(
                div()
                    .absolute()
                    .left(px(bounce(t * 260., w - side - 8.)))
                    .top(px(bounce(t * 190., h - side - 8.)))
                    .p(px(4.))
                    .rounded(px(18.))
                    .bg(hsla(hue(0.5), 0.9, 0.6, 1.))
                    .child(cover_box(art.as_deref(), side, side, 14., cx)),
            );
        }

        let slogan = SLOGANS[(t / 2.4) as usize % SLOGANS.len()];
        let size = (w / 26.).clamp(28., 56.);
        let mut letters = div().flex().flex_wrap().justify_center().px(px(22.)).py(px(10.)).rounded(px(16.)).bg(hsla(0., 0., 0.04, 0.88));
        for (i, c) in slogan.chars().enumerate() {
            let hop = if moving { (t * 9. + i as f32 * 0.55).sin() * size * 0.22 } else { 0. };
            let ch = if c == ' ' { '\u{00A0}' } else { c };
            letters = letters.child(
                div()
                    .relative()
                    .top(px(hop))
                    .text_size(px(size))
                    .line_height(px(size * 1.3))
                    .font_weight(ui::fw(900.))
                    .text_color(hsla(hue(i as f32 * 0.05), 0.95, 0.72, 1.))
                    .child(SharedString::from(ch.to_string())),
            );
        }
        layer = layer.child(div().absolute().left_0().w(px(w)).top(px(h * 0.3)).flex().justify_center().child(letters));

        let ring = theme.accent;
        let stop = ui::text_btn("party-stop", "Stop (Esc)", BtnStyle::Primary, false, &theme)
            .occlude()
            .tab_index(0)
            .focus_visible(move |s| s.border_2().border_color(ring))
            .on_click(cx.listener(|this, _, _, cx| this.stop_party(cx)));
        layer = layer.child(div().absolute().left_0().w(px(w)).bottom(px(200.)).flex().justify_center().child(stop));

        Some(layer.into_any_element())
    }
}
