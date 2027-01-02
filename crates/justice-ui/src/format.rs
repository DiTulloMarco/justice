//! Text formatting for numeric readouts.
//!
//! Every readout that changes during playback is rendered in the monospace font, so these
//! helpers only need to produce stable, predictable strings.

use justice_core::{TICKS_PER_QUARTER, TempoMap};
use justice_i18n::{tr_format, tr_plural};

/// Musical position as `BAR.BEAT.SIXTEENTH`, all one-based, in the song's bars.
#[must_use]
pub fn bar_beat_sixteenth(ticks: u64, map: &TempoMap) -> String {
    let at = map.bar_beat(ticks);
    let ticks_per_beat = map.beat_length_at(ticks).max(1);
    let sixteenth = at.tick * 4 / ticks_per_beat + 1;
    format!("{}.{}.{sixteenth}", at.bar + 1, at.beat + 1)
}

/// A position as `bar.beat`, with its sixteenth only where it is not on the beat.
#[must_use]
pub fn bar_beat(ticks: u64, map: &TempoMap) -> String {
    let place = bar_beat_sixteenth(ticks, map);
    match place.strip_suffix(".1") {
        Some(on_the_beat) => on_the_beat.to_owned(),
        None => place,
    }
}

/// Wall-clock time as `M:SS.cc`, hundredths last.
#[must_use]
pub fn clock(seconds: f64) -> String {
    // Whole hundredths that have passed, as a clock counts them. The small push is for a
    // position that is a hair under one only because of rounding.
    let passed = ((seconds.max(0.0) + 1e-6) * 100.0) as u64;
    let whole = passed / 100;
    format!("{}:{:02}.{:02}", whole / 60, whole % 60, passed % 100)
}

/// Gain in decibels, with `-inf` at the bottom of the range.
#[must_use]
pub fn decibels(db: f32) -> String {
    if db <= -96.0 {
        "-inf dB".to_owned()
    } else if db > 0.0 {
        format!("+{db:.1} dB")
    } else {
        format!("{db:.1} dB")
    }
}

/// [`decibels`] without the unit, where there is no room for it.
#[must_use]
pub fn bare_decibels(db: f32) -> String {
    decibels(db).trim_end_matches(" dB").to_owned()
}

/// Pan position as `C`, `25L` or `40R`.
#[must_use]
pub fn pan(pan: f32) -> String {
    let percent = (pan.clamp(-1.0, 1.0) * 100.0).round() as i32;
    match percent {
        0 => "C".to_owned(),
        p if p < 0 => format!("{}L", -p),
        p => format!("{p}R"),
    }
}

/// Frequency in hertz or kilohertz.
#[must_use]
pub fn hertz(hz: f32) -> String {
    if hz >= 1_000.0 {
        format!("{:.2} kHz", hz / 1_000.0)
    } else {
        format!("{hz:.0} Hz")
    }
}

/// Duration in milliseconds or seconds.
#[must_use]
pub fn millis(ms: f32) -> String {
    if ms >= 1_000.0 {
        format!("{:.2} s", ms / 1_000.0)
    } else {
        format!("{ms:.0} ms")
    }
}

/// Sample rate as a compact badge, e.g. `48 kHz`.
#[must_use]
pub fn sample_rate(hz: u32) -> String {
    if hz.is_multiple_of(1_000) {
        format!("{} kHz", hz / 1_000)
    } else {
        format!("{:.1} kHz", f64::from(hz) / 1_000.0)
    }
}

