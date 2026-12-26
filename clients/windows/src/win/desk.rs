//! Open windows and screens through Win32: the list the model is told, and
//! `window` and `arrange` lines. Where things go is decided in
//! `freefall_client_core::desk`; this reads and moves.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use freefall_client_core::desk::{
    self, Desk, DeskOp, DeskWindow, Place, Rect, Role, Rule, Screen, ScreenRef, Workspace,
};
use freefall_client_core::privacy::is_password_manager;
use serde_json::Value;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetForegroundWindow, GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, HWND_TOP, IsHungAppWindow,
    IsIconic, IsWindow, IsZoomed, PostMessageW, SW_MINIMIZE, SW_RESTORE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SetForegroundWindow, SetWindowPlacement, SetWindowPos, ShowWindow, WINDOWPLACEMENT, WM_CLOSE, WS_THICKFRAME,
};

use super::{capture, probe};
use crate::keys::EXTRA_INFO;
use crate::winlist;

type Placements = Vec<(isize, WINDOWPLACEMENT)>;
/// Windows as they were before each change, newest last: `arrange undo` goes
/// back one. Kept for the process: each task has a session of its own.
static BEFORE: Mutex<Vec<Placements>> = Mutex::new(Vec::new());
const MAX_UNDO: usize = 20;
/// How far a window may end up from its place and still count as there.
const NEAR_PX: i32 = 12;

pub struct WinDesk {
    file: PathBuf,
}

impl WinDesk {
    /// The user's layout file, `workspace.json` in Freefall's own folder.
    pub fn new() -> Result<WinDesk, String> {
        let home = std::env::var_os("USERPROFILE").ok_or("no user folder")?;
        Ok(Self::with_file(
            PathBuf::from(home).join(".freefall").join("workspace.json"),
        ))
    }

    pub fn with_file(file: PathBuf) -> WinDesk {
        WinDesk { file }
    }

    /// What was taught. A file that cannot be read is an error, so it is
    /// never replaced by an empty one.
    fn workspace(&self) -> Result<Workspace, String> {
        match std::fs::read_to_string(&self.file) {
            Ok(text) => serde_json::from_str(text.trim_start_matches('\u{feff}'))
                .map_err(|e| format!("window_failed: {} is not readable: {e}", self.file.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Workspace::default()),
            Err(e) => Err(format!("window_failed: {}: {e}", self.file.display())),
        }
    }

    fn save(&self, w: &Workspace) -> Result<(), String> {
        let fail = |e: &dyn std::fmt::Display| format!("window_failed: could not save the layout: {e}");
        let text = serde_json::to_string_pretty(w).map_err(|e| fail(&e))?;
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| fail(&e))?;
        }
        let new = self.file.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&new, text).map_err(|e| fail(&e))?;
        std::fs::rename(&new, &self.file).map_err(|e| fail(&e))
    }

    fn window(&self, name: &str, place: Place, screen: Option<ScreenRef>, always: bool) -> Result<String, String> {
        let windows = open_windows();
        let (w, by_title) = desk::find(&windows, name).ok_or_else(|| not_found(name, &windows))?;
        let h = probe::hwnd(w.id);
        ready(h, &w.app)?;
        match place {
            Place::Close => {
                // Asks the app to close, as its X does: it may still ask to save.
                // SAFETY: a message to a window handle; a stale one fails.
                unsafe { PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0)) }
                    .map_err(|e| format!("window_failed: {} did not take the request: {e}", w.app))?;
                return Ok(format!("asked {} to close; it may be asking to save", w.app));
            }
            Place::Minimize => {
                // SAFETY: state change on a window handle; a stale one fails.
                let _ = unsafe { ShowWindow(h, SW_MINIMIZE) };
                return Ok(format!("{} is minimized", w.app));
            }
            Place::Front | Place::Restore => {
                front(h, place == Place::Restore)?;
                return Ok(format!("{} is in front", w.app));
            }
            _ => {}
        }
        let screens = capture::screens();
        let workspace = self.workspace()?;
        let id = match screen {
            Some(s) => workspace
                .screen(s, &screens)
                .ok_or("window_not_found: this computer has no such screen")?,
            None => desk::screen_of(w.bounds, &screens).unwrap_or(1),
        };
        let area = screens
            .iter()
            .find(|s| s.id == id)
            .ok_or("window_not_found: this computer has no such screen")?;
        remember(&[(w.id, place.rect(area.work))]);
        put(h, place.rect(area.work)).map_err(|e| format!("window_failed: {}: {e}", w.app))?;
        front(h, false)?;
        if !always {
            return Ok(format!("{} is in place", w.app));
        }
        let role = workspace
            .roles(&screens)
            .into_iter()
            .find(|(_, i)| *i == id)
            .map(|(r, _)| r)
            .unwrap_or(Role::Main);
        self.save(&workspace.learn(Rule {
            name: if by_title {
                name.trim().to_string()
            } else {
                w.app.clone()
            },
            title: by_title,
            screen: role,
            place,
        }))?;
        Ok(format!("{} is in place and will go there on every arrange", w.app))
    }

    fn arrange(&self, only: &[String]) -> Result<String, String> {
        let all = open_windows();
        let mut windows: Vec<DeskWindow> = Vec::new();
        for name in only {
            let (w, _) = desk::find(&all, name).ok_or_else(|| not_found(name, &all))?;
            if !windows.iter().any(|x| x.id == w.id) {
                // Named, so it is wanted on screen even when minimized.
                windows.push(DeskWindow {
                    minimized: false,
                    ..w.clone()
                });
            }
        }
        if only.is_empty() {
            windows = all;
        }
        let places = self.workspace()?.arrange(&windows, &capture::screens());
        if places.is_empty() {
            return Err("window_not_found: no open window to arrange".into());
        }
        remember(&places);
        let mut failed = Vec::new();
        // The topmost window last, so it stays on top.
        for (id, rect) in places.iter().rev() {
            let app = windows.iter().find(|w| w.id == *id).map_or("", |w| &w.app);
            let h = probe::hwnd(*id);
            if let Err(e) = ready(h, app).and_then(|()| put(h, *rect)) {
                failed.push(format!("{app} ({e})"));
            }
        }
        let done = places.len() - failed.len();
        match (done, failed.is_empty()) {
            (0, _) => Err(format!(
                "window_failed: no window could be moved: {}",
                failed.join(", ")
            )),
            (_, true) => Ok(format!("{done} windows are in place")),
            _ => Ok(format!("{done} windows are in place; not moved: {}", failed.join(", "))),
        }
    }
}

