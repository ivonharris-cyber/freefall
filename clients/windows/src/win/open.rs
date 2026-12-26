//! `open` lines in Drive mode: an app by the name the Start menu shows
//! (`Photos`, `Notepad`), a folder or document that exists, or a web address,
//! through the Windows shell (ShellExecuteExW). Only the name is passed:
//! never arguments.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT, SEE_MASK_FLAG_NO_UI,
    SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHGetKnownFolderItem, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
    ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SW_SHOWNORMAL};
use windows::core::{PCWSTR, w};

use crate::winlist;

/// How long an app may take to come to the front.
const FRONT_WAIT: Duration = Duration::from_secs(4);

/// Wait until another window than `before` is in front, so the keys of the
/// next line do not go to the old one. An app that was in front already, or
/// is slow, only costs the wait.
fn wait_for_front(before: HWND) {
    let until = Instant::now() + FRONT_WAIT;
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
        // SAFETY: a read-only query.
        let now = unsafe { GetForegroundWindow() };
        if !now.is_invalid() && now != before {
            std::thread::sleep(Duration::from_millis(250));
            return;
        }
    }
}

/// Open `name`; Ok says how, for the command result.
pub fn open(name: &str) -> Result<String, String> {
    let target = winlist::open_target(name)?;
    // The Start menu knows apps Windows cannot find by a plain name (Photos).
    let target = match winlist::is_app_name(name) {
        true => winlist::start_app(name, &start_apps())?.map_or(target, |id| format!("shell:AppsFolder\\{id}")),
        false => target,
    };
    let wide: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: PCWSTR(wide.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: a read-only query.
    let before = unsafe { GetForegroundWindow() };
    // SAFETY: `info` and the string it points to live across the call.
    unsafe { ShellExecuteExW(&mut info) }
        .map_err(|e| format!("open_not_found: Windows could not open {name:?}: {}", e.message()))?;
    wait_for_front(before);
    Ok("shell-open".into())
}

/// Every app in the Start menu as (name, id). Empty when it cannot be read.
pub fn start_apps() -> Vec<(String, String)> {
    let text = |item: &IShellItem, kind: SIGDN| {
        // SAFETY: the returned string is ours, read once and freed.
        unsafe {
            let p = item.GetDisplayName(kind).ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            s
        }
    };
    let mut out = Vec::new();
    // SAFETY: plain COM calls on interfaces owned here; COM is started by `init`.
    let list = unsafe {
        SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)
            .and_then(|folder| folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems))
    };
    let Ok(list) = list else { return out };
    loop {
        let mut item = [None];
        let mut got = 0u32;
        // SAFETY: one slot and a count to fill.
        if unsafe { list.Next(&mut item, Some(&mut got)) }.is_err() || got == 0 {
            return out;
        }
        if let Some(item) = &item[0]
            && let (Some(name), Some(id)) = (text(item, SIGDN_NORMALDISPLAY), text(item, SIGDN_PARENTRELATIVEPARSING))
        {
            out.push((name, id));
        }
    }
}
