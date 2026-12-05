// Pointer position, screen capture, the foreground app, process freezing and the lookup's priority
// for each desktop.

#[cfg(target_os = "linux")]
pub mod kwin;
#[cfg(target_os = "linux")]
pub mod linux_mouse;
pub mod mouse_hotkey;
#[cfg(windows)]
pub mod win;
pub mod geometry;
pub mod locale;
pub mod memory;
pub mod priority;

use anyhow::{anyhow, Result};
use image::RgbaImage;
use serde::Serialize;
use tauri::AppHandle;
use geometry::{DisplayGeometry, Rect};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionKind {
    Windows,
    X11,
    KdeWayland,
    OtherWayland,
}

pub fn session_kind() -> SessionKind {
    if cfg!(windows) {
        return SessionKind::Windows;
    }
    let wayland = std::env::var("XDG_SESSION_TYPE").map(|v| v.eq_ignore_ascii_case("wayland")).unwrap_or(false)
        || std::env::var_os("WAYLAND_DISPLAY").is_some();
    if !wayland {
        return SessionKind::X11;
    }
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_ascii_uppercase();
    if desktop.split(':').any(|d| d == "KDE") {
        SessionKind::KdeWayland
    } else {
        SessionKind::OtherWayland
    }
}

/// A captured image and where it sits on the desktop.
#[derive(Clone)]
pub struct Capture {
    pub image: RgbaImage,
    /// Desktop coordinates of the image's top-left pixel.
    pub origin_x: f64,
    pub origin_y: f64,
    /// Image pixels per desktop coordinate unit.
    pub scale: f64,
}

impl Capture {
    pub fn to_image(&self, x: f64, y: f64) -> (f32, f32) {
        (((x - self.origin_x) * self.scale) as f32, ((y - self.origin_y) * self.scale) as f32)
    }

    pub fn to_desktop(&self, x: f32, y: f32) -> (f64, f64) {
        (self.origin_x + x as f64 / self.scale, self.origin_y + y as f64 / self.scale)
    }
}

/// Match by output name before crossing from KWin to XWayland's desktop layout.
pub fn display_geometry(app: &AppHandle, cx: f64, cy: f64, capture: &Capture) -> Result<DisplayGeometry> {
    geometry_at(app, cx, cy, Some(Rect { x: capture.origin_x, y: capture.origin_y,
        width: capture.image.width() as f64 / capture.scale, height: capture.image.height() as f64 / capture.scale }))
}

/// The monitor under the pointer before any capture, when it can be told.
pub fn pointer_display(app: &AppHandle, cx: f64, cy: f64) -> Option<DisplayGeometry> {
    geometry_at(app, cx, cy, None).ok()
}

/// `fallback` is the monitor's desktop rectangle when the pointer is on none Tauri knows.
fn geometry_at(app: &AppHandle, cx: f64, cy: f64, fallback: Option<Rect>) -> Result<DisplayGeometry> {
    #[cfg(target_os = "linux")]
    if session_kind() == SessionKind::KdeWayland {
        let report = kwin::latest().ok_or_else(|| anyhow!("KWin não informou o monitor da captura"))?;
        let monitor = app.available_monitors()?.into_iter()
            .find(|m| m.name().map(|n| n == &report.screen).unwrap_or(false))
            .ok_or_else(|| anyhow!("Monitor {} não encontrado pelo GTK/XWayland", report.screen))?;
        if report.sw <= 0.0 || report.sh <= 0.0 { return Err(anyhow!("KWin informou um monitor sem tamanho")); }
        return Ok(DisplayGeometry {
            desktop: Rect { x: report.sx, y: report.sy, width: report.sw, height: report.sh },
            native: Rect { x: monitor.position().x as f64, y: monitor.position().y as f64,
                width: monitor.size().width as f64, height: monitor.size().height as f64 },
            scale: monitor.scale_factor(),
        });
    }
    let monitor = app.monitor_from_point(cx, cy)?;
    let (rect, scale) = match monitor {
        Some(m) => (Rect { x: m.position().x as f64, y: m.position().y as f64,
            width: m.size().width as f64, height: m.size().height as f64 }, m.scale_factor()),
        None => (fallback.ok_or_else(|| anyhow!("no monitor at the pointer"))?, 1.0),
    };
    Ok(DisplayGeometry { desktop: rect, native: rect, scale })
}

/// Pointer position in desktop coordinates.
pub fn cursor_position(app: &AppHandle) -> Result<(f64, f64)> {
    #[cfg(target_os = "linux")]
    if session_kind() == SessionKind::KdeWayland {
        if let Some(p) = kwin::wait_for_cursor(std::time::Duration::from_millis(1500)) {
            return Ok(p);
        }
        // No report: KWin restarted under Lookitan or never started the relay. Load it again.
        log::warn!("no cursor report from KWin; reloading the relay");
        if let Some(p) = kwin::reload_and_wait(std::time::Duration::from_millis(1500)) {
            return Ok(p);
        }
        return Err(anyhow!("Não foi possível obter o cursor pelo KWin. Reinicie o Lookitan pela entrada instalada no menu e confira o serviço de script do KDE."));
    }
    let p = app.cursor_position().map_err(|e| anyhow!("cursor position: {e}"))?;
    Ok((p.x, p.y))
}

