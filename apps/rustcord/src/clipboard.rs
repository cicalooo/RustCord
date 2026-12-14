//! Pasting into the message box like Discord: text goes into the box, and
//! files or a picture on the clipboard (a screenshot, "Copy image") become
//! uploads. egui itself only ever pastes text, and on Windows, Ctrl+V with no
//! text on the clipboard is reported as nothing at all, so the key is watched
//! here too. Elsewhere the vendored egui-winit reports it as an empty paste.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// What a paste brings in.
pub enum Clip {
    Text(String),
    Files(Vec<PathBuf>),
    /// A picture, as Discord names it: image.png.
    Image(Vec<u8>),
}

/// The clipboard's contents, files and pictures first (Discord uploads
/// those rather than pasting any text that came with them).
pub fn read() -> Option<Clip> {
    if let Ok(mut cb) = arboard::Clipboard::new() {
        if let Ok(files) = cb.get().file_list() {
            if !files.is_empty() {
                return Some(Clip::Files(files));
            }
        }
        if let Ok(img) = cb.get_image() {
            if let Some(png) = encode_png(img.width, img.height, img.bytes.into_owned()) {
                return Some(Clip::Image(png));
            }
        }
        #[cfg(target_os = "linux")]
        if let Some(clip) = read_wayland_attachments() {
            return Some(clip);
        }
        return cb.get_text().ok().filter(|t| !t.is_empty()).map(|t| Clip::Text(t.replace("\r\n", "\n")));
    }
    #[cfg(target_os = "linux")]
    if let Some(clip) = read_wayland_attachments() {
        return Some(clip);
    }
    None
}

/// Under XWayland, Wayland-native screenshot tools / file managers can hold
/// image or URI selections that arboard's X11 clipboard doesn't see.
#[cfg(target_os = "linux")]
fn read_wayland_attachments() -> Option<Clip> {
    if !crate::linux::had_wayland() {
        return None;
    }
    let types = crate::linux::desktop_command("wl-paste")
        .arg("--list-types")
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let mime = choose_wayland_mime(&String::from_utf8_lossy(&types.stdout))?;
    let data = crate::linux::desktop_command("wl-paste")
        .args(["--no-newline", "--type", mime])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    if data.stdout.is_empty() {
        return None;
    }
    match mime {
        "text/uri-list" => {
            let paths = parse_uri_list(&String::from_utf8_lossy(&data.stdout));
            (!paths.is_empty()).then_some(Clip::Files(paths))
        }
        "image/png" => Some(Clip::Image(data.stdout)),
        "image/jpeg" | "image/webp" => {
            let img = image::load_from_memory(&data.stdout).ok()?.to_rgba8();
            let (w, h) = img.dimensions();
            encode_png(w as usize, h as usize, img.into_raw()).map(Clip::Image)
        }
        _ => None,
    }
}

#[cfg(any(target_os = "linux", test))]
fn choose_wayland_mime(types: &str) -> Option<&'static str> {
    let list: Vec<&str> = types.lines().map(str::trim).collect();
    ["text/uri-list", "image/png", "image/jpeg", "image/webp"]
        .into_iter()
        .find(|candidate| list.contains(candidate))
}

#[cfg(any(target_os = "linux", test))]
fn parse_uri_list(text: &str) -> Vec<PathBuf> {
    text.lines()
        .map(|l| l.trim_end_matches('\r').trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|line| line.strip_prefix("file://"))
        .map(percent_decode)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .collect()
}

#[cfg(any(target_os = "linux", test))]
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(any(target_os = "linux", test))]
fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Just the attachments (files / a picture), or None for text or nothing.
pub fn read_attachments() -> Option<Clip> {
    read().filter(|c| !matches!(c, Clip::Text(_)))
}

fn encode_png(width: usize, height: usize, rgba: Vec<u8>) -> Option<Vec<u8>> {
    let img = image::RgbaImage::from_raw(width as u32, height as u32, rgba)?;
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// Ctrl+V (or Shift+Insert) went down since the last call. Call once a frame.
pub fn paste_pressed() -> bool {
    static WAS_DOWN: AtomicBool = AtomicBool::new(false);
    let down = paste_keys_down();
    let was = WAS_DOWN.swap(down, Ordering::Relaxed);
    down && !was
}

#[cfg(windows)]
fn paste_keys_down() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_INSERT, VK_MENU, VK_SHIFT};
    // SAFETY: GetAsyncKeyState only reads the keyboard state.
    let down = |vk: u16| unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000 != 0;
    (down(VK_CONTROL) && !down(VK_MENU) && down(b'V' as u16)) || (down(VK_SHIFT) && down(VK_INSERT))
}

#[cfg(not(windows))]
fn paste_keys_down() -> bool {
    false
}

#[cfg(test)]
mod tests {
    #[test]
    fn pasted_pictures_become_pngs() {
        let rgba = vec![255u8, 0, 0, 255, 0, 255, 0, 128];
        let png = super::encode_png(2, 1, rgba.clone()).expect("encodes");
        let back = image::load_from_memory(&png).expect("decodes").to_rgba8();
        assert_eq!((back.width(), back.height()), (2, 1));
        assert_eq!(back.into_raw(), rgba);
    }

    #[test]
    fn wayland_mime_preference_and_uri_list_parsing() {
        let types = "text/plain\nimage/jpeg\nimage/png\ntext/uri-list\n";
        assert_eq!(super::choose_wayland_mime(types), Some("text/uri-list"));
        assert_eq!(super::choose_wayland_mime("image/webp\nimage/png\n"), Some("image/png"));
        assert_eq!(super::choose_wayland_mime("text/plain\n"), None);

        let uris = "# comment\r\nfile:///tmp/my%20shot%2B1.png\r\nhttps://example.com/skip\r\nfile:///home/user/clip.mp4\r\n";
        assert_eq!(
            super::parse_uri_list(uris),
            vec![
                std::path::PathBuf::from("/tmp/my shot+1.png"),
                std::path::PathBuf::from("/home/user/clip.mp4"),
            ]
        );
    }
}
