//! One-click client-side compression for oversized image and video uploads.

use discord::model::{Id, UploadData};
use image::imageops::FilterType;
use image::codecs::jpeg::JpegEncoder;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

const MIB: u64 = 1024 * 1024;
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Effective per-file upload cap in bytes for the user and current server.
pub fn upload_limit_bytes(premium_type: Option<u8>, guild_tier: Option<u8>) -> u64 {
    let user_cap = match premium_type {
        Some(2) => 500 * MIB,
        Some(1 | 3) => 50 * MIB,
        _ => 10 * MIB,
    };
    let guild_cap = match guild_tier {
        Some(3) => 100 * MIB,
        Some(2) => 50 * MIB,
        _ => 10 * MIB,
    };
    user_cap.max(guild_cap)
}

/// Whether `name` looks like a video format ffmpeg can transcode.
pub fn is_video_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".mp4", ".mov", ".webm", ".mkv", ".avi", ".m4v"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

/// Completed background compression job delivered back to the UI thread.
pub struct CompressResult {
    pub channel: Id,
    pub uri: String,
    pub outcome: Result<CompressedUpload, String>,
}

pub struct CompressedUpload {
    pub name: String,
    pub data: UploadData,
    pub size: u64,
    pub is_image: bool,
    pub temp_file: Option<PathBuf>,
}

/// Replace the extension on `name` (or append one) when changing format.
pub fn replace_extension(name: &str, ext: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => format!("{stem}.{ext}"),
        _ => format!("{name}.{ext}"),
    }
}

/// Compress encoded image bytes into JPEG strictly `<= max_bytes`.
pub fn compress_image(bytes: &[u8], max_bytes: u64) -> Result<Vec<u8>, String> {
    if max_bytes == 0 {
        return Err("Invalid upload limit".into());
    }
    let decoded = image::load_from_memory(bytes).map_err(|e| format!("Couldn't decode image: {e}"))?;
    let mut rgb = flatten_to_rgb(&decoded);

    for quality in [88u8, 76, 64, 52] {
        let encoded = encode_jpeg(&rgb, quality)?;
        if encoded.len() as u64 <= max_bytes {
            return Ok(encoded);
        }
    }

    let (mut w, mut h) = rgb.dimensions();
    while w.max(h) > 320 {
        let next_w = ((w as f32 * 0.8).round() as u32).max(1);
        let next_h = ((h as f32 * 0.8).round() as u32).max(1);
        if next_w == w && next_h == h {
            break;
        }
        w = next_w;
        h = next_h;
        rgb = image::imageops::resize(&rgb, w, h, FilterType::Lanczos3);
        for quality in [78u8, 64, 50] {
            let encoded = encode_jpeg(&rgb, quality)?;
            if encoded.len() as u64 <= max_bytes {
                return Ok(encoded);
            }
        }
    }

    Err("Image could not be shrunk under the upload limit".into())
}

fn flatten_to_rgb(img: &image::DynamicImage) -> image::RgbImage {
    if !img.color().has_alpha() {
        return img.to_rgb8();
    }
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut out = image::RgbImage::new(w, h);
    // Composite translucent pixels over Discord's dark theme surface (#313338).
    const BG: [u16; 3] = [0x31, 0x33, 0x38];
    for (x, y, px) in rgba.enumerate_pixels() {
        let a = px.0[3] as u16;
        let inv = 255 - a;
        let r = ((px.0[0] as u16 * a + BG[0] * inv) / 255) as u8;
        let g = ((px.0[1] as u16 * a + BG[1] * inv) / 255) as u8;
        let b = ((px.0[2] as u16 * a + BG[2] * inv) / 255) as u8;
        out.put_pixel(x, y, image::Rgb([r, g, b]));
    }
    out
}

fn encode_jpeg(rgb: &image::RgbImage, quality: u8) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    let (w, h) = rgb.dimensions();
    let mut enc = JpegEncoder::new_with_quality(&mut buf, quality);
    enc.encode(rgb.as_raw(), w, h, image::ExtendedColorType::Rgb8)
        .map_err(|e| format!("JPEG encode failed: {e}"))?;
    Ok(buf)
}

/// Compute target `(video_bps, audio_bps)` to stay comfortably under `max_bytes`.
pub fn target_video_bitrates(duration_secs: f64, max_bytes: u64) -> Result<(u64, u64), String> {
    if !duration_secs.is_finite() || duration_secs <= 0.05 || max_bytes == 0 {
        return Err("Could not determine video duration".into());
    }
    // 10% container/rate-control headroom so single-pass ABR does not overshoot.
    let total_bps = (max_bytes as f64 * 8.0 * 0.90) / duration_secs;
    let audio_bps = if total_bps > 350_000.0 { 96_000 } else { 64_000 };
    let video_bps = (total_bps as u64).saturating_sub(audio_bps);
    if video_bps < 120_000 {
        return Err("Video is too long to compress cleanly under the upload limit".into());
    }
    Ok((video_bps, audio_bps))
}

