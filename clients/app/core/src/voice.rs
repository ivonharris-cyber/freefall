//! Push to talk: the key goes down, a voice task starts and the microphone
//! opens; the key comes up, the microphone closes and the brain transcribes
//! what it was sent. The microphone is open only in between, and never
//! longer than [`MAX_HOLD`]. A short tap leaves it open: it closes after a
//! pause in the speech ([`crate::endpoint`]), or on the next tap.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::audio::Chunker;
use crate::bridge::{AppError, Bridge};
use crate::endpoint::{Endpoint, Heard, NOBODY};
use crate::mic::Microphone;

/// A key held this long is let go (a stuck key must not keep the microphone open).
pub const MAX_HOLD: Duration = Duration::from_secs(60);

/// A press shorter than this is a tap.
pub const TAP: Duration = Duration::from_millis(350);
const WATCH: Duration = Duration::from_millis(40);

/// The recording that is open now.
#[derive(Clone, Copy)]
struct Held {
    id: u64,
    since: Instant,
    /// Nobody holds the key: a pause closes it.
    hands_off: bool,
}

pub struct Ptt {
    bridge: Bridge,
    mic: Arc<Mutex<Box<dyn Microphone>>>,
    chunker: Arc<Mutex<Chunker>>,
    /// The voice task being recorded, if any.
    held: Arc<Mutex<Option<Held>>>,
    endpoint: Arc<Mutex<Endpoint>>,
    /// The newest voice task, also after it ended.
    last: Arc<Mutex<Option<u64>>>,
}

impl Ptt {
    pub fn new(bridge: Bridge, mic: Box<dyn Microphone>) -> Self {
        Ptt {
            bridge,
            mic: Arc::new(Mutex::new(mic)),
            chunker: Arc::new(Mutex::new(Chunker::new(40))),
            held: Arc::new(Mutex::new(None)),
            endpoint: Arc::default(),
            last: Arc::default(),
        }
    }

    pub fn recording(&self) -> bool {
        self.held.lock().unwrap().is_some()
    }

    /// Whether `id` was asked for by voice.
    pub fn was_spoken(&self, id: u64) -> bool {
        *self.last.lock().unwrap() == Some(id)
    }

    /// The talk key went down. A repeat (key auto-repeat) changes nothing; a
    /// press while a tapped microphone listens sends what was said.
    pub fn press(&self, mode: &str, private: Option<&str>) -> Result<(), AppError> {
        let held = *self.held.lock().unwrap();
        match held {
            Some(h) if h.hands_off => self.finish(Some(h.id)),
            Some(_) => {}
            None => self.open(mode, private, false)?,
        }
        Ok(())
    }

    /// Listen with nobody at the key: a pause sends, silence closes unsent.
    pub fn listen(&self, mode: &str, private: Option<&str>) -> Result<(), AppError> {
        self.open(mode, private, true)
    }

    fn open(&self, mode: &str, private: Option<&str>, hands_off: bool) -> Result<(), AppError> {
        let mut held = self.held.lock().unwrap();
        if held.is_some() {
            return Ok(());
        }
        let id = self.bridge.voice_begin(mode, private)?;
        *self.chunker.lock().unwrap() = Chunker::new(40);
        *self.endpoint.lock().unwrap() = Endpoint::default();
        let (bridge, chunker, endpoint) = (self.bridge.clone(), self.chunker.clone(), self.endpoint.clone());
        let started = self.mic.lock().unwrap().start(Box::new(move |samples| {
            endpoint.lock().unwrap().push(samples);
            for c in chunker.lock().unwrap().push(samples) {
                bridge.voice_chunk(c);
            }
        }));
        if let Err(why) = started {
            // No microphone: the voice task is stopped, nothing is sent.
            self.bridge.stop(id);
            return Err(AppError {
                code: "mic",
                detail: Some(why),
            });
        }
        *held = Some(Held {
            id,
            since: Instant::now(),
            hands_off,
        });
        *self.last.lock().unwrap() = Some(id);
        let this = self.clone_parts();
        std::thread::spawn(move || this.watch(id));
        Ok(())
    }

