//! Which bar and beat numbers a ruler has room for, shared by the arrangement's, the drum
//! editor's and the piano roll's rulers: a bar reads `2`, a beat of it `2.3`. Where they would touch, beats
//! are left out evenly (the middle of a bar before its quarters), then whole bars (every
//! 2nd, 4th …), so no label is cut or runs into another.

/// A counted beat where a ruler would put it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Place {
    /// Where the label stands, in pixels along the ruler.
    pub x: f32,
    /// The bar, counted from 1.
    pub bar: u64,
    /// The beat of that bar, counted from 1.
    pub beat: u64,
    /// How many counted beats its bar has.
    pub beats: u64,
}

/// A label to draw: the place it is for, its text, and whether it starts a bar.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Label {
    pub index: usize,
    pub text: String,
    pub bar: bool,
}

/// How a label stands around its `x`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Anchor {
    /// Centred over it (over a step's dot).
    Centre,
    /// Starting `x` pixels after it (beside a tick line).
    After(u8),
}

/// Space kept clear between two labels.
pub(crate) const GAP: f32 = 6.0;
/// The finest split of a bar into halves, quarters … that is ranked; beats off that (the 3rd
/// beat of a 3/4 bar) are all of the last rank.
const RANKS: u32 = 6;

/// How deep in a bar of `beats` its `beat` lies: 0 for the bar, 1 for its half, 2 for its
/// quarters …, `RANKS + 1` for a beat that halving never reaches.
fn rank(beat: u64, beats: u64) -> u32 {
    let index = beat.saturating_sub(1);
    if index == 0 {
        return 0;
    }
    (1..=RANKS)
        .find(|k| (index << k).is_multiple_of(beats.max(1)))
        .unwrap_or(RANKS + 1)
}

/// The beats to number, counted from 1, in a bar of `beats`, each beat `beat_px` wide and a
/// number needing `room`: all, else its half and quarters, else its half, else only the bar's
/// first. For a ruler that scrolls: it depends on the zoom alone, never on what is in view.
pub(crate) fn numbered(beats: u64, beat_px: f32, room: f32) -> Vec<u64> {
    let kept = |most: u32| -> Vec<u64> {
        (1..=beats.max(1))
            .filter(|beat| rank(*beat, beats) <= most)
            .collect()
    };
    (1..=RANKS + 1)
        .rev()
        .map(kept)
        .find(|kept| {
            // To the next one kept, the last to the next bar.
            let next = kept.iter().skip(1).copied().chain([beats + 1]);
            kept.iter()
                .zip(next)
                .all(|(beat, next)| (next - beat) as f32 * beat_px >= room)
        })
        .unwrap_or_else(|| vec![1])
}

fn text(place: &Place) -> String {
    name(place.bar, place.beat)
}

/// How a ruler names a counted beat: `2` for a bar's first, `2.3` for another.
pub(crate) fn name(bar: u64, beat: u64) -> String {
    if beat == 1 {
        bar.to_string()
    } else {
        format!("{bar}.{beat}")
    }
}

