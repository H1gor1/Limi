use super::{Chunk, CHUNK_BYTES, RATE};
use crossbeam_channel::Sender;

/// Converts native stereo frames into the fixed-size PCM chunks on the wire.
/// The fractional input position carries across device buffers.
pub(super) struct Chunker {
    sender: Sender<Chunk>,
    chunk: Chunk,
    filled: usize,
    input_rate: u32,
    phase: u32,
    previous: Option<[f32; 2]>,
}

impl Chunker {
    pub(super) fn new(input_rate: u32, sender: Sender<Chunk>) -> Self {
        Self {
            sender,
            chunk: [0; CHUNK_BYTES],
            filled: 0,
            input_rate,
            phase: input_rate,
            previous: None,
        }
    }

    #[cfg(target_os = "windows")]
    pub(super) fn reset(&mut self) {
        self.filled = 0;
        self.phase = self.input_rate;
        self.previous = None;
    }

    pub(super) fn push(&mut self, frame: [f32; 2]) {
        let frame = frame.map(|sample| if sample.is_finite() { sample } else { 0.0 });
        if self.input_rate == RATE {
            self.write(frame);
        } else if let Some(previous) = self.previous.replace(frame) {
            while self.phase <= RATE {
                let fraction = self.phase as f32 / RATE as f32;
                self.write([
                    previous[0] + (frame[0] - previous[0]) * fraction,
                    previous[1] + (frame[1] - previous[1]) * fraction,
                ]);
                self.phase += self.input_rate;
            }
            self.phase -= RATE;
        } else {
            self.write(frame);
        }
    }

    fn write(&mut self, frame: [f32; 2]) {
        for sample in frame {
            let sample = (sample * 32768.0).round().clamp(-32768.0, 32767.0) as i16;
            self.chunk[self.filled..self.filled + 2].copy_from_slice(&sample.to_le_bytes());
            self.filled += 2;
        }
        if self.filled == CHUNK_BYTES {
            let _ = self.sender.try_send(self.chunk);
            self.filled = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_resamples_into_bounded_wire_chunks() {
        for input_rate in [44_100, RATE, 96_000] {
            let (sender, receiver) = crossbeam_channel::bounded(2);
            let mut chunker = Chunker::new(input_rate, sender);
            let mut received = 0;
            // The last interpolated frame can need one following input frame.
            for _ in 0..=input_rate {
                chunker.push([0.5, -0.25]);
                if let Ok(chunk) = receiver.try_recv() {
                    received += 1;
                    assert!(chunk.chunks_exact(4).all(|frame| frame == [0, 64, 0, 224]));
                }
            }
            assert_eq!(received, 50);

            for _ in 0..input_rate / 10 {
                chunker.push([0.5, -0.25]);
            }
            assert_eq!(receiver.len(), 2);
        }
    }
}
