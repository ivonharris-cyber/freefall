//! Windows and screens: the `window`, `arrange` and `screen` lines, and where
//! each window goes. Pure: the OS backend lists windows and moves them
//! ([`Desk`]); every decision is made and tested here.
//!
//! ```text
//! window "Spotify" full media          put a window somewhere
//! window "Spotify" full media always   ... and remember it for `arrange`
//! window "Spotify" front|minimize|restore|close
//! arrange | arrange "Notepad, Photos" | arrange undo
//! screen media                         look at another screen
//! ```

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_NAME_CHARS: usize = 120;
/// Windows told to the model at most.
pub const MAX_LISTED: usize = 40;
/// `[left, top, right, bottom]` in physical pixels.
pub type Rect = [i32; 4];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Place {
    Full,
    Left,
    Right,
    Upper,
    Lower,
    Center,
    LeftThird,
    MiddleThird,
    RightThird,
    Front,
    Minimize,
    Restore,
    Close,
}

impl Place {
    pub fn parse(s: &str) -> Option<Place> {
        serde_json::from_value(Value::String(s.into())).ok()
    }
    /// It gives the window a place on a screen (the rest only change its state).
    pub fn lays_out(self) -> bool {
        !matches!(self, Place::Front | Place::Minimize | Place::Restore | Place::Close)
    }
    /// The part of the work area this place is.
    pub fn rect(self, area: Rect) -> Rect {
        let [l, t, r, b] = area;
        let (w, h) = (r - l, b - t);
        let x = |n: i32, d: i32| l + w * n / d;
        let y = |n: i32, d: i32| t + h * n / d;
        match self {
            Place::Left => [l, t, x(1, 2), b],
            Place::Right => [x(1, 2), t, r, b],
            Place::Upper => [l, t, r, y(1, 2)],
            Place::Lower => [l, y(1, 2), r, b],
            Place::Center => [x(1, 6), y(1, 10), x(5, 6), y(9, 10)],
            Place::LeftThird => [l, t, x(1, 3), b],
            Place::MiddleThird => [x(1, 3), t, x(2, 3), b],
            Place::RightThird => [x(2, 3), t, r, b],
            _ => area,
        }
    }
}

/// What a screen is for. The names are the ones the model writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// The workstation: the primary screen.
    Main,
    /// Music, video and photos: the screen above the main one.
    Media,
    /// Diagnostics: the remaining screen.
    Laptop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenRef {
    Role(Role),
    Number(u32),
}

