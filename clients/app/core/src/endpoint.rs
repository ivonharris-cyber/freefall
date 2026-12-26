//! When did the speaker finish? Loudness only, on this computer: a tapped
//! microphone closes after a pause, and closes unsent when nobody speaks.

use std::collections::VecDeque;
use std::time::Duration;

use crate::audio::RATE;

/// A pause this long after speech ends the request.
pub const PAUSE: Duration = Duration::from_millis(1300);
/// Nobody spoke for this long: the microphone closes and nothing is sent.
pub const NOBODY: Duration = Duration::from_secs(20);
/// Shorter sounds (a click, a key) are not speech.
const MIN_SPEECH: Duration = Duration::from_millis(200);
/// The room is as loud as the quietest moment of this long.
const ROOM: Duration = Duration::from_secs(3);
/// Speech is this many times louder than the room, within fixed bounds.
const OVER_ROOM: f32 = 3.0;
const QUIETEST_SPEECH: f32 = 0.008;
const LOUDEST_ROOM: f32 = 0.05;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heard {
    Waiting,
    Speaking,
    /// Speech, then a pause.
    Finished,
    /// No speech at all.
    Nothing,
}

#[derive(Default)]
pub struct Endpoint {
    room: VecDeque<(Duration, f32)>,
    room_length: Duration,
    speech: Duration,
    silence: Duration,
    total: Duration,
}

fn loudness(samples: &[i16]) -> f32 {
    let sum: f32 = samples.iter().map(|s| (*s as f32 / 32768.0).powi(2)).sum();
    (sum / samples.len() as f32).sqrt()
}

impl Endpoint {
    /// The next samples of the microphone (mono, [`RATE`] per second).
    pub fn push(&mut self, samples: &[i16]) {
        if samples.is_empty() {
            return;
        }
        let length = Duration::from_secs_f64(samples.len() as f64 / RATE as f64);
        let level = loudness(samples);
        self.room.push_back((length, level));
        self.room_length += length;
        while self.room_length > ROOM
            && let Some((l, _)) = self.room.pop_front()
        {
            self.room_length -= l;
        }
        let room = self.room.iter().map(|(_, l)| *l).fold(f32::MAX, f32::min);
        self.total += length;
        if level > (room * OVER_ROOM).clamp(QUIETEST_SPEECH, LOUDEST_ROOM) {
            self.speech += length;
            self.silence = Duration::ZERO;
            return;
        }
        self.silence += length;
        if self.silence >= PAUSE && self.speech < MIN_SPEECH {
            self.speech = Duration::ZERO; // single clicks never add up to speech
        }
    }

    pub fn heard(&self) -> Heard {
        match self.speech >= MIN_SPEECH {
            true if self.silence >= PAUSE => Heard::Finished,
            true => Heard::Speaking,
            false if self.total >= NOBODY => Heard::Nothing,
            false => Heard::Waiting,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hear(e: &mut Endpoint, level: f64, secs: f64) -> Heard {
        let tone: Vec<i16> = (0..(RATE as f64 * secs) as usize)
            .map(|i| ((i as f64 * 0.08).sin() * level * 1.414 * 32767.0) as i16)
            .collect();
        for block in tone.chunks(480) {
            e.push(block);
        }
        e.heard()
    }

    #[test]
    fn speech_then_a_pause_is_finished_and_a_breath_is_not() {
        let mut e = Endpoint::default();
        assert_eq!(hear(&mut e, 0.001, 0.5), Heard::Waiting);
        assert_eq!(hear(&mut e, 0.1, 1.0), Heard::Speaking);
        assert_eq!(hear(&mut e, 0.001, 0.6), Heard::Speaking, "a breath");
        assert_eq!(hear(&mut e, 0.1, 0.5), Heard::Speaking);
        assert_eq!(hear(&mut e, 0.001, 1.4), Heard::Finished);
    }

    #[test]
    fn a_quiet_speaker_and_a_noisy_room_both_work() {
        let mut quiet = Endpoint::default();
        hear(&mut quiet, 0.0005, 0.5);
        assert_eq!(hear(&mut quiet, 0.012, 0.6), Heard::Speaking);
        let mut fan = Endpoint::default();
        assert_eq!(hear(&mut fan, 0.015, 3.0), Heard::Waiting, "a fan is not speech");
        assert_eq!(hear(&mut fan, 0.15, 1.0), Heard::Speaking);
        assert_eq!(hear(&mut fan, 0.015, 1.4), Heard::Finished);
    }

    #[test]
    fn silence_and_clicks_are_nothing() {
        let mut e = Endpoint::default();
        hear(&mut e, 0.001, 1.0);
        for _ in 0..10 {
            assert_eq!(hear(&mut e, 0.3, 0.04), Heard::Waiting, "a click");
            hear(&mut e, 0.001, 1.5);
        }
        assert_eq!(hear(&mut e, 0.001, 5.0), Heard::Nothing);
        let mut none = Endpoint::default();
        none.push(&[]);
        assert_eq!(none.heard(), Heard::Waiting);
    }
}
