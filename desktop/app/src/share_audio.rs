// SPDX-License-Identifier: GPL-3.0-or-later
//! One PC app's sound shared into a voice chat that's on this PC: what the
//! app plays is added to what the microphone records (docs/guide/calls.md).
//! Only that app's sound, so the other people's voices don't go back to them.
//! Windows only.

#![cfg_attr(not(windows), allow(dead_code))]

use std::{collections::VecDeque, sync::Mutex};

/// Sound held back before mixing starts, so uneven arrival doesn't leave gaps
/// (40 ms at 16 kHz).
const PREBUFFER: usize = 640;
/// The most held: older sound is dropped, so it never lags far behind (200 ms).
const MOST: usize = 3200;
/// The volume sharing starts at, in percent: under the voice.
const VOLUME: u32 = 30;

/// The shared app's sound on its way into the microphone's (16-bit mono PCM).
#[derive(Debug, Default)]
struct Mix {
    queue: VecDeque<i16>,
    ready: bool,
}

impl Mix {
    fn push(&mut self, pcm: &[u8]) {
        self.queue.extend(pcm.as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s)));
        let over = self.queue.len().saturating_sub(MOST);
        self.queue.drain(..over);
    }

    /// Adds the app's sound to `mic`, at `volume` percent.
    fn add(&mut self, mic: &mut [u8], volume: u32) {
        if !self.ready && self.queue.len() < PREBUFFER {
            return;
        }
        self.ready = true;
        for sample in mic.as_chunks_mut::<2>().0 {
            let Some(app) = self.queue.pop_front() else {
                self.ready = false;
                return;
            };
            let mixed =
                i32::from(i16::from_le_bytes(*sample)) + i32::from(app) * volume.min(100) as i32 / 100;
            *sample = (mixed.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16).to_le_bytes();
        }
    }
}

/// An app playing sound on this PC.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct App {
    pub id: u32,
    pub name: String,
}

struct Shared {
    name: String,
    /// Recording stops when this goes.
    #[cfg(windows)]
    _capture: crate::platform::app_audio::Capture,
}

static SHARED: Mutex<Option<Shared>> = Mutex::new(None);
static MIX: Mutex<Option<Mix>> = Mutex::new(None);
static LEVEL: Mutex<u32> = Mutex::new(VOLUME);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether this system can share an app's sound.
pub fn supported() -> bool {
    cfg!(windows)
}

/// The apps playing sound now.
pub fn apps() -> Vec<App> {
    #[cfg(windows)]
    return crate::platform::app_audio::apps();
    #[cfg(not(windows))]
    Vec::new()
}

/// Shares `app`'s sound from now on, instead of any other's.
pub fn start(app: App) -> Result<(), String> {
    stop();
    #[cfg(windows)]
    {
        *lock(&MIX) = Some(Mix::default());
        let capture = crate::platform::app_audio::Capture::start(app.id, |pcm| {
            if let Some(mix) = lock(&MIX).as_mut() {
                mix.push(&pcm);
            }
        })
        .inspect_err(|_| *lock(&MIX) = None)?;
        *lock(&SHARED) = Some(Shared { name: app.name, _capture: capture });
        Ok(())
    }
    #[cfg(not(windows))]
    Err(format!("can't share {} on this system", app.name))
}

pub fn stop() {
    // Taken out before it goes: its thread may be waiting on MIX.
    let shared = lock(&SHARED).take();
    drop(shared);
    *lock(&MIX) = None;
}

/// The name of the app being shared.
pub fn shared() -> Option<String> {
    lock(&SHARED).as_ref().map(|s| s.name.clone())
}

pub fn volume() -> u32 {
    *lock(&LEVEL)
}

pub fn set_volume(percent: u32) {
    *lock(&LEVEL) = percent.min(100);
}

/// Adds the shared app's sound to a piece of the microphone's, if one is shared.
pub fn mix_into(mic: &mut [u8]) {
    let volume = volume();
    if let Some(mix) = lock(&MIX).as_mut() {
        mix.add(mic, volume);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcm(value: i16, samples: usize) -> Vec<u8> {
        value.to_le_bytes().repeat(samples)
    }

    #[test]
    fn waits_for_enough_then_adds_at_the_volume() {
        let mut mix = Mix::default();
        let mut mic = pcm(100, 160);
        mix.push(&pcm(1000, PREBUFFER - 1));
        mix.add(&mut mic, 50);
        assert_eq!(mic, pcm(100, 160));
        mix.push(&pcm(1000, 1));
        mix.add(&mut mic, 50);
        assert_eq!(mic, pcm(600, 160));
    }

    #[test]
    fn keeps_only_the_latest_and_never_wraps() {
        let mut mix = Mix::default();
        mix.push(&pcm(i16::MAX, MOST + 500));
        assert_eq!(mix.queue.len(), MOST);
        let mut mic = pcm(i16::MAX, 160);
        mix.add(&mut mic, 100);
        assert_eq!(mic, pcm(i16::MAX, 160));
    }
}
