//! Which of a plug-in's parameters its card shows, when the user chose: by plug-in, for
//! every project, in `plugin-cards.json` in the settings folder.

use crate::{app::Workspace, effects::DeviceKey, user_file};
use gpui::Context;
use justice_core::{EffectKind, Instrument, PluginDevice};
use justice_i18n::{tr, tr_format};
use justice_plugins::ParamView;
use std::{collections::BTreeMap, io};

/// Parameter ids by plug-in id, in the card's order.
pub(crate) type CardChoices = BTreeMap<String, Vec<u32>>;

const FILE: &str = "plugin-cards.json";

pub(crate) fn load() -> CardChoices {
    user_file::path(FILE)
        .and_then(|path| user_file::read(&path).ok())
        .unwrap_or_default()
}

/// The parameters of `all` a card with room for `most` shows: the chosen ones in their
/// order, else the first `usual` ones.
pub(crate) fn shown(
    all: &[ParamView],
    chosen: Option<&Vec<u32>>,
    usual: impl Fn(&ParamView) -> bool,
    most: usize,
) -> Vec<ParamView> {
    match chosen {
        Some(ids) => ids
            .iter()
            .filter_map(|id| all.iter().find(|param| param.id == *id))
            .take(most)
            .cloned()
            .collect(),
        None => all
            .iter()
            .filter(|p| usual(p))
            .take(most)
            .cloned()
            .collect(),
    }
}

/// `id` first, then what was shown, less the last when there is no room.
fn with_first(shown: &[u32], id: u32, most: usize) -> Vec<u32> {
    std::iter::once(id)
        .chain(shown.iter().copied().filter(|other| *other != id))
        .take(most)
        .collect()
}

impl Workspace {
    pub(crate) fn plugin_device(&self, key: DeviceKey) -> Option<&PluginDevice> {
        let Some(id) = key.1 else {
            return self
                .project
                .track(key.0)?
                .instrument
                .as_ref()
                .and_then(Instrument::plugin);
        };
        let effects = self.project.effects(key.0)?;
        match &effects.iter().find(|e| e.id == id)?.kind {
            EffectKind::Plugin(device) => Some(device),
            _ => None,
        }
    }

    /// Whether the user chose what the card of this device shows.
    pub(crate) fn has_card_choice(&self, key: DeviceKey) -> bool {
        self.plugin_device(key)
            .is_some_and(|device| self.hosted.cards.contains_key(&device.plugin_id))
    }

    fn card_ids(&self, key: DeviceKey) -> Vec<u32> {
        self.hosted
            .views
            .get(&key)
            .map(|view| view.params.iter().map(|param| param.id).collect())
            .unwrap_or_default()
    }

    /// Puts a parameter first on the plug-in's card; on a full one the last goes.
    pub(crate) fn show_on_card(&mut self, key: DeviceKey, id: u32, cx: &mut Context<'_, Self>) {
        let view = self.hosted.views.get(&key);
        let room = crate::hosted::card_room(
            view.is_some_and(|view| view.editor),
            view.is_some_and(|view| view.sidechain),
        );
        let ids = with_first(&self.card_ids(key), id, room);
        self.choose_card(key, Some(ids), cx);
    }

    pub(crate) fn hide_from_card(&mut self, key: DeviceKey, id: u32, cx: &mut Context<'_, Self>) {
        let mut ids = self.card_ids(key);
        ids.retain(|shown| *shown != id);
        self.choose_card(key, Some(ids), cx);
    }

    /// Keeps the choice for this plug-in, or forgets it (`None`: its first parameters again).
    pub(crate) fn choose_card(
        &mut self,
        key: DeviceKey,
        ids: Option<Vec<u32>>,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(plugin) = self.plugin_device(key).map(|d| d.plugin_id.clone()) else {
            return;
        };
        let changed = user_file::path(FILE)
            .ok_or_else(|| io::Error::other(tr("there is no settings folder")))
            .and_then(|path| {
                user_file::change(&path, |cards: &mut CardChoices| {
                    match ids {
                        Some(ids) => cards.insert(plugin, ids),
                        None => cards.remove(&plugin),
                    };
                })
            });
        match changed {
            Ok(cards) => {
                self.hosted.cards = cards;
                self.refresh_plugin_views();
                cx.notify();
            }
            Err(error) => self.notify_user(
                tr_format!(
                    "Can't keep the card's knobs ({file} in Justice's settings folder): {error}",
                    file = FILE,
                    error = error
                ),
                cx,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn param(id: u32) -> ParamView {
        ParamView {
            id,
            name: format!("P{id}"),
            module: String::new(),
            min: 0.0,
            max: 1.0,
            default: 0.0,
            value: 0.0,
            text: String::new(),
            stepped: false,
        }
    }

    #[test]
    fn a_card_shows_the_chosen_parameters_in_their_order() {
        let all: Vec<_> = (0..10).map(param).collect();
        let ids = |chosen: Option<&Vec<u32>>| -> Vec<u32> {
            shown(&all, chosen, |p| p.id != 0, 4)
                .iter()
                .map(|p| p.id)
                .collect()
        };
        assert_eq!(ids(None), [1, 2, 3, 4]);
        // One the plug-in no longer has is passed over.
        assert_eq!(ids(Some(&vec![7, 99, 0])), [7, 0]);
        assert!(ids(Some(&Vec::new())).is_empty());
        // The new one comes first; a full card loses its last.
        assert_eq!(with_first(&[1, 2, 3, 4], 7, 4), [7, 1, 2, 3]);
        assert_eq!(with_first(&[1, 7], 7, 4), [7, 1]);
    }
}
