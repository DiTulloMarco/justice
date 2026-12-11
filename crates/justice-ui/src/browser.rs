//! The browser: what can be added to the project.
//!
//! A search field and filter chips (All, Plug-ins, Samples) on top, then the matching items
//! by category. It lists plug-ins, not their presets: presets are chosen on the device
//! itself, in its header. Effect categories appear when effects exist (M6).

use crate::{
    arrangement::BoundsCell,
    drag::{Dragged, PluginKind},
    region::{Props, WorkspaceHandle},
    samples::SampleFile,
    theme::{self, Theme},
};
use gpui::{
    AnyElement, App, ClickEvent, Div, FontWeight, MouseButton, SharedString, Stateful, Window,
    canvas, div, prelude::*, px,
};
use std::sync::Arc;

/// Which kinds of items the browser lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum BrowserFilter {
    #[default]
    All,
    Plugins,
    Samples,
}

impl BrowserFilter {
    const ALL: [Self; 3] = [Self::All, Self::Plugins, Self::Samples];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Plugins => "Plug-ins",
            Self::Samples => "Samples",
        }
    }

    fn shows_plugins(self) -> bool {
        matches!(self, Self::All | Self::Plugins)
    }

    fn shows_samples(self) -> bool {
        matches!(self, Self::All | Self::Samples)
    }
}

/// A plug-in the browser offers.
struct Plugin {
    name: &'static str,
    kind: &'static str,
    plugin: PluginKind,
}

/// Built-in instruments. Installed plug-ins (CLAP, VST3, VST2) are listed after them.
const PLUGINS: [Plugin; 3] = [
    Plugin {
        name: "Subtractive",
        kind: "synth",
        plugin: PluginKind::Subtractive,
    },
    Plugin {
        name: "Piano",
        kind: "piano",
        plugin: PluginKind::Piano,
    },
    Plugin {
        name: "Drums",
        kind: "drum machine",
        plugin: PluginKind::Drums,
    },
];

/// Built-in effects.
const EFFECTS: [Plugin; 4] = {
    use crate::effects::EffectType;
    [
        Plugin {
            name: "EQ",
            kind: "equaliser",
            plugin: PluginKind::Effect(EffectType::Eq),
        },
        Plugin {
            name: "Compressor",
            kind: "dynamics",
            plugin: PluginKind::Effect(EffectType::Compressor),
        },
        Plugin {
            name: "Delay",
            kind: "echo",
            plugin: PluginKind::Effect(EffectType::Delay),
        },
        Plugin {
            name: "Reverb",
            kind: "space",
            plugin: PluginKind::Effect(EffectType::Reverb),
        },
    ]
};

/// Props of the browser region.
#[derive(Clone, PartialEq)]
pub(crate) struct BrowserProps {
    /// The track a plug-in loads onto, if one is selected.
    pub target: Option<SharedString>,
    pub filter: BrowserFilter,
    pub query: SharedString,
    /// The search field is being typed in.
    pub searching: bool,
    pub samples: Arc<Vec<SampleFile>>,
    /// Installed plugins (CLAP, VST3, VST2).
    pub hosted: Arc<Vec<justice_plugins::PluginInfo>>,
    /// Where the search field is painted, while it is edited.
    pub field_bounds: BoundsCell,
}

