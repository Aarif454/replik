// A console would pop up next to the window.
#![cfg_attr(windows, windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code))]

mod chime;
mod clip;
mod cut;
mod games;
mod library;
mod links;
mod logo;
mod medal;
mod mp4;
mod news;
mod programs;
mod ring;
mod settings;
mod share;
mod timeline;
mod toast;
mod voice;

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod audio;
#[cfg(windows)]
mod cloud;
#[cfg(windows)]
mod editor;
#[cfg(windows)]
mod encoder;
#[cfg(windows)]
mod game;
#[cfg(windows)]
mod http;
#[cfg(windows)]
mod install;
#[cfg(windows)]
mod mic;
#[cfg(windows)]
mod player;
#[cfg(windows)]
mod recode;
#[cfg(windows)]
mod system;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod video;
#[cfg(windows)]
mod window;

/// Writes a line to the console and to the log file.
#[macro_export]
macro_rules! log {
    ($($part:tt)*) => { $crate::write_log(format!($($part)*)) };
}

static LOG: std::sync::Mutex<Option<std::fs::File>> = std::sync::Mutex::new(None);

pub fn write_log(line: String) {
    use std::io::Write;
    let _ = writeln!(std::io::stdout(), "{line}");
    if let Some(file) = LOG.lock().unwrap().as_mut() {
        let _ = writeln!(file, "{line}");
    }
}

fn main() {
    #[cfg(windows)]
    if let Err(e) = app::run() {
        log!("erreur : {e}");
        std::process::exit(1);
    }
    #[cfg(not(windows))]
    println!("Replik ne fonctionne que sous Windows.");
}
