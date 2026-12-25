//! The plug-in manager: every plug-in found, with its maker, format, version, library and
//! status, and where the open project uses it. Plug-ins and whole formats can be turned
//! off, one format preferred when a plug-in is installed in several, a plug-in that crashed
//! blocked (never loaded or scanned), folders added to the scan, and one plug-in or all
//! scanned again. The settings live in `plugins.json` (`justice_plugins::manager`).

use crate::app::Workspace;
use crate::palette;
use crate::theme::{self, Theme};
use gpui::{
    ClickEvent, Context, Div, FontWeight, MouseButton, PathPromptOptions, SharedString, div,
    prelude::*, px,
};
use justice_i18n::{tr, tr_format, tr_plural};
use justice_plugins::manager::{PluginSettings, Status};
use justice_plugins::{PluginFormat, PluginInfo, PluginKind};
use std::path::PathBuf;
use std::sync::Arc;

const FORMATS: [PluginFormat; 3] = [PluginFormat::Vst3, PluginFormat::Clap, PluginFormat::Vst2];

impl Workspace {
    pub(crate) fn open_plugin_manager(&mut self, cx: &mut Context<'_, Self>) {
        self.palette = None;
        self.plugin_manager_open = true;
        cx.notify();
    }

    pub(crate) fn close_plugin_manager(&mut self, cx: &mut Context<'_, Self>) {
        self.plugin_manager_open = false;
        cx.notify();
    }

    /// Changes the plug-in manager's settings: saved, and the browser and the project's
    /// devices follow at once (a plug-in turned off stops, one let back starts).
    fn change_plugin_settings(
        &mut self,
        cx: &mut Context<'_, Self>,
        change: impl FnOnce(&mut PluginSettings, &[PluginInfo]),
    ) {
        let catalog = Arc::clone(&self.hosted.catalog);
        change(&mut self.hosted.settings, &catalog);
        if let Some(path) = crate::hosted::plugin_settings_path()
            && let Err(error) = self.hosted.settings.save(&path)
        {
            self.notify_user(
                tr_format!("Plug-in settings not saved: {error}", error = error),
                cx,
            );
        }
        self.hosted.listed = Arc::new(self.hosted.settings.listed(&catalog));
        self.hosted.host.set_settings(self.hosted.settings.clone());
        if self.sync_plugins() {
            let position = self.transport.position(self.ticks_per_second());
            self.transport.project_changed(&self.project, position);
        }
        self.hosted.invalidate();
        cx.notify();
    }

    fn toggle_plugin(&mut self, id: String, cx: &mut Context<'_, Self>) {
        self.change_plugin_settings(cx, |settings, _| {
            if !settings.disabled.remove(&id) {
                settings.disabled.insert(id);
            }
        });
    }

    fn toggle_format(&mut self, format: PluginFormat, cx: &mut Context<'_, Self>) {
        self.change_plugin_settings(cx, |settings, _| {
            if !settings.disabled_formats.remove(&format) {
                settings.disabled_formats.insert(format);
            }
        });
    }

    /// Puts `format` first: a plug-in installed in it and others is listed in it.
    fn prefer_format(&mut self, format: PluginFormat, cx: &mut Context<'_, Self>) {
        self.change_plugin_settings(cx, |settings, _| {
            settings.prefer.retain(|other| *other != format);
            settings.prefer.insert(0, format);
            for other in FORMATS {
                if !settings.prefer.contains(&other) {
                    settings.prefer.push(other);
                }
            }
        });
    }

    /// Blocks the plug-in with this id (after it crashed): its library is never loaded or
    /// scanned again, and its devices stay silent, keeping their settings.
    pub(crate) fn block_plugin(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        let Some(info) = self
            .hosted
            .catalog
            .iter()
            .find(|info| info.id == id)
            .cloned()
        else {
            return;
        };
        self.change_plugin_settings(cx, |settings, catalog| settings.block(&info, catalog));
        self.notify_user(
            tr_format!(
                "{plugin} ({format}) is blocked: it will not load or be scanned again. Its other \
                 formats stay. Unblock it in the plug-in manager (Settings → Plug-ins…).",
                plugin = info.name,
                format = info.format.label()
            ),
            cx,
        );
    }

