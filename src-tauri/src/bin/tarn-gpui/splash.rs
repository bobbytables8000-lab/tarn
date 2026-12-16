//! Launch animation (mirrors `src/lib/splash.ts`): the Tarn mark draws itself,
//! mountains first and then the water, the name settles in under it, and the
//! overlay fades away to reveal the app. Plays once per process.
//!
//! The mark is painted as filled polygons built here (a thick polyline with
//! mitered joins for the mountains, a flattened curve with round caps for the
//! water), so it only needs `PathBuilder::fill`, like the rest of the app.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{
    canvas, div, point, prelude::*, px, Animation, AnimationExt, AnyElement, Bounds, Hsla, PathBuilder, Pixels,
    SharedString, Window,
};

use crate::theme::{hex, with_alpha, Theme};
use crate::ui::{fw, FONT};

/// Whole animation, in ms: draw + hold, then the fade-out.
const TOTAL_MS: f32 = 2300.;
/// The fade-out starts here and lasts `TOTAL_MS - FADE_AT`.
const FADE_AT: f32 = 1800.;

/// The amber of the Tarn logo's water line.
const LOGO_AMBER: u32 = 0xd3913d;

static SHOWN: AtomicBool = AtomicBool::new(false);

/// True the first time it is asked in this process (and when not switched off),
/// so re-opening the window from the tray does not replay the animation.
pub fn take() -> bool {
    if std::env::var_os("TARN_NO_SPLASH").is_some() {
        return false;
    }
    !SHOWN.swap(true, Ordering::Relaxed)
}

// The mark in its 512-unit design space (same numbers as the website logo).
const MOUNTAINS: [(f32, f32); 5] = [(48.5, 308.8), (153.4, 183.), (231.5, 272.7), (331.4, 144.8), (460.3, 305.9)];
const MOUNTAIN_W: f32 = 31.;
const WATER_W: f32 = 13.2;
const WATER_START: (f32, f32) = (36., 372.);
const WATER_LINE_END: (f32, f32) = (62., 372.);
/// Cubic segments after the first straight run: (control 1, control 2, end).
const WATER_CURVES: [((f32, f32), (f32, f32), (f32, f32)); 6] = [
    ((85., 372.), (100., 352.5), (122., 352.5)),
    ((146., 352.5), (165., 384.), (190., 384.)),
    ((216., 384.), (240., 349.), (266., 349.)),
    ((293., 349.), (312., 384.), (338., 384.)),
    ((362., 384.), (380., 358.5), (402., 358.5)),
    ((424., 358.5), (436., 372.), (456., 372.)),
];
const WATER_END: (f32, f32) = (476., 372.);
/// Crop of the design space around the mark.
const VIEW: (f32, f32, f32, f32) = (20., 108., 472., 292.);
/// Logo width on screen, in px.
const LOGO_W: f32 = 176.;

fn ease_in_out(x: f32) -> f32 {
    let x = x.clamp(0., 1.);
    if x < 0.5 {
        4. * x * x * x
    } else {
        1. - (-2. * x + 2.).powi(3) / 2.
    }
}

fn ease_out(x: f32) -> f32 {
    1. - (1. - x.clamp(0., 1.)).powi(3)
}

type P = (f32, f32);

fn dist(a: P, b: P) -> f32 {
    ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt()
}

fn cubic(p0: P, p1: P, p2: P, p3: P, t: f32) -> P {
    let u = 1. - t;
    let (a, b, c, d) = (u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t);
    (a * p0.0 + b * p1.0 + c * p2.0 + d * p3.0, a * p0.1 + b * p1.1 + c * p2.1 + d * p3.1)
}

/// The water as a polyline.
fn water_points() -> Vec<P> {
    let mut pts = vec![WATER_START, WATER_LINE_END];
    let mut from = WATER_LINE_END;
    for (c1, c2, to) in WATER_CURVES {
        for i in 1..=14 {
            pts.push(cubic(from, c1, c2, to, i as f32 / 14.));
        }
        from = to;
    }
    pts.push(WATER_END);
    pts
}

/// The first `frac` (0..1) of a polyline, measured by length.
fn trim(pts: &[P], frac: f32) -> Vec<P> {
    let total: f32 = pts.windows(2).map(|w| dist(w[0], w[1])).sum();
    let mut left = total * frac.clamp(0., 1.);
    let mut out = vec![pts[0]];
    for w in pts.windows(2) {
        let d = dist(w[0], w[1]);
        if d <= 0. {
            continue;
        }
        if left >= d {
            out.push(w[1]);
            left -= d;
        } else {
            let t = left / d;
            out.push((w[0].0 + (w[1].0 - w[0].0) * t, w[0].1 + (w[1].1 - w[0].1) * t));
            break;
        }
    }
    out
}