impl Desk for WinDesk {
    fn view(&mut self) -> Value {
        desk::describe(
            &self.workspace().unwrap_or_default(),
            &open_windows(),
            &capture::screens(),
        )
    }

    fn display(&mut self, screen: ScreenRef) -> Option<u32> {
        self.workspace().unwrap_or_default().screen(screen, &capture::screens())
    }

    fn run(&mut self, op: &DeskOp) -> Result<String, String> {
        match op {
            DeskOp::Window {
                name,
                place,
                screen,
                always,
            } => self.window(name, *place, *screen, *always),
            DeskOp::Arrange { only } => self.arrange(only),
            DeskOp::Undo => undo(),
            DeskOp::Look(_) => Err("bad_command: the session looks at screens".into()),
        }
    }
}

fn not_found(name: &str, windows: &[DeskWindow]) -> String {
    let mut apps: Vec<&str> = windows.iter().map(|w| w.app.as_str()).collect();
    apps.sort_unstable();
    apps.dedup();
    format!(
        "window_not_found: no open window is called {name:?}; open: {}",
        apps.join(", ")
    )
}

/// The user's app windows, topmost first: what the taskbar would show, and
/// never Freefall's own.
fn open_windows() -> Vec<DeskWindow> {
    let me = std::process::id();
    probe::raw_windows()
        .into_iter()
        .filter(|w| w.visible && !w.cloaked && !w.tool && !winlist::is_shell_window(&w.class))
        .filter_map(|w| {
            let (pid, _) = winlist::owner(&w);
            let title = probe::title(w.hwnd);
            if pid == me || title.trim().is_empty() {
                return None;
            }
            let image = probe::image_path(pid).unwrap_or_default();
            let app = std::path::Path::new(&image).file_stem()?.to_string_lossy().into_owned();
            Some(DeskWindow {
                id: w.hwnd,
                private: is_password_manager(&image, &title),
                app,
                title,
                bounds: w.bounds,
                minimized: w.iconic,
            })
        })
        .collect()
}

/// The window is still there and answers: moving one that hangs would hang us.
fn ready(h: HWND, app: &str) -> Result<(), String> {
    // SAFETY: read-only queries on a window handle, valid or not.
    unsafe {
        if !IsWindow(Some(h)).as_bool() {
            return Err(format!("window_not_found: {app} was closed"));
        }
        if IsHungAppWindow(h).as_bool() {
            return Err(format!("window_failed: {app} is not responding"));
        }
    }
    Ok(())
}

/// The window's rect as seen, and with its invisible resize borders.
fn rects(h: HWND) -> Result<(Rect, Rect), String> {
    let (mut seen, mut whole) = (RECT::default(), RECT::default());
    // SAFETY: valid out pointers of the sizes given.
    unsafe {
        GetWindowRect(h, &mut whole).map_err(|e| e.message())?;
        let size = size_of::<RECT>() as u32;
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut seen as *mut _ as *mut c_void, size).is_err() {
            seen = whole;
        }
    }
    let r = |r: RECT| [r.left, r.top, r.right, r.bottom];
    Ok((r(seen), r(whole)))
}