impl Props for BrowserProps {
    fn render(&self, t: &Theme, ws: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        let query = self.query.to_lowercase();
        let matches = |text: &str| query.is_empty() || text.to_lowercase().contains(&query);
        let plugins: Vec<(usize, &Plugin)> = if self.filter.shows_plugins() {
            PLUGINS
                .iter()
                .enumerate()
                .filter(|(_, plugin)| matches(plugin.name) || matches(plugin.kind))
                .collect()
        } else {
            Vec::new()
        };
        let effects: Vec<(usize, &Plugin)> = if self.filter.shows_plugins() {
            EFFECTS
                .iter()
                .enumerate()
                .filter(|(_, plugin)| matches(plugin.name) || matches(plugin.kind))
                .collect()
        } else {
            Vec::new()
        };
        let hosted: Vec<(usize, &justice_plugins::PluginInfo)> = if self.filter.shows_plugins() {
            self.hosted
                .iter()
                .enumerate()
                .filter(|(_, info)| {
                    matches(&info.name)
                        || matches(&info.vendor)
                        || info.features.iter().any(|feature| matches(feature))
                })
                .collect()
        } else {
            Vec::new()
        };
        let samples: Vec<&SampleFile> = if self.filter.shows_samples() {
            self.samples
                .iter()
                .filter(|sample| matches(&sample.name))
                .collect()
        } else {
            Vec::new()
        };
        let nothing =
            plugins.is_empty() && effects.is_empty() && hosted.is_empty() && samples.is_empty();

        let mut list = div()
            .id("browser-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .pb(px(8.0));
        if !plugins.is_empty() {
            let hint = match &self.target {
                Some(track) => {
                    format!("Click: load on {track}.  +: on a new track.  Or drag onto a track.")
                }
                None => "Click to add a track playing it, or drag onto a track.".to_owned(),
            };
            list = list
                .child(category(t, "Instruments"))
                .children(plugins.into_iter().map(|(index, plugin)| {
                    let kind = plugin.plugin;
                    let theme = t.clone();
                    item(t, plugin.name, plugin.kind)
                        .id(("plugin", index))
                        .on_drag(Dragged::Plugin(kind), move |dragged, _, _, cx| {
                            crate::drag::ghost(dragged, &theme, cx)
                        })
                        .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                            match this.selected_track {
                                Some(track) => this.load_plugin_on(kind, track, cx),
                                None => this.add_plugin_track(kind, cx),
                            }
                        }))
                        .child(add_button(t, ws, index, kind))
                }))
                .child(note(t, hint));
        }
        if !effects.is_empty() {
            let hint = match &self.target {
                Some(track) => format!("Click: add to {track}'s devices.  Or drag onto a track."),
                None => "Select a track, then click to add it; or drag onto a track.".to_owned(),
            };
            list = list
                .child(category(t, "Effects"))
                .children(effects.into_iter().map(|(index, plugin)| {
                    let kind = plugin.plugin;
                    let theme = t.clone();
                    item(t, plugin.name, plugin.kind)
                        .id(("effect", index))
                        .on_drag(Dragged::Plugin(kind), move |dragged, _, _, cx| {
                            crate::drag::ghost(dragged, &theme, cx)
                        })
                        .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                            this.add_plugin_track(kind, cx);
                        }))
                }))
                .child(note(t, hint));
        }
        if self.filter.shows_plugins() && (!hosted.is_empty() || query.is_empty()) {
            list = list.child(category(t, "Installed plug-ins"));
            if self.hosted.is_empty() {
                list = list.child(note(
                    t,
                    "None found. Justice looks for CLAP, VST3 and VST2 plug-ins in ~/.clap, \
                     ~/.vst3, ~/.vst and /usr/lib/{clap,vst3,vst}.",
                ));
            }
            list = list.children(hosted.into_iter().map(|(index, info)| {
                let theme = t.clone();
                let detail = format!(
                    "{} · {}",
                    match info.kind {
                        justice_plugins::PluginKind::Instrument => "instrument",
                        justice_plugins::PluginKind::Effect => "effect",
                    },
                    info.format.label()
                );
                let loaded = info.clone();
                item(t, info.name.clone(), detail)
                    .id(("clap", index))
                    .on_drag(Dragged::Hosted(info.clone()), move |dragged, _, _, cx| {
                        crate::drag::ghost(dragged, &theme, cx)
                    })
                    .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                        this.load_hosted(&loaded, this.selected_track, cx);
                    }))
            }));
            list = list.child(
                div()
                    .id("clap-rescan")
                    .mx(px(10.0))
                    .mt(px(2.0))
                    .text_size(px(11.0))
                    .text_color(t.accent)
                    .cursor_pointer()
                    .child("Scan for plug-ins again")
                    .on_click(ws.listener(|this, _: &ClickEvent, _, cx| {
                        this.rescan_plugins(cx);
                        this.notify_user("Scanning for plug-ins…", cx);
                    })),
            );
        }
        if self.filter.shows_samples() && (!samples.is_empty() || query.is_empty()) {
            list = list.child(category(t, "Samples"));
            if self.samples.is_empty() {
                let folder = crate::samples::folder()
                    .map(|dir| dir.display().to_string())
                    .unwrap_or_else(|| "the sample folder".to_owned());
                list = list.child(note(
                    t,
                    format!("No samples yet: put WAV or FLAC files in {folder}."),
                ));
            } else {
                list = list.children(samples.into_iter().enumerate().map(|(index, sample)| {
                    let theme = t.clone();
                    item(t, sample.name.clone(), sample.kind.clone())
                        .id(("sample", index))
                        .on_drag(Dragged::Sample(sample.clone()), move |dragged, _, _, cx| {
                            crate::drag::ghost(dragged, &theme, cx)
                        })
                        .on_click(ws.listener(|this, _: &ClickEvent, _, cx| {
                            this.notify_user(
                                "Drag a sample onto a drum pad to play it there, onto a drum \
                                 track to add a pad, or below the tracks for a new drum track.",
                                cx,
                            );
                        }))
                }));
                list = list.child(note(
                    t,
                    "Drag onto the timeline for an audio clip, onto the track list for a \
                     sampler, or onto a drum pad.",
                ));
            }
        }
        if nothing && !query.is_empty() {
            list = list.child(note(t, format!("Nothing matches “{}”.", self.query)));
        }

        div()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .child(search_field(
                t,
                ws,
                &self.query,
                self.searching,
                &self.field_bounds,
            ))
            .child(
                div()
                    .flex()
                    .gap(px(4.0))
                    .px(px(8.0))
                    .pb(px(6.0))
                    .border_b_1()
                    .border_color(t.border)
                    .children(BrowserFilter::ALL.into_iter().map(|filter| {
                        chip(t, filter.label(), filter == self.filter)
                            .id(filter.label())
                            .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                                this.browser_filter = filter;
                                // Files may have been added since: look again.
                                this.samples = Arc::new(crate::samples::scan());
                                cx.notify();
                            }))
                    })),
            )
            .child(list)
            .into_any_element()
    }
}

