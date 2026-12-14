// RustCord addition; MIT OR Apache-2.0 like the rest of the crate.
//! Linux webcam discovery and capture (Wayland/PipeWire-first, V4L2 fallback),
//! feeding the shared GStreamer H.264 pipeline in `gstreamer_linux.rs`.

use ::gstreamer as gst;
use gst::prelude::*;
use std::collections::HashSet;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::Mutex;

pub(super) const NOT_FOUND: &str = "The selected camera is not connected";
pub(super) const OPEN_FAILED: &str = "The camera could not be opened; another app may be using it";
const UNAVAILABLE: &str = "Cameras are unavailable on this system";
const PORTAL_STABLE_KEY: &str = "portal:camera";

pub(crate) struct Device {
    pub id: u64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CandidateProps {
    api: String,
    media_role: String,
    media_class: String,
    node_name: String,
    device_path: String,
    v4l2_path: String,
    object_path: String,
    object_serial: String,
    description: String,
    display_name: String,
}

impl CandidateProps {
    fn from_device(device: &gst::Device) -> Self {
        let get = |props: Option<&gst::StructureRef>, key: &str| -> String {
            props
                .and_then(|p| p.get::<String>(key).ok())
                .unwrap_or_default()
        };
        let props = device.properties();
        let p = props.as_deref();
        let display_name = device.display_name().to_string();
        let description = get(p, "device.description");
        Self {
            api: get(p, "device.api"),
            media_role: get(p, "media.role"),
            media_class: get(p, "media.class"),
            node_name: get(p, "node.name"),
            device_path: get(p, "device.path"),
            v4l2_path: get(p, "api.v4l2.path"),
            object_path: get(p, "object.path"),
            object_serial: get(p, "object.serial"),
            description: if description.is_empty() {
                display_name.clone()
            } else {
                description
            },
            display_name,
        }
    }
}

/// PipeWire's `Video/Source` device class also lists desktop ScreenCast streams.
/// Exclude them strictly so monitors/windows never appear as webcams.
fn is_camera_candidate(p: &CandidateProps) -> bool {
    let role = p.media_role.to_ascii_lowercase();
    if matches!(role.as_str(), "screen" | "monitor" | "desktop") {
        return false;
    }
    let class = p.media_class.to_ascii_lowercase();
    if class.contains("screen") || class.contains("sink") {
        return false;
    }
    if !class.is_empty() && !class.starts_with("video/source") {
        return false;
    }
    for hay in [&p.node_name, &p.description, &p.display_name] {
        let low = hay.to_ascii_lowercase();
        if [
            "xdg-desktop-portal",
            "screencast",
            "screen-cast",
            "kwin_wayland",
            "mutter-screen",
            "wlroots",
        ]
        .iter()
        .any(|needle| low.contains(needle))
        {
            return false;
        }
    }
    true
}

fn candidate_identity(p: &CandidateProps) -> (String, Option<String>, bool) {
    let is_pipewire = p.api.eq_ignore_ascii_case("pipewire")
        || !p.node_name.is_empty()
        || !p.object_serial.is_empty();
    let v4l2_node = [&p.v4l2_path, &p.device_path, &p.object_path]
        .into_iter()
        .find_map(|raw| {
            let trimmed = raw.strip_prefix("v4l2:").unwrap_or(raw);
            trimmed.starts_with("/dev/video").then(|| trimmed.to_string())
        });
    let stable_key = if is_pipewire {
        if !p.node_name.is_empty() {
            format!("pw:{}", p.node_name)
        } else if !p.object_serial.is_empty() {
            format!("pw:{}", p.object_serial)
        } else {
            format!("pw:{}", p.display_name)
        }
    } else if let Some(path) = &v4l2_node {
        format!("v4l2:{path}")
    } else {
        format!("v4l2:{}", p.display_name)
    };
    (stable_key, v4l2_node, is_pipewire)
}

#[derive(Clone)]
struct ResolvedDevice {
    id: u64,
    name: String,
    device: Option<gst::Device>,
    is_portal: bool,
}

/// Prefer PipeWire nodes over raw V4L2 nodes when both represent the same
/// `/dev/video*` device: PipeWire allows concurrent sharing on Wayland and
/// supports libcamera/IPU6 cameras cleanly.
fn dedup_candidates(items: Vec<(CandidateProps, Option<gst::Device>)>) -> Vec<ResolvedDevice> {
    let mut pw_v4l2_paths = HashSet::new();
    let mut pipewire = Vec::new();
    let mut v4l2 = Vec::new();
    for (props, device) in items {
        if !is_camera_candidate(&props) {
            continue;
        }
        let (key, v4l2_node, is_pw) = candidate_identity(&props);
        let id = super::camera_id(&key);
        let name = if props.display_name.is_empty() {
            props.description.clone()
        } else {
            props.display_name.clone()
        };
        if is_pw {
            if let Some(path) = &v4l2_node {
                pw_v4l2_paths.insert(path.clone());
            }
            pipewire.push((id, name, device));
        } else {
            v4l2.push((id, name, device, v4l2_node));
        }
    }

    let mut out = Vec::new();
    let mut seen_ids = HashSet::new();
    for (id, name, device) in pipewire {
        if seen_ids.insert(id) {
            out.push(ResolvedDevice {
                id,
                name,
                device,
                is_portal: false,
            });
        }
    }
    for (id, name, device, v4l2_node) in v4l2 {
        if v4l2_node.as_ref().is_some_and(|p| pw_v4l2_paths.contains(p)) {
            continue;
        }
        if seen_ids.insert(id) {
            out.push(ResolvedDevice {
                id,
                name,
                device,
                is_portal: false,
            });
        }
    }
    out
}

fn discover_devices() -> Result<Vec<ResolvedDevice>, &'static str> {
    gst::init().map_err(|_| UNAVAILABLE)?;
    let monitor = gst::DeviceMonitor::new();
    monitor.add_filter(Some("Video/Source"), None);
    if monitor.start().is_err() {
        return Err(UNAVAILABLE);
    }
    let raw: Vec<(CandidateProps, Option<gst::Device>)> = monitor
        .devices()
        .into_iter()
        .map(|d| (CandidateProps::from_device(&d), Some(d)))
        .collect();
    monitor.stop();
    let mut devices = dedup_candidates(raw);
    if devices.is_empty() && Path::new("/.flatpak-info").exists() {
        devices.push(ResolvedDevice {
            id: super::camera_id(PORTAL_STABLE_KEY),
            name: "Camera (Portal)".into(),
            device: None,
            is_portal: true,
        });
    }
    Ok(devices)
}

