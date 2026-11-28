//! Core Audio process tap capture and Audio Queue playback.

use super::{pcm::Chunker, Chunk, CHANNELS, CHUNK_BYTES, MAX_BACKLOG, RATE};
use crossbeam_channel::{Receiver, Sender};
use objc2::rc::autoreleasepool;
use objc2::runtime::{AnyClass, NSObject};
use objc2::AnyThread;
use objc2_audio_toolbox::*;
use objc2_core_audio::*;
use objc2_core_audio_types::*;
use objc2_core_foundation::CFDictionary;
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSUUID};
use std::ffi::{c_void, CStr};
use std::mem::{self, MaybeUninit};
use std::ptr::{self, NonNull};
use std::slice;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const CAPTURE_PERMISSION: &str =
    "Allow Limi to record system audio in System Settings → Privacy & Security.";

fn status(code: i32, operation: &str) -> Result<(), String> {
    if code == 0 {
        Ok(())
    } else {
        Err(format!("{operation} (Core Audio status {code})"))
    }
}

type CreateTap = unsafe extern "C-unwind" fn(Option<&CATapDescription>, *mut AudioObjectID) -> i32;
type DestroyTap = unsafe extern "C-unwind" fn(AudioObjectID) -> i32;

struct Tap {
    id: AudioObjectID,
    destroy: DestroyTap,
}

impl Tap {
    fn open() -> Result<(Self, objc2::rc::Retained<NSUUID>), String> {
        // Resolve just the macOS 14.2 entry points at runtime so playback can
        // work on older releases without loading either symbol at launch.
        let create = unsafe {
            libc::dlsym(
                libc::RTLD_DEFAULT,
                c"AudioHardwareCreateProcessTap".as_ptr(),
            )
        };
        let destroy = unsafe {
            libc::dlsym(
                libc::RTLD_DEFAULT,
                c"AudioHardwareDestroyProcessTap".as_ptr(),
            )
        };
        if create.is_null() || destroy.is_null() || AnyClass::get(c"CATapDescription").is_none() {
            return Err("system audio capture requires macOS 14.2 or later".into());
        }
        let create: CreateTap = unsafe { mem::transmute(create) };
        let destroy: DestroyTap = unsafe { mem::transmute(destroy) };
        let pid = unsafe { libc::getpid() };
        let own_process = unsafe {
            property::<AudioObjectID>(
                kAudioObjectSystemObject as AudioObjectID,
                kAudioHardwarePropertyTranslatePIDToProcessObject,
                Some(&pid),
            )
        };
        let excluded: Vec<_> = own_process
            .into_iter()
            .filter(|id| *id != kAudioObjectUnknown as AudioObjectID)
            .map(NSNumber::numberWithUnsignedInt)
            .collect();
        let processes = NSArray::from_retained_slice(&excluded);
        let uuid = NSUUID::new();
        let mut id = 0;
        let result = unsafe {
            let description = CATapDescription::initStereoGlobalTapButExcludeProcesses(
                CATapDescription::alloc(),
                &processes,
            );
            description.setName(&NSString::from_str("Limi"));
            description.setPrivate(true);
            description.setUUID(&uuid);
            create(Some(&description), &mut id)
        };
        status(result, "cannot create the macOS system audio tap")
            .map_err(|error| format!("{error}. {CAPTURE_PERMISSION}"))?;
        Ok((Self { id, destroy }, uuid))
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        unsafe { (self.destroy)(self.id) };
    }
}

// Safety: T must match the plain-data type documented for the selector.
unsafe fn property<T: Copy>(
    device: AudioObjectID,
    selector: AudioObjectPropertySelector,
    qualifier: Option<&libc::pid_t>,
) -> Result<T, String> {
    let mut address = AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut data = MaybeUninit::<T>::uninit();
    let mut size = mem::size_of::<T>() as u32;
    let (qualifier_size, qualifier_data) = qualifier.map_or((0, ptr::null()), |pid| {
        (mem::size_of_val(pid) as u32, ptr::from_ref(pid).cast())
    });
    let code = unsafe {
        AudioObjectGetPropertyData(
            device,
            NonNull::from(&mut address),
            qualifier_size,
            qualifier_data,
            NonNull::from(&mut size),
            NonNull::from(&mut data).cast(),
        )
    };
    status(code, "cannot read a macOS audio device property")?;
    if size != mem::size_of::<T>() as u32 {
        return Err("macOS returned an invalid audio device property".into());
    }
    Ok(unsafe { data.assume_init() })
}

struct Aggregate(AudioObjectID);

