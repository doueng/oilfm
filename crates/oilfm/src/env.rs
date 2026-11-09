//! Process setup before GPUI starts: fonts and Vulkan, as dusk does it on this machine.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

/// Variables oilfm set for itself, kept out of the programs it opens.
static OURS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

fn set_ours(key: &'static str, value: &Path) {
    // SAFETY: called from main before GPUI or any other thread exists.
    unsafe { std::env::set_var(key, value) };
    OURS.lock().unwrap().push(key);
}

/// A command for another program, with the environment oilfm was started with.
pub fn child_command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    for key in OURS.lock().unwrap().iter() {
        cmd.env_remove(key);
    }
    cmd
}

/// Guix has no global Vulkan ICD directory: point the loader at the build profile's drivers.
pub fn configure_vulkan() {
    if std::env::var_os("VK_DRIVER_FILES").is_some() || std::env::var_os("VK_ICD_FILENAMES").is_some() {
        return;
    }
    let Some(profile) = option_env!("OILFM_PROFILE") else { return };
    let icd = Path::new(profile).join("share/vulkan/icd.d");
    if icd.is_dir() {
        set_ours("VK_DRIVER_FILES", &icd);
    }
}

/// GPUI's font database reads `/etc/fonts/fonts.conf`, which on Guix may not list the fonts the
/// real fontconfig knows. Hand it a generated config with the directories `fc-list` reports.
pub fn configure_fontconfig() {
    if std::env::var_os("FONTCONFIG_FILE").is_some() {
        return;
    }
    let mut dirs = BTreeSet::new();
    if let Ok(out) = Command::new("fc-list").args(["--format", "%{file}\n"]).output() {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some(parent) = Path::new(line).parent() {
                dirs.insert(parent.to_path_buf());
            }
        }
    }
    for base in std::env::var("XDG_DATA_DIRS").unwrap_or_default().split(':').filter(|d| !d.is_empty()) {
        dirs.insert(Path::new(base).join("fonts"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        dirs.insert(Path::new(&home).join(".local/share/fonts"));
    }
    let mut conf = String::from("<?xml version=\"1.0\"?>\n<fontconfig>\n");
    for dir in dirs.iter().filter(|d| d.is_dir()) {
        let escaped = dir.display().to_string().replace('&', "&amp;").replace('<', "&lt;");
        conf.push_str(&format!("  <dir>{escaped}</dir>\n"));
    }
    conf.push_str("</fontconfig>\n");
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let path = runtime.join("oilfm-fonts.conf");
    if std::fs::write(&path, conf).is_ok() {
        set_ours("FONTCONFIG_FILE", &path);
    }
}

/// The concrete family fontconfig picks for `generic` (GPUI matches family names literally).
pub fn resolve_family(generic: &str) -> String {
    Command::new("fc-match")
        .args(["-f", "%{family[0]}", generic])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "DejaVu Sans Mono".to_owned())
}