pub(crate) fn devices() -> Result<Vec<Device>, &'static str> {
    Ok(discover_devices()?
        .into_iter()
        .map(|d| Device {
            id: d.id,
            name: d.name,
        })
        .collect())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SelectedFormat {
    mime: &'static str,
    width: u32,
    height: u32,
    fps_num: i32,
    fps_den: i32,
}

fn clamp_dim(s: &gst::StructureRef, key: &str, want: i32) -> Option<u32> {
    if let Ok(v) = s.get::<i32>(key) {
        return u32::try_from(v).ok().filter(|&v| v >= 2);
    }
    if let Ok(range) = s.get::<gst::IntRange<i32>>(key) {
        let clamped = want.clamp(range.min(), range.max());
        return u32::try_from(clamped).ok().filter(|&v| v >= 2);
    }
    None
}

fn best_fps(s: &gst::StructureRef) -> (i32, i32) {
    let mut best = (30, 1);
    let mut best_val = 0.0f64;
    let mut consider = |f: gst::Fraction| {
        if f.denom() > 0 && f.numer() > 0 {
            let val = f64::from(f.numer()) / f64::from(f.denom());
            // Prefer 30 fps (or the highest rate <= 30), else the smallest >= 29.
            let better = if best_val == 0.0 {
                true
            } else if val <= 30.5 && best_val <= 30.5 {
                val > best_val
            } else if val <= 30.5 {
                val >= 29.0 || best_val < 29.0
            } else if best_val <= 30.5 {
                best_val < 29.0 && val < best_val
            } else {
                val < best_val
            };
            if better {
                best = (f.numer(), f.denom());
                best_val = val;
            }
        }
    };
    if let Ok(f) = s.get::<gst::Fraction>("framerate") {
        consider(f);
    } else if let Ok(r) = s.get::<gst::FractionRange>("framerate") {
        let max_val = f64::from(r.max().numer()) / f64::from(r.max().denom().max(1));
        if max_val >= 30.0 {
            consider(gst::Fraction::new(30, 1));
        } else {
            consider(r.max());
        }
    } else if let Ok(list) = s.get::<gst::List>("framerate") {
        for item in list.as_slice() {
            if let Ok(f) = item.get::<gst::Fraction>() {
                consider(f);
            }
        }
    }
    if best_val > 0.0 { best } else { (0, 1) }
}

