//! The Settings window: everything that applies to Justice rather than to one project, in
//! one place. A list of pages on the left (Audio, MIDI, Look, Editing, Files & backups,
//! Plug-ins, Keys, Language) and the chosen page on the right, its rows named on the left
//! and set on the right.

use crate::app::Workspace;
use crate::audio_sheet::note;
use crate::palette::{self, Dismiss};
use crate::theme::{self, Theme};
use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, MouseButton, SharedString, Window, div,
    prelude::*, px,
};
use justice_i18n::{tr, tr_plural};

/// A page of the Settings window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingsPage {
    Audio,
    Midi,
    Look,
    Editing,
    Files,
    PlugIns,
    Keys,
    Language,
}

impl SettingsPage {
    /// The pages in the order they are listed.
    pub(crate) const ALL: [Self; 8] = [
        Self::Audio,
        Self::Midi,
        Self::Look,
        Self::Editing,
        Self::Files,
        Self::PlugIns,
        Self::Keys,
        Self::Language,
    ];

    /// The page's name in the list.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Audio => tr("Audio"),
            Self::Midi => tr("MIDI"),
            Self::Look => tr("Look"),
            Self::Editing => tr("Editing"),
            Self::Files => tr("Files & backups"),
            Self::PlugIns => tr("Plug-ins"),
            Self::Keys => tr("Keys"),
            Self::Language => tr("Language"),
        }
    }

    /// The scroll area's id: each page starts at its top.
    fn scroll_id(self) -> &'static str {
        match self {
            Self::Audio => "settings-audio",
            Self::Midi => "settings-midi",
            Self::Look => "settings-look",
            Self::Editing => "settings-editing",
            Self::Files => "settings-files",
            Self::PlugIns => "settings-plugins",
            Self::Keys => "settings-keys",
            Self::Language => "settings-language",
        }
    }
}

/// Width of the page list.
const NAV_WIDTH: f32 = 180.0;

impl Workspace {
    /// Opens the Settings window on `page`, or shows `page` when it is open.
    pub(crate) fn open_settings(
        &mut self,
        page: SettingsPage,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.settings_page.is_none() {
            (self.languages, self.language_problems) = crate::languages::available();
            self.palette = None;
            self.export_open = false;
            self.start_audio_sheet(cx);
            // The pages' own state: their keys and guards still ask for these.
            self.preferences_open = true;
            self.plugin_manager_open = true;
        }
        self.show_settings_page(page, cx);
        window.focus(&self.palette_focus);
        cx.notify();
    }

    fn show_settings_page(&mut self, page: SettingsPage, cx: &mut Context<'_, Self>) {
        if self.settings_page != Some(page) {
            // A template being typed is kept; an open language list is not.
            self.close_language_list(cx);
            self.finish_text(true, cx);
            self.settings_page = Some(page);
        }
        cx.notify();
    }

    /// Closes the Settings window, leaving the focus where it was.
    pub(crate) fn end_settings(&mut self, cx: &mut Context<'_, Self>) {
        if self.settings_page.take().is_none() {
            return;
        }
        self.close_language_list(cx);
        self.finish_text(true, cx);
        self.audio_sheet = None;
        self.preferences_open = false;
        self.plugin_manager_open = false;
        cx.notify();
    }

