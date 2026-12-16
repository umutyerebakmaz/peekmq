use std::collections::VecDeque;

/// A value sampled over time, keeping only the most recent `window` seconds.
///
/// Times are seconds since any fixed origin the caller picks (the app uses
/// the moment it connected), which keeps this type free of clocks and easy
/// to test.
#[derive(Clone, Debug)]
pub struct MetricHistory {
    window: f64,
    samples: VecDeque<(f64, f64)>,
}

impl MetricHistory {
    pub fn new(window_secs: f64) -> Self {
        Self {
            window: window_secs,
            samples: VecDeque::new(),
        }
    }

    /// Adds a sample and drops those older than the window.
    /// Samples must arrive in time order; an out-of-order one is ignored.
    pub fn push(&mut self, at: f64, value: f64) {
        if self.samples.back().is_some_and(|&(last, _)| at < last) {
            return;
        }
        self.samples.push_back((at, value));
        while self
            .samples
            .front()
            .is_some_and(|&(t, _)| at - t > self.window)
        {
            self.samples.pop_front();
        }
    }

    pub fn latest(&self) -> Option<f64> {
        self.samples.back().map(|&(_, v)| v)
    }

    /// `(time, value)` pairs, oldest first.
    pub fn samples(&self) -> impl ExactSizeIterator<Item = (f64, f64)> + '_ {
        self.samples.iter().copied()
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_the_window() {
        let mut h = MetricHistory::new(60.0);
        for t in 0..=90 {
            h.push(t as f64, t as f64 * 2.0);
        }
        let first = h.samples().next().unwrap();
        assert_eq!(first, (30.0, 60.0));
        assert_eq!(h.latest(), Some(180.0));
        assert_eq!(h.len(), 61);
    }

    #[test]
    fn ignores_out_of_order_samples() {
        let mut h = MetricHistory::new(60.0);
        h.push(10.0, 1.0);
        h.push(5.0, 2.0);
        assert_eq!(h.len(), 1);
        assert_eq!(h.latest(), Some(1.0));
    }

    #[test]
    fn clear_empties() {
        let mut h = MetricHistory::new(60.0);
        h.push(1.0, 1.0);
        h.clear();
        assert!(h.is_empty());
        assert_eq!(h.latest(), None);
    }
}
