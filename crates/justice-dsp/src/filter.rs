//! Topology-preserving state-variable filter.
//!
//! Based on Vadim Zavalishin's TPT SVF. Stable under fast cutoff changes and high resonance,
//! with denormal flushing in the integrator state.

use crate::math::flush_denormal;
use std::f32::consts::PI;

/// Filter response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterMode {
    /// Low-pass.
    LowPass,
    /// Band-pass.
    BandPass,
    /// High-pass.
    HighPass,
}

/// A 12 dB/octave state-variable filter.
#[derive(Clone, Debug)]
pub struct StateVariableFilter {
    sample_rate: f32,
    cutoff_hz: f32,
    resonance: f32,
    mode: FilterMode,
    ic1eq: f32,
    ic2eq: f32,
    k: f32,
    a1: f32,
    a2: f32,
    a3: f32,
}

impl StateVariableFilter {
    /// Creates a filter with a 1 kHz cutoff and moderate resonance.
    #[must_use]
    pub fn new(sample_rate: f32) -> Self {
        let mut filter = Self {
            sample_rate: sample_rate.max(1.0),
            cutoff_hz: 1_000.0,
            resonance: 0.707,
            mode: FilterMode::LowPass,
            ic1eq: 0.0,
            ic2eq: 0.0,
            k: 0.0,
            a1: 0.0,
            a2: 0.0,
            a3: 0.0,
        };
        filter.recalculate();
        filter
    }

    /// Updates the sample rate.
    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        self.sample_rate = sample_rate.max(1.0);
        self.recalculate();
    }

    /// Sets the cutoff frequency in hertz. Values are clamped to 20 Hz..=0.45 * sample rate.
    pub fn set_cutoff(&mut self, hz: f32) {
        let max = self.sample_rate * 0.45;
        self.cutoff_hz = hz.clamp(20.0, max);
        self.recalculate();
    }

    /// Returns the cutoff frequency in hertz.
    #[must_use]
    pub fn cutoff(&self) -> f32 {
        self.cutoff_hz
    }

    /// Sets the resonance (Q), clamped to 0.1..=20.0.
    pub fn set_resonance(&mut self, q: f32) {
        self.resonance = q.clamp(0.1, 20.0);
        self.recalculate();
    }

    /// Selects the filter response.
    pub fn set_mode(&mut self, mode: FilterMode) {
        self.mode = mode;
    }

    /// Resets the integrator state.
    pub fn reset(&mut self) {
        self.ic1eq = 0.0;
        self.ic2eq = 0.0;
    }

    /// Processes one sample.
    pub fn process(&mut self, input: f32) -> f32 {
        let v3 = input - self.ic2eq;
        let v1 = self.a1 * self.ic1eq + self.a2 * v3;
        let v2 = self.ic2eq + self.a2 * self.ic1eq + self.a3 * v3;

        self.ic1eq = flush_denormal(2.0 * v1 - self.ic1eq);
        self.ic2eq = flush_denormal(2.0 * v2 - self.ic2eq);

        match self.mode {
            FilterMode::LowPass => v2,
            FilterMode::BandPass => v1,
            FilterMode::HighPass => input - self.k * v1 - v2,
        }
    }

    fn recalculate(&mut self) {
        let g = (PI * self.cutoff_hz / self.sample_rate).tan();
        let k = 1.0 / self.resonance;
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        self.k = k;
        self.a1 = a1;
        self.a2 = a2;
        self.a3 = a3;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(filter: &mut StateVariableFilter, input: f32, samples: usize) -> Vec<f32> {
        (0..samples).map(|_| filter.process(input)).collect()
    }

    #[test]
    fn lowpass_passes_dc() {
        let mut filter = StateVariableFilter::new(48_000.0);
        filter.set_mode(FilterMode::LowPass);
        filter.set_cutoff(1_000.0);
        let output = run(&mut filter, 1.0, 48_000);
        let last = *output.last().expect("output");
        assert!((last - 1.0).abs() < 1.0e-3, "last = {last}");
    }

    #[test]
    fn highpass_rejects_dc() {
        let mut filter = StateVariableFilter::new(48_000.0);
        filter.set_mode(FilterMode::HighPass);
        filter.set_cutoff(1_000.0);
        let output = run(&mut filter, 1.0, 48_000);
        let last = *output.last().expect("output");
        assert!(last.abs() < 1.0e-3, "last = {last}");
    }

    #[test]
    fn high_resonance_is_stable() {
        let mut filter = StateVariableFilter::new(48_000.0);
        filter.set_mode(FilterMode::BandPass);
        filter.set_cutoff(8_000.0);
        filter.set_resonance(20.0);
        for index in 0..48_000 {
            let input = if index % 2 == 0 { 1.0 } else { -1.0 };
            let output = filter.process(input);
            assert!(output.is_finite(), "NaN at sample {index}");
            assert!(
                output.abs() < 100.0,
                "unbounded at sample {index}: {output}"
            );
        }
    }

    #[test]
    fn cutoff_is_clamped() {
        let mut filter = StateVariableFilter::new(48_000.0);
        filter.set_cutoff(1.0);
        assert!(filter.cutoff() >= 20.0);
        filter.set_cutoff(100_000.0);
        assert!(filter.cutoff() <= 48_000.0 * 0.45);
    }

    #[test]
    fn reset_clears_state() {
        let mut filter = StateVariableFilter::new(48_000.0);
        filter.set_mode(FilterMode::LowPass);
        run(&mut filter, 1.0, 1_000);
        filter.reset();
        assert_eq!(filter.process(0.0), 0.0);
    }
}
