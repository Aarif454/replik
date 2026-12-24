//! Which programs are running and which ones play sound.

#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub pid: u32,
    pub parent: u32,
    /// Executable name without its extension.
    pub name: String,
}

/// Discord or a browser is a family of processes, and any of them may play the
/// sound. Listening to the oldest one covers them all.
pub fn root(programs: &[Program], pid: u32) -> Option<u32> {
    let find = |pid| programs.iter().find(|p| p.pid == pid);
    let mut oldest = find(pid)?;
    // Process numbers are reused, which could draw a circle.
    for _ in 0..programs.len() {
        match find(oldest.parent) {
            Some(p) if p.name == oldest.name && p.pid != oldest.pid => oldest = p,
            _ => break,
        }
    }
    Some(oldest.pid)
}

/// The family to listen to for `name`: the one that plays sound or, before the
/// first sound, the only one there is. With its slider in the volume mixer.
pub fn family(programs: &[Program], sliders: &[(u32, f32)], name: &str) -> Option<(u32, Option<f32>)> {
    let named = |pid: u32| programs.iter().any(|p| p.pid == pid && p.name.eq_ignore_ascii_case(name));
    let mut playing = sliders.iter().filter(|(pid, _)| named(*pid));
    if let Some(&(pid, slider)) = playing.next() {
        let chosen = root(programs, pid)?;
        let same = playing.filter(|(pid, _)| root(programs, *pid) == Some(chosen));
        return Some((chosen, Some(same.fold(slider, |most, (_, s)| most.max(*s)))));
    }
    let mut roots: Vec<_> = programs.iter().filter(|p| named(p.pid)).filter_map(|p| root(programs, p.pid)).collect();
    roots.sort();
    roots.dedup();
    if let [only] = roots[..] { Some((only, None)) } else { None }
}

#[cfg(windows)]
pub use list::*;

#[cfg(windows)]
mod list {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    use windows::core::{Interface, Result};

    use super::Program;

    pub fn running() -> Vec<Program> {
        let mut out = Vec::new();
        unsafe {
            let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
            let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
            while more {
                let length = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
                let file = String::from_utf16_lossy(&entry.szExeFile[..length]);
                let name = file.strip_suffix(".exe").unwrap_or(&file).to_string();
                out.push(Program { pid: entry.th32ProcessID, parent: entry.th32ParentProcessID, name });
                more = Process32NextW(snapshot, &mut entry).is_ok();
            }
            let _ = CloseHandle(snapshot);
        }
        out
    }

    /// Each program of the Windows volume mixer, with its slider.
    pub fn sliders() -> Result<Vec<(u32, f32)>> {
        let mut out = Vec::new();
        unsafe {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let outputs = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            for i in 0..outputs.GetCount()? {
                let Ok(manager) = outputs.Item(i)?.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
                let sessions = manager.GetSessionEnumerator()?;
                for j in 0..sessions.GetCount()? {
                    let session: IAudioSessionControl2 = sessions.GetSession(j)?.cast()?;
                    if let Ok(pid) = session.GetProcessId()
                        && session.GetState()? != AudioSessionStateExpired
                    {
                        out.push((pid, session.cast::<ISimpleAudioVolume>()?.GetMasterVolume()?));
                    }
                }
            }
        }
        Ok(out)
    }

    /// Names of the programs that have played sound lately.
    pub fn heard() -> Vec<String> {
        const PARTS_OF_WINDOWS: &[&str] = &["replik", "svchost", "explorer", "msrdc", "ShellExperienceHost"];
        let programs = running();
        let mut names: Vec<_> = sliders()
            .unwrap_or_default()
            .iter()
            .filter(|(pid, _)| *pid != 0)
            .filter_map(|(pid, _)| programs.iter().find(|p| p.pid == *pid).map(|p| p.name.clone()))
            .filter(|n| !PARTS_OF_WINDOWS.iter().any(|w| n.eq_ignore_ascii_case(w)))
            .collect();
        names.sort_by_key(|n| n.to_lowercase());
        names.dedup();
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn programs() -> Vec<Program> {
        [(1, 0, "explorer"), (10, 1, "Discord"), (11, 10, "Discord"), (12, 11, "Discord"), (20, 1, "chrome"), (21, 20, "chrome"), (30, 1, "chrome")]
            .map(|(pid, parent, name)| Program { pid, parent, name: name.into() })
            .into()
    }

    #[test]
    fn a_family_is_followed_up_to_its_oldest_process() {
        assert_eq!(root(&programs(), 12), Some(10));
        assert_eq!(root(&programs(), 99), None);
        let circle = [(1, 2), (2, 1)].map(|(pid, parent)| Program { pid, parent, name: "a".into() });
        assert!(root(&circle, 1).is_some());
    }

    #[test]
    fn the_family_that_plays_sound_is_chosen() {
        let p = programs();
        assert_eq!(family(&p, &[(12, 0.4), (11, 0.7), (21, 1.0)], "discord"), Some((10, Some(0.7))));
        assert_eq!(family(&p, &[(21, 0.5)], "chrome"), Some((20, Some(0.5))));
        // Silent so far: fine for one family, a guess between two.
        assert_eq!(family(&p, &[], "Discord"), Some((10, None)));
        assert_eq!(family(&p, &[], "chrome"), None);
        assert_eq!(family(&p, &[], "spotify"), None);
    }
}
