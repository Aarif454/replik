//! Sharing by link: sends a clip, takes it back, or fetches the one of a friend.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::json;

use crate::cut::Progress;
use crate::http::{self, call};
use crate::links::{self, Link};
use crate::{cut, recode, share, system};

/// The user, as the service knows them.
#[derive(Clone, Debug)]
pub struct Account {
    pub name: String,
    pub admin: bool,
    /// Online for everyone, and the most there can be.
    pub used: u64,
    pub limit: u64,
    /// Same, for this user alone.
    pub own: u64,
    pub share: u64,
}

/// Someone who may share too.
#[derive(Clone, Debug)]
pub struct Friend {
    pub id: String,
    pub name: String,
    /// What they have online.
    pub used: u64,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn links_path() -> PathBuf {
    system::data_folder().join("liens.txt")
}

/// The list in this file. One that cannot be read is not an empty one: writing
/// it again would forget clips that are still online.
fn read_list(path: &Path) -> io::Result<Vec<Link>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(links::read_links(&text, now())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// Whole or not at all, even if the computer stops in the middle.
fn write_list(path: &Path, list: &[Link]) -> io::Result<()> {
    let partial = path.with_extension("part");
    fs::write(&partial, links::write_links(list))?;
    fs::rename(partial, path)
}

pub fn links() -> Vec<Link> {
    read_list(&links_path()).unwrap_or_default()
}

/// Links that must go offline, until the service confirms that they are.
fn leaving_path() -> PathBuf {
    system::data_folder().join("retraits.txt")
}

fn leaving() -> Vec<Link> {
    read_list(&leaving_path()).unwrap_or_default()
}

pub fn anything_leaving() -> bool {
    !leaving().is_empty()
}

/// Several threads may write these small lists.
static LISTS: Mutex<()> = Mutex::new(());

fn strange() -> io::Error {
    io::Error::other("le service a répondu n'importe quoi")
}

pub fn account(code: &str) -> io::Result<Account> {
    let a = call("GET", "/api/moi", Some(code), &[])?;
    Ok(Account {
        name: a["nom"].as_str().unwrap_or_default().into(),
        admin: a["admin"] == true,
        used: a["utilise"].as_u64().unwrap_or(0),
        limit: a["limite"].as_u64().unwrap_or(1),
        own: a["a_toi"].as_u64().unwrap_or(0),
        share: a["part"].as_u64().unwrap_or(0),
    })
}

pub fn friends(code: &str) -> io::Result<Vec<Friend>> {
    let answer = call("GET", "/api/codes", Some(code), &[])?;
    let read = |f: &serde_json::Value| {
        let used = f["octets"].as_u64().unwrap_or(0);
        Some(Friend { id: f["id"].as_str()?.into(), name: f["nom"].as_str()?.into(), used })
    };
    Ok(answer["codes"].as_array().ok_or_else(strange)?.iter().filter_map(read).collect())
}

/// Gives the address to send to a friend.
pub fn invite(code: &str, name: &str) -> io::Result<String> {
    let answer = call("POST", "/api/codes", Some(code), json!({ "nom": name }).to_string().as_bytes())?;
    Ok(format!("{}/invitation#{}", links::SERVER, answer["code"].as_str().ok_or_else(strange)?))
}

pub fn forget_friend(code: &str, id: &str) -> io::Result<()> {
    call("DELETE", &format!("/api/codes/{id}"), Some(code), &[]).map(|_| ())
}

/// Puts a clip online, at full quality but with the full sound only.
/// `name`: the file that the clip is named after.
pub fn send(clip: &Path, name: &Path, code: &str, progress: &Arc<Progress>) -> io::Result<Link> {
    let folder = system::data_folder().join("envoi");
    fs::create_dir_all(&folder)?;
    let light = folder.join("clip.mp4");
    let result = share::lighten(clip, &light, share::NO_LIMIT, recode::recode, recode::resound, progress)
        .and_then(|_| send_file(clip, name, &light, code, progress));
    let _ = fs::remove_dir_all(&folder);
    result
}

fn send_file(clip: &Path, name: &Path, light: &Path, code: &str, progress: &Arc<Progress>) -> io::Result<Link> {
    let mut file = File::open(light)?;
    let size = file.metadata()?.len();
    let (width, height, seconds) = cut::about(light)?;
    let name = name.file_stem().unwrap_or_default().to_string_lossy();
    let (game, taken) = crate::library::parts(&name);
    let about = json!({
        "jeu": game, "pris": taken, "secondes": seconds, "largeur": width, "hauteur": height, "taille": size,
    });
    let opened = call("POST", "/api/clips", Some(code), about.to_string().as_bytes())?;
    let id = opened["id"].as_str().filter(|i| i.bytes().all(|b| b.is_ascii_alphanumeric())).ok_or_else(strange)?.to_string();
    let piece = opened["morceau"].as_u64().filter(|m| (1 << 20..1 << 27).contains(m)).ok_or_else(strange)? as usize;
    let sent = send_pieces(&mut file, size, piece, &id, clip, code, progress);
    if sent.is_err() {
        // Frees the place right away instead of in a day.
        let _ = call("DELETE", &format!("/api/clips/{id}"), Some(code), &[]);
    }
    let expires = sent?;
    let link = Link { id, expires, clip: clip.into() };
    let _lists = LISTS.lock().unwrap();
    let mut all = read_list(&links_path())?;
    all.retain(|l| l.clip != link.clip);
    all.push(link.clone());
    write_list(&links_path(), &all)?;
    Ok(link)
}

fn send_pieces(
    file: &mut File,
    size: u64,
    piece: usize,
    id: &str,
    clip: &Path,
    code: &str,
    progress: &Arc<Progress>,
) -> io::Result<u64> {
    if let Ok(image) = system::jpeg(clip, 1280, 720) {
        // Only for the preview: the clip does without it.
        let _ = call("PUT", &format!("/api/clips/{id}/image"), Some(code), &image);
    }
    let (mut data, mut marks, mut before) = (vec![0u8; piece], Vec::new(), 0u64);
    while before < size {
        let length = piece.min((size - before) as usize);
        file.read_exact(&mut data[..length])?;
        let path = format!("/api/clips/{id}/morceaux/{}", marks.len() + 1);
        let mut wait = [1, 4, 10].into_iter();
        let answer = loop {
            let mut done = before;
            let mut sent = |n: usize| {
                done += n as u64;
                progress.done.store((done * 1000 / size) as u32, Relaxed);
                !progress.stop.load(Relaxed)
            };
            match http::call_with_progress("PUT", &path, Some(code), &data[..length], &mut sent) {
                Ok(answer) => break answer,
                // A cut in the connection should not cost the whole clip.
                Err(e) if matches!(e.kind(), io::ErrorKind::NotConnected | io::ErrorKind::ConnectionReset) => {
                    let Some(seconds) = wait.next() else { return Err(e) };
                    std::thread::sleep(Duration::from_secs(seconds));
                }
                Err(e) => return Err(e),
            }
        };
        marks.push(answer["marque"].as_str().ok_or_else(strange)?.to_string());
        before += length as u64;
    }
    let end = json!({ "marques": marks }).to_string();
    let answer = call("POST", &format!("/api/clips/{id}/fin"), Some(code), end.as_bytes())?;
    answer["expire"].as_u64().ok_or_else(strange)
}

/// The clip has a new name on the disk: its link stays with it.
pub fn renamed(from: &Path, to: &Path) -> io::Result<()> {
    let _lists = LISTS.lock().unwrap();
    let mut all = read_list(&links_path())?;
    let Some(link) = all.iter_mut().find(|l| l.clip == from) else { return Ok(()) };
    link.clip = to.into();
    write_list(&links_path(), &all)
}

/// Writes down that a clip must go offline. The order survives a cut in the
/// connection, or the end of Replik.
pub fn plan_withdrawal(link: &Link) -> io::Result<()> {
    let _lists = LISTS.lock().unwrap();
    let mut orders = read_list(&leaving_path())?;
    if orders.iter().all(|l| l.id != link.id) {
        orders.push(link.clone());
    }
    write_list(&leaving_path(), &orders)?;
    let mut all = read_list(&links_path())?;
    all.retain(|l| l.id != link.id);
    write_list(&links_path(), &all)
}

/// Takes offline all the clips that must be. Those that resist stay on the list.
pub fn withdraw_planned(code: &str) -> io::Result<()> {
    let mut problem = Ok(());
    for link in leaving() {
        match call("DELETE", &format!("/api/clips/{}", link.id), Some(code), &[]) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => problem = Err(e),
            // Gone, now or before.
            _ => {
                let _lists = LISTS.lock().unwrap();
                let mut orders = read_list(&leaving_path())?;
                orders.retain(|l| l.id != link.id);
                write_list(&leaving_path(), &orders)?;
            }
        }
    }
    problem
}

/// Fetches the clip of a friend into the clips folder.
pub fn fetch(id: &str, folder: &Path, progress: &Arc<Progress>) -> io::Result<PathBuf> {
    const BIGGEST: u64 = 1_500_000_000;
    let about = call("GET", &format!("/api/clips/{id}"), None, &[]).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => io::Error::other("ce clip n'est plus en ligne"),
        _ => e,
    })?;
    let size = about["taille"].as_u64().filter(|s| (1..=BIGGEST).contains(s)).ok_or_else(strange)?;
    let name = links::file_name(about["nom"].as_str().unwrap_or("clip"));
    let folder = folder.join(links::RECEIVED);
    fs::create_dir_all(&folder)?;
    let to = folder.join(&name);
    if to.metadata().is_ok_and(|m| m.len() == size) {
        return Ok(to);
    }
    let to = crate::library::free_name(&to);
    let partial = folder.join(format!("{id}.part"));
    let mut file = File::create(&partial)?;
    let (mut received, mut failure, mut start) = (0u64, None, Vec::new());
    let result = http::request("GET", &format!("/v/{id}.mp4"), None, &[], &mut |_| true, &mut |status, piece| {
        received += piece.len() as u64;
        if start.len() < 12 {
            start.extend_from_slice(&piece[..piece.len().min(12)]);
        }
        if status != 200 || received > size {
            return false;
        }
        if let Err(e) = file.write_all(piece) {
            failure = Some(e);
            return false;
        }
        progress.done.store((received * 1000 / size) as u32, Relaxed);
        !progress.stop.load(Relaxed)
    });
    drop(file);
    let complete = match (failure, result) {
        (Some(e), _) | (None, Err(e)) => Err(e),
        (None, Ok(200)) if received == size && start.get(4..8) == Some(b"ftyp") => fs::rename(&partial, &to),
        _ => Err(io::Error::other("le clip est arrivé abîmé, réessaie")),
    };
    if let Err(e) = complete {
        let _ = fs::remove_file(&partial);
        return Err(e);
    }
    Ok(to)
}