/// The labels from `places` (in order along the ruler) that fit, each character
/// `char_width` wide: all the beats if there is room, else fewer evenly.
pub(crate) fn fit(places: &[Place], char_width: f32, anchor: Anchor) -> Vec<Label> {
    let extent = |x: f32, chars: usize| {
        let width = chars as f32 * char_width;
        match anchor {
            Anchor::Centre => (x - width / 2.0, x + width / 2.0),
            Anchor::After(by) => (x + f32::from(by), x + f32::from(by) + width),
        }
    };
    let pick = |keep: &dyn Fn(&Place) -> bool| -> Option<Vec<Label>> {
        let mut labels = Vec::new();
        let mut end = f32::NEG_INFINITY;
        for (index, place) in places.iter().enumerate().filter(|(_, p)| keep(p)) {
            let text = text(place);
            let (from, to) = extent(place.x, text.chars().count());
            if from < end + GAP {
                return None;
            }
            end = to;
            labels.push(Label {
                index,
                text,
                bar: place.beat == 1,
            });
        }
        Some(labels)
    };
    (0..=RANKS + 1)
        .rev()
        .find_map(|most| pick(&|p| rank(p.beat, p.beats) <= most))
        .or_else(|| {
            (1..12)
                .map(|n| 1u64 << n)
                .find_map(|every| pick(&|p| p.beat == 1 && (p.bar - 1).is_multiple_of(every)))
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `bars` bars of `beats`, each beat `width` apart.
    fn ruler(bars: u64, beats: u64, width: f32) -> Vec<Place> {
        (0..bars * beats)
            .map(|i| Place {
                x: i as f32 * width,
                bar: i / beats + 1,
                beat: i % beats + 1,
                beats,
            })
            .collect()
    }

    fn texts(labels: &[Label]) -> Vec<&str> {
        labels.iter().map(|l| l.text.as_str()).collect()
    }

    #[test]
    fn with_room_every_beat_reads_bar_dot_beat() {
        let labels = fit(&ruler(2, 4, 40.0), 6.0, Anchor::Centre);
        assert_eq!(
            texts(&labels),
            ["1", "1.2", "1.3", "1.4", "2", "2.2", "2.3", "2.4"]
        );
        assert!(labels[0].bar && !labels[1].bar && labels[4].bar);
    }

    #[test]
    fn a_scrolling_ruler_numbers_beats_by_zoom_alone() {
        assert_eq!(numbered(4, 90.0, 36.0), [1, 2, 3, 4]);
        assert_eq!(numbered(4, 36.0, 36.0), [1, 2, 3, 4]);
        assert_eq!(numbered(4, 20.0, 36.0), [1, 3], "the middle stays longest");
        assert_eq!(numbered(4, 10.0, 36.0), [1]);
        assert_eq!(numbered(8, 20.0, 36.0), [1, 3, 5, 7]);
        // No even half: all of them or none.
        assert_eq!(numbered(3, 40.0, 36.0), [1, 2, 3]);
        assert_eq!(numbered(3, 20.0, 36.0), [1]);
        assert_eq!(numbered(1, 5.0, 36.0), [1]);
    }

    #[test]
    fn short_of_room_the_middle_of_a_bar_stays_longest() {
        // 3 characters of 6 px and a gap need 24 px: beats 20 apart do not, 40 apart do.
        assert_eq!(
            texts(&fit(&ruler(2, 4, 20.0), 6.0, Anchor::Centre)),
            ["1", "1.3", "2", "2.3"]
        );
        assert_eq!(
            texts(&fit(&ruler(2, 4, 8.0), 6.0, Anchor::Centre)),
            ["1", "2"]
        );
    }

    #[test]
    fn with_less_room_still_bars_are_left_out_evenly() {
        let labels = fit(&ruler(8, 4, 2.0), 6.0, Anchor::Centre);
        assert_eq!(texts(&labels), ["1", "3", "5", "7"]);
    }

    #[test]
    fn no_two_labels_touch() {
        for width in [2.0, 5.0, 9.0, 14.0, 23.0, 31.0, 50.0] {
            for beats in [2, 3, 4, 5, 6, 7, 12] {
                for anchor in [Anchor::Centre, Anchor::After(3)] {
                    let places = ruler(12, beats, width);
                    let labels = fit(&places, 6.0, anchor);
                    for pair in labels.windows(2) {
                        let (a, b) = (&places[pair[0].index], &places[pair[1].index]);
                        let room = b.x - a.x;
                        let need = match anchor {
                            Anchor::Centre => {
                                (pair[0].text.len() + pair[1].text.len()) as f32 * 3.0
                            }
                            Anchor::After(_) => pair[0].text.len() as f32 * 6.0,
                        };
                        assert!(room >= need + GAP, "{width} {beats} {:?}", texts(&labels));
                    }
                }
            }
        }
    }

    #[test]
    fn beats_off_the_halves_go_together() {
        // 3/4: beats 2 and 3 are of one rank, so both stay or both go.
        assert_eq!(
            texts(&fit(&ruler(2, 3, 40.0), 6.0, Anchor::Centre)),
            ["1", "1.2", "1.3", "2", "2.2", "2.3"]
        );
        assert_eq!(
            texts(&fit(&ruler(2, 3, 15.0), 6.0, Anchor::Centre)),
            ["1", "2"]
        );
        // 6/4 by halves: its 4th beat is the bar's middle.
        assert_eq!(rank(4, 6), 1);
        assert_eq!(rank(3, 4), 1);
        assert_eq!(rank(2, 4), 2);
    }
}
