//! The microphone as the settings show it: how loud the voice is right now, and
//! a try to hear what the clips will keep. Nothing is written on the disk, and
//! nothing listens once the page is closed.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

use crate::voice::{Filter, Voice};

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    broken: AtomicBool,
    /// Hundredths of a decibel above -100, the loudest since the last look.
    level: AtomicU32,
    /// What is said during a try.
    tape: Mutex<Option<Vec<i16>>>,
}

/// Listens as long as it exists.
pub struct Live(Arc<Shared>);

impl Live {
    /// `chosen`: as `audio::Config::mic`.
    pub fn start(chosen: &str) -> Self {
        let shared = Arc::new(Shared::default());
        let (live, chosen) = (Self(shared.clone()), chosen.to_string());
        std::thread::spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let mut voice = Voice::new(Filter::default());
            while !shared.stop.load(Relaxed) {
                let result = crate::audio::listen(&chosen, &shared.stop, |sound| {
                    shared.broken.store(false, Relaxed);
                    if let Some(level) = voice.measure(sound) {
                        let decibels = 20.0 * (level / 32768.0).max(1e-5).log10();
                        shared.level.fetch_max(((decibels + 100.0) * 100.0) as u32, Relaxed);
                    }
                    if let Some(tape) = shared.tape.lock().unwrap().as_mut() {
                        tape.extend(sound);
                    }
                });
                // Unplugged, or refused by Windows: it may come back.
                if result.is_err() {
                    shared.broken.store(true, Relaxed);
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
        });
        live
    }

    /// Decibels above -100, since the last call.
    pub fn level(&self) -> f32 {
        self.0.level.swap(0, Relaxed) as f32 / 100.0
    }

    pub fn broken(&self) -> bool {
        self.0.broken.load(Relaxed)
    }

    pub fn record(&self) {
        *self.0.tape.lock().unwrap() = Some(Vec::new());
    }

    /// What was said since `record`.
    pub fn tape(&self) -> Vec<i16> {
        self.0.tape.lock().unwrap().take().unwrap_or_default()
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.0.stop.store(true, Relaxed);
    }
}