impl ScreenRef {
    pub fn parse(s: &str) -> Option<ScreenRef> {
        match s {
            "main" => Some(ScreenRef::Role(Role::Main)),
            "media" => Some(ScreenRef::Role(Role::Media)),
            "laptop" => Some(ScreenRef::Role(Role::Laptop)),
            _ => s.parse().ok().filter(|n| (1..=9).contains(n)).map(ScreenRef::Number),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum DeskOp {
    Window {
        name: String,
        place: Place,
        screen: Option<ScreenRef>,
        always: bool,
    },
    /// Tile the open windows; `only` names the ones to touch (empty: all).
    Arrange {
        only: Vec<String>,
    },
    Undo,
    Look(ScreenRef),
}

/// The canonical line the brain sends (src/freefall/desk.py writes it).
/// `text`: the unquoted first string, if there is one; `tail`: what follows.
pub fn parse(verb: &str, text: Option<String>, tail: &str) -> Result<DeskOp, String> {
    let mut words = tail.split_whitespace();
    let named = |s: &str| -> Result<String, String> {
        let s = s.trim();
        if s.is_empty() || s.chars().count() > MAX_NAME_CHARS || s.chars().any(char::is_control) {
            return Err("needs a window name".into());
        }
        Ok(s.to_string())
    };
    let op = match verb {
        "window" => {
            let name = named(&text.ok_or("window needs a quoted name")?)?;
            let place = words.next().and_then(Place::parse).ok_or("unknown window place")?;
            let mut next = words.next();
            let screen = next.and_then(ScreenRef::parse);
            if screen.is_some() {
                next = words.next();
            }
            let always = next == Some("always");
            if next.is_some() && !always {
                return Err("unknown window option".into());
            }
            if !place.lays_out() && (screen.is_some() || always) {
                return Err("only a place on a screen takes a screen".into());
            }
            DeskOp::Window {
                name,
                place,
                screen,
                always,
            }
        }
        "arrange" => match text {
            Some(list) => DeskOp::Arrange {
                only: list.split(',').map(named).collect::<Result<_, _>>()?,
            },
            None => match words.next() {
                None => DeskOp::Arrange { only: vec![] },
                Some("undo") => DeskOp::Undo,
                Some(_) => return Err("unknown arrange option".into()),
            },
        },
        "screen" => DeskOp::Look(words.next().and_then(ScreenRef::parse).ok_or("unknown screen")?),
        _ => return Err("not a window line".into()),
    };
    match words.next() {
        Some(_) => Err("too many arguments".into()),
        None => Ok(op),
    }
}

/// One screen: `id` is its display number in the session.
#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    pub id: u32,
    pub bounds: Rect,
    /// Without the taskbar.
    pub work: Rect,
}

/// One open app window.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DeskWindow {
    pub id: isize,
    /// The program's file name without `.exe`.
    pub app: String,
    pub title: String,
    pub bounds: Rect,
    pub minimized: bool,
    /// Its title is never told to the model (a password manager).
    pub private: bool,
}

/// What the user taught: kept in `workspace.json`, in plain words so it can
/// be read, edited and copied to another computer.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    /// Which display number has which role, when the guess is wrong.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub screens: Vec<ScreenRule>,
    #[serde(default)]
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScreenRule {
    pub role: Role,
    pub display: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    /// The app's name, or words in its title when `title` is true.
    pub name: String,
    #[serde(default)]
    pub title: bool,
    pub screen: Role,
    pub place: Place,
}

impl Workspace {
    /// Remember a place; the newest word about a name replaces the older one.
    pub fn learn(&self, rule: Rule) -> Workspace {
        let same = |r: &&Rule| !(r.title == rule.title && r.name.eq_ignore_ascii_case(&rule.name));
        let mut rules: Vec<Rule> = self.rules.iter().filter(same).cloned().collect();
        rules.push(rule);
        Workspace {
            screens: self.screens.clone(),
            rules,
        }
    }

    /// A rule about a title beats one about its app: "YouTube" is a browser.
    fn rule_for(&self, w: &DeskWindow) -> Option<&Rule> {
        let title = w.title.to_lowercase();
        self.rules
            .iter()
            .find(|r| r.title && title.contains(&r.name.to_lowercase()))
            .or_else(|| {
                self.rules
                    .iter()
                    .find(|r| !r.title && r.name.eq_ignore_ascii_case(&w.app))
            })
    }

    /// The role of every screen: the user's word, then the primary is main,
    /// the one above it media, and the next one the laptop.
    pub fn roles(&self, screens: &[Screen]) -> Vec<(Role, u32)> {
        let mut out: Vec<(Role, u32)> = Vec::new();
        let give = |role: Role, id: u32, out: &mut Vec<(Role, u32)>| {
            if screens.iter().any(|s| s.id == id) && !out.iter().any(|(r, i)| *r == role || *i == id) {
                out.push((role, id));
            }
        };
        for r in &self.screens {
            give(r.role, r.display, &mut out);
        }
        let Some(primary) = screens.first() else { return out };
        give(Role::Main, primary.id, &mut out);
        for s in screens.iter().filter(|s| s.bounds[3] <= primary.bounds[1]) {
            give(Role::Media, s.id, &mut out);
        }
        for s in screens {
            give(Role::Laptop, s.id, &mut out);
        }
        out
    }

    pub fn screen(&self, wanted: ScreenRef, screens: &[Screen]) -> Option<u32> {
        match wanted {
            ScreenRef::Number(n) => screens.iter().find(|s| s.id == n).map(|s| s.id),
            ScreenRef::Role(role) => self.roles(screens).iter().find(|(r, _)| *r == role).map(|(_, id)| *id),
        }
    }

