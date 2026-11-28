//! PulseAudio and PipeWire system audio.

use super::{Chunk, CHANNELS, RATE};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

const PLAY_LATENCY_MS: u32 = 60;
const CAPTURE_COMMANDS: &str = "capture requires parec or pw-record";
const PLAYBACK_COMMANDS: &str = "playback requires pacat or pw-play";

fn spawn_capture() -> Option<Child> {
    let tries: [(&str, Vec<String>); 2] = [
        (
            "parec",
            vec![
                "-d".into(),
                "@DEFAULT_MONITOR@".into(),
                "--format=s16le".into(),
                format!("--rate={RATE}"),
                format!("--channels={CHANNELS}"),
                "--latency-msec=20".into(),
                "--client-name=Limi".into(),
            ],
        ),
        (
            "pw-record",
            vec![
                "-P".into(),
                "stream.capture.sink=true".into(),
                "--format".into(),
                "s16".into(),
                "--rate".into(),
                RATE.to_string(),
                "--channels".into(),
                CHANNELS.to_string(),
                "-".into(),
            ],
        ),
    ];
    for (prog, args) in tries {
        if let Ok(mut c) = Command::new(prog)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            if c.stdout
                .as_ref()
                .is_some_and(|out| nonblocking(out.as_raw_fd()))
            {
                return Some(c);
            }
            stop(&mut c);
        }
    }
    None
}

fn spawn_player() -> Option<(Child, ChildStdin)> {
    let tries: [(&str, Vec<String>); 2] = [
        (
            "pacat",
            vec![
                "--playback".into(),
                "--format=s16le".into(),
                format!("--rate={RATE}"),
                format!("--channels={CHANNELS}"),
                format!("--latency-msec={PLAY_LATENCY_MS}"),
                "--client-name=Limi".into(),
                "--stream-name=Remote computer audio".into(),
            ],
        ),
        (
            "pw-play",
            vec![
                "--format".into(),
                "s16".into(),
                "--rate".into(),
                RATE.to_string(),
                "--channels".into(),
                CHANNELS.to_string(),
                "--latency".into(),
                format!("{PLAY_LATENCY_MS}ms"),
                "-".into(),
            ],
        ),
    ];
    for (prog, args) in tries {
        if let Ok(mut c) = Command::new(prog)
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(stdin) = c.stdin.take() {
                if nonblocking(stdin.as_raw_fd()) {
                    return Some((c, stdin));
                }
            }
            stop(&mut c);
        }
    }
    None
}

fn nonblocking(fd: RawFd) -> bool {
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        flags >= 0 && libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) >= 0
    }
}

fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

pub(super) struct Capture {
    child: Child,
    stdout: ChildStdout,
    filled: usize,
}

impl Capture {
    pub(super) fn open() -> Result<Self, String> {
        let mut child = spawn_capture().ok_or(CAPTURE_COMMANDS)?;
        // spawn_capture only succeeds with a nonblocking pipe.
        let stdout = child.stdout.take().unwrap();
        Ok(Self {
            child,
            stdout,
            filled: 0,
        })
    }

    pub(super) fn read(&mut self, chunk: &mut Chunk) -> Result<bool, String> {
        while self.filled < chunk.len() {
            match self.stdout.read(&mut chunk[self.filled..]) {
                Ok(0) => {
                    return Err(
                        "capture process ended. Check the audio server and its default output"
                            .into(),
                    )
                }
                Ok(bytes) => self.filled += bytes,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(format!("capture pipe: {error}")),
            }
        }
        self.filled = 0;
        Ok(true)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        stop(&mut self.child);
    }
}

pub(super) struct Player {
    child: Child,
    stdin: ChildStdin,
}

impl Player {
    pub(super) fn open() -> Result<Self, String> {
        let (child, stdin) = spawn_player().ok_or(PLAYBACK_COMMANDS)?;
        Ok(Self { child, stdin })
    }

    pub(super) fn write(&mut self, chunk: &Chunk) -> Result<(), String> {
        // A nonblocking Linux pipe writes up to PIPE_BUF (4096) atomically.
        match self.stdin.write(chunk) {
            Ok(bytes) if bytes == chunk.len() => Ok(()),
            Ok(_) => Err("playback pipe accepted a partial audio chunk".into()),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                Ok(())
            }
            Err(error) => Err(format!("playback pipe: {error}")),
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        stop(&mut self.child);
    }
}
