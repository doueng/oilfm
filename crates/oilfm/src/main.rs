//! oilfm: a directory is a text buffer. Edit it, then save to apply the edits after confirming.

mod env;
mod trash;
mod view;

use std::path::PathBuf;

use gpui::{App, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};

/// Reads the one optional argument: a directory, a file (opened in its directory with the cursor
/// on it), or a `file://` URI as `xdg-open` and portals pass them.
fn start_target(arg: Option<String>) -> (PathBuf, Option<String>) {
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
        if bytes[i] == b'%' && i + 2 < bytes.len() && bytes[i + 1].is_ascii_hexdigit() && bytes[i + 2].is_ascii_hexdigit() {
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

fn main() {
    let arg = std::env::args().nth(1);
    if matches!(arg.as_deref(), Some("-h" | "--help")) {
        println!("usage: oilfm [DIRECTORY | FILE | file://URI]");
        return;
    }
    let (dir, focus) = start_target(arg);
    let session = match oilfm_core::session::Session::new(&dir, false) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("oilfm: {}: {e}", dir.display());
            std::process::exit(1);
        }
    };
    // Resolve with the user's fontconfig, before ours (which has no aliases) takes over.
    let mono = env::resolve_family("monospace");
    env::configure_fontconfig();
    env::configure_vulkan();
    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1000.), px(720.)), cx);
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions { title: Some("oilfm".into()), ..Default::default() }),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            app_id: Some("oilfm".to_owned()),
            ..Default::default()
        };
        let opened = cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                view::FileManager::new(session, Box::new(trash::Freedesktop), mono.clone().into(), focus.clone(), window, cx)
            })
        });
        if let Err(e) = opened {
            eprintln!("oilfm: cannot open a window: {e:#}");
            cx.quit();
        }
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn decodes_file_uris() {
        assert_eq!(super::percent_decode("/home/a%20b/%C3%A5"), "/home/a b/å");
        assert_eq!(super::percent_decode("/x%2"), "/x%2");
    }
}
