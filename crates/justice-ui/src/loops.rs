//! Telling an imported audio file that is a loop, so that it follows the tempo.

/// How close a length must be to a whole number of bars or beats: 0.5 %.
const TOLERANCE: f64 = 0.005;

/// Bar counts a loop is cut to.
const BARS: [u32; 5] = [1, 2, 4, 8, 16];

/// What an imported file is, for following the tempo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Loop {
    /// Not a loop: it keeps its speed, as before.
    No,
    /// A whole number of bars at the project's tempo.
    Bars(u32),
    /// Made at this tempo, as its name says, and a whole number of beats long at it.
    Tempo(f64),
}

/// Whether `seconds` is within [`TOLERANCE`] of a whole number of `unit`-second steps,
/// at least `least` of them; that number.
fn whole(seconds: f64, unit: f64, least: f64) -> Option<f64> {
    if unit <= 0.0 || seconds <= 0.0 {
        return None;
    }
    let count = (seconds / unit).round();
    (count >= least && (seconds - count * unit).abs() <= TOLERANCE * seconds).then_some(count)
}

/// A tempo a file's name gives: a number with "bpm" after it (40–300), or a number from
/// 60 to 200 standing alone between separators ("Beat 120.wav", "_120_"). The name's
/// extension is left out.
fn named_tempo(name: &str) -> Option<f64> {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let lower = stem.to_lowercase();
    let bytes = lower.as_bytes();
    let mut at = 0;
    let mut found = None;
    while at < bytes.len() {
        if !bytes[at].is_ascii_digit() {
            at += 1;
            continue;
        }
        let start = at;
        while at < bytes.len() && (bytes[at].is_ascii_digit() || bytes[at] == b'.') {
            at += 1;
        }
        let Ok(value) = lower[start..at].trim_end_matches('.').parse::<f64>() else {
            continue;
        };
        let rest = lower[at..].trim_start_matches([' ', '_', '-']);
        let before_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        let after_ok = at == bytes.len() || !bytes[at].is_ascii_alphanumeric();
        if rest.starts_with("bpm") && (40.0..=300.0).contains(&value) {
            return Some(value);
        }
        if before_ok && after_ok && (60.0..=200.0).contains(&value) && found.is_none() {
            found = Some(value);
        }
    }
    found
}

/// What a file of `seconds` named `name` is, in a project at `bpm` with `bar_beats`
/// quarter notes to the bar. A number in the name counts only when the length is a whole
/// number of beats (one bar or more) at it.
pub(crate) fn detect(name: &str, seconds: f64, bpm: f64, bar_beats: f64) -> Loop {
    let bar = 60.0 / bpm * bar_beats;
    if let Some(bars) = whole(seconds, bar, 1.0)
        && BARS.contains(&(bars as u32))
    {
        return Loop::Bars(bars as u32);
    }
    if let Some(tempo) = named_tempo(name)
        && whole(seconds, 60.0 / tempo, 4.0).is_some()
    {
        return Loop::Tempo(tempo);
    }
    Loop::No
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_number_of_bars_is_a_loop() {
        // 120 BPM, 4/4: a bar is 2 s.
        assert_eq!(detect("drums.wav", 4.0, 120.0, 4.0), Loop::Bars(2));
        assert_eq!(detect("drums.wav", 8.03, 120.0, 4.0), Loop::Bars(4));
        // Near misses: 1 % off, 3 bars, and a one-shot.
        assert_eq!(detect("drums.wav", 4.08, 120.0, 4.0), Loop::No);
        assert_eq!(detect("drums.wav", 6.0, 120.0, 4.0), Loop::No);
        assert_eq!(detect("kick.wav", 0.4, 120.0, 4.0), Loop::No);
    }

    #[test]
    fn a_tempo_in_the_name_counts_with_a_length_to_match() {
        // 100 BPM: a beat is 0.6 s; 8 beats are 4.8 s.
        assert_eq!(detect("Beat 100.wav", 4.8, 120.0, 4.0), Loop::Tempo(100.0));
        assert_eq!(
            detect("loop_100bpm.wav", 4.8, 120.0, 4.0),
            Loop::Tempo(100.0)
        );
        assert_eq!(
            detect("Loop_100_Am.wav", 4.8, 120.0, 4.0),
            Loop::Tempo(100.0)
        );
        // A bare number alone is not enough: the length does not fit it.
        assert_eq!(detect("Take 100.wav", 5.1, 120.0, 4.0), Loop::No);
        // A one-shot named with a tempo: under a bar.
        assert_eq!(detect("Hit 100.wav", 0.6, 120.0, 4.0), Loop::No);
        // Numbers that are not tempos.
        assert_eq!(named_tempo("Track 3.wav"), None);
        assert_eq!(named_tempo("A440.wav"), None);
        assert_eq!(named_tempo("mix2023.wav"), None);
        assert_eq!(named_tempo("song 128 BPM.flac"), Some(128.0));
    }
}
