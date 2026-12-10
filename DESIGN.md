# oilfm design

A GUI file manager that replaces Thunar and works like oil.nvim: a directory is a text
buffer you edit, and saving applies the diff after you confirm it.

## GUI framework: gpui

v1 was first built on zgui (https://github.com/zortax/zgui), then rewritten on **gpui** at the
Zed revision dusk uses (Cargo.toml has the pin), at the user's request. Both lack a drag source on
Wayland; gpui also has no multi-line editor, so oilfm-core has its own vim line editor
(`editor.rs`), testable without a window.

- gpui receives file drops (text/uri-list) out of the box.
- **Drag out** is a patch to gpui_linux's Wayland client: `gpui_linux::start_file_drag(uris)`
  creates a `wl_data_source` offering `text/uri-list`, sets the Copy action and calls
  `wl_data_device.start_drag` with the latest pointer-press serial; `send` is written from a
  thread; `dnd_finished`/`cancelled` destroy the source. It lives in
  `patches/gpui-wayland-drag-source.patch`; `scripts/vendor-gpui` puts the pinned Zed crates oilfm
  builds (a sparse 12 MB copy) at `vendor/zed` with the patch applied, and `[patch]` in
  Cargo.toml points the Zed git source there.
- Fonts and Vulkan are set up before gpui starts, as dusk does (`env.rs`); those variables are
  removed again for programs oilfm opens.
- Text uses grayscale antialiasing (`cx.set_text_rendering_mode` in `main.rs`). gpui's Linux
  default is LCD subpixel AA whenever the GPU can blend it, which fringes every stem red and blue
  and looks fuzzy on the Retina panel. Rendering itself is already native: gpui uses
  wp_fractional_scale_v1 and wp_viewporter and rasterizes at size x scale.

## Build and check

- `scripts/vendor-gpui` once (and after changing a patch), then `scripts/cargo build --release`.
  `scripts/cargo` runs cargo inside the dev profile from `manifest.scm`, with the binary's
  RUNPATH on that profile.
- Check: `scripts/cargo test --workspace --features oilfm/ui-tests` (core property tests, the
  vim editor, and headless gpui window tests that type keys and check the files on disk).
- Live drag check on Hyprland: `scripts/drag-check` drags between two oilfm windows with
  ydotool and saves a screenshot.
- Live text check on Hyprland: `scripts/text-fringe-check [binary]` captures a window at native
  pixels and fails on colour-fringed (subpixel AA) text.
- Clipboard check, headless segel: `scripts/clipboard-check [binary]` types `gy` on a file, quits
  oilfm and fails unless wl-paste still returns the path.
- Redraw check: `scripts/redraw-check [--segel PATH] [--rounds N] [--dir DIR] [binary]` runs
  oilfm in a throwaway headless segel at the panel's 2560x1600 @ 1.6, holds j and k over
  ~/Pictures, and fails on magenta (#FF00FF) in any frame. That was T420: pink blocks and
  streaks while moving the cursor came from segel compositing oilfm's Vulkan frames before
  their explicit-sync (linux-drm-syncobj-v1) acquire point signalled, so it showed half-drawn
  AGX tiles. segel's fix and its own gate (check.sh 26, test/syncobj_e2e.clj) live in segel;
  oilfm needed no change.

## Architecture (one Cargo workspace)

- `oilfm-core` (pure library, no GUI): parses a listing, the planner and the executor.
  This is where the property tests run (`cargo test -p oilfm-core`).
- `oilfm` (binary): gpui window with a header for the path, the buffer drawn from the
  core editor, a preview pane, a confirm panel and DnD wiring.
- Patched gpui_linux (vendored, see above).

## Edit-and-apply model (as in oil.nvim)

- Each line is `/<id> <name>` with the id hidden (concealed) and dirs ending in `/`. The
  id ties a line to an entry from a directory snapshot taken when the buffer was read.
- On save (`:w`, Ctrl+s), every modified buffer, including other directories you visited
  in this session, is diffed against its snapshot:
  - known id, new name in the same dir: **rename**
  - known id that appears in another dir's buffer: **move**. It is a **copy** when the
    original line is still there too, as with yy and p.
  - known id missing from every buffer: **delete**
  - a line with no id: **create**. A name ending in `/` creates a directory, and `a/b/c`
    creates the parents.
- Planner (pure function, snapshot plus buffers to an ordered op list) safety rules:
  - It refuses (as an error the user sees) duplicate names, empty names, `.` and `..`,
    names with NUL, names that escape the dir, and targets that already exist on disk
    without being deleted in the same plan.
  - It orders ops topologically and breaks rename cycles (a to b, b to a) through temp
    names in the same dir.
  - It **re-stats** each entry before acting. If anything changed since the snapshot it
    aborts and offers to reload.
  - Deletes go to the **freedesktop Trash** by default and only touch ids from the
    snapshot, never anything outside the listed dirs.
- Confirm dialog: lists the planned ops grouped by kind (deletes in red), with y/Enter to
  apply and n/q/Esc to cancel. A plan with no ops applies nothing.
- Tests (proptest):
  1. Random tree plus random edits: plan, apply on a temp dir, then re-list. The result
     equals the edited buffers.
  2. Every path the executor removes or overwrites appears in the confirmation's delete
     list. Deletes never reach outside the snapshot.
  3. A refused plan touches nothing.

## Keybindings (normal mode, matching evil and the nvim habits)

- Plain vim editing from oilfm-core's editor: i/a/o, dd, yy, p, cw, ciw, visual,
  u, Ctrl+r, `/`.
- `l` or Enter: open the entry. A dir opens in place, a file goes to xdg-open.
- `h` or `-`: parent dir with the cursor on the dir you left, as in ranger, lf, yazi, oil and
  evil dired-jump. So `h` and `l` don't move by character in normal mode; the arrow keys
  still do, and visual mode, operators (`dl`, `ch`) and insert mode keep `h` and `l` as usual.
- `_`: start dir. `~`: home.
- `g.`: hidden files on or off. `gs`: change sort. `gp` or Ctrl+p: preview on or off.
- `gx`: open externally. `gy`: copy the path, through `wl-copy` on Wayland so it stays on
  the clipboard after oilfm closes (GPUI's own clipboard dies with the process). `g?`: help.
- `:w` or Ctrl+s: save (plan, confirm, apply). `:e!` or `gR`: discard changes and reload.
  `:q` or `q`: quit.
- SPC SPC: command palette. This follows the leader rule. The app never binds
  Ctrl+h/j/k/l, which keyleader nav owns for window focus.
- Mouse: click moves the cursor, double click opens, press and drag carries the row (or
  the visual selection holding it) out as files.

## Drag and drop with Chrome (Wayland)

- **Into oilfm** (Chrome to oilfm): already supported. On drop, copy the dropped paths (or
  move them with Shift) into the current dir. This becomes a normal plan with its own
  confirmation. Chrome drags files out as text/uri-list, and images dragged off web pages
  as image/png plus a URL. v1 handles uri-list file:// only.
- **Out of oilfm** (oilfm to Chrome upload fields and Gmail): the gpui_linux patch above,
  `text/uri-list` with `file://` URIs and `\r\n` endings, no drag icon yet. Verified between
  two oilfm windows on Hyprland; Chrome is to be confirmed by hand.

## Desktop integration

- `oilfm.desktop` with MimeType=inode/directory, Exec=oilfm %U, and Guix Home's mimeapps
  set to `inode/directory=oilfm.desktop`. xdg-open and Chrome's "show in folder" then
  open it.
- Hyprland rule: none required. It's a plain tiled window. A float or size rule can be
  added when it's opened as a picker.
- **FileChooser portal** (deferred to v2): this needs a D-Bus service implementing
  `org.freedesktop.impl.portal.FileChooser` (OpenFile/SaveFile), a
  `share/xdg-desktop-portal/portals/oilfm.portal`, and `hyprland-portals.conf` with
  `org.freedesktop.impl.portal.FileChooser=oilfm`. It's feasible with zbus (zgui already
  is in the lockfile already), but it's a second mode of the app (pick, then return a uri). Chrome only
  uses the portal when started with portal support (GTK_USE_PORTAL=1 or
  --xdg-portal-required-version), so it needs testing.

## Guix

- Built like dusk (the user's choice over a cargo-build-system package with ~600 crate
  inputs): `make oilfm` in the guix repo runs `scripts/vendor-gpui` and a release
  `scripts/cargo build` here; `desktop/bin/oilfm` (stowed to ~/.local/bin) runs
  `target/release/oilfm`. Guix Home installs `applications/oilfm.desktop` (Exec by full path,
  since Hyprland's PATH lacks ~/.local/bin) and sets mimeapps `inode/directory=oilfm.desktop`.
  `data/oilfm.desktop` here is the same entry for other setups.
- Add it to the home packages, set mimeapps inode/directory, and leave Thunar in place
  until you approve removing it.

## Risks

- gpui churn: Zed is pinned to dusk's revision; move both pins together.
- Build weight and memory on 16 GB, with roughly 4 GB free now.
- Vulkan on Asahi through nixpkgs mesa, the same path hex already uses.
- The drag-source patch, and its upstream acceptance.
- Data loss: mitigated by the planner's refusals, re-stat before acting, Trash by default,
  the confirmation, and property tests.