/// Move a window so that what is seen of it fills `to`. A window that cannot
/// be resized keeps its size and is centred there.
fn put(h: HWND, to: Rect) -> Result<(), String> {
    // SAFETY: window calls on a handle `ready` just checked.
    unsafe {
        if IsIconic(h).as_bool() || IsZoomed(h).as_bool() {
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        }
        let resizable = GetWindowLongPtrW(h, GWL_STYLE) as u32 & WS_THICKFRAME.0 != 0;
        let mut target = to;
        // Again after the first move: another screen may have another scale,
        // and the invisible borders change with it.
        for _ in 0..4 {
            let (seen, whole) = rects(h)?;
            if !resizable {
                let (w, t) = (seen[2] - seen[0], seen[3] - seen[1]);
                let (x, y) = (
                    to[0] + (to[2] - to[0] - w).max(0) / 2,
                    to[1] + (to[3] - to[1] - t).max(0) / 2,
                );
                target = [x, y, x + w, y + t];
            }
            if near(seen, target, 1) {
                return Ok(());
            }
            let edge = |i: usize| target[i] + whole[i] - seen[i];
            let (l, t, r, b) = (edge(0), edge(1), edge(2), edge(3));
            SetWindowPos(h, Some(HWND_TOP), l, t, r - l, b - t, SWP_NOACTIVATE).map_err(|e| e.message())?;
            std::thread::sleep(Duration::from_millis(40));
        }
        let (seen, _) = rects(h)?;
        // An app may insist on a smallest size: its corner is what counts.
        if (seen[0] - target[0]).abs() <= NEAR_PX && (seen[1] - target[1]).abs() <= NEAR_PX {
            return Ok(());
        }
        Err("it did not move there".into())
    }
}

fn near(a: Rect, b: Rect, by: i32) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= by)
}

/// Bring a window to the front with the keyboard focus.
fn front(h: HWND, restore: bool) -> Result<(), String> {
    // SAFETY: window calls on a handle `ready` just checked; one tagged key
    // that no program uses.
    unsafe {
        if IsIconic(h).as_bool() || (restore && IsZoomed(h).as_bool()) {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        for attempt in 0..3 {
            let _ = SetForegroundWindow(h);
            std::thread::sleep(Duration::from_millis(60));
            if GetForegroundWindow() == h {
                return Ok(());
            }
            if attempt == 0 {
                // Windows gives the foreground only to a program that got the
                // last input: send a key that does nothing.
                let key = |flags: KEYBD_EVENT_FLAGS| INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VIRTUAL_KEY(0xE8),
                            dwFlags: flags,
                            dwExtraInfo: EXTRA_INFO,
                            ..Default::default()
                        },
                    },
                };
                SendInput(
                    &[key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)],
                    size_of::<INPUT>() as i32,
                );
            }
        }
    }
    Err("window_failed: Windows kept another window in front; click the window instead".into())
}

/// Keep where these windows are before they go to their new places. Nothing
/// is kept when all are there already, so a repeated `arrange` keeps the undo.
fn remember(places: &[(isize, Rect)]) {
    let there = |(id, to): &(isize, Rect)| rects(probe::hwnd(*id)).is_ok_and(|(seen, _)| near(seen, *to, NEAR_PX));
    if places.iter().all(there) {
        return;
    }
    let now = places
        .iter()
        .filter_map(|(id, _)| {
            let mut p = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            // SAFETY: a sized out struct.
            unsafe { GetWindowPlacement(probe::hwnd(*id), &mut p) }.ok()?;
            Some((*id, p))
        })
        .collect();
    let mut before = BEFORE.lock().unwrap_or_else(|e| e.into_inner());
    if before.len() == MAX_UNDO {
        before.remove(0);
    }
    before.push(now);
}

fn undo() -> Result<String, String> {
    let before = BEFORE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .pop()
        .unwrap_or_default();
    let back = before
        .iter()
        .rev()
        // SAFETY: a placement Windows gave for this same handle; a closed one fails.
        .filter(|(id, p)| {
            ready(probe::hwnd(*id), "").is_ok() && unsafe { SetWindowPlacement(probe::hwnd(*id), p) }.is_ok()
        })
        .count();
    if back == 0 {
        return Err("window_not_found: there is nothing to put back".into());
    }
    Ok(format!("{back} windows are back where they were"))
}

/// Exposed for the end-to-end test: where a window is seen.
pub fn seen_rect(id: isize) -> Option<Rect> {
    rects(probe::hwnd(id)).ok().map(|(seen, _)| seen)
}

/// Exposed for the end-to-end test: put a window back, or close it.
pub fn leave(id: isize, back: Option<Rect>) -> Result<(), String> {
    match back {
        Some(rect) => put(probe::hwnd(id), rect),
        // SAFETY: a message to a window handle; a stale one fails.
        None => unsafe { PostMessageW(Some(probe::hwnd(id)), WM_CLOSE, WPARAM(0), LPARAM(0)) }.map_err(|e| e.message()),
    }
}

/// Exposed for the end-to-end test: the screens as arranged on.
pub fn screens() -> Vec<Screen> {
    capture::screens()
}
