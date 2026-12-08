//! Video posters from a system ffmpeg (desktop only). yap does not ship ffmpeg.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use url::Url;

fn ffmpeg() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

/// A PNG frame from one second into the video, 480 px wide.
pub async fn poster(url: Url) -> Result<Vec<u8>, String> {
    let program = ffmpeg().ok_or("ffmpeg is not installed")?;
    crate::net::native::RUNTIME
        .spawn(async move {
            let child = tokio::process::Command::new(program)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-ss",
                    "1",
                    "-protocol_whitelist",
                    "http,https,tcp,tls,crypto",
                    "-i",
                    url.as_str(),
                ])
                .args([
                    "-frames:v",
                    "1",
                    "-vf",
                    "scale=480:-2",
                    "-f",
                    "image2pipe",
                    "-vcodec",
                    "png",
                    "-",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .map_err(|e| e.to_string())?;
            let output = tokio::time::timeout(Duration::from_secs(20), child.wait_with_output())
                .await
                .map_err(|_| "ffmpeg timed out".to_string())?
                .map_err(|e| e.to_string())?;
            if output.status.success() && !output.stdout.is_empty() {
                Ok(output.stdout)
            } else {
                Err("ffmpeg found no frame".to_string())
            }
        })
        .await
        .map_err(|e| e.to_string())?
}