    /// Close recording `id` when its time has come: a stuck key lets go by
    /// itself, a tapped microphone follows the speech, and none stays open
    /// for a task that has already ended.
    fn watch(&self, id: u64) {
        loop {
            std::thread::sleep(WATCH);
            let Some(h) = self.held.lock().unwrap().filter(|h| h.id == id) else {
                return;
            };
            let heard = self.endpoint.lock().unwrap().heard();
            // By the clock too: a blocked microphone may deliver nothing at all.
            let nobody = heard == Heard::Nothing || (heard == Heard::Waiting && h.since.elapsed() >= NOBODY);
            if !self.bridge.busy() || (h.hands_off && nobody) {
                self.cancel(id);
            } else if h.since.elapsed() >= MAX_HOLD || (h.hands_off && heard == Heard::Finished) {
                self.finish(Some(id));
            }
        }
    }

    /// The talk key came up: a tap goes on listening, a held key sends.
    pub fn let_go(&self) {
        {
            let mut held = self.held.lock().unwrap();
            if let Some(h) = held.as_mut() {
                if h.hands_off {
                    return;
                }
                if h.since.elapsed() < TAP {
                    h.hands_off = true;
                    return;
                }
            }
        }
        self.release();
    }

    /// Close the microphone and send what was said.
    pub fn release(&self) {
        self.finish(None);
    }

    /// `only`: leave any other recording alone.
    fn finish(&self, only: Option<u64>) {
        let mut held = self.held.lock().unwrap();
        if held.is_none_or(|h| only.is_some_and(|id| id != h.id)) {
            return;
        }
        *held = None;
        self.mic.lock().unwrap().stop();
        if let Some(tail) = self.chunker.lock().unwrap().flush() {
            self.bridge.voice_chunk(tail);
        }
        self.bridge.voice_end();
    }

    /// Close recording `id` and stop its task: nothing is transcribed.
    fn cancel(&self, id: u64) {
        let ours = self.held.lock().unwrap().is_some_and(|h| h.id == id);
        if ours {
            self.abort();
            self.bridge.stop(id);
        }
    }

    /// Stop listening when nobody holds the key (hands-free was turned off).
    pub fn stop_listening(&self) {
        let held = *self.held.lock().unwrap();
        if let Some(h) = held.filter(|h| h.hands_off) {
            self.cancel(h.id);
        }
    }

    /// Stop recording without sending the end (the task is being stopped).
    pub fn abort(&self) {
        let mut held = self.held.lock().unwrap();
        if held.take().is_some() {
            self.mic.lock().unwrap().stop();
            self.chunker.lock().unwrap().flush();
        }
    }