fn best_format(caps: &gst::CapsRef, (want_w, want_h): (u32, u32)) -> Option<SelectedFormat> {
    let mut fits: Option<((bool, u64, bool), SelectedFormat)> = None;
    let mut smallest: Option<(u64, SelectedFormat)> = None;
    for s in caps.iter() {
        let mime = match s.name().as_str() {
            "video/x-raw" => "video/x-raw",
            "image/jpeg" => "image/jpeg",
            _ => continue,
        };
        let Some(width) = clamp_dim(s, "width", want_w as i32) else {
            continue;
        };
        let Some(height) = clamp_dim(s, "height", want_h as i32) else {
            continue;
        };
        let (fps_num, fps_den) = best_fps(s);
        let fps = if fps_num > 0 && fps_den > 0 {
            f64::from(fps_num) / f64::from(fps_den)
        } else {
            30.0
        };
        let fast = fps >= 29.0;
        let is_raw = mime == "video/x-raw";
        let area = u64::from(width) * u64::from(height);
        let fmt = SelectedFormat {
            mime,
            width,
            height,
            fps_num,
            fps_den,
        };
        if width <= want_w && height <= want_h {
            let rank = (fast, area, is_raw);
            if fits.as_ref().is_none_or(|(best, _)| rank > *best) {
                fits = Some((rank, fmt));
            }
        }
        if smallest.as_ref().is_none_or(|(best_area, _)| area < *best_area) {
            smallest = Some((area, fmt));
        }
    }
    fits.map(|(_, f)| f).or(smallest.map(|(_, f)| f))
}

pub(crate) fn size(id: u64, want: (u32, u32)) -> Result<(u32, u32), &'static str> {
    let dev = discover_devices()?
        .into_iter()
        .find(|d| d.id == id)
        .ok_or(NOT_FOUND)?;
    if let Some(caps) = dev.device.as_ref().and_then(gst::Device::caps)
        && let Some(fmt) = best_format(&caps, want)
    {
        return Ok((fmt.width, fmt.height));
    }
    Ok(want)
}

/// Keeps the Flatpak camera portal PipeWire FD alive while its `pipewiresrc` runs.
static PORTAL_FDS: Mutex<Vec<zbus::zvariant::OwnedFd>> = Mutex::new(Vec::new());

fn open_portal_camera_fd() -> Result<zbus::zvariant::OwnedFd, &'static str> {
    use std::collections::HashMap;
    use zbus::zvariant::Value;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| UNAVAILABLE)?;
    runtime.block_on(async {
        let conn = zbus::Connection::session().await.map_err(|_| UNAVAILABLE)?;
        let proxy = zbus::Proxy::new(
            &conn,
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Camera",
        )
        .await
        .map_err(|_| UNAVAILABLE)?;
        let opts: HashMap<&str, Value<'_>> = HashMap::new();
        let _: zbus::zvariant::OwnedObjectPath = proxy
            .call("AccessCamera", &(&opts,))
            .await
            .map_err(|_| OPEN_FAILED)?;
        let msg = proxy
            .call_method("OpenPipeWireRemote", &(&opts,))
            .await
            .map_err(|_| OPEN_FAILED)?;
        msg.body().deserialize().map_err(|_| OPEN_FAILED)
    })
}