    /// Where every window goes: its learned screen, else by the kind of app,
    /// else main. A learned part of a screen is kept and the others share
    /// what is left. A screen that is not there falls back to main.
    pub fn arrange(&self, windows: &[DeskWindow], screens: &[Screen]) -> Vec<(isize, Rect)> {
        let Some(primary) = screens.first() else { return vec![] };
        let main = self.screen(ScreenRef::Role(Role::Main), screens).unwrap_or(primary.id);
        let home = |w: &DeskWindow| {
            let role = self.rule_for(w).map_or_else(|| kind(w), |r| r.screen);
            self.screen(ScreenRef::Role(role), screens).unwrap_or(main)
        };
        let mut out = Vec::new();
        for s in screens {
            let here: Vec<&DeskWindow> = windows.iter().filter(|w| !w.minimized && home(w) == s.id).collect();
            let pinned = |w: &&DeskWindow| self.rule_for(w).map(|r| r.place).filter(|p| *p != Place::Full);
            let mut free = s.work;
            for w in &here {
                if let Some(place) = pinned(w) {
                    out.push((w.id, place.rect(s.work)));
                    free = left_over(free, place, s.work);
                }
            }
            let rest: Vec<&&DeskWindow> = here.iter().filter(|w| pinned(w).is_none()).collect();
            out.extend(rest.iter().map(|w| w.id).zip(tile(rest.len(), free)));
        }
        out
    }
}

/// The work area without a pinned half or side third (all of it when nothing
/// useful would be left).
fn left_over(free: Rect, place: Place, work: Rect) -> Rect {
    let p = place.rect(work);
    let [l, t, r, b] = free;
    let next = match place {
        Place::Left | Place::LeftThird => [l.max(p[2]), t, r, b],
        Place::Right | Place::RightThird => [l, t, r.min(p[0]), b],
        Place::Upper => [l, t.max(p[3]), r, b],
        Place::Lower => [l, t, r, b.min(p[1])],
        _ => free,
    };
    let useful = next[2] - next[0] >= (work[2] - work[0]) / 4 && next[3] - next[1] >= (work[3] - work[1]) / 4;
    if useful { next } else { work }
}

/// `n` cells filling `area`, in the number of columns that keeps each cell
/// closest to a normal window's shape. The last row stretches.
pub fn tile(n: usize, area: Rect) -> Vec<Rect> {
    if n == 0 {
        return vec![];
    }
    let (w, h) = ((area[2] - area[0]) as f64, (area[3] - area[1]) as f64);
    let shape = |cols: usize| {
        let rows = n.div_ceil(cols) as f64;
        ((w / cols as f64) / (h / rows) / 1.3).ln().abs()
    };
    let cols = (1..=n).min_by(|a, b| shape(*a).total_cmp(&shape(*b))).unwrap_or(1);
    let rows = n.div_ceil(cols);
    let at = |from: i32, to: i32, i: usize, of: usize| from + ((to - from) as i64 * i as i64 / of as i64) as i32;
    (0..n)
        .map(|i| {
            let (row, col) = (i / cols, i % cols);
            let in_row = if row == rows - 1 { n - row * cols } else { cols };
            [
                at(area[0], area[2], col, in_row),
                at(area[1], area[3], row, rows),
                at(area[0], area[2], col + 1, in_row),
                at(area[1], area[3], row + 1, rows),
            ]
        })
        .collect()
}

const MEDIA_APPS: &[&str] = &[
    "spotify",
    "vlc",
    "wmplayer",
    "microsoft.media.player",
    "photos",
    "photosapp",
    "microsoft.photos",
    "itunes",
    "applemusic",
    "appletv",
    "netflix",
    "plex",
    "mpv",
    "mpc-hc64",
    "kodi",
];
const DIAGNOSTIC_APPS: &[&str] = &[
    "taskmgr",
    "perfmon",
    "resmon",
    "eventvwr",
    "mmc",
    "hwinfo64",
    "hwmonitor",
    "msiafterburner",
    "gpu-z",
    "cpuz",
    "docker desktop",
    "tailscale-ipn",
    "wireshark",
    "nvidia app",
    "crystaldiskinfo",
];

/// Where a kind of app goes until the user says otherwise: by its program, or
/// by a title that is only the app's name (Photos runs in OneDrive.App.exe).
fn kind(w: &DeskWindow) -> Role {
    let names = [w.app.to_lowercase(), w.title.trim().to_lowercase()];
    let one_of = |list: &[&str]| names.iter().any(|n| list.contains(&n.as_str()));
    if one_of(MEDIA_APPS) {
        Role::Media
    } else if one_of(DIAGNOSTIC_APPS) {
        Role::Laptop
    } else {
        Role::Main
    }
}

/// The window `name` means, topmost first on a tie, and whether only its
/// title said so.
pub fn find<'a>(windows: &'a [DeskWindow], name: &str) -> Option<(&'a DeskWindow, bool)> {
    let want = name.trim().to_lowercase();
    let want = want.strip_suffix(".exe").unwrap_or(&want);
    if want.is_empty() {
        return None;
    }
    let score = |w: &DeskWindow| {
        let (app, title) = (w.app.to_lowercase(), w.title.to_lowercase());
        if app == want {
            Some((0, false))
        } else if title == want || title.ends_with(&format!(" - {want}")) {
            Some((1, true))
        } else if title.contains(want) {
            Some((2, true))
        } else if want.chars().count() >= 3 && app.contains(want) {
            Some((3, false))
        } else {
            None
        }
    };
    windows
        .iter()
        .filter_map(|w| score(w).map(|s| (w, s)))
        .min_by_key(|(_, (rank, _))| *rank)
        .map(|(w, (_, by_title))| (w, by_title))
}

