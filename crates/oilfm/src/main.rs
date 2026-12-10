//! oilfm: a directory is a text buffer. Edit it, then save to apply the edits after confirming.

mod clip;
mod env;
mod trash;
mod view;

use std::path::PathBuf;

use gpui::{App, AppContext, Bounds, TextRenderingMode, TitlebarOptions, WindowBounds, WindowOptions, px, size};

/// Reads the one optional argument: a directory, a file (opened in its directory with the cursor
/// on it), or a `file://` URI as `xdg-open` and portals pass them.
fn start_target(arg: Option<String>) -> (PathBuf, Option<String>) {
    let path = match arg {
        Some(a) if a.starts_with("file://") => PathBuf::from(oilfm_core::uri::percent_decode(&a["file://".len()..])),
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
        // GPUI's Linux text system defaults to LCD subpixel AA whenever the GPU can blend it. On
        // the HiDPI panel (Hyprland scale 1.6) that leaves red and blue fringes on every stem and
        // reads as fuzzy text; grayscale AA is what Apple panels want.
        cx.set_text_rendering_mode(TextRenderingMode::Grayscale);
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
