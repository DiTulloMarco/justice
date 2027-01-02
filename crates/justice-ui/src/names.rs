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

/// What an automation lane is headed: the control's name, without the "Track" or "Master"
/// that its place already says.
pub(crate) fn lane_name(param: Param) -> String {
    match param {
        Param::TrackVolume(_) | Param::MasterVolume => tr("Volume").to_owned(),
        Param::TrackPan(_) => tr("Pan").to_owned(),
        _ => param_name(param),
    }
}

/// What an effect is called: a built-in one by its translated name, a plug-in by its own.
pub(crate) fn effect_name(effect: &EffectKind) -> String {
    effect
        .built_in_name()
        .map_or_else(|| effect.name().to_owned(), |name| tr(name).to_owned())
}

/// `value` of `param` as a lane writes it beside a point: in its unit.
pub(crate) fn param_value(param: Param, value: f64) -> String {
    use justice_core::{DrumParam, EffectParam as E, PianoParam, SamplerParam, SynthParam as S};
    let percent = |value: f64| format!("{:.0}%", value * 100.0);
    let plain = |value: f64| {
        let text = format!("{value:.2}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    };
    let small = value as f32;
    match param {
        Param::TrackVolume(_)
        | Param::Send(..)
        | Param::MasterVolume
        | Param::MasterCeiling
        | Param::Synth(_, S::Gain)
        | Param::Drum(_, _, DrumParam::Level)
        | Param::Sampler(_, SamplerParam::Gain)
        | Param::Piano(_, PianoParam::Gain)
        | Param::Effect(
            _,
            _,
            E::EqLowGain
            | E::EqMidGain
            | E::EqHighGain
            | E::EqBell1Gain
            | E::EqBell2Gain
            | E::EqBell3Gain
            | E::CompThreshold
            | E::CompMakeup
            | E::SaturationDrive
            | E::SaturationOutput,
        ) => crate::format::decibels(small),
        Param::TrackPan(_) | Param::Drum(_, _, DrumParam::Pan) => crate::format::pan(small),
        Param::Synth(_, S::Cutoff)
        | Param::Effect(
            _,
            _,
            E::EqLowFreq
            | E::EqMidFreq
            | E::EqHighFreq
            | E::EqLowCut
            | E::EqHighCut
            | E::EqBell1Freq
            | E::EqBell2Freq
            | E::EqBell3Freq
            | E::FilterCutoff,
        ) => crate::format::hertz(small),
        Param::Synth(
            _,
            S::AmpAttack
            | S::AmpDecay
            | S::AmpRelease
            | S::FilterAttack
            | S::FilterDecay
            | S::FilterRelease,
        )
        | Param::Sampler(_, SamplerParam::Attack | SamplerParam::Release)
        | Param::Effect(_, _, E::CompAttack | E::CompRelease | E::DelayTime | E::ReverbPredelay) => {
            crate::format::millis(small)
        }
        // On or off.
        Param::MasterLimiter | Param::Effect(_, _, E::Enabled | E::DelayPingPong) => {
            if value >= 0.5 { tr("On") } else { tr("Off") }.to_owned()
        }
        Param::Plugin(..) => percent(value),
        // Levels from nothing to all; anything else is its number.
        _ => {
            let spec = param.spec();
            if (spec.min, spec.max) == (0.0, 1.0) && spec.step == 0.0 {
                percent(value)
            } else {
                plain(value)
            }
        }
    }
}

#[cfg(test)]
mod value_tests {
    use super::*;
    use justice_core::{EffectId, SynthParam, TrackId};

    #[test]
    fn a_lane_writes_values_in_their_unit() {
        let track = TrackId::new(1);
        let synth = |param| Param::Synth(track, param);
        let effect = |param| Param::Effect(track, EffectId::new(2), param);
        assert_eq!(param_value(Param::TrackVolume(track), -6.0), "-6.0 dB");
        assert_eq!(param_value(Param::TrackPan(track), -0.25), "25L");
        assert_eq!(param_value(synth(SynthParam::Cutoff), 4_200.0), "4.20 kHz");
        assert_eq!(param_value(synth(SynthParam::AmpSustain), 0.6), "60%");
        assert_eq!(param_value(effect(EffectParam::ReverbMix), 0.25), "25%");
        assert_eq!(param_value(effect(EffectParam::CompRatio), 4.0), "4");
        assert_eq!(param_value(effect(EffectParam::Enabled), 0.0), "Off");
        assert_eq!(param_value(Param::MasterCeiling, -1.0), "-1.0 dB");
        assert_eq!(lane_name(Param::TrackVolume(track)), "Volume");
    }
}