    fn clone_parts(&self) -> Ptt {
        Ptt {
            bridge: self.bridge.clone(),
            mic: self.mic.clone(),
            chunker: self.chunker.clone(),
            held: self.held.clone(),
            endpoint: self.endpoint.clone(),
            last: self.last.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::{BridgeConfig, NullSink};
    use crate::mic::FakeMic;
    use crate::os::{AppEntry, BackendFactory, FakeFactory, Prepared};
    use freefall_client_core::protocol::Mode;

    /// A task that runs for as long as a test does, or fails at once.
    struct Backend {
        works: bool,
    }

    impl BackendFactory for Backend {
        fn list_apps(&self) -> Result<Vec<AppEntry>, String> {
            FakeFactory.list_apps()
        }
        fn build(&self, mode: Mode, private: Option<&str>) -> Result<Prepared, String> {
            if !self.works {
                return Err("no screen".into());
            }
            std::thread::sleep(Duration::from_secs(30));
            FakeFactory.build(mode, private)
        }
        fn label(&self) -> &'static str {
            "fake"
        }
        fn client_name(&self) -> String {
            FakeFactory.client_name()
        }
    }

    fn ptt(mic: FakeMic) -> Ptt {
        ptt_on(mic, true)
    }

    fn ptt_on(mic: FakeMic, works: bool) -> Ptt {
        let bridge = Bridge::new(
            BridgeConfig {
                brain_url: "ws://127.0.0.1:1/v1/session".into(),
                seconds: 5,
            },
            Arc::new(Backend { works }),
            Arc::new(NullSink),
        );
        Ptt::new(bridge, Box::new(mic))
    }

    #[test]
    fn the_microphone_is_open_only_between_press_and_release() {
        let mic = FakeMic::default();
        let p = ptt(mic.clone());
        assert_eq!((mic.opened(), mic.closed()), (0, 0));
        assert!(!mic.running_now());
        p.press("dry-run", None).unwrap();
        assert!(p.recording() && mic.running_now());
        p.press("dry-run", None).unwrap(); // auto-repeat
        assert_eq!(mic.opened(), 1);
        p.release();
        assert!(!p.recording() && !mic.running_now());
        assert_eq!((mic.opened(), mic.closed()), (1, 1));
        p.release(); // a second release does nothing
        assert_eq!(mic.closed(), 1);
    }

    fn say(mic: &FakeMic, level: i16, blocks: usize) {
        for _ in 0..blocks {
            mic.feed(&[level; 480]);
        }
    }

    fn closes(mic: &FakeMic) -> bool {
        let end = Instant::now() + Duration::from_secs(5);
        while mic.running_now() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        !mic.running_now()
    }

    #[test]
    fn a_tap_listens_until_a_pause() {
        let mic = FakeMic::default();
        let p = ptt(mic.clone());
        p.press("dry-run", None).unwrap();
        p.let_go();
        assert!(p.recording() && mic.running_now(), "a tap leaves the microphone open");
        say(&mic, 10, 25);
        say(&mic, 6000, 50);
        std::thread::sleep(WATCH * 3);
        assert!(mic.running_now(), "still speaking");
        say(&mic, 10, 70);
        assert!(closes(&mic) && !p.recording());
    }

    #[test]
    fn a_second_tap_sends_and_a_held_key_ends_on_release() {
        let mic = FakeMic::default();
        let p = ptt(mic.clone());
        p.press("dry-run", None).unwrap();
        p.let_go();
        p.press("dry-run", None).unwrap();
        assert!(!mic.running_now(), "the second tap closes it");
        p.let_go();
        assert_eq!((mic.opened(), mic.closed()), (1, 1));

        let mic = FakeMic::default();
        let p = ptt(mic.clone());
        p.press("dry-run", None).unwrap();
        say(&mic, 6000, 50);
        say(&mic, 10, 100);
        std::thread::sleep(TAP + WATCH);
        assert!(mic.running_now(), "a pause does not close a held key");
        p.let_go();
        assert!(!mic.running_now());
    }

    #[test]
    fn listening_to_nobody_closes_and_stops_its_task() {
        let mic = FakeMic::default();
        let p = ptt(mic.clone());
        p.listen("dry-run", None).unwrap();
        let id = p.bridge.tasks()[0].id;
        assert!(p.was_spoken(id) && !p.was_spoken(id + 1));
        say(&mic, 10, 1001);
        assert!(closes(&mic));

        let mic = FakeMic::default();
        let p = ptt(mic.clone());
        p.listen("dry-run", None).unwrap();
        let long_ago = Instant::now().checked_sub(NOBODY).unwrap();
        p.held.lock().unwrap().as_mut().unwrap().since = long_ago;
        assert!(closes(&mic), "a microphone that delivers nothing closes too");

        let mic = FakeMic::default();
        let p = ptt(mic.clone());
        p.stop_listening();
        p.listen("dry-run", None).unwrap();
        p.stop_listening();
        assert!(!mic.running_now() && !p.recording());
    }

    #[test]
    fn the_microphone_closes_when_its_task_fails() {
        let mic = FakeMic::default();
        let p = ptt_on(mic.clone(), false);
        p.listen("dry-run", None).unwrap();
        assert!(closes(&mic) && !p.recording());
    }

    #[test]
    fn no_microphone_means_no_voice_task() {
        let mic = FakeMic::failing("no microphone found");
        let p = ptt(mic);
        let e = p.press("dry-run", None).unwrap_err();
        assert_eq!(e.code, "mic");
        assert!(!p.recording());
        assert_eq!(e.detail.as_deref(), Some("no microphone found"));
    }

    #[test]
    fn a_drive_voice_request_is_refused_before_the_microphone_opens() {
        let mic = FakeMic::default();
        let p = ptt(mic.clone());
        assert_eq!(p.press("drive", None).unwrap_err().code, "drive_gated");
        assert_eq!(mic.opened(), 0);
    }
}
