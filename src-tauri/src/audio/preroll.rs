use std::collections::VecDeque;

pub const DEFAULT_PREROLL_SECONDS: usize = 2;
pub const DEFAULT_PREROLL_SAMPLES: usize = super::COMMAND_SAMPLE_RATE_HZ as usize * DEFAULT_PREROLL_SECONDS;

#[derive(Debug, Clone)]
pub struct PreRollRingBuffer {
    capacity: usize,
    samples: VecDeque<f32>,
}

impl PreRollRingBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            samples: VecDeque::with_capacity(capacity),
        }
    }

    pub fn two_seconds_16khz() -> Self {
        Self::new(DEFAULT_PREROLL_SAMPLES)
    }

    pub fn capacity(&self) -> usize {
        self.capacity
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

    pub fn push(&mut self, chunk: &[f32]) {
        if self.capacity == 0 || chunk.is_empty() {
            return;
        }
        if chunk.len() >= self.capacity {
            self.samples.clear();
            self.samples
                .extend(chunk[chunk.len() - self.capacity..].iter().copied());
            return;
        }
        let overflow = (self.samples.len() + chunk.len()).saturating_sub(self.capacity);
        for _ in 0..overflow {
            self.samples.pop_front();
        }
        self.samples.extend(chunk.iter().copied());
    }

    pub fn snapshot(&self) -> Vec<f32> {
        self.samples.iter().copied().collect()
    }

    pub fn snapshot_tail(&self, max_samples: usize) -> Vec<f32> {
        let len = self.samples.len();
        let skip = len.saturating_sub(max_samples);
        self.samples.iter().skip(skip).copied().collect()
    }
}

#[inline]
pub fn clamp_unit_pcm(sample: f32) -> f32 {
    if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

pub fn f32_to_i16_pcm(samples: &[f32]) -> Vec<i16> {
    samples
        .iter()
        .map(|&s| (clamp_unit_pcm(s) * 32_767.0).round() as i16)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preroll_retains_latest_two_seconds_in_chronological_order() {
        let mut preroll = PreRollRingBuffer::new(5);
        assert_eq!(preroll.capacity(), 5);
        assert!(preroll.is_empty());

        preroll.push(&[0.1, 0.2, 0.3]);
        assert_eq!(preroll.snapshot(), vec![0.1, 0.2, 0.3]);

        preroll.push(&[0.4, 0.5, 0.6, 0.7]);
        assert_eq!(preroll.len(), 5);
        assert_eq!(preroll.snapshot(), vec![0.3, 0.4, 0.5, 0.6, 0.7]);
        assert_eq!(preroll.snapshot_tail(2), vec![0.6, 0.7]);

        preroll.clear();
        assert!(preroll.is_empty());

        let default_buf = PreRollRingBuffer::two_seconds_16khz();
        assert_eq!(default_buf.capacity(), 32_000);
    }
}
