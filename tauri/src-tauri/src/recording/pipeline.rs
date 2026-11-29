//! The audio half of a capture: one thread that pulls the mixer every 20 ms,
//! encodes the block to AAC and hands the frames to the mux thread with
//! timestamps counted from the samples, so the track never drifts from its
//! own sample clock.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::capture::{AacEncoder, MuxSink, Packet, SAMPLE_RATE};
use super::mixer::{BLOCK_FRAMES, Mixer};

/// Samples per AAC-LC frame.
const AAC_FRAME: i64 = 1024;

pub struct AudioPipeline {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl AudioPipeline {
    /// Starts the tick. The first frame's timestamp is the time since `t0`
    /// when the thread starts; each later frame adds 1024 samples.
    pub fn start(
        mixer: Mixer,
        mut encoder: Box<dyn AacEncoder>,
        sink: MuxSink,
        t0: Instant,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let thread = std::thread::Builder::new()
            .name("bmt-audio-mix".into())
            .spawn(move || {
                sink.audio_format(encoder.format());
                let start = Instant::now();
                let origin_us = start.duration_since(t0).as_micros() as i64;
                let block = Duration::from_millis(20);
                let mut frames: i64 = 0;
                let mut tick: u32 = 0;
                while !stopping.load(Ordering::SeqCst) {
                    tick += 1;
                    let due = start + block * tick;
                    if let Some(wait) = due.checked_duration_since(Instant::now()) {
                        std::thread::sleep(wait);
                    }
                    let pcm = mixer.pull(BLOCK_FRAMES);
                    let Ok(encoded) = encoder.encode(&pcm) else {
                        continue;
                    };
                    for data in encoded {
                        let pts_us =
                            origin_us + frames * AAC_FRAME * 1_000_000 / i64::from(SAMPLE_RATE);
                        frames += 1;
                        sink.audio(Packet {
                            pts_us,
                            keyframe: true,
                            data,
                        });
                    }
                }
            })
            .expect("spawn the audio mix thread");
        Self {
            stop,
            thread: Some(thread),
        }
    }

    /// Stops the tick and waits for its last frames to reach the sink. Safe
    /// to call twice.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
    }
}

impl Drop for AudioPipeline {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;
    use crate::recording::capture::{AudioFormat, CaptureError, MuxMessage};

    /// One "frame" per 1024 samples pulled, carrying how many were nonzero.
    struct CountingEncoder(Vec<f32>);

    impl AacEncoder for CountingEncoder {
        fn format(&self) -> AudioFormat {
            AudioFormat {
                sample_rate: 48_000,
                channels: 2,
                asc: vec![0x11, 0x90],
            }
        }
        fn encode(&mut self, pcm: &[f32]) -> Result<Vec<Vec<u8>>, CaptureError> {
            self.0.extend_from_slice(pcm);
            let mut out = Vec::new();
            while self.0.len() >= 2048 {
                let frame: Vec<f32> = self.0.drain(..2048).collect();
                out.push(vec![frame.iter().filter(|s| **s != 0.0).count() as u8]);
            }
            Ok(out)
        }
    }

    #[test]
    fn frames_follow_the_sample_clock_after_the_format() {
        let (tx, rx) = mpsc::channel();
        let mut mixer = Mixer::new();
        mixer.input(1.0).push(&[0.5; 20]);
        let t0 = Instant::now();
        let mut pipeline = AudioPipeline::start(
            mixer,
            Box::new(CountingEncoder(Vec::new())),
            MuxSink::new(tx),
            t0,
        );
        std::thread::sleep(Duration::from_millis(150));
        pipeline.stop();
        let messages: Vec<MuxMessage> = rx.try_iter().collect();
        assert!(matches!(messages[0], MuxMessage::AudioFormat(_)));
        let packets: Vec<&Packet> = messages[1..]
            .iter()
            .map(|m| match m {
                MuxMessage::Audio(p) => p,
                other => panic!("{other:?}"),
            })
            .collect();
        assert!(packets.len() >= 4, "{} frames in 150 ms", packets.len());
        assert_eq!(packets[0].data, vec![20]);
        // Counted from samples, not ticks: frame n starts n * 1024 / 48 kHz in
        for (n, packet) in packets.iter().enumerate() {
            let n = n as i64;
            assert_eq!(
                packet.pts_us - packets[0].pts_us,
                n * 1024 * 1_000_000 / 48_000
            );
        }
    }
}