    /// Blocks a library that crashed during the scan.
    fn block_crashed_library(
        &mut self,
        format: PluginFormat,
        path: PathBuf,
        cx: &mut Context<'_, Self>,
    ) {
        self.hosted
            .scan_crashed
            .retain(|(_, crashed)| *crashed != path);
        self.change_plugin_settings(cx, |settings, _| settings.block_library(&path, format));
    }

    fn unblock_plugin(&mut self, path: PathBuf, cx: &mut Context<'_, Self>) {
        self.change_plugin_settings(cx, |settings, _| settings.unblock(&path));
        // Not scanned while it was blocked: find what it holds again.
        self.scan_plugins(Some(path), cx);
    }

    fn add_plugin_folder(&mut self, format: PluginFormat, cx: &mut Context<'_, Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(tr("Add").into()),
        });
        cx.spawn(async move |this, cx| {
            let result = picked.await;
            this.update(cx, |this, cx| match result {
                Ok(Ok(Some(folders))) => {
                    this.change_plugin_settings(cx, |settings, _| {
                        let list = settings.folders.of_mut(format);
                        for folder in folders {
                            if !list.contains(&folder) {
                                list.push(folder);
                            }
                        }
                    });
                    this.rescan_plugins(cx);
                }
                Ok(Ok(None)) | Err(_) => {}
                Ok(Err(error)) => {
                    this.notify_user(
                        tr_format!("The folder picker did not open ({error}).", error = error),
                        cx,
                    );
                }
            })
            .ok();
        })
        .detach();
    }

    fn remove_plugin_folder(
        &mut self,
        format: PluginFormat,
        index: usize,
        cx: &mut Context<'_, Self>,
    ) {
        self.change_plugin_settings(cx, |settings, _| {
            let list = settings.folders.of_mut(format);
            if index < list.len() {
                list.remove(index);
            }
        });
        self.rescan_plugins(cx);
    }

    /// Where the open project uses a plug-in: its tracks, "Lead (instrument)".
    fn plugin_uses(&self, info: &PluginInfo) -> Vec<String> {
        justice_project::repair::plugins(&self.project)
            .into_iter()
            .filter(|used| used.name == info.name && used.format == info.format.label())
            .map(|used| match used.effect {
                None => tr_format!("{track} (instrument)", track = used.track),
                Some(index) => tr_format!(
                    "{track} (effect {number})",
                    track = used.track,
                    number = index + 1
                ),
            })
            .collect()
    }

    /// The plug-in manager sheet, when open.
    pub(crate) fn plugin_manager_view(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Option<Div> {
        if !self.plugin_manager_open {
            return None;
        }
        let settings = &self.hosted.settings;
        let catalog = &self.hosted.catalog;

        // Formats: on or off, and which comes first.
        let formats = FORMATS.into_iter().map(|format| {
            let count = catalog.iter().filter(|info| info.format == format).count();
            let on = !settings.disabled_formats.contains(&format);
            let first = settings.prefer.first() == Some(&format);
            row(t)
                .child(
                    div()
                        .w(px(64.0))
                        .text_size(crate::theme::FONT_TEXT)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text)
                        .child(format.label()),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(crate::theme::FONT_TEXT)
                        .text_color(t.text_muted)
                        .child(if first {
                            tr_plural!("{n} plug-in · preferred", "{n} plug-ins · preferred", count)
                        } else {
                            tr_plural!("{n} plug-in", "{n} plug-ins", count)
                        }),
                )
                .when(!first, |row| {
                    row.child(
                        button(t, ("plugins-prefer", format as usize), tr("Prefer")).on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.prefer_format(format, cx);
                            }),
                        ),
                    )
                })
                .child(toggle(t, ("plugins-format", format as usize), on).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_format(format, cx)),
                ))
                .into_any_element()
        });

        // Extra folders, per format.
        let standard = justice_plugins::default_paths();
        let folders = FORMATS.into_iter().map(|format| {
            let extra = settings.folders.of(format);
            let standard: Vec<String> = standard
                .iter()
                .filter(|(of, _)| *of == format)
                .map(|(_, path)| path.display().to_string())
                .collect();
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    row(t)
                        .child(
                            div()
                                .w(px(64.0))
                                .text_size(crate::theme::FONT_TEXT)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text)
                                .child(format.label()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .h(px(15.0))
                                .text_size(crate::theme::FONT_SMALL)
                                .text_color(t.text_muted)
                                .child(crate::widgets::line(tr_format!(
                                    "Also: {folders}",
                                    folders = standard.join(", ")
                                ))),
                        )
                        .child(
                            button(
                                t,
                                ("plugins-add-folder", format as usize),
                                tr("Add folder…"),
                            )
                            .on_click(cx.listener(
                                move |this, _: &ClickEvent, _, cx| {
                                    this.add_plugin_folder(format, cx);
                                },
                            )),
                        ),
                )
                .children(extra.iter().enumerate().map(|(index, folder)| {
                    row(t)
                        .pl(px(80.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .h(px(15.0))
                                .text_size(crate::theme::FONT_TEXT)
                                .font_family(theme::mono_font())
                                .text_color(t.text)
                                .child(crate::widgets::line(folder.display().to_string())),
                        )
                        .child(
                            button(
                                t,
                                ("plugins-remove-folder", format as usize * 1000 + index),
                                tr("Remove"),
                            )
                            .on_click(cx.listener(
                                move |this, _: &ClickEvent, _, cx| {
                                    this.remove_plugin_folder(format, index, cx);
                                },
                            )),
                        )
                }))
                .into_any_element()
        });

        // Every plug-in, instruments first, then the blocked ones (no longer scanned).
        // A blocked one is listed once, at the bottom with Unblock.
        let mut sorted: Vec<&PluginInfo> = catalog
            .iter()
            .filter(|info| !settings.is_blocked(&info.id))
            .collect();
        sorted.sort_by_key(|info| {
            (
                info.kind != PluginKind::Instrument,
                info.name.to_lowercase(),
            )
        });
        let plugins =
            sorted.into_iter().enumerate().map(|(index, info)| {
                let status = settings.status(info, catalog);
                let uses = self.plugin_uses(info);
                let id = info.id.clone();
                let path = info.path.clone();
                let detail = [info.vendor.as_str(), info.version.as_str()]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                plugin_row(t, info, status, detail, &uses)
                    .child(button(t, ("plugins-rescan", index), tr("Rescan")).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.scan_plugins(Some(path.clone()), cx);
                        }),
                    ))
                    .child(
                        toggle(
                            t,
                            ("plugins-toggle", index),
                            !settings.disabled.contains(&info.id),
                        )
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                this.toggle_plugin(id.clone(), cx);
                            },
                        )),
                    )
                    .into_any_element()
            });
        let blocked = settings.blocked.iter().enumerate().map(|(index, blocked)| {
            let path = blocked.path.clone();
            row(t)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            div()
                                .text_size(crate::theme::FONT_TEXT)
                                .text_color(t.text)
                                .child(format!("{} · {}", blocked.name, blocked.format.label())),
                        )
                        .child(
                            div()
                                .flex()
                                .h(px(15.0))
                                .text_size(crate::theme::FONT_SMALL)
                                .font_family(theme::mono_font())
                                .text_color(t.text_muted)
                                .child(crate::widgets::line(blocked.path.display().to_string())),
                        ),
                )
                .child(status_tag(t, Status::Blocked))
                .child(
                    button(t, ("plugins-unblock", index), tr("Unblock")).on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            this.unblock_plugin(path.clone(), cx);
                        },
                    )),
                )
                .into_any_element()
        });
        let empty = catalog.is_empty() && settings.blocked.is_empty();
        let crashed = self
            .hosted
            .scan_crashed
            .iter()
            .enumerate()
            .map(|(index, (format, path))| {
                let (format, block_path) = (*format, path.clone());
                row(t)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .h(px(15.0))
                            .text_size(crate::theme::FONT_TEXT)
                            .font_family(theme::mono_font())
                            .text_color(t.text)
                            .child(crate::widgets::line(path.display().to_string())),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(crate::theme::FONT_SMALL)
                            .text_color(t.record)
                            .child(tr("Crashed the scan")),
                    )
                    .child(
                        button(t, ("plugins-block-crashed", index), tr("Block")).on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.block_crashed_library(format, block_path.clone(), cx);
                            }),
                        ),
                    )
                    .into_any_element()
            });
        let failed = self.hosted.failed.iter().map(|(path, why)| {
            let name = path.file_name().unwrap_or(path.as_os_str());
            row(t)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            div()
                                .flex()
                                .h(px(15.0))
                                .text_size(crate::theme::FONT_TEXT)
                                .text_color(t.text)
                                .child(crate::widgets::line(name.to_string_lossy().into_owned())),
                        )
                        .child(
                            div()
                                .flex()
                                .h(px(15.0))
                                .text_size(crate::theme::FONT_SMALL)
                                .text_color(t.text_muted)
                                .child(crate::widgets::line(
                                    justice_i18n::tr_stored(why).to_owned(),
                                )),
                        ),
                )
                .into_any_element()
        });
        let has_failed = !self.hosted.failed.is_empty();
        let has_crashed = !self.hosted.scan_crashed.is_empty();

        let body = div()
            .flex()
            .flex_col()
            .pb(px(14.0))
            .when(has_crashed, |body| {
                body.child(palette::group_heading(t, tr("Crashed while scanning")))
                    .children(crashed)
            })
            .child(palette::group_heading(t, tr("Formats")))
            .children(formats)
            .child(crate::audio_sheet::note(
                t,
                tr(
                    "A plug-in installed in several formats is listed once, in the preferred one. \
                 A format turned off is neither listed nor loaded.",
                )
                .to_owned(),
            ))
            .child(palette::group_heading(t, tr("Folders")))
            .children(folders)
            .child(palette::group_heading(t, tr("Plug-ins")))
            .when(empty, |body| {
                body.child(crate::audio_sheet::note(
                    t,
                    tr("No plug-ins found yet. Rescan, or add the folder they are installed in.")
                        .to_owned(),
                ))
            })
            .children(plugins)
            .children(blocked)
            .when(has_failed, |body| {
                body.child(palette::group_heading(t, tr("Couldn't be loaded")))
                    .children(failed)
            });

        let status_text: SharedString = if self.hosted.scanning {
            tr("Scanning…").into()
        } else {
            [
                tr_plural!("{n} plug-in", "{n} plug-ins", catalog.len()),
                tr_format!("{n} listed", n = self.hosted.listed.len()),
                tr_format!("{n} blocked", n = settings.blocked.len()),
                tr_format!("{n} couldn't be loaded", n = self.hosted.failed.len()),
            ]
            .join(" · ")
            .into()
        };
        let body = crate::widgets::scroller("plugin-manager-body", body);
        let card = div()
            .id("plugin-manager")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .w(px(760.0))
            .max_h(px(720.0))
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
                            .child(tr("Plug-ins")),
                    )
                    .child(palette::keycap(t, "Esc"))
                    .child(palette::close_button(t, "plugins-close").on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.close_plugin_manager(cx)),
                    )),
            )
            .child(body)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(12.0))
                    .h(px(40.0))
                    .px(px(16.0))
                    .border_t_1()
                    .border_color(t.border)
                    .bg(t.panel)
                    .child(
                        div()
                            .flex_1()
                            .text_size(crate::theme::FONT_TEXT)
                            .text_color(t.text_muted)
                            .child(status_text),
                    )
                    .child(button(t, "plugins-rescan-all", tr("Rescan all")).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.rescan_plugins(cx)),
                    )),
            );
        Some(
            div()
                .absolute()
                .inset_0()
                // Nothing behind it takes clicks or scrolls.
                .occlude()
                .flex()
                // A column: the sheet shrinks to a small window.
                .flex_col()
                .items_center()
                .pb(px(16.0))
                .bg(gpui::Rgba {
                    a: 0.45,
                    ..t.canvas
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.close_plugin_manager(cx)),
                )
                .child(card),
        )
    }
}

