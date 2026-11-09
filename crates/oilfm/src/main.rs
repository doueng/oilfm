//! oilfm: a directory is a text buffer. Edit it, then save to apply the edits after confirming.

mod trash;
mod ui;
mod vim;

use std::path::PathBuf;

/// Reads the one optional argument: a directory, a file (opened in its directory with the cursor
/// on it), or a `file://` URI as `xdg-open` and portals pass them.
fn start_target() -> (PathBuf, Option<String>) {
    let arg = std::env::args().nth(1);
    let path = match arg {
        Some(a) if a.starts_with("file://") => PathBuf::from(percent_decode(&a["file://".len()..])),
        Some(a) => PathBuf::from(a),
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")),
    };
    if path.is_dir() {
        return (path, None);
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    let dir = path.parent().filter(|p| p.is_dir()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
    (dir, name)
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && bytes[i + 1].is_ascii_hexdigit()
            && bytes[i + 2].is_ascii_hexdigit()
        {
            let hex = |b: u8| (b as char).to_digit(16).unwrap_or(0) as u8;
            out.push(hex(bytes[i + 1]) * 16 + hex(bytes[i + 2]));
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn main() -> Result<(), zgui::Error> {
    let (dir, focus) = start_target();
    ui::run(dir, focus)
}

#[cfg(test)]
mod tests {
    #[test]
    fn decodes_file_uris() {
        assert_eq!(super::percent_decode("/home/a%20b/%C3%A5"), "/home/a b/å");
        assert_eq!(super::percent_decode("/x%2"), "/x%2");
    }
}