/// Transcode `path` to an `.mp4` temporary file under `max_bytes` using `ffprobe` + `ffmpeg`.
pub fn compress_video(path: &Path, max_bytes: u64) -> Result<(PathBuf, u64), String> {
    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "format=duration", "-of", "default=nw=1:nk=1"])
        .arg(path)
        .output()
        .map_err(|e| format!("ffprobe is required to compress videos ({e})"))?;
    if !probe.status.success() {
        return Err("ffprobe could not inspect the video".into());
    }
    let duration_secs: f64 = String::from_utf8_lossy(&probe.stdout)
        .trim()
        .parse()
        .map_err(|_| "ffprobe returned an invalid duration".to_string())?;
    let (v_bps, a_bps) = target_video_bitrates(duration_secs, max_bytes)?;

    let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let out_path = std::env::temp_dir().join(format!("rustcord-compress-{}-{id}.mp4", std::process::id()));
    let v_str = v_bps.to_string();
    let maxrate_str = (v_bps * 12 / 10).to_string();
    let bufsize_str = (v_bps * 2).to_string();
    let a_str = a_bps.to_string();

    let status = Command::new("ffmpeg")
        .arg("-y")
        .arg("-i")
        .arg(path)
        .args([
            "-c:v", "libx264",
            "-preset", "fast",
            "-b:v", &v_str,
            "-maxrate", &maxrate_str,
            "-bufsize", &bufsize_str,
            "-vf", "scale='min(1280,iw)':-2",
            "-pix_fmt", "yuv420p",
            "-c:a", "aac",
            "-b:a", &a_str,
            "-movflags", "+faststart",
        ])
        .arg(&out_path)
        .output()
        .map_err(|e| format!("ffmpeg is required to compress videos ({e})"))?;

    if !status.status.success() {
        let _ = std::fs::remove_file(&out_path);
        return Err("ffmpeg failed to compress the video".into());
    }
    let size = std::fs::metadata(&out_path)
        .map(|m| m.len())
        .map_err(|e| format!("Compressed file missing: {e}"))?;
    if size > max_bytes || size == 0 {
        let _ = std::fs::remove_file(&out_path);
        return Err("Compressed video still exceeded the upload limit".into());
    }
    Ok((out_path, size))
}

/// Dispatch compression work for one pending upload on a background thread.
pub fn compress_upload(name: String, data: UploadData, is_image: bool, max_bytes: u64) -> Result<CompressedUpload, String> {
    if is_image {
        let raw = match &data {
            UploadData::Memory(b) => b.to_vec(),
            UploadData::Disk(p) => std::fs::read(p).map_err(|e| format!("Couldn't read image: {e}"))?,
        };
        let jpeg = compress_image(&raw, max_bytes)?;
        let size = jpeg.len() as u64;
        return Ok(CompressedUpload {
            name: replace_extension(&name, "jpg"),
            data: UploadData::Memory(jpeg.into()),
            size,
            is_image: true,
            temp_file: None,
        });
    }

    if is_video_name(&name) {
        let UploadData::Disk(path) = data else {
            return Err("Only video files on disk can be compressed".into());
        };
        let (out_path, size) = compress_video(&path, max_bytes)?;
        return Ok(CompressedUpload {
            name: replace_extension(&name, "mp4"),
            data: UploadData::Disk(out_path.clone()),
            size,
            is_image: false,
            temp_file: Some(out_path),
        });
    }

    Err("Only images and videos can be compressed automatically".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_limit_follows_nitro_and_server_boost_tiers() {
        assert_eq!(upload_limit_bytes(None, None), 10 * MIB);
        assert_eq!(upload_limit_bytes(Some(1), None), 50 * MIB);
        assert_eq!(upload_limit_bytes(Some(3), Some(0)), 50 * MIB);
        assert_eq!(upload_limit_bytes(Some(2), Some(0)), 500 * MIB);
        assert_eq!(upload_limit_bytes(None, Some(2)), 50 * MIB);
        assert_eq!(upload_limit_bytes(None, Some(3)), 100 * MIB);
    }

    #[test]
    fn image_compression_shrinks_large_noise_below_limit() {
        let mut img = image::RgbImage::new(640, 480);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let v = ((x.wrapping_mul(2654435761) ^ y.wrapping_mul(2246822519)) & 0xFF) as u8;
            let g = ((x * 7 + y * 13) & 0xFF) as u8;
            let b = ((x ^ y.wrapping_mul(31)) & 0xFF) as u8;
            *px = image::Rgb([v, g, b]);
        }
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let raw = png.into_inner();
        assert!(raw.len() > 80_000);

        let shrunk = compress_image(&raw, 40_000).expect("compresses under 40 KB");
        assert!(shrunk.len() <= 40_000);
        let decoded = image::load_from_memory(&shrunk).expect("decodes valid JPEG");
        assert!(decoded.width() >= 100 && decoded.height() >= 100);
    }

    #[test]
    fn video_bitrate_calculation_checks_bounds() {
        let (v, a) = target_video_bitrates(20.0, 10 * MIB).expect("20s in 10 MiB fits");
        assert!(v > 1_000_000 && a == 96_000);
        assert!(target_video_bitrates(0.0, 10 * MIB).is_err());
        assert!(target_video_bitrates(3600.0, 10 * MIB).is_err());
    }
}