/// Captures the whole monitor under the pointer.
pub fn capture_screen(cx: f64, cy: f64) -> Result<Capture> {
    #[cfg(target_os = "linux")]
    if session_kind() == SessionKind::KdeWayland {
        if let Some((x, y, w, h)) = kwin::screen_rect() {
            return kwin::capture_rect(x as i32, y as i32, w as u32, h as u32)
                .map_err(|e| anyhow!("Captura do KDE falhou: {e:#}. Instale o .deb ou .rpm e abra o Lookitan pelo menu de aplicativos para usar a autorização de captura."));
        }
        return Err(anyhow!("KWin não informou o monitor sob o cursor; o serviço de captura ainda não está pronto"));
    }
    let monitor = xcap::Monitor::from_point(cx as i32, cy as i32).map_err(|e| anyhow!("monitor at pointer: {e}"))?;
    let mx = monitor.x().map_err(|e| anyhow!("{e}"))? as f64;
    let my = monitor.y().map_err(|e| anyhow!("{e}"))? as f64;
    let image = monitor.capture_image().map_err(|e| anyhow!("capture: {e}"))?;
    Ok(Capture { image, origin_x: mx, origin_y: my, scale: 1.0 })
}

/// Captures a `width` x `height` region (logical size) centred on the pointer, clamped to its monitor.
pub fn capture_around(cx: f64, cy: f64, width: u32, height: u32) -> Result<Capture> {
    #[cfg(target_os = "linux")]
    if session_kind() == SessionKind::KdeWayland {
        let screen = kwin::screen_rect().ok_or_else(|| anyhow!("KWin não informou a geometria do monitor sob o cursor"))?;
        let (x, y, width, height) = region_rect(cx, cy, width, height, screen);
        return kwin::capture_rect(x, y, width, height)
            .map_err(|e| anyhow!("Captura do KDE falhou: {e:#}. Instale o .deb ou .rpm e abra o Lookitan pelo menu de aplicativos para usar a autorização de captura."));
    }
    let monitor = xcap::Monitor::from_point(cx as i32, cy as i32).map_err(|e| anyhow!("monitor at pointer: {e}"))?;
    let mx = monitor.x().map_err(|e| anyhow!("{e}"))? as f64;
    let my = monitor.y().map_err(|e| anyhow!("{e}"))? as f64;
    let mw = monitor.width().map_err(|e| anyhow!("{e}"))?;
    let mh = monitor.height().map_err(|e| anyhow!("{e}"))?;
    let scale = monitor.scale_factor().map(|s| s as f64).unwrap_or(1.0).max(0.5);
    // Desktop coordinates are physical pixels on Windows and X11.
    let w = ((width as f64 * scale) as u32).clamp(64, mw.max(64));
    let h = ((height as f64 * scale) as u32).clamp(32, mh.max(32));
    let rx = (cx - mx - w as f64 / 2.0).clamp(0.0, (mw.saturating_sub(w)) as f64) as u32;
    let ry = (cy - my - h as f64 / 2.0).clamp(0.0, (mh.saturating_sub(h)) as f64) as u32;
    let image = monitor.capture_region(rx, ry, w.min(mw), h.min(mh)).map_err(|e| anyhow!("capture: {e}"))?;
    Ok(Capture { image, origin_x: mx + rx as f64, origin_y: my + ry as f64, scale: 1.0 })
}

/// A region in compositor coordinates, including monitors left/above the primary one.
#[cfg(any(target_os = "linux", test))]
fn region_rect(cx: f64, cy: f64, width: u32, height: u32, screen: (f64, f64, f64, f64)) -> (i32, i32, u32, u32) {
    let (sx, sy, sw, sh) = screen;
    let w = (width as f64).min(sw).max(1.0);
    let h = (height as f64).min(sh).max(1.0);
    let x = (cx - w / 2.0).clamp(sx, sx + sw - w);
    let y = (cy - h / 2.0).clamp(sy, sy + sh - h);
    (x.round() as i32, y.round() as i32, w as u32, h as u32)
}

#[cfg(test)]
mod capture_geometry_tests {
    use super::region_rect;

    #[test]
    fn region_stays_on_negative_and_small_monitors() {
        assert_eq!(region_rect(-100.0, 100.0, 900, 260, (-1920.0, 0.0, 1920.0, 1080.0)), (-900, 0, 900, 260));
        assert_eq!(region_rect(100.0, -100.0, 900, 260, (0.0, -1080.0, 1920.0, 1080.0)), (0, -260, 900, 260));
        assert_eq!(region_rect(50.0, 25.0, 900, 260, (0.0, 0.0, 100.0, 50.0)), (0, 0, 100, 50));
    }
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForegroundApp {
    pub pid: u32,
    /// Executable file name on Windows, window class on KDE.
    pub executable: String,
    pub title: String,
}

/// The app in front of the user when the lookup started, used to pick its profile.
#[cfg(windows)]
pub fn foreground_app() -> Option<ForegroundApp> {
    win::foreground_app().map(|a| ForegroundApp { pid: a.pid, executable: a.executable, title: a.title })
}

/// The app in front of the user when the lookup started (reported by the KWin relay).
#[cfg(target_os = "linux")]
pub fn foreground_app() -> Option<ForegroundApp> {
    let r = kwin::latest()?;
    if r.app_pid == 0 || r.app_pid == std::process::id() {
        return None;
    }
    Some(ForegroundApp { pid: r.app_pid, executable: r.app_class, title: r.app_title })
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn foreground_app() -> Option<ForegroundApp> {
    None
}

pub fn suspend_process(pid: u32) {
    #[cfg(windows)]
    win::suspend_process(pid);
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("kill").args(["-STOP", &pid.to_string()]).status();
    }
}

pub fn resume_process(pid: u32) {
    #[cfg(windows)]
    win::resume_process(pid);
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("kill").args(["-CONT", &pid.to_string()]).status();
    }
}