/// The display a window is on: the one showing the largest part of it.
pub fn screen_of(bounds: Rect, screens: &[Screen]) -> Option<u32> {
    let part = |s: &Screen| {
        let w = (bounds[2].min(s.bounds[2]) - bounds[0].max(s.bounds[0])).max(0) as i64;
        let h = (bounds[3].min(s.bounds[3]) - bounds[1].max(s.bounds[1])).max(0) as i64;
        w * h
    };
    screens
        .iter()
        .filter(|s| part(s) > 0)
        .max_by_key(|s| part(s))
        .map(|s| s.id)
}

/// What the model is told: every screen with its role and every window with
/// its screen. A minimized window, which no picture could show, is named by
/// its app only.
pub fn describe(workspace: &Workspace, windows: &[DeskWindow], screens: &[Screen]) -> Value {
    let roles = workspace.roles(screens);
    let name = |id: u32| {
        roles
            .iter()
            .find(|(_, i)| *i == id)
            .map_or_else(|| Value::from(id), |(r, _)| serde_json::json!(r))
    };
    let screens_out: Vec<Value> = screens
        .iter()
        .map(|s| {
            serde_json::json!({
                "id": s.id, "name": name(s.id),
                "w": s.bounds[2] - s.bounds[0], "h": s.bounds[3] - s.bounds[1],
            })
        })
        .collect();
    let windows_out: Vec<Value> = windows
        .iter()
        .take(MAX_LISTED)
        .map(|w| {
            let title: String = if w.minimized || w.private {
                String::new()
            } else {
                w.title.chars().take(80).collect()
            };
            let screen = if w.minimized {
                Value::Null
            } else {
                screen_of(w.bounds, screens).map_or(Value::Null, name)
            };
            serde_json::json!({ "app": w.app, "title": title, "screen": screen, "minimized": w.minimized })
        })
        .collect();
    serde_json::json!({ "screens": screens_out, "windows": windows_out })
}

/// The OS side: list the windows and carry out one line.
pub trait Desk {
    /// [`describe`] of the desktop as it is now.
    fn view(&mut self) -> Value;
    /// The display number a screen name means.
    fn display(&mut self, screen: ScreenRef) -> Option<u32>;
    /// Carry out a `window` or `arrange` line. Ok: a short note for the model.
    fn run(&mut self, op: &DeskOp) -> Result<String, String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screens() -> Vec<Screen> {
        let s = |id, bounds: Rect, bar| Screen {
            id,
            bounds,
            work: [bounds[0], bounds[1], bounds[2], bounds[3] - bar],
        };
        vec![
            s(1, [0, 0, 1920, 1080], 48),
            s(2, [320, -720, 1600, 0], 48),
            s(3, [1920, 0, 3840, 1200], 48),
        ]
    }
    fn win(id: isize, app: &str, title: &str) -> DeskWindow {
        DeskWindow {
            id,
            app: app.into(),
            title: title.into(),
            bounds: [10, 10, 500, 500],
            ..Default::default()
        }
    }
    fn inside(r: Rect, a: Rect) -> bool {
        r[0] >= a[0] && r[1] >= a[1] && r[2] <= a[2] && r[3] <= a[3] && r[0] < r[2] && r[1] < r[3]
    }