/// A grid step in ticks as a note value such as `1/16` or `2 bars`.
#[must_use]
pub fn grid_step(ticks: u64, ticks_per_bar: u64) -> String {
    if ticks_per_bar > 0 && ticks >= ticks_per_bar && ticks.is_multiple_of(ticks_per_bar) {
        let bars = ticks / ticks_per_bar;
        return tr_plural!("{n} bar", "{n} bars", bars);
    }
    let whole = TICKS_PER_QUARTER * 4;
    // Triplets ("1/8T": three in the time of two) and dotted steps ("1/8D").
    for (times, of, mark) in [(2, 3, 'T'), (3, 2, 'D')] {
        if ticks > 0 && (whole * times).is_multiple_of(ticks * of) {
            let note = whole * times / (ticks * of);
            let plain = whole.is_multiple_of(ticks) && (whole / ticks).is_power_of_two();
            if note.is_power_of_two() && !plain {
                return format!("1/{note}{mark}");
            }
        }
    }
    if ticks > 0 && whole.is_multiple_of(ticks) {
        format!("1/{}", whole / ticks)
    } else {
        tr_format!("{ticks} ticks", ticks = ticks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use justice_core::TimeSignature;

    fn four_four() -> TempoMap {
        TempoMap::from_changes(&[], &[])
    }

    #[test]
    fn a_place_on_the_beat_has_no_sixteenth() {
        assert_eq!(bar_beat(0, &four_four()), "1.1");
        assert_eq!(bar_beat(8 * 3840 + 960, &four_four()), "9.2");
        assert_eq!(bar_beat(240, &four_four()), "1.1.2");
    }

    #[test]
    fn positions_are_one_based() {
        assert_eq!(bar_beat_sixteenth(0, &four_four()), "1.1.1");
        assert_eq!(bar_beat_sixteenth(240, &four_four()), "1.1.2");
        assert_eq!(bar_beat_sixteenth(960, &four_four()), "1.2.1");
        assert_eq!(bar_beat_sixteenth(3_840, &four_four()), "2.1.1");
        assert_eq!(bar_beat_sixteenth(3_839, &four_four()), "1.4.4");
    }

    #[test]
    fn positions_follow_compound_meters() {
        let six_eight = TimeSignature::new(6, 8).expect("signature");
        let six_eight = &TempoMap::from_changes(&[], &[(0, six_eight)]);
        // A 6/8 beat is an eighth note (480 ticks); a bar is 2_880 ticks.
        assert_eq!(bar_beat_sixteenth(480, six_eight), "1.2.1");
        assert_eq!(bar_beat_sixteenth(2_880, six_eight), "2.1.1");
    }

    #[test]
    fn positions_count_through_a_signature_change() {
        // Two bars of 4/4, then 3/4: bar 3 starts at 7680 and is three beats long.
        let map = TempoMap::from_changes(
            &[],
            &[
                (0, TimeSignature::new(4, 4).expect("signature")),
                (2, TimeSignature::new(3, 4).expect("signature")),
            ],
        );
        assert_eq!(bar_beat_sixteenth(7_680, &map), "3.1.1");
        assert_eq!(bar_beat_sixteenth(7_680 + 2_880, &map), "4.1.1");
        assert_eq!(bar_beat_sixteenth(7_680 + 2_879, &map), "3.3.4");
    }

    #[test]
    fn clock_formats_minutes_and_seconds() {
        assert_eq!(clock(0.0), "0:00.00");
        assert_eq!(clock(61.9), "1:01.90");
        assert_eq!(clock(59.999), "0:59.99");
        assert_eq!(clock(-3.0), "0:00.00");
    }

    #[test]
    fn decibels_and_pan() {
        assert_eq!(bare_decibels(-18.0), "-18.0");
        assert_eq!(bare_decibels(-120.0), "-inf");
        assert_eq!(decibels(0.0), "0.0 dB");
        assert_eq!(decibels(3.0), "+3.0 dB");
        assert_eq!(decibels(-6.04), "-6.0 dB");
        assert_eq!(decibels(-96.0), "-inf dB");
        assert_eq!(pan(0.0), "C");
        assert_eq!(pan(-0.25), "25L");
        assert_eq!(pan(1.0), "100R");
    }

    #[test]
    fn units() {
        assert_eq!(hertz(440.0), "440 Hz");
        assert_eq!(hertz(1_200.0), "1.20 kHz");
        assert_eq!(millis(5.0), "5 ms");
        assert_eq!(millis(1_500.0), "1.50 s");
        assert_eq!(sample_rate(48_000), "48 kHz");
        assert_eq!(sample_rate(44_100), "44.1 kHz");
    }

    #[test]
    fn grid_steps_read_as_note_values() {
        assert_eq!(grid_step(240, 3_840), "1/16");
        assert_eq!(grid_step(960, 3_840), "1/4");
        assert_eq!(grid_step(3_840, 3_840), "1 bar");
        assert_eq!(grid_step(15_360, 3_840), "4 bars");
    }
}
