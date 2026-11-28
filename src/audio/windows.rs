//! Shared-mode WASAPI capture and playback on the default render endpoint.

use super::{pcm::Chunker, Chunk, CHANNELS, CHUNK_BYTES, MAX_BACKLOG, RATE};
use crossbeam_channel::Receiver;
use std::ptr::{self, NonNull};
use std::slice;
use windows::core::Result as WinResult;
use windows::Win32::Media::{Audio::*, KernelStreaming::*, Multimedia::*};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};

const FRAME_BYTES: usize = CHANNELS as usize * 2;
const CHUNK_FRAMES: u32 = (CHUNK_BYTES / FRAME_BYTES) as u32;
const BUFFER_DURATION: i64 = 60 * 10_000;

struct Com;

impl Com {
    fn initialize() -> WinResult<Self> {
        // Each WASAPI stream lives on a dedicated worker for its whole lifetime.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn default_client() -> WinResult<IAudioClient> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
        device.Activate(CLSCTX_ALL, None)
    }
}

struct MixFormat(NonNull<WAVEFORMATEX>);

impl Drop for MixFormat {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.as_ptr().cast())) };
    }
}

enum Sample {
    Float,
    Unsigned8,
    Signed16,
    Signed24,
    Signed32,
}

impl Sample {
    fn decode(&self, bytes: &[u8]) -> f32 {
        match self {
            Self::Float => f32::from_le_bytes(bytes.try_into().unwrap()),
            Self::Unsigned8 => (f32::from(bytes[0]) - 128.0) / 128.0,
            Self::Signed16 => f32::from(i16::from_le_bytes(bytes.try_into().unwrap())) / 32768.0,
            Self::Signed24 => {
                i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]]) as f32 / 2147483648.0
            }
            Self::Signed32 => i32::from_le_bytes(bytes.try_into().unwrap()) as f32 / 2147483648.0,
        }
    }
}

struct CaptureFormat {
    rate: u32,
    sample: Sample,
    sample_bytes: usize,
    gains: Vec<[f32; 2]>,
}

impl CaptureFormat {
    fn from_mix(format: &MixFormat) -> Option<Self> {
        let basic = unsafe { format.0.as_ptr().read_unaligned() };
        let channels = usize::from(basic.nChannels);
        let (tag, channel_mask) = if u32::from(basic.wFormatTag) == WAVE_FORMAT_EXTENSIBLE {
            if basic.cbSize < 22 {
                return None;
            }
            let extended = unsafe {
                format
                    .0
                    .cast::<WAVEFORMATEXTENSIBLE>()
                    .as_ptr()
                    .read_unaligned()
            };
            let tag = match extended.SubFormat {
                KSDATAFORMAT_SUBTYPE_PCM => WAVE_FORMAT_PCM,
                KSDATAFORMAT_SUBTYPE_IEEE_FLOAT => WAVE_FORMAT_IEEE_FLOAT,
                _ => return None,
            };
            (tag, extended.dwChannelMask)
        } else {
            (u32::from(basic.wFormatTag), 0)
        };
        let sample = match (tag, basic.wBitsPerSample) {
            (WAVE_FORMAT_IEEE_FLOAT, 32) => Sample::Float,
            (WAVE_FORMAT_PCM, 8) => Sample::Unsigned8,
            (WAVE_FORMAT_PCM, 16) => Sample::Signed16,
            (WAVE_FORMAT_PCM, 24) => Sample::Signed24,
            (WAVE_FORMAT_PCM, 32) => Sample::Signed32,
            _ => return None,
        };
        let rate = basic.nSamplesPerSec;
        let sample_bytes = usize::from(basic.wBitsPerSample) / 8;
        if !(8_000..=384_000).contains(&rate)
            || !(1..=32).contains(&channels)
            || usize::from(basic.nBlockAlign) != channels * sample_bytes
        {
            return None;
        }
        let gains = if channels == 1 {
            vec![[1.0, 1.0]]
        } else if channel_mask.count_ones() as usize == channels {
            (0..32)
                .map(|index| 1 << index)
                .filter(|speaker| channel_mask & speaker != 0)
                .map(speaker_gains)
                .collect()
        } else {
            // An unspecified channel mask follows device order.
            let mut gains = vec![[0.5, 0.5]; channels];
            gains[0] = [1.0, 0.0];
            gains[1] = [0.0, 1.0];
            gains
        };
        Some(Self {
            rate,
            sample,
            sample_bytes,
            gains,
        })
    }

    fn frame_bytes(&self) -> usize {
        self.gains.len() * self.sample_bytes
    }

    fn stereo(&self, bytes: &[u8]) -> [f32; 2] {
        let mut frame = [0.0, 0.0];
        for (sample, [left, right]) in bytes.chunks_exact(self.sample_bytes).zip(&self.gains) {
            let value = self.sample.decode(sample);
            frame[0] += value * left;
            frame[1] += value * right;
        }
        frame
    }
}