/// Build a GStreamer video source `Bin` for camera `id` delivering `video/x-raw`
/// frames sized to `want` for `gstreamer_linux::Capture`.
pub(super) fn source(id: u64, want: (u32, u32)) -> Result<gst::Element, &'static str> {
    gst::init().map_err(|_| UNAVAILABLE)?;
    let dev = discover_devices()?
        .into_iter()
        .find(|d| d.id == id)
        .ok_or(NOT_FOUND)?;

    let (src_el, selected) = if dev.is_portal {
        let fd = open_portal_camera_fd()?;
        let raw_fd = fd.as_raw_fd();
        PORTAL_FDS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(fd);
        let pw = gst::ElementFactory::make("pipewiresrc")
            .property("fd", raw_fd)
            .property("do-timestamp", true)
            .build()
            .map_err(|_| OPEN_FAILED)?;
        (pw, None)
    } else {
        let gdev = dev.device.ok_or(NOT_FOUND)?;
        let fmt = gdev.caps().and_then(|c| best_format(&c, want));
        let el = gdev.create_element(None).map_err(|_| OPEN_FAILED)?;
        if el.find_property("do-timestamp").is_some() {
            el.set_property("do-timestamp", true);
        }
        (el, fmt)
    };

    let bin = gst::Bin::new();
    let caps_filter = gst::ElementFactory::make("capsfilter")
        .build()
        .map_err(|_| UNAVAILABLE)?;
    let mut caps_str = match selected {
        Some(f) if f.fps_num > 0 => format!(
            "{},width={},height={},framerate={}/{}",
            f.mime, f.width, f.height, f.fps_num, f.fps_den
        ),
        Some(f) => format!("{},width={},height={}", f.mime, f.width, f.height),
        None => format!("video/x-raw,width=[1,{}],height=[1,{}]", want.0, want.1),
    };
    if let Ok(caps) = caps_str.parse::<gst::Caps>() {
        caps_filter.set_property("caps", &caps);
    } else {
        caps_str = "video/x-raw".into();
        if let Ok(caps) = caps_str.parse::<gst::Caps>() {
            caps_filter.set_property("caps", &caps);
        }
    }

    let convert = gst::ElementFactory::make("videoconvert")
        .build()
        .map_err(|_| UNAVAILABLE)?;
    let out_caps = gst::ElementFactory::make("capsfilter")
        .build()
        .map_err(|_| UNAVAILABLE)?;
    if let Ok(caps) = "video/x-raw".parse::<gst::Caps>() {
        out_caps.set_property("caps", &caps);
    }

    if selected.is_some_and(|f| f.mime == "image/jpeg") {
        let jpegdec = gst::ElementFactory::make("jpegdec")
            .build()
            .map_err(|_| "MJPEG camera decoding needs GStreamer's Good plugins (gst-plugins-good)")?;
        bin.add_many([&src_el, &caps_filter, &jpegdec, &convert, &out_caps])
            .map_err(|_| UNAVAILABLE)?;
        gst::Element::link_many([&src_el, &caps_filter, &jpegdec, &convert, &out_caps])
            .map_err(|_| OPEN_FAILED)?;
    } else {
        bin.add_many([&src_el, &caps_filter, &convert, &out_caps])
            .map_err(|_| UNAVAILABLE)?;
        gst::Element::link_many([&src_el, &caps_filter, &convert, &out_caps])
            .map_err(|_| OPEN_FAILED)?;
    }

    let pad = out_caps.static_pad("src").ok_or(UNAVAILABLE)?;
    let ghost = gst::GhostPad::with_target(&pad).map_err(|_| UNAVAILABLE)?;
    ghost.set_active(true).map_err(|_| UNAVAILABLE)?;
    bin.add_pad(&ghost).map_err(|_| UNAVAILABLE)?;
    Ok(bin.upcast())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::{Settings, SourceId, gstreamer as capture};
    use std::str::FromStr;
    use std::sync::{
        Arc,
        atomic::AtomicBool,
    };
    use std::time::{Duration, Instant};

    fn props() -> CandidateProps {
        CandidateProps {
            api: String::new(),
            media_role: String::new(),
            media_class: "Video/Source".into(),
            node_name: String::new(),
            device_path: String::new(),
            v4l2_path: String::new(),
            object_path: String::new(),
            object_serial: String::new(),
            description: String::new(),
            display_name: "Webcam".into(),
        }
    }

    #[test]
    fn rejects_pipewire_screencast_nodes() {
        let mut p = props();
        p.api = "pipewire".into();
        p.media_role = "Screen".into();
        p.node_name = "kwin_wayland-0".into();
        assert!(!is_camera_candidate(&p));

        let mut p2 = props();
        p2.api = "pipewire".into();
        p2.node_name = "xdg-desktop-portal-hyprland".into();
        assert!(!is_camera_candidate(&p2));

        let mut cam = props();
        cam.api = "pipewire".into();
        cam.node_name = "v4l2_input.pci-0000_00_14.0-usb-0_1_1.0".into();
        cam.v4l2_path = "/dev/video0".into();
        assert!(is_camera_candidate(&cam));
    }

    #[test]
    fn deduplicates_v4l2_already_exposed_by_pipewire() {
        let mut pw = props();
        pw.api = "pipewire".into();
        pw.node_name = "v4l2_input.usb0".into();
        pw.v4l2_path = "/dev/video0".into();
        pw.display_name = "Logitech C920 (PW)".into();

        let mut v4l = props();
        v4l.api = "v4l2".into();
        v4l.device_path = "/dev/video0".into();
        v4l.display_name = "Logitech C920".into();

        let mut libcam = props();
        libcam.api = "pipewire".into();
        libcam.node_name = "libcamera_input.ipu6".into();
        libcam.display_name = "Built-in Camera".into();

        let out = dedup_candidates(vec![(v4l, None), (pw, None), (libcam, None)]);
        let names: Vec<&str> = out.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["Logitech C920 (PW)", "Built-in Camera"]);
    }

    #[test]
    fn picks_best_camera_format_up_to_720p_preferring_30fps() {
        gst::init().unwrap();
        let caps = gst::Caps::from_str(
            "video/x-raw,format=YUY2,width=1280,height=720,framerate=10/1;\
             image/jpeg,width=1280,height=720,framerate=30/1;\
             video/x-raw,format=YUY2,width=1920,height=1080,framerate=30/1;\
             video/x-raw,format=YUY2,width=640,height=480,framerate=30/1",
        )
        .unwrap();
        let best = best_format(&caps, (1280, 720)).unwrap();
        assert_eq!(best.mime, "image/jpeg");
        assert_eq!((best.width, best.height), (1280, 720));
        assert_eq!((best.fps_num, best.fps_den), (30, 1));
    }

    #[test]
    fn camera_settings_encode_through_capture_pipeline() {
        gst::init().unwrap();
        let source = gst::ElementFactory::make("videotestsrc")
            .property("is-live", true)
            .build()
            .unwrap();
        let settings = Settings::new(
            SourceId::Camera(1),
            (1280, 720),
            crate::StreamQuality {
                max_height: 720,
                fps: 30,
            },
            false,
        )
        .unwrap();
        let capture = capture::Capture::new(
            settings,
            capture::Mode::Software,
            settings.bit_rate(),
            source,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(true)),
            Arc::new(AtomicBool::new(true)),
            || true,
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let wait = gst::ClockTime::from_mseconds(50);
        let mut preview = None;
        let mut frame = None;
        while (preview.is_none() || frame.is_none()) && Instant::now() < deadline {
            if preview.is_none() {
                preview = capture.preview.try_pull_sample(wait);
            }
            if frame.is_none() {
                frame = capture.frames.try_pull_sample(wait);
            }
        }
        assert!(preview.is_some());
        assert!(frame.is_some());
        assert!(!capture.failed());
    }
}
