//! Names from the project's model, in the interface's language.

use justice_core::{EffectKind, EffectParam, Param};
use justice_i18n::{control_name, tr, tr_format};

/// What a control is called: "Drive", or "Pad 3 Tune" for a drum pad's.
pub(crate) fn param_name(param: Param) -> String {
    let name = tr(control_name(param.label()));
    match param {
        Param::Drum(_, pad, _) => {
            tr_format!("Pad {pad} {control}", pad = pad + 1, control = name)
        }
        Param::Effect(_, _, EffectParam::Enabled) => tr("On/Off").to_owned(),
        _ => name.to_owned(),
    }
}

/// What an effect is called: a built-in one by its translated name, a plug-in by its own.
pub(crate) fn effect_name(effect: &EffectKind) -> String {
    effect
        .built_in_name()
        .map_or_else(|| effect.name().to_owned(), |name| tr(name).to_owned())
}