    #[test]
    fn lines_read_as_they_are_written() {
        let window = |place, screen, always| {
            Ok(DeskOp::Window {
                name: "A b".into(),
                place,
                screen,
                always,
            })
        };
        let p = |tail| parse("window", Some("A b".into()), tail);
        assert_eq!(p("left"), window(Place::Left, None, false));
        assert_eq!(
            p("full media always"),
            window(Place::Full, Some(ScreenRef::Role(Role::Media)), true)
        );
        assert_eq!(
            p("right-third 2"),
            window(Place::RightThird, Some(ScreenRef::Number(2)), false)
        );
        for bad in [
            "",
            "sideways",
            "close media",
            "front always",
            "left main extra",
            "left main always x",
            "left 0",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
        assert!(parse("window", None, "left").is_err());
        assert_eq!(parse("arrange", None, ""), Ok(DeskOp::Arrange { only: vec![] }));
        assert_eq!(
            parse("arrange", Some("Notepad, Photos".into()), ""),
            Ok(DeskOp::Arrange {
                only: vec!["Notepad".into(), "Photos".into()]
            })
        );
        assert!(parse("arrange", Some("Notepad,,".into()), "").is_err());
        assert_eq!(parse("arrange", None, "undo"), Ok(DeskOp::Undo));
        assert_eq!(
            parse("screen", None, "laptop"),
            Ok(DeskOp::Look(ScreenRef::Role(Role::Laptop)))
        );
        assert!(parse("screen", None, "").is_err());
    }

    #[test]
    fn the_screens_get_their_roles_and_the_user_can_overrule_them() {
        let w = Workspace::default();
        assert_eq!(
            w.roles(&screens()),
            [(Role::Main, 1), (Role::Media, 2), (Role::Laptop, 3)]
        );
        assert_eq!(w.roles(&screens()[..1]), [(Role::Main, 1)]);
        assert!(w.roles(&[]).is_empty());
        let swapped = Workspace {
            screens: vec![
                ScreenRule {
                    role: Role::Media,
                    display: 3,
                },
                ScreenRule {
                    role: Role::Laptop,
                    display: 9,
                },
            ],
            ..Default::default()
        };
        assert_eq!(
            swapped.roles(&screens()),
            [(Role::Media, 3), (Role::Main, 1), (Role::Laptop, 2)]
        );
        assert_eq!(w.screen(ScreenRef::Number(4), &screens()), None);
    }

    #[test]
    fn apps_go_to_the_screen_for_their_kind_and_nothing_overlaps() {
        let windows = [
            win(1, "Spotify", "Song"),
            win(2, "Taskmgr", "Task Manager"),
            win(3, "chrome", "Mail"),
            win(4, "notepad", "a"),
            win(5, "Code", "b"),
            DeskWindow {
                minimized: true,
                ..win(6, "calc", "c")
            },
        ];
        assert_eq!(kind(&win(7, "OneDrive.App", "Photos")), Role::Media);
        assert_eq!(kind(&win(8, "notepad", "photos.txt - Notepad")), Role::Main);
        let s = screens();
        let out = Workspace::default().arrange(&windows, &s);
        assert_eq!(out.len(), 5, "a minimized window stays minimized");
        let at = |id| out.iter().find(|(i, _)| *i == id).unwrap().1;
        assert_eq!(at(1), s[1].work);
        assert_eq!(at(2), s[2].work);
        let main = [at(3), at(4), at(5)];
        for (i, a) in main.iter().enumerate() {
            assert!(inside(*a, s[0].work));
            for b in &main[i + 1..] {
                assert!(
                    a[2] <= b[0] || b[2] <= a[0] || a[3] <= b[1] || b[3] <= a[1],
                    "{a:?} {b:?}"
                );
            }
        }
        // One screen only: everything goes there.
        let one = Workspace::default().arrange(&windows, &s[..1]);
        assert!(one.iter().all(|(_, r)| inside(*r, s[0].work)));
        assert!(Workspace::default().arrange(&windows, &[]).is_empty());
    }

    #[test]
    fn a_tile_layout_fills_the_area_for_any_number_of_windows() {
        for area in [[0, 0, 1920, 1032], [320, -720, 1600, -48], [1920, 0, 3840, 1152]] {
            for n in 1..=25 {
                let cells = tile(n, area);
                assert_eq!(cells.len(), n);
                assert!(cells.iter().all(|c| inside(*c, area)));
                let covered: i64 = cells.iter().map(|c| (c[2] - c[0]) as i64 * (c[3] - c[1]) as i64).sum();
                assert_eq!(covered, (area[2] - area[0]) as i64 * (area[3] - area[1]) as i64, "{n}");
            }
        }
        assert!(tile(0, [0, 0, 10, 10]).is_empty());
        assert_eq!(tile(2, [0, 0, 1920, 1032]), [[0, 0, 960, 1032], [960, 0, 1920, 1032]]);
    }

    #[test]
    fn it_learns_places_and_the_newest_word_wins() {
        let rule = |name: &str, title, screen, place| Rule {
            name: name.into(),
            title,
            screen,
            place,
        };
        let w = Workspace::default()
            .learn(rule("chrome", false, Role::Media, Place::Full))
            .learn(rule("Chrome", false, Role::Main, Place::Left))
            .learn(rule("youtube", true, Role::Media, Place::Full));
        assert_eq!(w.rules.len(), 2);
        let s = screens();
        let out = w.arrange(
            &[
                win(1, "chrome", "Mail"),
                win(2, "chrome", "Cats - YouTube"),
                win(3, "notepad", ""),
            ],
            &s,
        );
        let at = |id| out.iter().find(|(i, _)| *i == id).unwrap().1;
        assert_eq!(at(1), Place::Left.rect(s[0].work));
        assert_eq!(at(2), s[1].work);
        assert_eq!(at(3), Place::Right.rect(s[0].work), "the rest share what is left");
        // The file reads back as it was written.
        let text = serde_json::to_string_pretty(&w).unwrap();
        assert_eq!(serde_json::from_str::<Workspace>(&text).unwrap(), w);
        assert!(text.contains("\"screen\": \"media\""));
    }

    #[test]
    fn a_name_finds_its_app_before_a_title_that_mentions_it() {
        let windows = [
            win(1, "chrome", "How to use Notepad - Google Chrome"),
            win(2, "Notepad", "todo.txt - Notepad"),
            win(3, "PhotosApp", "Photos"),
        ];
        let id = |n| find(&windows, n).map(|(w, t)| (w.id, t));
        assert_eq!(id("notepad.exe"), Some((2, false)));
        assert_eq!(id("Photos"), Some((3, true)));
        assert_eq!(id("google chrome"), Some((1, true)));
        assert_eq!(id("todo"), Some((2, true)));
        assert_eq!(id("excel"), None);
        assert_eq!(id(" "), None);
    }

    #[test]
    fn hidden_titles_are_not_told() {
        let secret = |id| win(id, "app", "secret plan");
        let v = describe(
            &Workspace::default(),
            &[
                DeskWindow {
                    minimized: true,
                    ..secret(1)
                },
                DeskWindow {
                    private: true,
                    ..secret(2)
                },
                DeskWindow {
                    bounds: [1200, -700, 1400, -100],
                    ..win(3, "vlc", "Film")
                },
            ],
            &screens(),
        );
        assert!(!v.to_string().contains("secret"));
        assert_eq!(v["windows"][2]["screen"], "media");
        assert_eq!(v["windows"][0]["screen"], Value::Null);
        assert_eq!(v["screens"][2]["name"], "laptop");
    }
}