impl Aggregate {
    fn open(tap_uid: &NSUUID) -> Result<Self, String> {
        let uid = tap_uid.UUIDString();
        let aggregate_uid = NSUUID::new().UUIDString();
        let name = NSString::from_str("Limi system audio");
        let yes = NSNumber::numberWithBool(true);
        let tap = description(
            [kAudioSubTapUIDKey, kAudioSubTapDriftCompensationKey],
            &[&*uid, &*yes],
        );
        let taps = NSArray::from_slice(&[&*tap]);
        let aggregate = description(
            [
                kAudioAggregateDeviceNameKey,
                kAudioAggregateDeviceUIDKey,
                kAudioAggregateDeviceIsPrivateKey,
                kAudioAggregateDeviceTapAutoStartKey,
                kAudioAggregateDeviceTapListKey,
            ],
            &[&*name, &*aggregate_uid, &*yes, &*yes, &*taps],
        );
        let mut device = 0;
        let cf_dictionary: &CFDictionary<NSString, NSObject> = aggregate.as_ref();
        let code = unsafe {
            AudioHardwareCreateAggregateDevice(
                cf_dictionary.as_opaque(),
                NonNull::from(&mut device),
            )
        };
        status(code, "cannot create the macOS system audio capture device")
            .map_err(|error| format!("{error}. {CAPTURE_PERMISSION}"))?;
        Ok(Self(device))
    }
}

impl Drop for Aggregate {
    fn drop(&mut self) {
        unsafe { AudioHardwareDestroyAggregateDevice(self.0) };
    }
}

fn description(
    keys: impl IntoIterator<Item = &'static CStr>,
    values: &[&NSObject],
) -> objc2::rc::Retained<NSDictionary<NSString, NSObject>> {
    let keys: Vec<_> = keys
        .into_iter()
        .map(|key| NSString::from_str(key.to_str().unwrap()))
        .collect();
    let keys: Vec<_> = keys.iter().map(|key| &**key).collect();
    NSDictionary::from_slices(&keys, values)
}

pub(super) struct Capture {
    device: Aggregate,
    tap: Tap,
    callback: AudioDeviceIOProcID,
    context: *mut Mutex<Chunker>,
    chunks: Receiver<Chunk>,
    format: AudioStreamBasicDescription,
    next_format_check: Instant,
}

impl Capture {
    pub(super) fn open() -> Result<Self, String> {
        autoreleasepool(|_| Self::open_tap())
    }

    fn open_tap() -> Result<Self, String> {
        let (tap, uid) = Tap::open()?;
        let format: AudioStreamBasicDescription =
            unsafe { property(tap.id, kAudioTapPropertyFormat, None)? };
        let rate = format.mSampleRate;
        let flags = format.mFormatFlags;
        if format.mFormatID != kAudioFormatLinearPCM
            || flags & kAudioFormatFlagIsFloat == 0
            || flags & kAudioFormatFlagIsBigEndian != 0
            || format.mBitsPerChannel != 32
            || format.mChannelsPerFrame != u32::from(CHANNELS)
            || format.mBytesPerFrame
                != if flags & kAudioFormatFlagIsNonInterleaved != 0 {
                    4
                } else {
                    8
                }
            || !(8_000.0..=384_000.0).contains(&rate)
        {
            return Err("macOS returned an unsupported system audio tap format".into());
        }
        let device = Aggregate::open(&uid)?;
        let (sender, chunks) = crossbeam_channel::bounded(MAX_BACKLOG);
        // The callback holds this pointer until the device unregisters it.
        let context = Box::into_raw(Box::new(Mutex::new(Chunker::new(
            rate.round() as u32,
            sender,
        ))));
        let mut capture = Self {
            device,
            tap,
            callback: None,
            context,
            chunks,
            format,
            next_format_check: Instant::now() + Duration::from_secs(1),
        };
        let code = unsafe {
            AudioDeviceCreateIOProcID(
                capture.device.0,
                Some(tap_callback),
                context.cast(),
                NonNull::from(&mut capture.callback),
            )
        };
        status(code, "cannot configure the macOS system audio tap")?;
        let code = unsafe { AudioDeviceStart(capture.device.0, capture.callback) };
        status(code, "cannot start macOS system audio capture")
            .map_err(|error| format!("{error}. {CAPTURE_PERMISSION}"))?;
        Ok(capture)
    }

