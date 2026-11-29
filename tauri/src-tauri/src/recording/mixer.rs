//! The one audio track: every source's PCM summed at its volume. Sources run
//! on their own OS clocks, so each feeds a FIFO and the mixer pulls a fixed
//! block from all of them on its own tick, padding a short source with
//! silence and trimming one that runs ahead, which bounds drift.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use super::capture::{AudioInput, CHANNELS, SAMPLE_RATE};

/// The most a source may run ahead of the mixer before its oldest samples go
pub const MAX_BACKLOG_MS: usize = 200;
/// Frames the mixer pulls per tick: 20 ms
pub const BLOCK_FRAMES: usize = SAMPLE_RATE as usize / 50;

const MAX_BACKLOG_SAMPLES: usize = SAMPLE_RATE as usize * CHANNELS as usize * MAX_BACKLOG_MS / 1000;

#[derive(Default)]
pub struct Fifo {
    samples: VecDeque<f32>,
}

impl Fifo {
    pub fn push(&mut self, samples: &[f32]) {
        self.samples.extend(samples);
        let over = self.samples.len().saturating_sub(MAX_BACKLOG_SAMPLES);
        // Whole frames only, so left and right never swap
        let over = over + over % CHANNELS as usize;
        self.samples.drain(..over.min(self.samples.len()));
    }

    /// Adds `out.len()` samples at `volume` into `out`, silence where short.
    fn mix_into(&mut self, out: &mut [f32], volume: f32) {
        let ready = out.len().min(self.samples.len());
        for (slot, sample) in out.iter_mut().zip(self.samples.drain(..ready)) {
            *slot += sample * volume;
        }
    }
}

#[derive(Default)]
pub struct Mixer {
    sources: Vec<(Arc<Mutex<Fifo>>, f32)>,
}

impl Mixer {
    pub fn new() -> Self {
        Self::default()
    }

    /// A new source at `volume` (1.0 is unchanged).
    pub fn input(&mut self, volume: f32) -> AudioInput {
        let fifo = Arc::new(Mutex::new(Fifo::default()));
        self.sources.push((fifo.clone(), volume.clamp(0.0, 2.0)));
        AudioInput(fifo)
    }

    /// One block of `frames` stereo frames, clamped to [-1, 1].
    pub fn pull(&self, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames * CHANNELS as usize];
        for (fifo, volume) in &self.sources {
            fifo.lock().expect("audio fifo").mix_into(&mut out, *volume);
        }
        for sample in &mut out {
            *sample = sample.clamp(-1.0, 1.0);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_sources_at_their_volumes_and_pads_with_silence() {
        let mut mixer = Mixer::new();
        let a = mixer.input(1.0);
        let b = mixer.input(0.5);
        a.push(&[0.25, 0.25, 0.25, 0.25]);
        b.push(&[0.5, 0.5]);
        assert_eq!(mixer.pull(3), vec![0.5, 0.5, 0.25, 0.25, 0.0, 0.0]);
        // Drained: the next block is silence
        assert_eq!(mixer.pull(1), vec![0.0, 0.0]);
    }

    #[test]
    fn clamps_the_sum() {
        let mut mixer = Mixer::new();
        mixer.input(1.0).push(&[0.9, -0.9]);
        mixer.input(1.0).push(&[0.9, -0.9]);
        assert_eq!(mixer.pull(1), vec![1.0, -1.0]);
    }

    #[test]
    fn a_source_running_ahead_loses_its_oldest_whole_frames() {
        let mut mixer = Mixer::new();
        let a = mixer.input(1.0);
        let mut pcm = vec![0.0; MAX_BACKLOG_SAMPLES];
        pcm.extend([0.1, 0.2, 0.3, 0.4]);
        a.push(&pcm);
        let block = mixer.pull(MAX_BACKLOG_SAMPLES / 2);
        assert_eq!(&block[block.len() - 4..], &[0.1, 0.2, 0.3, 0.4]);
    }
}