fn row(t: &Theme) -> Div {
    div()
        .flex()
        // Never squeezed: the list scrolls.
        .flex_none()
        .items_center()
        .gap(px(10.0))
        .min_h(px(32.0))
        .px(px(16.0))
        .py(px(5.0))
        .border_b_1()
        .border_color(crate::widgets::mix_over(t.elevated, t.border, 0.5))
}

/// A plug-in's row: its name, maker and version, library, where it is used, format and status.
fn plugin_row(
    t: &Theme,
    info: &PluginInfo,
    status: Status,
    detail: String,
    uses: &[String],
) -> Div {
    let quiet = status != Status::On;
    row(t)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .items_center()
                        .child(
                            div()
                                .flex_none()
                                .text_size(crate::theme::FONT_TEXT)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if quiet { t.text_muted } else { t.text })
                                .child(info.name.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .h(px(15.0))
                                .text_size(crate::theme::FONT_TEXT)
                                .text_color(t.text_muted)
                                .child(crate::widgets::line(detail)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .h(px(15.0))
                        .text_size(crate::theme::FONT_SMALL)
                        .font_family(theme::mono_font())
                        .text_color(t.text_muted)
                        .child(crate::widgets::line(info.path.display().to_string())),
                )
                .when(!uses.is_empty(), |column| {
                    column.child(
                        div()
                            .flex()
                            .h(px(15.0))
                            .text_size(crate::theme::FONT_SMALL)
                            .text_color(t.accent)
                            .child(crate::widgets::line(tr_format!(
                                "Used on {tracks}",
                                tracks = uses.join(", ")
                            ))),
                    )
                }),
        )
        .child(
            div()
                .flex_none()
                .text_size(crate::theme::FONT_SMALL)
                .text_color(t.text_muted)
                .child(match info.kind {
                    PluginKind::Instrument => tr("Instrument"),
                    PluginKind::Effect => tr("Effect"),
                }),
        )
        .child(
            div()
                .flex_none()
                .px(px(5.0))
                .rounded(theme::RADIUS_SMALL)
                .bg(t.control)
                .text_size(crate::theme::FONT_SMALL)
                .text_color(t.text_muted)
                .child(info.format.label()),
        )
        .child(status_tag(t, status))
}

fn status_tag(t: &Theme, status: Status) -> Div {
    let color = match status {
        Status::On => t.text_muted,
        Status::Blocked => t.record,
        _ => t.text_disabled,
    };
    div()
        .flex_none()
        .w(px(88.0))
        .truncate()
        .text_size(crate::theme::FONT_SMALL)
        .text_color(color)
        .child(status.label())
}

fn button(t: &Theme, id: impl Into<gpui::ElementId>, label: &'static str) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .px(px(8.0))
        .py(px(3.0))
        .rounded(theme::RADIUS)
        .border_1()
        .border_color(t.border)
        .bg(t.control)
        .text_size(crate::theme::FONT_TEXT)
        .text_color(t.text)
        .cursor_pointer()
        .child(label)
}

/// An on/off switch-like chip.
fn toggle(t: &Theme, id: impl Into<gpui::ElementId>, on: bool) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .w(px(40.0))
        .flex()
        .justify_center()
        .py(px(3.0))
        .rounded(theme::RADIUS)
        .bg(if on { t.accent } else { t.control })
        .text_size(crate::theme::FONT_SMALL)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(if on { t.on_accent } else { t.text_muted })
        .cursor_pointer()
        .child(if on { tr("On") } else { tr("Off") })
}
