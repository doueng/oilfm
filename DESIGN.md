# oilfm design (draft for review)

A GUI file manager that replaces Thunar and works like oil.nvim: a directory is a text
buffer you edit, and saving applies the diff after you confirm it.

## zgui: what it is and how it fits

- Language: **Rust**, not Zig (https://github.com/zortax/zgui, 0.1.0, last commit 2026-11-08).
  The tree is developed on nightly, but published crates target stable Rust >= 1.90. Guix
  ships rust 1.93.
- Model: Leptos-style signals and components, real CSS through Stylo, wgpu and Vello
  rendering. It warns that it is experimental and changes often between 0.x releases.
- Backends: a native Wayland backend (smithay-client-toolkit) plus winit, DRM and headless.
  On this machine wgpu needs Vulkan from the Asahi ICD at /run/opengl-driver, set with
  VK_DRIVER_FILES the same way the hex package does it.
- Widgets: zgui-ui (shadcn port: dialogs, lists, toasts, popovers) and zgui-editor (a
  separate repo, Apache-2.0). zgui-editor provides an editable buffer with a key filter and
  ships a vim example: counts, operators, registers, visual mode and `/` search. That
  example is the base for the buffer.
- **DnD gap**: the Wayland backend *receives* drops (text/uri-list becomes paths, with
  enter, move and drop events). It cannot *start* a drag: `drag_source = false` in
  crates/zgui-platform-wayland/src/capabilities.rs. Dragging a file *out* to Chrome needs
  a patch.
- Cost: Stylo, wgpu and Vello make for a heavy first build (RAM and minutes). Build one
  thing at a time with a limited -j, and use the guix builder (T118) once it's ready. As
  of now I can't see it configured.

## Architecture (one Cargo workspace)

- `oilfm-core` (pure library, no GUI): parses a listing, the planner and the executor.
  This is where the property tests run (`cargo test -p oilfm-core`).
- `oilfm` (binary): zgui window with a header for the path, the buffer
  (zgui-editor plus a vim layer), a preview pane, a confirm dialog and DnD wiring.
- Patched zgui: a pinned git fork that adds a Wayland drag source. I'll send it upstream.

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

- Plain vim editing comes from zgui-editor's vim layer: i/a/o, dd, yy, p, cw, visual,
  u, Ctrl+r, `/`.
- Enter or `l`: open the entry. A dir opens in place, a file goes to xdg-open.
- `-` or `h`: parent dir, as in oil and evil dired-jump.
- `_`: start dir. `~`: home.
- `g.`: hidden files on or off. `gs`: change sort. `gp` or Ctrl+p: preview on or off.
- `gx`: open externally. `gy`: copy the path. `g?`: help.
- `:w` or Ctrl+s: save (plan, confirm, apply). `:e!` or `gR`: discard changes and reload.
  `:q` or `q`: quit.
- SPC SPC: command palette. This follows the leader rule. The app never binds
  Ctrl+h/j/k/l, which keyleader nav owns for window focus.
- Drag: pressing on an entry's icon gutter starts a drag. Visual-mode `gd` drags the
  selected entries.

## Drag and drop with Chrome (Wayland)

- **Into oilfm** (Chrome to oilfm): already supported. On drop, copy the dropped paths (or
  move them with Shift) into the current dir. This becomes a normal plan with its own
  confirmation. Chrome drags files out as text/uri-list, and images dragged off web pages
  as image/png plus a URL. v1 handles uri-list file:// only.
- **Out of oilfm** (oilfm to Chrome upload fields and Gmail): patch zgui-platform-wayland
  to support drag sources. That means `wl_data_device_manager.create_data_source`, offering
  `text/uri-list` (plus `text/plain`), `start_drag` with the pointer's button serial,
  writing `file:///…` with `\r\n` endings on `send`, a drag icon surface, and
  `dnd_finished`/`cancelled`. SCTK already wraps all of this
  (DataDeviceManagerState::create_drag_and_drop_source). This is about 300 to 500 lines
  plus tests in their style. Fallback if upstream drifts: exec `ripdrag`/`dragon` for
  dragging out.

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
  depends on it), but it's a second mode of the app (pick, then return a uri). Chrome only
  uses the portal when started with portal support (GTK_USE_PORTAL=1 or
  --xdg-portal-required-version), so it needs testing.

## Guix

- Package `oilfm` in `modules/engstrand/packages/oilfm.scm`. It's built from source with
  cargo-build-system, with crate inputs imported from Cargo.lock (`guix import crate
  --lockfile`). That's several hundred crate origins in a generated module, and the git
  deps (zgui fork, zgui-editor) are pinned origins. It's wrapped with VK_DRIVER_FILES and
  LD_LIBRARY_PATH for vulkan-loader, wayland and libxkbcommon, as hex is.
- Add it to the home packages, set mimeapps inode/directory, and leave Thunar in place
  until you approve removing it.

## Risks

- zgui churn: pin the commits and update on purpose.
- Build weight and memory on 16 GB, with roughly 4 GB free now.
- Vulkan on Asahi through nixpkgs mesa, the same path hex already uses.
- The drag-source patch, and its upstream acceptance.
- Data loss: mitigated by the planner's refusals, re-stat before acting, Trash by default,
  the confirmation, and property tests.