/// Outline of a thick polyline: mitered joins, flat ends. Needs 2+ points.
fn thick(pts: &[P], width: f32) -> Vec<P> {
    let hw = width / 2.;
    let normal = |a: P, b: P| {
        let d = dist(a, b).max(1e-6);
        (-(b.1 - a.1) / d, (b.0 - a.0) / d)
    };
    let n = pts.len();
    let mut left = Vec::with_capacity(n);
    let mut right = Vec::with_capacity(n);
    for i in 0..n {
        let n0 = if i > 0 { normal(pts[i - 1], pts[i]) } else { normal(pts[0], pts[1]) };
        let n1 = if i + 1 < n { normal(pts[i], pts[i + 1]) } else { n0 };
        let mut m = (n0.0 + n1.0, n0.1 + n1.1);
        let ml = (m.0 * m.0 + m.1 * m.1).sqrt().max(1e-6);
        m = (m.0 / ml, m.1 / ml);
        let cos = (m.0 * n0.0 + m.1 * n0.1).max(0.35); // cap the miter length
        let k = hw / cos;
        left.push((pts[i].0 + m.0 * k, pts[i].1 + m.1 * k));
        right.push((pts[i].0 - m.0 * k, pts[i].1 - m.1 * k));
    }
    right.reverse();
    left.extend(right);
    left
}

fn circle(c: P, r: f32) -> Vec<P> {
    (0..28)
        .map(|i| {
            let a = i as f32 / 28. * std::f32::consts::TAU;
            (c.0 + r * a.cos(), c.1 + r * a.sin())
        })
        .collect()
}

fn fill(window: &mut Window, poly: &[P], to_px: &impl Fn(P) -> gpui::Point<Pixels>, color: Hsla) {
    if poly.len() < 3 {
        return;
    }
    let mut pb = PathBuilder::fill();
    pb.move_to(to_px(poly[0]));
    for p in &poly[1..] {
        pb.line_to(to_px(*p));
    }
    pb.close();
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

/// The mark, drawn up to `ms` into the animation.
fn logo(ms: f32, scale_up: f32, mountain: Hsla, water: Hsla) -> impl IntoElement {
    let p_m = ease_in_out((ms - 150.) / 950.);
    let p_w = ease_in_out((ms - 500.) / 850.);
    let (vx, vy, vw, vh) = VIEW;
    let h = LOGO_W * vh / vw;
    canvas(
        |_, _, _| (),
        move |b: Bounds<Pixels>, _, window: &mut Window, _| {
            let s = LOGO_W / vw * scale_up;
            // Centre of the box, so growing at the end stays centred.
            let (cx, cy) = (f32::from(b.origin.x) + LOGO_W / 2., f32::from(b.origin.y) + h / 2.);
            let (mx, my) = (vx + vw / 2., vy + vh / 2.);
            let to_px = move |p: P| point(px(cx + (p.0 - mx) * s), px(cy + (p.1 - my) * s));
            if p_m > 0.001 {
                let pts = trim(&MOUNTAINS, p_m);
                if pts.len() >= 2 {
                    fill(window, &thick(&pts, MOUNTAIN_W), &to_px, mountain);
                }
            }
            if p_w > 0.001 {
                let pts = trim(&water_points(), p_w);
                if pts.len() >= 2 {
                    fill(window, &thick(&pts, WATER_W), &to_px, water);
                    // Round caps: the start, and the tip that is still drawing.
                    fill(window, &circle(pts[0], WATER_W / 2.), &to_px, water);
                    fill(window, &circle(*pts.last().unwrap(), WATER_W / 2.), &to_px, water);
                }
            }
        },
    )
    .w(px(LOGO_W))
    .h(px(h))
}

/// The overlay, on top of the app for the first ~2.3 s. `None` once it has
/// played (or when it is switched off).
pub fn overlay(active: bool, t: &Theme) -> Option<AnyElement> {
    if !active {
        return None;
    }
    // The water is the logo's own amber, not the accent (which follows the
    // playing song's cover art).
    let (bg, text, accent) = (hex_or(t.bg, 0x0c0b0a), t.text, hex(LOGO_AMBER));
    Some(
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(22.))
            .bg(bg)
            .with_animation("tarn-splash", Animation::new(Duration::from_millis(TOTAL_MS as u64)), move |el, d| {
                let ms = d * TOTAL_MS;
                let out = ease_in_out((ms - FADE_AT) / (TOTAL_MS - FADE_AT));
                let name_a = ease_out((ms - 1000.) / 750.);
                let name = div()
                    .relative()
                    .top(px(8. * (1. - name_a)))
                    .text_size(px(30.))
                    .line_height(px(36.))
                    .font_family(FONT)
                    .font_weight(fw(700.))
                    .text_color(with_alpha(text, name_a))
                    .child(SharedString::from("Tarn"));
                // Until the fade is over, the splash also eats clicks and keys meant for the app below.
                let el = if d < 1. { el.occlude() } else { el };
                el.opacity(1. - out)
                    .child(logo(ms, 1. + 0.06 * out, text, accent))
                    .child(name)
            })
            .into_any_element(),
    )
}

fn hex_or(c: Hsla, _fallback: u32) -> Hsla {
    // A glass (translucent) theme has a see-through background; the splash needs a solid one.
    if c.a < 0.99 {
        hex(0x0c0b0a)
    } else {
        c
    }
}
