//! `open`, `window` and `arrange` on the real desktop, with two Windows apps:
//! Notepad and Photos. It touches only those: opens them, arranges them,
//! puts them back, and closes the windows it opened.
//!
//! It moves real windows, so it runs only when FREEFALL_WINDOWS_DESK=1.
#![cfg(windows)]

use std::time::{Duration, Instant};

use freefall_client_core::desk::{self, Desk, DeskOp, Place, Rect, Role, ScreenRef};
use freefall_windows::win::desk::{WinDesk, screens, seen_rect};
use freefall_windows::win::{self, open, probe};

/// Windows of an app by title ending, as handles.
fn titled(end: &str) -> Vec<isize> {
    probe::raw_windows()
        .iter()
        .filter(|w| w.visible && !w.cloaked && !w.tool && probe::title(w.hwnd).ends_with(end))
        .map(|w| w.hwnd)
        .collect()
}

fn wait_for(end: &str) -> isize {
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(id) = titled(end).first() {
            return *id;
        }
        assert!(Instant::now() < until, "{end} did not open");
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn near(a: Rect, b: Rect) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 2)
}

fn window(name: &str, place: Place, screen: Option<Role>, always: bool) -> DeskOp {
    DeskOp::Window {
        name: name.into(),
        place,
        screen: screen.map(ScreenRef::Role),
        always,
    }
}

#[test]
fn notepad_and_photos_open_and_go_where_they_are_told() {
    if std::env::var("FREEFALL_WINDOWS_DESK").as_deref() != Ok("1") {
        eprintln!("skipped: set FREEFALL_WINDOWS_DESK=1 on a Windows desktop you can give to the test");
        return;
    }
    win::init().unwrap();
    let (notepads, photos) = (titled("Notepad"), titled("Photos"));
    eprintln!("already open: {} Notepad, {} Photos", notepads.len(), photos.len());

    assert_eq!(open::open("Notepad").unwrap(), "shell-open");
    assert_eq!(open::open("photos").unwrap(), "shell-open");
    wait_for("Photos");
    wait_for("Notepad");
    std::thread::sleep(Duration::from_secs(2));

    let file = std::env::temp_dir().join(format!("freefall-desk-{}.json", std::process::id()));
    let mut d = WinDesk::with_file(file.clone());
    let all = screens();
    for s in &all {
        eprintln!("screen {}: {:?}, usable {:?}", s.id, s.bounds, s.work);
    }
    let both = DeskOp::Arrange {
        only: vec!["Notepad".into(), "Photos".into()],
    };
    let place = |id| seen_rect(id).unwrap();
    let work = |role| {
        let id = d_screen(&file, role);
        all.iter().find(|s| s.id == id).unwrap().work
    };
    // The windows the names mean: topmost first, as the client finds them.
    let (n, p) = (wait_for("Notepad"), wait_for("Photos"));
    let start = (place(n), place(p));

    eprintln!("arrange: {}", d.run(&both).unwrap());
    eprintln!("Notepad {:?}, Photos {:?}", place(n), place(p));
    assert!(near(place(n), work(Role::Main)), "Notepad fills the main screen");
    assert!(near(place(p), work(Role::Media)), "Photos fills the media screen");

    d.run(&both).unwrap(); // again: nothing moves, and the undo stays
    eprintln!("undo: {}", d.run(&DeskOp::Undo).unwrap());
    std::thread::sleep(Duration::from_millis(300));
    let back = (place(n), place(p));
    eprintln!("before {start:?}, after undo {back:?}");
    assert!(near(start.0, back.0) && near(start.1, back.1));

    for (role, part) in [
        (Role::Laptop, Place::Left),
        (Role::Media, Place::Right),
        (Role::Main, Place::LeftThird),
    ] {
        let said = d.run(&window("Notepad", part, Some(role), false)).unwrap();
        eprintln!("Notepad {part:?} on {role:?}: {said}: {:?}", place(n));
        assert!(near(place(n), part.rect(work(role))), "{role:?}");
    }
    // Learned: Photos goes to the laptop's right half on the next arrange.
    d.run(&window("Photos", Place::Right, Some(Role::Laptop), true))
        .unwrap();
    d.run(&window("Photos", Place::Full, Some(Role::Main), false)).unwrap();
    d.run(&both).unwrap();
    assert!(near(place(p), Place::Right.rect(work(Role::Laptop))), "learned place");
    eprintln!("learned file: {}", std::fs::read_to_string(&file).unwrap());

    d.run(&window("Notepad", Place::Minimize, None, false)).unwrap();
    d.run(&window("Notepad", Place::Front, None, false)).unwrap();
    let e = d
        .run(&window("no such app 7f3a", Place::Left, None, false))
        .unwrap_err();
    assert!(e.starts_with("window_not_found"));
    let _ = std::fs::remove_file(&file);

    // Close only what this test opened; an own window is put back instead.
    for (id, first, ours) in [(n, start.0, !notepads.contains(&n)), (p, start.1, !photos.contains(&p))] {
        eprintln!(
            "{}: opened by this test: {ours}",
            probe::title(id).rsplit(" - ").next().unwrap_or("")
        );
        win::desk::leave(id, (!ours).then_some(first)).unwrap();
    }
}

fn d_screen(file: &std::path::Path, role: Role) -> u32 {
    WinDesk::with_file(file.to_path_buf())
        .display(ScreenRef::Role(role))
        .or_else(|| desk::Workspace::default().screen(ScreenRef::Role(Role::Main), &screens()))
        .unwrap()
}

/// `screen media` and back: one capture backend shows every screen in turn.
/// The pictures are measured and dropped.
#[test]
fn one_session_can_look_at_every_screen() {
    use freefall_client_core::privacy::{self, CaptureScope};
    if std::env::var("FREEFALL_WINDOWS_DESK").as_deref() != Ok("1") {
        return;
    }
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let ids: Vec<u32> = screens().iter().map(|s| s.id).collect();
    for id in ids.iter().chain(ids.iter().rev()) {
        let bounds = b.capture.display_bounds(*id).unwrap();
        let plan = privacy::plan_capture(&CaptureScope::FullScreen { display: *id }, bounds, &[]).unwrap();
        let f = b.capture.grab(*id, &plan).unwrap();
        eprintln!("screen {id}: {bounds:?} seen as {}x{}", f.width, f.height);
        let shape = f.width as f64 / f.height as f64;
        assert!((shape - bounds[2] / bounds[3]).abs() < 0.02);
    }
}