fn speaker_gains(speaker: u32) -> [f32; 2] {
    let attenuated = std::f32::consts::FRAC_1_SQRT_2;
    match speaker {
        SPEAKER_FRONT_LEFT => [1.0, 0.0],
        SPEAKER_FRONT_RIGHT => [0.0, 1.0],
        SPEAKER_BACK_LEFT | SPEAKER_SIDE_LEFT | SPEAKER_FRONT_LEFT_OF_CENTER => [attenuated, 0.0],
        SPEAKER_BACK_RIGHT | SPEAKER_SIDE_RIGHT | SPEAKER_FRONT_RIGHT_OF_CENTER => {
            [0.0, attenuated]
        }
        SPEAKER_FRONT_CENTER | SPEAKER_BACK_CENTER => [attenuated; 2],
        SPEAKER_LOW_FREQUENCY => [0.0; 2],
        _ => [0.5; 2],
    }
}

pub(super) struct Capture {
    reader: IAudioCaptureClient,
    client: IAudioClient,
    format: CaptureFormat,
    chunker: Chunker,
    chunks: Receiver<Chunk>,
    _com: Com,
}

impl Capture {
    pub(super) fn open() -> Result<Self, String> {
        Self::open_wasapi().map_err(|error| {
            format!("cannot capture the Windows default output. Check the sound output device ({error})")
        })
    }

    fn open_wasapi() -> WinResult<Self> {
        unsafe {
            let com = Com::initialize()?;
            let client = default_client()?;
            let invalid_format = || {
                windows::core::Error::new(
                    AUDCLNT_E_UNSUPPORTED_FORMAT,
                    "Unsupported WASAPI output mix format",
                )
            };
            let mix = MixFormat(NonNull::new(client.GetMixFormat()?).ok_or_else(invalid_format)?);
            let format = CaptureFormat::from_mix(&mix).ok_or_else(invalid_format)?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                BUFFER_DURATION,
                0,
                mix.0.as_ptr(),
                None,
            )?;
            let reader = client.GetService()?;
            let (sender, chunks) = crossbeam_channel::bounded(MAX_BACKLOG);
            let chunker = Chunker::new(format.rate, sender);
            client.Start()?;
            Ok(Self {
                reader,
                client,
                format,
                chunker,
                chunks,
                _com: com,
            })
        }
    }

    pub(super) fn read(&mut self, chunk: &mut Chunk) -> Result<bool, String> {
        for _ in 0..MAX_BACKLOG {
            if let Ok(next) = self.chunks.try_recv() {
                *chunk = next;
                return Ok(true);
            }
            if !self
                .read_packet()
                .map_err(|error| format!("Windows audio capture stopped ({error})"))?
            {
                break;
            }
        }
        Ok(false)
    }

    fn read_packet(&mut self) -> WinResult<bool> {
        unsafe {
            if self.reader.GetNextPacketSize()? == 0 {
                return Ok(false);
            }
            let mut data = ptr::null_mut();
            let mut frames = 0;
            let mut flags = 0;
            self.reader
                .GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            if flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 {
                self.chunker.reset();
            }
            if data.is_null() || flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                for _ in 0..frames {
                    self.chunker.push([0.0, 0.0]);
                }
            } else {
                let size = self.format.frame_bytes();
                let bytes = slice::from_raw_parts(data, frames as usize * size);
                for frame in bytes.chunks_exact(size) {
                    self.chunker.push(self.format.stereo(frame));
                }
            }
            self.reader.ReleaseBuffer(frames)?;
            Ok(frames != 0)
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

pub(super) struct Player {
    writer: IAudioRenderClient,
    client: IAudioClient,
    capacity: u32,
    started: bool,
    _com: Com,
}

impl Player {
    pub(super) fn open() -> Result<Self, String> {
        Self::open_wasapi().map_err(|error| {
            format!("cannot play audio on the Windows default output. Check the sound output device ({error})")
        })
    }

    fn open_wasapi() -> WinResult<Self> {
        unsafe {
            let com = Com::initialize()?;
            let client = default_client()?;
            let format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: CHANNELS,
                nSamplesPerSec: RATE,
                nAvgBytesPerSec: RATE * FRAME_BYTES as u32,
                nBlockAlign: FRAME_BYTES as u16,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                BUFFER_DURATION,
                0,
                &format,
                None,
            )?;
            let writer = client.GetService()?;
            let capacity = client.GetBufferSize()?;
            Ok(Self {
                writer,
                client,
                capacity,
                started: false,
                _com: com,
            })
        }
    }

    pub(super) fn write(&mut self, chunk: &Chunk) -> Result<(), String> {
        self.write_wasapi(chunk)
            .map_err(|error| format!("Windows audio playback stopped ({error})"))
    }

    fn write_wasapi(&mut self, chunk: &Chunk) -> WinResult<()> {
        unsafe {
            let queued = self.client.GetCurrentPadding()?;
            if self.capacity.saturating_sub(queued) < CHUNK_FRAMES || queued >= 2 * CHUNK_FRAMES {
                return Ok(());
            }
            let buffer = self.writer.GetBuffer(CHUNK_FRAMES)?;
            ptr::copy_nonoverlapping(chunk.as_ptr(), buffer, chunk.len());
            self.writer.ReleaseBuffer(CHUNK_FRAMES, 0)?;
            if !self.started {
                self.client.Start()?;
                self.started = true;
            }
            Ok(())
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}