    pub(super) fn read(&mut self, chunk: &mut Chunk) -> Result<bool, String> {
        if Instant::now() >= self.next_format_check {
            let format: AudioStreamBasicDescription =
                unsafe { property(self.tap.id, kAudioTapPropertyFormat, None)? };
            if format != self.format {
                return Err("the macOS system audio tap format changed".into());
            }
            self.next_format_check = Instant::now() + Duration::from_secs(1);
        }
        match self.chunks.try_recv() {
            Ok(next) => {
                *chunk = next;
                Ok(true)
            }
            Err(crossbeam_channel::TryRecvError::Empty) => Ok(false),
            Err(crossbeam_channel::TryRecvError::Disconnected) => {
                Err("macOS system audio tap stopped".into())
            }
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe {
            if self.callback.is_some() {
                let _ = AudioDeviceStop(self.device.0, self.callback);
                if AudioDeviceDestroyIOProcID(self.device.0, self.callback) != 0 {
                    // Keep the context alive if Core Audio could not unregister the callback.
                    return;
                }
            }
            drop(Box::from_raw(self.context));
        }
    }
}

unsafe extern "C-unwind" fn tap_callback(
    _device: AudioObjectID,
    _now: NonNull<AudioTimeStamp>,
    input: NonNull<AudioBufferList>,
    _input_time: NonNull<AudioTimeStamp>,
    _output: NonNull<AudioBufferList>,
    _output_time: NonNull<AudioTimeStamp>,
    context: *mut c_void,
) -> i32 {
    // The aggregate owns one stereo tap. Core Audio provides either one
    // interleaved buffer or two single-channel buffers for this callback.
    unsafe {
        let input = input.as_ptr();
        let buffers = ptr::addr_of!((*input).mBuffers).cast::<AudioBuffer>();
        let context = &*context.cast::<Mutex<Chunker>>();
        let Ok(mut chunker) = context.try_lock() else {
            return 0;
        };
        match (*input).mNumberBuffers {
            1 if (*buffers).mNumberChannels == 2 => {
                for frame in samples(&*buffers).chunks_exact(2) {
                    chunker.push([frame[0], frame[1]]);
                }
            }
            2 if (*buffers).mNumberChannels == 1 && (*buffers.add(1)).mNumberChannels == 1 => {
                for (&left, &right) in samples(&*buffers).iter().zip(samples(&*buffers.add(1))) {
                    chunker.push([left, right]);
                }
            }
            _ => {}
        }
    }
    0
}

unsafe fn samples(buffer: &AudioBuffer) -> &[f32] {
    if buffer.mData.is_null() {
        &[]
    } else {
        unsafe {
            slice::from_raw_parts(
                buffer.mData.cast(),
                buffer.mDataByteSize as usize / mem::size_of::<f32>(),
            )
        }
    }
}

struct PlaybackContext {
    chunks: Receiver<Chunk>,
    error: AtomicI32,
}

pub(super) struct Player {
    queue: AudioQueueRef,
    context: *mut PlaybackContext,
    sender: Sender<Chunk>,
}

impl Player {
    pub(super) fn open() -> Result<Self, String> {
        let (sender, chunks) = crossbeam_channel::bounded(MAX_BACKLOG / 2);
        // The callback holds this pointer until the queue is disposed.
        let context = Box::into_raw(Box::new(PlaybackContext {
            chunks,
            error: AtomicI32::new(0),
        }));
        let mut player = Self {
            queue: ptr::null_mut(),
            context,
            sender,
        };
        let frame_bytes = u32::from(CHANNELS) * 2;
        let mut format = AudioStreamBasicDescription {
            mSampleRate: f64::from(RATE),
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
            mBytesPerPacket: frame_bytes,
            mFramesPerPacket: 1,
            mBytesPerFrame: frame_bytes,
            mChannelsPerFrame: u32::from(CHANNELS),
            mBitsPerChannel: 16,
            mReserved: 0,
        };
        unsafe {
            let code = AudioQueueNewOutput(
                NonNull::from(&mut format),
                Some(output_callback),
                context.cast(),
                None,
                None,
                0,
                NonNull::from(&mut player.queue),
            );
            status(
                code,
                "cannot open the macOS audio output. Check the sound output device",
            )?;
            // Two buffers keep the queue running through short network gaps.
            for _ in 0..2 {
                let mut buffer = ptr::null_mut();
                let code = AudioQueueAllocateBuffer(
                    player.queue,
                    CHUNK_BYTES as u32,
                    NonNull::from(&mut buffer),
                );
                status(code, "cannot allocate the macOS playback buffer")?;
                let code = enqueue(player.queue, buffer, &[0; CHUNK_BYTES]);
                status(code, "cannot queue macOS playback")?;
            }
            status(
                AudioQueueStart(player.queue, ptr::null()),
                "cannot start macOS playback",
            )?;
        }
        Ok(player)
    }

    pub(super) fn write(&mut self, chunk: &Chunk) -> Result<(), String> {
        let error = unsafe { (*self.context).error.load(Ordering::Relaxed) };
        status(error, "macOS audio playback stopped")?;
        let _ = self.sender.try_send(*chunk);
        Ok(())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            if !self.queue.is_null() && AudioQueueDispose(self.queue, true) != 0 {
                // Keep the context alive if Core Audio could not dispose of the queue.
                return;
            }
            drop(Box::from_raw(self.context));
        }
    }
}

unsafe fn enqueue(queue: AudioQueueRef, buffer: AudioQueueBufferRef, chunk: &Chunk) -> i32 {
    unsafe {
        ptr::copy_nonoverlapping(
            chunk.as_ptr(),
            (*buffer).mAudioData.as_ptr().cast(),
            CHUNK_BYTES,
        );
        (*buffer).mAudioDataByteSize = CHUNK_BYTES as u32;
        AudioQueueEnqueueBuffer(queue, buffer, 0, ptr::null())
    }
}

unsafe extern "C-unwind" fn output_callback(
    context: *mut c_void,
    queue: AudioQueueRef,
    buffer: AudioQueueBufferRef,
) {
    unsafe {
        let context = &*context.cast::<PlaybackContext>();
        let chunk = context.chunks.try_recv().unwrap_or([0; CHUNK_BYTES]);
        let code = enqueue(queue, buffer, &chunk);
        if code != 0 {
            context.error.store(code, Ordering::Relaxed);
        }
    }
}
