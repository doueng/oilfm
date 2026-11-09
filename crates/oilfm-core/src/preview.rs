//! What the preview pane shows for an entry.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Preview {
    /// A directory's names (directories first, with `/`), and how many there are in all.
    Dir { names: Vec<String>, total: usize },
    /// The first lines of a text file, and whether there is more.
    Text { lines: Vec<String>, truncated: bool },
    /// A picture the window can draw.
    Image(PathBuf),
    /// Anything else: a one-line description.
    Info(String),
}

const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif"];
const TEXT_BYTES: usize = 64 * 1024;

/// Reads what the pane shows for `path`, keeping at most `max_lines` lines or names.
pub fn preview(path: &Path, max_lines: usize, show_hidden: bool) -> Preview {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) => return Preview::Info(format!("{}: {e}", path.display())),
    };
    if meta.is_dir() {
        let Ok(read) = fs::read_dir(path) else {
            return Preview::Info("cannot read this directory".into());
        };
        let mut items: Vec<(bool, String)> = read
            .filter_map(Result::ok)
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let dir = e.file_type().ok()?.is_dir();
                (show_hidden || !crate::listing::is_hidden(&name)).then_some((!dir, name))
            })
            .collect();
        items.sort_by(|a, b| (a.0, a.1.to_lowercase()).cmp(&(b.0, b.1.to_lowercase())));
        let total = items.len();
        let names = items
            .into_iter()
            .take(max_lines)
            .map(|(file, name)| if file { name } else { format!("{name}/") })
            .collect();
        return Preview::Dir { names, total };
    }
    let extension = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    if extension.as_deref().is_some_and(|e| IMAGE_EXTENSIONS.contains(&e)) {
        return Preview::Image(path.to_owned());
    }
    let mut head = Vec::with_capacity(TEXT_BYTES.min(meta.len() as usize));
    if let Err(e) = fs::File::open(path).and_then(|f| f.take(TEXT_BYTES as u64).read_to_end(&mut head)) {
        return Preview::Info(format!("{e}"));
    }
    if head.contains(&0) || std::str::from_utf8(&head[..head.len().saturating_sub(4)]).is_err() {
        return Preview::Info(format!("binary, {}", human_size(meta.len())));
    }
    let text = String::from_utf8_lossy(&head);
    let mut lines: Vec<String> = text.lines().take(max_lines + 1).map(|l| l.replace('\t', "    ")).collect();
    let truncated = lines.len() > max_lines || (meta.len() as usize) > TEXT_BYTES;
    lines.truncate(max_lines);
    Preview::Text { lines, truncated }
}

pub fn human_size(bytes: u64) -> String {
    let mut size = bytes as f64;
    for unit in ["B", "KiB", "MiB", "GiB"] {
        if size < 1024.0 || unit == "GiB" {
            return if unit == "B" { format!("{bytes} B") } else { format!("{size:.1} {unit}") };
        }
        size /= 1024.0;
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        fs::create_dir(d.join("sub")).unwrap();
        fs::write(d.join("b.txt"), "one\n\ttwo\nthree\n").unwrap();
        fs::write(d.join(".h"), "").unwrap();
        fs::write(d.join("bin"), [0u8, 1, 2]).unwrap();
        fs::write(d.join("p.PNG"), [0u8]).unwrap();
        assert_eq!(preview(d, 10, false), Preview::Dir { names: vec!["sub/".into(), "b.txt".into(), "bin".into(), "p.PNG".into()], total: 4 });
        assert_eq!(preview(&d.join("b.txt"), 2, false), Preview::Text { lines: vec!["one".into(), "    two".into()], truncated: true });
        assert_eq!(preview(&d.join("bin"), 2, false), Preview::Info("binary, 3 B".into()));
        assert_eq!(preview(&d.join("p.PNG"), 2, false), Preview::Image(d.join("p.PNG")));
        assert_eq!(human_size(1536), "1.5 KiB");
    }
}
