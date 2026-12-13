//! Settings rows for the OBS overlay, bass lights, Home Assistant and the
//! Slack / Telegram status. The backend keeps the values.

use tarn_lib::{home_assistant_yaml, Integration, IntegrationNote, Integrations, OVERLAY_URL};

use super::*;

/// Text fields, in `IntgUi::fields` order.
const WLED: usize = 0;
const SLACK: usize = 1;
const TG_TOKEN: usize = 2;
const TG_CHAT: usize = 3;

pub struct IntgUi {
    fields: [Entity<TextInput>; 4],
    focus: [bool; 4],
    watching: bool,
}

impl IntgUi {
    pub fn new(cx: &mut Context<Tarn>) -> Self {
        let config = cx.global::<Bridge>().be.as_ref().map(|b| b.integrations()).unwrap_or_default();
        let fields = [
            field(tr("WLED address, e.g. 192.168.1.50"), 13., cx),
            field(tr("Slack user token (xoxp-…)"), 13., cx),
            field(tr("Telegram bot token"), 13., cx),
            field(tr("Chat id or @channel"), 13., cx),
        ];
        let values = [&config.wled_host, &config.slack_token, &config.telegram_token, &config.telegram_chat];
        for (i, (e, v)) in fields.iter().zip(values).enumerate() {
            e.update(cx, |input, cx| {
                input.line_height = 22.;
                input.masked = i == SLACK || i == TG_TOKEN;
                input.set_value(v, cx);
            });
            cx.subscribe(e, move |this: &mut Tarn, _, ev: &InputEvent, cx| {
                match ev {
                    InputEvent::Focus => this.set.intg.focus[i] = true,
                    InputEvent::Blur => {
                        this.set.intg.focus[i] = false;
                        this.change_integrations(|_| {}, cx);
                    }
                    InputEvent::Submit => this.change_integrations(|_| {}, cx),
                    _ => {}
                }
                cx.notify();
            })
            .detach();
        }
        Self { fields, focus: [false; 4], watching: false }
    }
}

impl Tarn {
    fn integrations(&self, cx: &Context<Self>) -> Integrations {
        cx.global::<Bridge>().be.as_ref().map(|b| b.integrations()).unwrap_or_default()
    }

    /// Save what is typed together with `change`.
    fn change_integrations(&mut self, change: impl FnOnce(&mut Integrations), cx: &mut Context<Self>) {
        let Some(be) = cx.global::<Bridge>().be.clone() else { return };
        let mut c = be.integrations();
        let text = |i: usize| self.set.intg.fields[i].read(cx).value().trim().to_string();
        c.wled_host = text(WLED);
        c.slack_token = text(SLACK);
        c.telegram_token = text(TG_TOKEN);
        c.telegram_chat = text(TG_CHAT);
        change(&mut c);
        be.set_integrations(c);
        cx.notify();
    }

    fn integration_line(&self, kind: Integration, cx: &Context<Self>) -> Option<(String, bool)> {
        match cx.global::<Bridge>().be.as_ref()?.integration_note(kind)? {
            IntegrationNote::Working(s) if s.is_empty() => Some((tr("Running"), false)),
            IntegrationNote::Working(s) => Some((trf("Running: {what}", &[("what", &s)]), false)),
            IntegrationNote::Failed(e) => Some((trf("Not working: {e}", &[("e", &e)]), true)),
        }
    }