/// The search field: a click starts typing; while typing it shows a caret.
fn search_field(
    t: &Theme,
    ws: &WorkspaceHandle,
    query: &SharedString,
    focused: bool,
    bounds: &BoundsCell,
) -> Stateful<Div> {
    let cell = bounds.0.clone();
    let empty = query.is_empty();
    div()
        .id("browser-search")
        .relative()
        .flex()
        .items_center()
        .gap(px(6.0))
        .m(px(8.0))
        .h(px(26.0))
        .px(px(8.0))
        .rounded(theme::RADIUS)
        .bg(t.canvas)
        .border_1()
        .border_color(if focused { t.accent } else { t.border })
        .cursor(gpui::CursorStyle::IBeam)
        .text_size(px(12.0))
        .child(crate::icons::icon(
            crate::icons::Icon::Search,
            12.0,
            t.text_muted,
        ))
        .child(
            div()
                .flex()
                .items_center()
                .flex_1()
                .overflow_hidden()
                .whitespace_nowrap()
                .when(!empty, |row| row.text_color(t.text).child(query.clone()))
                .when(focused, |row| {
                    row.child(div().w(px(1.0)).h(px(14.0)).ml(px(1.0)).bg(t.accent))
                })
                .when(empty && !focused, |row| {
                    row.text_color(t.text_disabled).child("Search")
                }),
        )
        .when(focused, |field| {
            // Reports where the field is, so a click outside it ends the edit.
            field.child(
                canvas(move |b, _, _| cell.set(Some(b)), |_, (), _, _| {})
                    .absolute()
                    .inset_0(),
            )
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(ws.listener(|this, _: &ClickEvent, _, cx| this.edit_search(cx)))
}

fn chip(t: &Theme, label: &'static str, active: bool) -> Div {
    let hover = t.control;
    div()
        .px(px(8.0))
        .h(px(20.0))
        .flex()
        .items_center()
        .rounded(px(10.0))
        .text_size(px(11.0))
        .cursor_pointer()
        .when(active, |chip| chip.bg(t.accent).text_color(t.on_accent))
        .when(!active, |chip| {
            chip.text_color(t.text_muted)
                .hover(move |style| style.bg(hover))
        })
        .child(label)
}

/// The "+" at an item's right: adds a track playing it. Shown on hover of the row.
fn add_button(t: &Theme, ws: &WorkspaceHandle, index: usize, kind: PluginKind) -> impl IntoElement {
    let hover = t.border;
    div()
        .id(("add-plugin", index))
        .flex()
        .items_center()
        .justify_center()
        .size(px(18.0))
        .ml(px(6.0))
        .rounded(theme::RADIUS_SMALL)
        .invisible()
        .group_hover("browser-item", |style| style.visible())
        .hover(move |style| style.bg(hover))
        .child(crate::icons::icon(
            crate::icons::Icon::Plus,
            12.0,
            t.text_muted,
        ))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.add_plugin_track(kind, cx);
        }))
}

fn category(t: &Theme, label: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .h(px(24.0))
        .mt(px(6.0))
        .px(theme::PADDING)
        .text_size(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.text_muted)
        .child(label)
}

fn note(t: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .px(theme::PADDING)
        .pt(px(6.0))
        .text_size(px(10.0))
        .text_color(t.text_disabled)
        .child(text.into())
}

fn item(t: &Theme, label: impl Into<SharedString>, badge: impl Into<SharedString>) -> Div {
    let hover = t.control;
    div()
        .group("browser-item")
        .flex()
        .items_center()
        .h(px(24.0))
        .mx(px(4.0))
        .px(px(6.0))
        .rounded(theme::RADIUS_SMALL)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .text_size(px(12.0))
        .text_color(t.text)
        .child(
            div()
                .flex_1()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(label.into()),
        )
        .child(
            div()
                .flex_none()
                .ml(px(6.0))
                .text_size(px(10.0))
                .text_color(t.text_muted)
                .child(badge.into()),
        )
}
