//! Swing: a MIDI clip's off-steps played late, while its notes stay on the grid.
//!
//! The clip's time is cut into pairs of steps, counted from the clip's start. Swing moves
//! the middle of each pair later, by `amount` of a step, and stretches what lies before it
//! and squeezes what lies after, so a note never leaves its pair and notes keep their order.
//! What lies on a pair's edge does not move. Straight (`amount` 0) changes nothing.

use crate::time::TICKS_PER_QUARTER;
use serde::{Deserialize, Serialize};

/// The step swing works on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwingStep {
    /// Sixteenth notes: the usual swing of a drum pattern.
    #[default]
    Sixteenth,
    /// Eighth notes: a shuffle.
    Eighth,
}

impl SwingStep {
    /// Both steps, shortest first.
    pub const ALL: [Self; 2] = [Self::Sixteenth, Self::Eighth];

    /// The step's length, in ticks.
    #[must_use]
    pub const fn ticks(self) -> u64 {
        match self {
            Self::Sixteenth => TICKS_PER_QUARTER / 4,
            Self::Eighth => TICKS_PER_QUARTER / 2,
        }
    }
}

/// A clip's swing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Swing {
    /// How late the off-steps play, as a share of a step, 0..=[`Swing::MAX`].
    #[serde(default)]
    pub amount: f32,
    /// The step it works on.
    #[serde(default, skip_serializing_if = "is_sixteenth")]
    pub step: SwingStep,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_sixteenth(step: &SwingStep) -> bool {
    *step == SwingStep::Sixteenth
}

impl Swing {
    /// The most swing: an off-step three quarters of a step late.
    pub const MAX: f32 = 0.75;

    /// Whether it is the default, left out of files.
    #[allow(clippy::trivially_copy_pass_by_ref)]
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Whether it moves nothing.
    #[must_use]
    pub fn is_straight(self) -> bool {
        self.amount <= 0.0 || !self.amount.is_finite()
    }

    /// The most a note is moved, in ticks: what scheduling must look ahead.
    #[must_use]
    pub fn reach(self) -> u64 {
        if self.is_straight() {
            0
        } else {
            (f64::from(self.amount.min(Self::MAX)) * self.step.ticks() as f64).ceil() as u64
        }
    }

    /// Where a tick of the clip (from its start) plays. Never earlier, never past the end
    /// of its pair of steps, and in order: `a <= b` gives `at(a) <= at(b)`.
    #[must_use]
    pub fn at(self, tick: u64) -> u64 {
        if self.is_straight() {
            return tick;
        }
        let step = self.step.ticks();
        let pair = step * 2;
        let within = tick % pair;
        let start = tick - within;
        let (step, within) = (step as f64, within as f64);
        let middle = step * (1.0 + f64::from(self.amount.min(Self::MAX)));
        let moved = if within < step {
            within * middle / step
        } else {
            middle + (within - step) * (2.0 * step - middle) / step
        };
        start + (moved.round() as u64).min(pair - 1).max(within as u64)
    }

    /// Puts a damaged document's value back in range: what repair keeps.
    pub fn mend(&mut self) {
        self.amount = if self.amount.is_finite() {
            self.amount.clamp(0.0, Self::MAX)
        } else {
            0.0
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = TICKS_PER_QUARTER / 4;

    fn swing(amount: f32) -> Swing {
        Swing {
            amount,
            step: SwingStep::Sixteenth,
        }
    }

    #[test]
    fn straight_moves_nothing() {
        for tick in [0, 1, S - 1, S, S + 7, 3 * S, 10_000] {
            assert_eq!(Swing::default().at(tick), tick);
        }
        assert_eq!(Swing::default().reach(), 0);
    }

    #[test]
    fn the_off_steps_play_late_and_the_on_steps_stay() {
        let half = swing(0.5);
        assert_eq!(half.at(0), 0);
        assert_eq!(half.at(S), S + S / 2);
        assert_eq!(half.at(2 * S), 2 * S);
        assert_eq!(half.at(3 * S), 3 * S + S / 2);
        let eighths = Swing {
            amount: 0.5,
            step: SwingStep::Eighth,
        };
        assert_eq!(eighths.at(2 * S), 3 * S);
        assert_eq!(eighths.at(S), S + S / 2);
    }

    #[test]
    fn notes_keep_their_order_and_their_pair() {
        let most = swing(Swing::MAX);
        let mut last = 0;
        for tick in 0..8 * S {
            let at = most.at(tick);
            assert!(at >= last, "{tick}");
            assert!(
                at >= tick && at / (2 * S) == tick / (2 * S),
                "{tick} -> {at}"
            );
            last = at;
        }
        assert!(most.reach() >= most.at(S) - S);
    }

    #[test]
    fn a_damaged_amount_is_put_back_in_range() {
        let mut bad = swing(3.0);
        bad.mend();
        assert_eq!(bad.amount, Swing::MAX);
        let mut bad = swing(f32::NAN);
        bad.mend();
        assert!(bad.is_default());
    }

    #[test]
    fn straight_is_left_out_of_files() {
        let json = serde_json::to_string(&Swing {
            amount: 0.25,
            step: SwingStep::Eighth,
        })
        .unwrap();
        assert_eq!(json, r#"{"amount":0.25,"step":"eighth"}"#);
        let back: Swing = serde_json::from_str(r#"{"amount":0.25}"#).unwrap();
        assert_eq!(back.step, SwingStep::Sixteenth);
    }
}