    /// Closes the Settings window and gives the focus back to the workspace.
    pub(crate) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.end_settings(cx);
        window.focus(&self.focus);
    }

    /// The Settings window, when open.
    pub(crate) fn settings_view(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Option<Div> {
        let page = self.settings_page?;
        let (body, footer) = match page {
            SettingsPage::Audio => match self.audio_page(t, cx) {
                Some((body, footer)) => (body, Some(footer)),
                None => (div(), None),
            },
            SettingsPage::PlugIns => {
                let (body, footer) = self.plugins_page(t, cx);
                (body, Some(footer))
            }
            SettingsPage::Midi => (self.midi_page(t, cx), None),
            SettingsPage::Keys => (self.keys_page(t), None),
            other => (self.preferences_page(other, t, cx), None),
        };

        let nav = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(NAV_WIDTH))
            .gap(px(2.0))
            .p(px(8.0))
            .border_r_1()
            .border_color(t.border)
            .children(SettingsPage::ALL.into_iter().map(|item| {
                let selected = item == page;
                div()
                    .id(SharedString::from(format!("settings-page-{item:?}")))
                    .flex()
                    .items_center()
                    .h(px(30.0))
                    .pl(px(12.0))
                    .rounded(theme::RADIUS_SMALL)
                    .border_l_2()
                    .border_color(if selected { t.accent } else { t.elevated })
                    .bg(if selected { t.control } else { t.elevated })
                    .text_size(crate::theme::FONT_TEXT)
                    .text_color(if selected { t.text } else { t.text_muted })
                    .cursor_pointer()
                    .when(!selected, |row| {
                        row.hover(|style| style.bg(t.panel)).on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| this.show_settings_page(item, cx),
                        ))
                    })
                    .child(item.label())
            }));

        let page_column = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .child(crate::widgets::scroller(page.scroll_id(), body))
            .children(footer);

        let panel = div()
            .id("settings")
            .key_context(palette::CONTEXT)
            .track_focus(&self.palette_focus)
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                if this.language_list_open {
                    this.close_language_list(cx);
                } else {
                    this.close_settings(window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.close_language_list(cx);
                }),
            )
            .flex()
            .flex_col()
            .w(px(880.0))
            .h(px(640.0))
            .min_h(px(0.0))
            .mt(px(56.0))
            .rounded(theme::RADIUS_LARGE)
            .overflow_hidden()
            .bg(t.elevated)
            .border_1()
            .border_color(t.border)
            .shadow(vec![gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.45),
                offset: gpui::point(px(0.0), px(12.0)),
                blur_radius: px(32.0),
                spread_radius: px(0.0),
            }])
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(48.0))
                    .px(px(16.0))
                    .border_b_1()
                    .border_color(t.border)
                    .child(
                        div()
                            .flex_1()
                            .text_size(crate::theme::FONT_LARGE)
                            .text_color(t.text)
                            .child(tr("Settings")),
                    )
                    .child(palette::keycap(t, "Esc"))
                    .child(
                        palette::close_button(t, "settings-close").on_click(cx.listener(
                            |this, _: &ClickEvent, window, cx| this.close_settings(window, cx),
                        )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(nav)
                    .child(page_column),
            );

        Some(
            div()
                .absolute()
                .inset_0()
                // Nothing behind it takes clicks or scrolls.
                .occlude()
                .flex()
                // A column: the window shrinks with a small Justice window.
                .flex_col()
                .items_center()
                .pb(px(16.0))
                .bg(gpui::Rgba {
                    a: 0.45,
                    ..t.canvas
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_settings(window, cx)),
                )
                .child(panel),
        )
    }

    /// The MIDI page: the keyboards and controllers connected, the computer keyboard, and
    /// MIDI Learn.
    fn midi_page(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Div {
        let mut body = div()
            .flex()
            .flex_col()
            .pb(px(14.0))
            .child(palette::group_heading(t, tr("Inputs")));
        if let Some(trouble) = &self.midi.trouble {
            body = body.child(note(t, trouble.clone()).text_color(t.record));
        } else if self.midi.sources.is_empty() {
            body = body.child(note(
                t,
                tr(
                    "No MIDI keyboard or controller is connected. Plug one in: it is listed here \
                    and plays at once.",
                )
                .to_owned(),
            ));
        }
        for source in &self.midi.sources {
            body = body.child(setting_row(
                t,
                source.clone(),
                tr("Connected · plays the selected track").to_owned(),
                None,
            ));
        }
        let keys_on = self.keys.enabled;
        body = body.child(setting_row(
            t,
            tr("Computer keyboard").to_owned(),
            tr("Letters play notes on the selected track · Ctrl+M turns it on or off").to_owned(),
            Some(
                crate::plugin_manager::toggle(t, "settings-computer-keys", keys_on)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.toggle_computer_keys(cx);
                    }))
                    .into_any_element(),
            ),
        ));
        let learned = self.project.midi_map.len();
        body.child(palette::group_heading(t, tr("MIDI Learn")))
            .child(setting_row(
                t,
                tr_plural!("{n} control learned", "{n} controls learned", learned),
                tr(
                    "Right-click a knob, fader or selector and choose Learn MIDI, then move a \
                    control on the keyboard. Kept with the project.",
                )
                .to_owned(),
                None,
            ))
    }

    /// The Keys page: every shortcut, by section. They are fixed for now.
    fn keys_page(&self, t: &Theme) -> Div {
        let mut body = div().flex().flex_col().pb(px(14.0)).child(note(
            t,
            tr(
                "Shortcuts can't be changed yet. The command palette lists them too, and runs \
                them.",
            )
            .to_owned(),
        ));
        let mut group = "";
        for entry in self.shortcut_entries() {
            if entry.group != group {
                group = entry.group;
                body = body.child(palette::group_heading(t, tr(group)));
            }
            let keys =
                entry.shortcut.map(|shortcut| {
                    div().flex().flex_wrap().gap(px(3.0)).children(
                        palette::split_keys(shortcut).map(|key| palette::keycap(t, tr(key))),
                    )
                });
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .min_h(px(28.0))
                    .px(px(16.0))
                    .child(div().w(px(170.0)).flex_none().children(keys))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(crate::theme::FONT_TEXT)
                            .text_color(t.text)
                            .child(entry.label),
                    ),
            );
        }
        body
    }
}

/// One setting: its name and what it does on the left, its control on the right.
fn setting_row(t: &Theme, name: String, detail: String, control: Option<AnyElement>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .min_h(px(44.0))
        .py(px(4.0))
        .px(px(16.0))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .child(
                    div()
                        .text_size(crate::theme::FONT_TEXT)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text)
                        .child(name),
                )
                .child(
                    div()
                        .text_size(crate::theme::FONT_SMALL)
                        .text_color(t.text_muted)
                        .child(detail),
                ),
        )
        .children(control)
}
