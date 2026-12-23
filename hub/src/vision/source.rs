//! Live frames: ffmpeg decodes the camera's restream from go2rtc (already
//! running and preloaded for the garage camera, so the NVR sees no extra
//! session) to raw BGR frames on its stdout.

use std::path::Path;
use std::process::Stdio;

use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStdout, Command};

use super::frame::{Gray, H, W};

/// go2rtc's RTSP restream of a camera (its `rtsp.listen` in
/// config/go2rtc.yaml).
pub fn restream_url(camera: &str) -> String {
    format!("rtsp://127.0.0.1:18554/{camera}")
}

/// ffmpeg's arguments to decode `input` to raw 352x288 BGR frames on stdout.
pub fn decode_args(input: &str, live: bool) -> Vec<String> {
    let mut args: Vec<&str> = vec!["-hide_banner", "-loglevel", "error", "-nostdin"];
    if live {
        args.extend([
            "-fflags",
            "nobuffer",
            "-flags",
            "low_delay",
            "-rtsp_transport",
            "tcp",
            "-timeout",
            "5000000",
        ]);
    }
    let size = format!("{W}x{H}");
    let mut args: Vec<String> = args.into_iter().map(String::from).collect();
    args.extend(
        [
            "-i",
            input,
            "-map",
            "0:v:0",
            "-an",
            "-fps_mode",
            "passthrough",
            "-f",
            "rawvideo",
        ]
        .map(String::from),
    );
    args.extend([
        "-pix_fmt".into(),
        "bgr24".into(),
        "-s".into(),
        size,
        "pipe:1".into(),
    ]);
    args
}

/// ffmpeg's arguments to copy the live `input`, not decoded, as Matroska on
/// stdout, each frame stamped with its arrival time (Unix), as
/// vision-lab/record.ps1 does. One frame per cluster, so every keyframe
/// starts one and a clip can be cut there (ffmpeg otherwise packs a quiet
/// scene's keyframes inside clusters).
pub fn record_args(input: &str) -> Vec<String> {
    [
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-use_wallclock_as_timestamps",
        "1",
        "-rtsp_transport",
        "tcp",
        "-timeout",
        "5000000",
        "-i",
        input,
        "-map",
        "0:v:0",
        "-c",
        "copy",
        "-copyts",
        "-f",
        "matroska",
        "-cluster_time_limit",
        "1",
        "-flush_packets",
        "1",
        "pipe:1",
    ]
    .map(String::from)
    .to_vec()
}

pub struct Frames {
    _child: Child,
    stdout: ChildStdout,
    buf: Vec<u8>,
}

impl Frames {
    pub fn start(ffmpeg: &Path, url: &str) -> std::io::Result<Self> {
        let mut child = Command::new(ffmpeg)
            .args(decode_args(url, true))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()?;
        let stdout = child.stdout.take().expect("stdout is piped");
        Ok(Self {
            _child: child,
            stdout,
            buf: vec![0; W * H * 3],
        })
    }

    /// The next frame; an error once ffmpeg stops.
    pub async fn next(&mut self) -> std::io::Result<Gray> {
        self.stdout.read_exact(&mut self.buf).await?;
        Ok(Gray::from_bgr(W, H, &self.buf))
    }
}