    /// One integration: title and switch, its fields, then how it is doing.
    #[allow(clippy::too_many_arguments)]
    fn integration_row(
        &self,
        kind: Integration,
        id: &'static str,
        label: String,
        meta: String,
        fields: &[usize],
        on: bool,
        set: fn(&mut Integrations, bool),
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> It {
        let toggle = self.tog(id, on, false, move |this, v, cx| this.change_integrations(|c| set(c, v), cx), cx);
        let mut el = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .py(px(14.))
            .child(div().flex().items_center().gap(px(20.)).child(lb(t, None, label.clone(), Some(meta.clone())).flex_1()).child(toggle));
        for &i in fields {
            let ids = ["intg-wled", "intg-slack", "intg-tg-token", "intg-tg-chat"];
            el = el.child(self.scr_input(ids[i], &self.set.intg.fields[i], self.set.intg.focus[i], t, cx));
        }
        if let Some((line, failed)) = self.integration_line(kind, cx) {
            el = el.child(div().text_size(px(12.)).text_color(if failed { t.danger } else { t.text_2 }).child(line));
        } else if on && !fields.is_empty() {
            el = el.child(div().text_size(px(12.)).text_color(t.text_2).child(tr("Fill in the fields above to start")));
        }
        It { text: format!("{label} {meta}"), el, row: true }
    }

    pub(super) fn integration_rows(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<It> {
        let c = self.integrations(cx);
        let mut v = vec![];

        let mut obs = self.integration_row(
            Integration::Overlay,
            "intg-obs",
            tr("Now playing overlay for OBS"),
            tr("A page with the cover, title and artist, for a Browser source on this computer"),
            &[],
            c.overlay,
            |c, v| c.overlay = v,
            t,
            cx,
        );
        if c.overlay {
            obs.el = obs.el.child(
                div().flex().items_center().gap(px(10.)).text_size(px(13.)).text_color(t.text_2).child(OVERLAY_URL).child(
                    self.btn("intg-obs-copy", tr("Copy link"), true, t).on_click(cx.listener(|this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(OVERLAY_URL.to_string()));
                        this.info(tr("Copied"), 1600, cx);
                    })),
                ),
            );
        }
        v.push(obs);

        v.push(self.integration_row(
            Integration::OpenRgb,
            "intg-openrgb",
            tr("Lights on the bass (OpenRGB)"),
            tr("Keyboard and PC lights pulse with the music. Start the SDK server in OpenRGB first"),
            &[],
            c.openrgb,
            |c, v| c.openrgb = v,
            t,
            cx,
        ));
        v.push(self.integration_row(
            Integration::Wled,
            "intg-wled-on",
            tr("Lights on the bass (WLED)"),
            tr("An LED strip on your network pulses with the music"),
            &[WLED],
            c.wled,
            |c, v| c.wled = v,
            t,
            cx,
        ));

        let ha_label = tr("Home Assistant");
        let ha_meta = tr("Shows what's playing and adds play controls, through the phone remote. The copied text holds its secret key");
        let ha_btn = self.btn("intg-ha", tr("Copy config"), true, t).on_click(cx.listener(|this, _, _, cx| {
            let url = this.pop.remote.url.clone().filter(|_| this.pop.remote.running);
            match url.and_then(|u| home_assistant_yaml(&u)) {
                Some(yaml) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(yaml));
                    this.info(tr("Copied. Paste it into configuration.yaml"), 3200, cx);
                }
                None => this.info(tr("Turn on Phone remote first"), 2600, cx),
            }
        }));
        v.push(It {
            text: format!("{ha_label} {ha_meta}"),
            el: self.row(false, lb(t, None, ha_label, Some(ha_meta)), ha_btn),
            row: true,
        });

        v.push(self.integration_row(
            Integration::Slack,
            "intg-slack-on",
            tr("Slack status"),
            tr("While music plays, your status becomes the song. Needs a user token with users.profile:write"),
            &[SLACK],
            c.slack,
            |c, v| c.slack = v,
            t,
            cx,
        ));
        v.push(self.integration_row(
            Integration::Telegram,
            "intg-tg-on",
            tr("Telegram now playing"),
            tr("Keeps one message with the current song in a chat where your bot can post"),
            &[TG_TOKEN, TG_CHAT],
            c.telegram,
            |c, v| c.telegram = v,
            t,
            cx,
        ));

        let any = c.overlay || c.openrgb || c.wled || c.slack || c.telegram;
        if any && !self.set.intg.watching {
            self.set.intg.watching = true;
            self.watch_integrations(cx);
        }
        v
    }

    /// Their state changes on its own, so repaint while the page is open.
    fn watch_integrations(&mut self, cx: &mut Context<Self>) {
        self.after(1000, cx, |this, cx| {
            if this.view == View::Settings {
                cx.notify();
                this.watch_integrations(cx);
            } else {
                this.set.intg.watching = false;
            }
        });
    }
}
