// SPDX-License-Identifier: GPL-3.0-or-later
//! Native desktop files and wallpaper. Filesystem scans, image decoding and file
//! operations run on a bounded worker; rendering uses only immutable snapshots.
//! The former per-output desktop layout files are intentionally never rewritten.
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::{CString, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{Cursor, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context as _, Result};
use async_channel::Sender;
use clarion_app_catalog::AppCatalog;
use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer};
use gpui::prelude::*;
use gpui::*;
use image::ImageReader;
use unicode_segmentation::UnicodeSegmentation;

use crate::desktop_menu::{DesktopMenuView, MenuColors};
use crate::desktop_new_file::NewFileKind;
use crate::desktop_layout::{
    append_cells, clamp_cell, from_legacy_order, nearest_in_direction, place_group,
    push_to_nearest_free, Cell, DesktopGeometry,
};
use crate::input::{QueryChanged, TextInput};
use crate::preferences::{SurfaceAppearance, WallpaperTransition};

const MAX_ENTRIES: usize = 500;
const MAX_VISITED: usize = 4096;
const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
const CONFIG_LIMIT: u64 = 65536;
/// Custom desktop icon positions, keyed by directory, live beside the Shell's
/// other preferences rather than inside the user's desktop folder.
const DESKTOP_ORDER_FILE: &str = "desktop-positions.json";
const MAX_OPEN_SELECTION: usize = 16;
const DESKTOP_CELL_HEIGHT: f32 = 112.;
const DESKTOP_ICON_SIZE: f32 = 64.;
const DESKTOP_LABEL_WIDTH: f32 = 104.;
/// The inline rename/new-folder field. One compact capsule for both so a
/// tile never grows a control larger than its own grid cell.
const DESKTOP_EDIT_FIELD_HEIGHT: f32 = 28.;
/// The floating name editor: a card with a diamond arrow pointing at the tile.
const DESKTOP_EDITOR_WIDTH: f32 = 240.;
const DESKTOP_EDITOR_HEIGHT: f32 = 44.;
const DESKTOP_EDITOR_RADIUS: f32 = 14.;
const DESKTOP_EDITOR_ARROW_W: f32 = 16.;
const DESKTOP_EDITOR_ARROW_H: f32 = 9.;
/// Space between the tile and the arrow tip.
const DESKTOP_EDITOR_GAP: f32 = 2.;
const DESKTOP_EDIT_FIELD_RADIUS: f32 = 7.;

/// Desktop file clipboard. It is thread-local because the Shell UI and all of
/// its `DesktopView`s live on one thread; separate test threads stay isolated.
#[derive(Clone, Debug)]
struct DesktopClipboard {
    paths: Vec<PathBuf>,
    cut: bool,
}

thread_local! {
    static DESKTOP_CLIPBOARD: RefCell<Option<DesktopClipboard>> = const { RefCell::new(None) };
}

fn desktop_clipboard() -> Option<DesktopClipboard> {
    DESKTOP_CLIPBOARD.with(|clipboard| clipboard.borrow().clone())
}

fn set_desktop_clipboard(clipboard: Option<DesktopClipboard>) {
    DESKTOP_CLIPBOARD.with(|slot| *slot.borrow_mut() = clipboard);
}

actions!(
    clarion_desktop,
    [
        OpenSelection,
        RenameSelection,
        TrashSelection,
        SelectAllEntries,
        CopySelection,
        CutSelection,
        PasteSelection,
        GetInfo,
        QuickLook,
        NewFolder,
        Cancel,
        SelectUp,
        SelectDown,
        SelectLeft,
        SelectRight,
        ExtendUp,
        ExtendDown,
        ExtendLeft,
        ExtendRight
    ]
);

#[derive(Clone, Debug)]
pub enum DesktopAction {
    Open(PathBuf),
    /// Open one file through the desktop's application chooser.
    OpenWith(PathBuf),
    /// Launch one file with a specific desktop entry chosen from the Open With
    /// flyout, without first opening the chooser.
    LaunchWith {
        desktop_file: PathBuf,
        path: PathBuf,
    },
    /// Show one file in the shell's quick previewer (GNOME Sushi, the same
    /// window Nautilus opens on space).
    Preview(PathBuf),
    Settings,
    /// None asks the host to choose an image; Some supplies a desktop image.
    Wallpaper(Option<PathBuf>),
    /// Show one path in the file manager (its folder for a file).
    Reveal(PathBuf),
    /// Move one path (from any folder) to the trash.
    Trash(PathBuf),
    /// Rescan a folder popup after a copy or move finished in the worker.
    RefreshFolder(PathBuf),
    /// Show the finished inspector card as a modal on the desktop's output.
    Info {
        output: String,
        path: Option<PathBuf>,
        title: String,
        rows: Vec<(String, String)>,
    },
    /// Ask the host to surface a hint through the session's notification
    /// service. The desktop itself never paints a banner over the files.
    Notify {
        body: String,
    },
    /// The first snapshot is on screen (or has just been applied). The Host
    /// uses this to release the Bar/Dock only after the wallpaper surface has
    /// real content to paint under them.
    Ready {
        output: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EntryKind {
    Directory,
    File,
    Image,
    Application,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DesktopEntry {
    path: PathBuf,
    name: String,
    kind: EntryKind,
    /// Finder-style tags (`user.xdg.tags`), drawn as dots on the artwork.
    tags: Vec<String>,
    modified: Option<SystemTime>,
}

struct DesktopSnapshot {
    directory: Option<PathBuf>,
    entries: Vec<DesktopEntry>,
    positions: DesktopPositions,
    wallpaper: Option<Arc<Image>>,
    error: Option<String>,
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
struct DesktopPositions {
    placements: HashMap<String, Cell>,
    legacy_order: Vec<String>,
}

struct Inspector {
    title: String,
    rows: Vec<(String, String)>,
    /// The file the card belongs to; `None` for a multi-selection.
    path: Option<PathBuf>,
}

#[derive(Debug)]
enum Work {
    Inspect {
        generation: u64,
        paths: Vec<PathBuf>,
    },
    CreateFolder(String),
    Refresh,
    Rename {
        path: PathBuf,
        name: String,
    },
    Trash(Vec<PathBuf>),
    CreateFile {
        name: String,
        kind: NewFileKind,
    },
    SetPlacements(Vec<(String, Cell)>),
    AutoArrange,
    MoveInto {
        paths: Vec<PathBuf>,
        target: PathBuf,
    },
    /// Move files that were picked from a Dock folder, which may live outside
    /// the desktop directory.
    MoveAny {
        paths: Vec<PathBuf>,
        target: PathBuf,
    },
    CopyInto {
        paths: Vec<PathBuf>,
        target: PathBuf,
    },
    Wallpaper(PathBuf),
}
enum Update {
    Snapshot(DesktopSnapshot),
    Error(String),
    Created(PathBuf),
    Inspector {
        generation: u64,
        result: std::result::Result<Inspector, String>,
    },
}

/// The inline "new item" editor is shared by folders and the menu's file
/// formats. The chosen kind only decides the icon and the worker command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NewEntry {
    Folder,
    File(NewFileKind),
}

/// Where the floating name editor sits: below the tile when there is room, above
/// it in the last rows, clamped to the grid. The arrow always points at the
/// tile's center while staying inside the card's rounded corners.
#[derive(Clone, Copy, Debug, PartialEq)]
struct EditorPopup {
    card: Bounds<Pixels>,
    arrow: Bounds<Pixels>,
    above: bool,
}

fn editor_popup(tile: Bounds<Pixels>, width: f32, height: f32) -> EditorPopup {
    let card_width = DESKTOP_EDITOR_WIDTH.min(width.max(1.));
    let card_height = DESKTOP_EDITOR_HEIGHT;
    let center = f32::from(tile.center().x);
    let x = (center - card_width / 2.).clamp(0., (width - card_width).max(0.));
    let below = f32::from(tile.bottom()) + DESKTOP_EDITOR_GAP + DESKTOP_EDITOR_ARROW_H;
    let above =
        f32::from(tile.top()) - DESKTOP_EDITOR_GAP - DESKTOP_EDITOR_ARROW_H - card_height;
    let place_above = below + card_height > height && above >= 0.;
    let y = if place_above { above } else { below }
        .clamp(0., (height - card_height).max(0.));
    let card = Bounds::new(point(px(x), px(y)), size(px(card_width), px(card_height)));
    let arrow_center = center.clamp(x + 14., x + card_width - 14.);
    let arrow_y = if place_above {
        y + card_height
    } else {
        y - DESKTOP_EDITOR_ARROW_H
    };
    let arrow = Bounds::new(
        point(
            px(arrow_center - DESKTOP_EDITOR_ARROW_W / 2.),
            px(arrow_y),
        ),
        size(px(DESKTOP_EDITOR_ARROW_W), px(DESKTOP_EDITOR_ARROW_H)),
    );
    EditorPopup {
        card,
        arrow,
        above: place_above,
    }
}

#[derive(Clone, Copy, Debug)]
enum SelectionDirection {
    Up,
    Down,
    Left,
    Right,
}

impl SelectionDirection {
    /// Grid deltas for this direction. Columns run right to left, so moving
    /// left on screen increases the column index.
    fn delta(self) -> (i64, i64) {
        match self {
            SelectionDirection::Up => (0, -1),
            SelectionDirection::Down => (0, 1),
            SelectionDirection::Left => (1, 0),
            SelectionDirection::Right => (-1, 0),
        }
    }
}

struct MarqueeSelection {
    start: Point<Pixels>,
    end: Point<Pixels>,
    base: BTreeSet<PathBuf>,
}

impl MarqueeSelection {
    fn bounds(&self) -> Bounds<Pixels> {
        Bounds::from_corners(
            point(self.start.x.min(self.end.x), self.start.y.min(self.end.y)),
            point(self.start.x.max(self.end.x), self.start.y.max(self.end.y)),
        )
    }

    fn visible(&self) -> bool {
        (self.start.x - self.end.x).abs() + (self.start.y - self.end.y).abs() >= px(3.)
    }
}

/// Two explicitly measured lines, preserving a long filename's identifying
/// suffix. Clip-only labels made similarly prefixed downloads indistinguishable.
fn desktop_label(name: &str, width: f32, measure: impl Fn(&str) -> f32) -> Vec<String> {
    let name: String = name
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    if measure(&name) <= width {
        return vec![name];
    }
    let graphemes: Vec<&str> = name.graphemes(true).collect();
    let fit_prefix = |parts: &[&str], available: f32| {
        let mut low = 0;
        let mut high = parts.len();
        while low < high {
            let middle = (low + high).div_ceil(2);
            if measure(&parts[..middle].concat()) <= available {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        low
    };
    let first_count = fit_prefix(&graphemes, width).max(1);
    let first = graphemes[..first_count].concat();
    let remaining = &graphemes[first_count..];
    if measure(&remaining.concat()) <= width {
        return vec![first, remaining.concat()];
    }
    let mut suffix_start = remaining.len();
    while suffix_start > 0 && measure(&remaining[suffix_start - 1..].concat()) <= width * 0.72 {
        suffix_start -= 1;
    }
    let suffix = remaining[suffix_start..].concat();
    let prefix_count = fit_prefix(
        &remaining[..suffix_start],
        (width - measure(&format!("…{suffix}"))).max(0.),
    );
    vec![
        first,
        format!("{}…{suffix}", remaining[..prefix_count].concat()),
    ]
}

fn label_width_fn(text: &str, window: &Window) -> f32 {
    let mut label_font = font("Noto Sans");
    label_font.weight = FontWeight::MEDIUM;
    let run = TextRun {
        len: text.len(),
        font: label_font,
        color: rgb(0xffffff).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    f32::from(
        window
            .text_system()
            .shape_line(text.to_owned().into(), px(12.), &[run], None)
            .width,
    )
}

#[derive(Clone)]
struct DesktopDrag {
    path: PathBuf,
}

/// The in-process follow element for a desktop file drag. A native drag is
/// routed by the compositor, so the preview is empty and the compositor paints
/// the file icon instead.
struct DesktopDragPreview {
    path: PathBuf,
    is_dir: bool,
    tags: Vec<String>,
    hidden: bool,
}

impl Render for DesktopDragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if self.hidden {
            div().size(px(0.)).into_any_element()
        } else {
            crate::file_icons::icon(
                Some(&self.path),
                self.is_dir,
                &self.tags,
                DESKTOP_ICON_SIZE,
                0.,
            )
        }
    }
}

pub struct DesktopView {
    output: String,
    actions: Sender<DesktopAction>,
    /// The application catalog as of the last Host update. It only feeds the
    /// context menu's Open With flyout; the Host owns the authoritative copy.
    catalog: Arc<AppCatalog>,
    preview: bool,
    entries: Vec<DesktopEntry>,
    positions: DesktopPositions,
    directory: Option<PathBuf>,
    wallpaper: Option<Arc<Image>>,
    external_wallpaper: bool,
    wallpaper_previous: Option<Arc<Image>>,
    wallpaper_transition: WallpaperTransition,
    wallpaper_transition_duration: Duration,
    wallpaper_transition_started: Option<Instant>,
    selected: Option<PathBuf>,
    selected_many: BTreeSet<PathBuf>,
    selection_anchor: Option<PathBuf>,
    marquee: Option<MarqueeSelection>,
    labels: HashMap<(String, u32), Vec<String>>,
    new_entry: Option<NewEntry>,
    inspector: Option<Inspector>,
    inspection_generation: u64,
    menu: Option<Point<Pixels>>,
    /// The path a menu opened for a Dock folder entry acts on. `None` means
    /// the menu belongs to the desktop grid and uses the grid selection.
    menu_target: Option<PathBuf>,
    /// The overlay surface painting the context menu. It is a window of its
    /// own so the compositor can frost the desktop behind it.
    menu_window: Option<WindowHandle<DesktopMenuView>>,
    /// This window's handle, captured when the menu first opens so closing it
    /// can hand activation back to the desktop.
    own_window: Option<WindowHandle<DesktopView>>,
    rename: Option<PathBuf>,
    rename_name: String,
    input: Entity<TextInput>,
    focus: FocusHandle,
    /// The last hint already handed to the notification service. A repeated
    /// failure (a rescan that keeps hitting the same unreadable directory) is
    /// posted once until something succeeds in between.
    last_notice: Option<String>,
    announced_ready: bool,
    busy: bool,
    work: mpsc::SyncSender<Work>,
    alive: Arc<AtomicBool>,
    scroll: ScrollHandle,
    reserved_edges: [f32; 4],
    appearance: SurfaceAppearance,
    accent: Hsla,
    /// Folder highlighted while a file drag hovers it.
    drop_target: Option<PathBuf>,
    /// Cell highlighted while an internal desktop drag hovers the grid.
    drop_cell: Option<Cell>,
    /// Cells aligned with `entries`, derived from `positions` and the current
    /// output's grid. The key makes the derivation cheap to revalidate.
    cells: Vec<Cell>,
    cells_key: Option<CellsKey>,
}

/// Cache key for [`DesktopView::cells`]. Any change to the directory, the
/// entry names, the saved positions or the output grid invalidates the cells.
#[derive(Clone, PartialEq, Eq)]
struct CellsKey {
    directory: Option<PathBuf>,
    names: Vec<String>,
    positions: DesktopPositions,
    rows: usize,
    max_columns: usize,
}

impl DesktopView {
    pub fn bind_keys(cx: &mut App) {
        cx.bind_keys([
            KeyBinding::new("enter", OpenSelection, Some("ClarionDesktop")),
            KeyBinding::new("super-o", OpenSelection, Some("ClarionDesktop")),
            KeyBinding::new("super-down", OpenSelection, Some("ClarionDesktop")),
            KeyBinding::new("super-a", SelectAllEntries, Some("ClarionDesktop")),
            KeyBinding::new("super-c", CopySelection, Some("ClarionDesktop")),
            KeyBinding::new("super-x", CutSelection, Some("ClarionDesktop")),
            KeyBinding::new("super-v", PasteSelection, Some("ClarionDesktop")),
            KeyBinding::new("super-i", GetInfo, Some("ClarionDesktop")),
            KeyBinding::new("super-y", QuickLook, Some("ClarionDesktop")),
            KeyBinding::new("super-backspace", TrashSelection, Some("ClarionDesktop")),
            KeyBinding::new("super-shift-n", NewFolder, Some("ClarionDesktop")),
            KeyBinding::new("f2", RenameSelection, Some("ClarionDesktop")),
            KeyBinding::new("delete", TrashSelection, Some("ClarionDesktop")),
            KeyBinding::new("escape", Cancel, Some("ClarionDesktop")),
            KeyBinding::new("right", SelectRight, Some("ClarionDesktop")),
            KeyBinding::new("down", SelectDown, Some("ClarionDesktop")),
            KeyBinding::new("left", SelectLeft, Some("ClarionDesktop")),
            KeyBinding::new("up", SelectUp, Some("ClarionDesktop")),
            KeyBinding::new("shift-right", ExtendRight, Some("ClarionDesktop")),
            KeyBinding::new("shift-down", ExtendDown, Some("ClarionDesktop")),
            KeyBinding::new("shift-left", ExtendLeft, Some("ClarionDesktop")),
            KeyBinding::new("shift-up", ExtendUp, Some("ClarionDesktop")),
        ]);
    }

    pub fn new(
        output: String,
        environment: HashMap<String, String>,
        actions: Sender<DesktopAction>,
        catalog: Arc<AppCatalog>,
        preview: bool,
        defer_scan: bool,
        appearance: SurfaceAppearance,
        accent: Hsla,
        wallpaper_transition: WallpaperTransition,
        wallpaper_transition_duration: Duration,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(cx)
                .with_placeholder("文件名称")
                .with_capsule(appearance.dark)
        });
        cx.subscribe(&input, |this, _, QueryChanged(name), cx| {
            this.rename_name = name.clone();
            cx.notify();
        })
        .detach();
        let (work, incoming) = mpsc::sync_channel(16);
        let (updates, received) = async_channel::bounded::<Update>(4);
        let alive = Arc::new(AtomicBool::new(true));
        let announced_ready = false;
        // A real worker thread would wake the foreground task from outside
        // GPUI's deterministic test scheduler, which aborts the process.
        #[cfg(not(test))]
        {
            let worker_alive = alive.clone();
            let startup_error = std::thread::Builder::new()
                .name("clarion-desktop-files".into())
                .spawn(move || {
                    worker(
                        environment,
                        preview,
                        defer_scan,
                        incoming,
                        updates,
                        worker_alive,
                    )
                })
                .err()
                .map(|error| format!("无法启动桌面文件服务：{error}"));
            if let Some(error) = startup_error {
                let _ = actions.try_send(DesktopAction::Notify { body: error });
            }
        }
        #[cfg(test)]
        {
            let _ = (environment, defer_scan, incoming, updates);
        }
        cx.spawn(async move |this, cx| {
            while let Ok(update) = received.recv().await {
                if this
                    .update(cx, |this, cx| {
                        this.busy = false;
                        match update {
                            Update::Snapshot(snapshot) => {
                                if !this.announced_ready {
                                    this.announced_ready = true;
                                    let _ = this.actions.try_send(DesktopAction::Ready {
                                        output: this.output.clone(),
                                    });
                                }
                                this.entries = snapshot.entries;
                                this.positions = snapshot.positions;
                                this.cells_key = None;
                                this.labels.retain(|(name, _), _| {
                                    this.entries.iter().any(|entry| &entry.name == name)
                                });
                                this.marquee = None;
                                this.directory = snapshot.directory;
                                this.apply_wallpaper(snapshot.wallpaper);
                                match snapshot.error {
                                    Some(error) => this.send_notice(error, cx),
                                    None => this.clear_notice(),
                                }
                                this.selected_many.retain(|path| {
                                    this.entries.iter().any(|entry| &entry.path == path)
                                });
                                if this.selected.as_ref().is_some_and(|path| {
                                    !this.entries.iter().any(|entry| &entry.path == path)
                                }) {
                                    this.selected = None;
                                }
                                if this.selection_anchor.as_ref().is_some_and(|path| {
                                    !this.entries.iter().any(|entry| &entry.path == path)
                                }) {
                                    this.selection_anchor = None;
                                }
                            }
                            Update::Error(error) => this.send_notice(error, cx),
                            Update::Created(path) => {
                                this.clear_notice();
                                this.selected = Some(path.clone());
                                this.selection_anchor = Some(path.clone());
                                this.selected_many = [path].into();
                            }
                            Update::Inspector { generation, result } => {
                                if generation == this.inspection_generation {
                                    match result {
                                        // The card is a modal of its own so it can
                                        // rise above application windows instead
                                        // of living on the desktop layer.
                                        Ok(inspector) => {
                                            let _ = this.actions.try_send(DesktopAction::Info {
                                                output: this.output.clone(),
                                                path: inspector.path,
                                                title: inspector.title,
                                                rows: inspector.rows,
                                            });
                                        }
                                        Err(error) => this.send_notice(error, cx),
                                    }
                                }
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            output,
            actions,
            catalog,
            preview,
            entries: Vec::new(),
            positions: DesktopPositions::default(),
            directory: None,
            wallpaper: None,
            external_wallpaper: false,
            wallpaper_previous: None,
            wallpaper_transition,
            wallpaper_transition_duration,
            wallpaper_transition_started: None,
            selected: None,
            selected_many: BTreeSet::new(),
            selection_anchor: None,
            marquee: None,
            labels: HashMap::new(),
            new_entry: None,
            inspector: None,
            inspection_generation: 0,
            menu: None,
            menu_target: None,
            menu_window: None,
            own_window: None,
            rename: None,
            rename_name: String::new(),
            input,
            focus: cx.focus_handle(),
            last_notice: None,
            announced_ready,
            busy: false,
            work,
            alive,
            scroll: ScrollHandle::new(),
            reserved_edges: [28., 78., 0., 0.],
            appearance,
            accent,
            drop_target: None,
            drop_cell: None,
            cells: Vec::new(),
            cells_key: None,
        }
    }

    /// Space occupied by the top bar and the chosen Dock edge, in logical
    /// pixels. The grid adds its own 16px breathing room inside these edges.
    pub fn set_reserved_edges(
        &mut self,
        top: f32,
        bottom: f32,
        left: f32,
        right: f32,
        cx: &mut Context<Self>,
    ) {
        let edges = [top, bottom, left, right].map(|value| {
            if value.is_finite() {
                value.clamp(0., 16384.)
            } else {
                0.
            }
        });
        if self.reserved_edges != edges {
            self.reserved_edges = edges;
            cx.notify();
        }
    }

    /// Replace the catalog snapshot used by the Open With flyout. The Host
    /// owns the catalog and pushes a fresh copy whenever it reloads.
    pub fn set_catalog(&mut self, catalog: Arc<AppCatalog>, _cx: &mut Context<Self>) {
        self.catalog = catalog;
    }

    /// Mirrors the shell's opacity, frost and theme controls into the desktop
    /// context menu and inspector.
    pub fn set_appearance(&mut self, appearance: SurfaceAppearance, cx: &mut Context<Self>) {
        if self.appearance != appearance {
            self.appearance = appearance;
            self.input
                .update(cx, |input, cx| input.set_dark(appearance.dark, cx));
            if let Some(menu) = self.menu_window {
                let _ = menu.update(cx, |menu, _, cx| menu.set_appearance(appearance, cx));
            }
            cx.notify();
        }
    }

    pub fn set_accent(&mut self, accent: Hsla, cx: &mut Context<Self>) {
        if self.accent != accent {
            self.accent = accent;
            if let Some(menu) = self.menu_window {
                let _ = menu.update(cx, |menu, _, cx| menu.set_accent(accent, cx));
            }
            cx.notify();
        }
    }

    /// Open the context menu as its own overlay surface. `position` is the
    /// click point in the desktop window's logical coordinates; the overlay
    /// covers the same output, so the card lands where the user clicked while
    /// the compositor can still frost the desktop below it.
    /// Open the desktop's context menu for one file that is not on the
    /// desktop: a Dock folder entry. The file rows act on that path, and the
    /// menu keeps its own frosted overlay.
    pub(crate) fn open_entry_menu(
        &mut self,
        path: PathBuf,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu_target = Some(path);
        self.open_menu(position, window, cx);
    }

    fn open_menu(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        // Take the target before closing: `close_menu` clears it.
        let target = self.menu_target.take();
        self.close_menu(cx);
        let Some(desktop) = window.window_handle().downcast::<DesktopView>() else {
            return;
        };
        self.own_window = Some(desktop);
        let viewport = window.viewport_size();
        let width = f32::from(viewport.width);
        let height = f32::from(viewport.height);
        let display = window.display(cx).map(|display| display.id());
        let has_selection = target.is_some() || self.selected.is_some();
        let has_image = match &target {
            Some(path) => {
                crate::file_icons::kind(path, path.is_dir()) == crate::file_icons::FileKind::Image
            }
            None => self
                .entries
                .iter()
                .find(|entry| Some(&entry.path) == self.selected.as_ref())
                .is_some_and(|entry| entry.kind == EntryKind::Image),
        };
        let selected = target.clone().or_else(|| self.selected.clone());
        let open_with_apps = selected
            .as_deref()
            .map(|path| crate::mime::open_with_apps(&self.catalog, path))
            .unwrap_or_default();
        let can_paste = desktop_clipboard().is_some();
        let reserved = self.reserved_edges;
        let appearance = self.appearance;
        let accent = self.accent;
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(width), px(height)));
        let options = crate::app::window_options(
            "clarion-desktop-menu",
            display,
            bounds,
            false,
            Anchor::all(),
            -1,
            KeyboardInteractivity::Exclusive,
            None,
            Layer::Overlay,
        );
        match cx.open_window_sync(options, move |window, cx| {
            let menu = cx.new(|cx| {
                DesktopMenuView::new(
                    desktop,
                    position,
                    width,
                    height,
                    reserved,
                    appearance,
                    accent,
                    has_selection,
                    has_image,
                    can_paste,
                    open_with_apps,
                    selected,
                    target,
                    cx,
                )
            });
            let focus = menu.read(cx).focus_handle();
            window.focus(&focus, cx);
            window.activate_window();
            menu
        }) {
            Ok(menu) => {
                self.menu = Some(position);
                self.menu_window = Some(menu);
            }
            Err(error) => self.send_notice(format!("无法打开桌面菜单：{error}"), cx),
        }
        cx.notify();
    }

    /// Release the menu surface and clear its anchor. The removal is deferred so
    /// a row click can close the very surface that is currently dispatching.
    pub(crate) fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        self.menu_target = None;
        let own = self.own_window;
        if let Some(menu) = self.menu_window.take() {
            cx.defer(move |cx| {
                let _ = menu.update(cx, |_, window, _| window.remove_window());
                if let Some(own) = own {
                    let _ = own.update(cx, |_, window, _| window.activate_window());
                }
            });
        }
    }

    pub(crate) fn open_desktop_folder(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.directory.clone() {
            self.send(DesktopAction::Open(path), cx)
        }
    }

    /// The host calls this after selecting a file. Validation, image decoding and
    /// atomic preference saving happen on the desktop worker.
    pub fn set_wallpaper(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.enqueue(Work::Wallpaper(path), cx);
    }

    pub(crate) fn set_external_wallpaper(&mut self, external: bool) {
        self.external_wallpaper = external;
    }

    pub fn set_wallpaper_transition(
        &mut self,
        transition: WallpaperTransition,
        duration: Duration,
        cx: &mut Context<Self>,
    ) {
        self.wallpaper_transition = transition;
        self.wallpaper_transition_duration = duration;
        if transition == WallpaperTransition::None || duration.is_zero() {
            self.wallpaper_previous = None;
            self.wallpaper_transition_started = None;
        }
        cx.notify();
    }

    fn apply_wallpaper(&mut self, next: Option<Arc<Image>>) {
        let changed = match (&self.wallpaper, &next) {
            (None, None) => false,
            (Some(old), Some(new)) => !Arc::ptr_eq(old, new),
            _ => true,
        };
        if !changed {
            return;
        }
        let previous = self.wallpaper.clone();
        self.wallpaper = next;
        if self.wallpaper.is_none()
            || self.wallpaper_transition == WallpaperTransition::None
            || self.wallpaper_transition_duration.is_zero()
        {
            self.wallpaper_previous = None;
            self.wallpaper_transition_started = None;
            return;
        }
        self.wallpaper_previous = previous;
        self.wallpaper_transition_started = Some(Instant::now());
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.enqueue(Work::Refresh, cx);
    }

    /// Hints never paint a banner over the user's files: they go through the
    /// session's notification service like any other desktop application. A
    /// message that repeats because the same operation keeps failing is only
    /// posted once until something succeeds in between.
    fn send_notice(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        if self.last_notice.as_deref() == Some(message.as_str()) {
            return;
        }
        self.last_notice = Some(message.clone());
        let _ = self
            .actions
            .try_send(DesktopAction::Notify { body: message });
        cx.notify();
    }

    /// The condition that produced the last hint is gone: a later failure is
    /// worth posting again.
    fn clear_notice(&mut self) {
        self.last_notice = None;
    }

    fn enqueue(&mut self, work: Work, cx: &mut Context<Self>) -> bool {
        if self.preview && !matches!(work, Work::Refresh) {
            self.send_notice("预览模式不会修改文件", cx);
            return false;
        }
        let sent = match self.work.try_send(work) {
            Ok(()) => {
                self.busy = true;
                self.clear_notice();
                true
            }
            Err(_) => {
                self.send_notice("文件操作正在处理中，请稍后重试", cx);
                false
            }
        };
        cx.notify();
        sent
    }

    pub(crate) fn send(&mut self, action: DesktopAction, cx: &mut Context<Self>) {
        if self.preview {
            self.send_notice("预览模式不会打开或修改用户文件", cx);
        } else if self.actions.try_send(action).is_err() {
            self.send_notice("桌面操作暂时不可用", cx);
        }
        self.close_menu(cx);
        cx.notify();
    }

    pub(crate) fn begin_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy
            || self.rename.is_some()
            || self.new_entry.is_some()
            || self.inspector.is_some()
        {
            return;
        }
        if self.preview {
            self.send_notice("预览模式不会修改文件", cx);
            return;
        }
        if self.selected_many.len() != 1 {
            self.send_notice("请选择一个项目进行重命名", cx);
            return;
        }
        let Some(entry) = self
            .entries
            .iter()
            .find(|entry| Some(&entry.path) == self.selected.as_ref())
            .cloned()
        else {
            return;
        };
        self.close_menu(cx);
        self.rename = Some(entry.path);
        self.rename_name = entry.name.clone();
        self.input
            .update(cx, |input, cx| input.set_text(&entry.name, true, cx));
        self.focus_editor(window, cx);
        cx.notify();
    }

    pub(crate) fn activate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inspector.is_some() {
            return;
        }
        if let Some(entry) = self.new_entry {
            if self.input.read(cx).has_preedit() {
                return;
            }
            let name = self.rename_name.clone();
            if let Err(error) = validate_name(&name) {
                self.send_notice(error.to_string(), cx);
                return;
            }
            if let NewEntry::File(kind) = entry {
                if kind.stem(&name).is_empty() {
                    self.send_notice("文件名不能为空", cx);
                    return;
                }
            }
            self.new_entry = None;
            window.focus(&self.focus, cx);
            match entry {
                NewEntry::Folder => {
                    self.enqueue(Work::CreateFolder(name), cx);
                }
                NewEntry::File(kind) => {
                    self.enqueue(Work::CreateFile { name, kind }, cx);
                }
            }
        } else if let Some(path) = self.rename.clone() {
            if self
                .input
                .update(cx, |input, cx| input.marked_text_range(window, cx))
                .is_some()
            {
                return;
            }
            if let Err(error) = validate_name(&self.rename_name) {
                self.send_notice(error.to_string(), cx);
                return;
            }
            self.rename = None;
            window.focus(&self.focus, cx);
            self.enqueue(
                Work::Rename {
                    path,
                    name: self.rename_name.clone(),
                },
                cx,
            );
        } else {
            let paths = self.selection();
            if paths.len() > MAX_OPEN_SELECTION {
                self.send_notice(
                    format!("一次最多打开 {MAX_OPEN_SELECTION} 个项目，请缩小选择范围"),
                    cx,
                );
                return;
            }
            for path in paths {
                self.send(DesktopAction::Open(path), cx);
            }
        }
    }

    fn selection(&self) -> Vec<PathBuf> {
        self.entries
            .iter()
            .filter(|entry| self.selected_many.contains(&entry.path))
            .map(|entry| entry.path.clone())
            .collect()
    }

    /// Copy or cut the selected desktop entries into the Shell's file
    /// clipboard. Only direct children of the desktop directory are valid.
    pub(crate) fn copy_selection(&mut self, cut: bool, cx: &mut Context<Self>) {
        if self.preview {
            self.send_notice("预览模式不会修改文件", cx);
            return;
        }
        let paths: Vec<PathBuf> = self
            .selection()
            .into_iter()
            .filter(|path| path.parent() == self.directory.as_deref())
            .collect();
        if paths.is_empty() {
            return;
        }
        set_desktop_clipboard(Some(DesktopClipboard { paths, cut }));
        self.close_menu(cx);
        cx.notify();
    }

    /// Paste the Shell's file clipboard into the selected folder, or onto the
    /// desktop when the selection is not a folder.
    pub(crate) fn paste(&mut self, cx: &mut Context<Self>) {
        if self.preview {
            self.send_notice("预览模式不会修改文件", cx);
            return;
        }
        let Some(clipboard) = desktop_clipboard() else {
            return;
        };
        let Some(directory) = self.directory.clone() else {
            return;
        };
        let target = self
            .selected
            .as_ref()
            .filter(|path| path.is_dir())
            .cloned()
            .unwrap_or(directory);
        self.close_menu(cx);
        if clipboard.cut {
            let paths: Vec<PathBuf> = clipboard
                .paths
                .into_iter()
                .filter(|path| path.parent() != Some(target.as_path()))
                .collect();
            if paths.is_empty() {
                cx.notify();
                return;
            }
            if self.enqueue(Work::MoveInto { paths, target }, cx) {
                set_desktop_clipboard(None);
            }
        } else {
            self.enqueue(
                Work::CopyInto {
                    paths: clipboard.paths,
                    target,
                },
                cx,
            );
        }
        cx.notify();
    }

    /// Copy or cut one path that the Dock folder menu targets. Unlike the
    /// grid selection this does not require the path to live on the desktop.
    pub(crate) fn copy_path(&mut self, path: PathBuf, cut: bool, cx: &mut Context<Self>) {
        if self.preview {
            self.send_notice("预览模式不会修改文件", cx);
            return;
        }
        set_desktop_clipboard(Some(DesktopClipboard {
            paths: vec![path],
            cut,
        }));
        self.close_menu(cx);
        cx.notify();
    }

    /// Paste the Shell's file clipboard beside one Dock folder entry: into the
    /// folder itself when the target is a folder, otherwise into its parent.
    pub(crate) fn paste_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.preview {
            self.send_notice("预览模式不会修改文件", cx);
            return;
        }
        let Some(clipboard) = desktop_clipboard() else {
            return;
        };
        let target = if path.is_dir() {
            path
        } else {
            let Some(parent) = path.parent() else {
                return;
            };
            parent.to_path_buf()
        };
        self.close_menu(cx);
        let changed = target.clone();
        if clipboard.cut {
            let paths: Vec<PathBuf> = clipboard
                .paths
                .into_iter()
                .filter(|path| path.parent() != Some(target.as_path()))
                .collect();
            if paths.is_empty() {
                cx.notify();
                return;
            }
            if self.enqueue(
                Work::MoveAny {
                    paths,
                    target: target.clone(),
                },
                cx,
            ) {
                set_desktop_clipboard(None);
            }
        } else {
            self.enqueue(
                Work::CopyInto {
                    paths: clipboard.paths,
                    target,
                },
                cx,
            );
        }
        // The Dock folder popup has its own scan; refresh it after the worker
        // has had time to settle the copy or move.
        let _ = self.actions.try_send(DesktopAction::RefreshFolder(changed));
        cx.notify();
    }

    pub(crate) fn select_all(&mut self, cx: &mut Context<Self>) {
        if self.rename.is_some() || self.new_entry.is_some() || self.inspector.is_some() {
            return;
        }
        self.selected_many = self
            .entries
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
        self.selected = self.entries.first().map(|entry| entry.path.clone());
        self.selection_anchor = self.selected.clone();
        self.close_menu(cx);
        cx.notify();
    }

    /// Inspect one path that is not on the desktop: the Dock folder menu knows
    /// its target, so it never has to touch the desktop grid selection.
    pub(crate) fn inspect_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.rename.is_some() || self.new_entry.is_some() {
            return;
        }
        self.inspection_generation = self.inspection_generation.wrapping_add(1);
        self.close_menu(cx);
        self.enqueue(
            Work::Inspect {
                generation: self.inspection_generation,
                paths: vec![path],
            },
            cx,
        );
    }

    pub(crate) fn inspect(&mut self, quick_look: bool, cx: &mut Context<Self>) {
        if self.rename.is_some() || self.new_entry.is_some() {
            return;
        }
        let paths = self.selection();
        if quick_look {
            // Quick Look belongs to GNOME Sushi, the previewer Nautilus opens
            // on space. The shell never paints its own preview sheet, so a
            // large file lands in a proper preview window (and an unsupported
            // one is reported by the system notification service).
            if paths.len() != 1 {
                self.send_notice("快速查看一次只预览一个项目", cx);
                return;
            }
            self.send(DesktopAction::Preview(paths[0].clone()), cx);
            return;
        }
        if paths.is_empty() {
            self.send_notice("请先选择桌面项目", cx);
            return;
        }
        self.inspection_generation = self.inspection_generation.wrapping_add(1);
        self.close_menu(cx);
        self.enqueue(
            Work::Inspect {
                generation: self.inspection_generation,
                paths,
            },
            cx,
        );
    }

    pub(crate) fn begin_new_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy
            || self.rename.is_some()
            || self.new_entry.is_some()
            || self.inspector.is_some()
        {
            return;
        }
        if self.preview || self.directory.is_none() {
            self.send_notice("预览模式不会创建文件夹", cx);
            return;
        }
        self.rename_name = available_folder_name(&self.entries);
        self.new_entry = Some(NewEntry::Folder);
        self.close_menu(cx);
        self.selected = None;
        self.selection_anchor = None;
        self.selected_many.clear();
        self.input
            .update(cx, |input, cx| input.set_text(&self.rename_name, true, cx));
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// Start the inline editor for one of the context menu's file formats. The
    /// extension is fixed by `kind`, so only the stem is editable.
    pub(crate) fn begin_new_file(
        &mut self,
        kind: NewFileKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy
            || self.rename.is_some()
            || self.new_entry.is_some()
            || self.inspector.is_some()
        {
            return;
        }
        if self.preview || self.directory.is_none() {
            self.send_notice("预览模式不会创建文件", cx);
            return;
        }
        let names: Vec<String> = self
            .entries
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        self.rename_name = kind.available_name(&names);
        self.new_entry = Some(NewEntry::File(kind));
        self.close_menu(cx);
        self.selected = None;
        self.selection_anchor = None;
        self.selected_many.clear();
        self.input
            .update(cx, |input, cx| input.set_text(&self.rename_name, true, cx));
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// Focus the name editor in the window that actually paints it. Menu
    /// actions run with the menu window, so focusing there leaves the field
    /// without keyboard input; queue the focus behind the menu removal instead.
    fn focus_editor(&self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.input.focus_handle(cx);
        if window.window_handle().downcast::<DesktopView>().is_some() {
            window.activate_window();
            window.focus(&input, cx);
            return;
        }
        if let Some(desktop) = self.own_window {
            cx.defer(move |cx| {
                let _ = desktop.update(cx, |_, window, cx| {
                    window.activate_window();
                    window.focus(&input, cx);
                });
            });
        }
    }

    pub(crate) fn trash(&mut self, cx: &mut Context<Self>) {
        if self.rename.is_none()
            && self.new_entry.is_none()
            && self.inspector.is_none()
            && !self.busy
        {
            let paths = self.selection();
            if !paths.is_empty() {
                self.close_menu(cx);
                self.enqueue(Work::Trash(paths), cx);
            }
        }
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.marquee = None;
        self.rename = None;
        self.new_entry = None;
        self.inspector = None;
        self.inspection_generation = self.inspection_generation.wrapping_add(1);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn grid(&self, window: &Window) -> DesktopGeometry {
        DesktopGeometry::new(window.viewport_size(), self.reserved_edges)
    }

    /// Recompute every entry's cell. Saved v2 placements win (clamped and
    /// de-duplicated by entry order), a v1 order is compacted with the current
    /// grid, and entries without a saved cell are appended after the last
    /// positioned icon without filling earlier gaps.
    fn ensure_cells(&mut self, window: &Window) {
        let grid = self.grid(window);
        let (rows, max_columns) = (grid.rows(), grid.max_columns());
        let key = CellsKey {
            directory: self.directory.clone(),
            names: self.entries.iter().map(|entry| entry.name.clone()).collect(),
            positions: self.positions.clone(),
            rows,
            max_columns,
        };
        if self.cells_key.as_ref() == Some(&key) && self.cells.len() == self.entries.len() {
            return;
        }
        let saved: HashMap<String, Cell> = if !self.positions.placements.is_empty() {
            self.positions.placements.clone()
        } else if !self.positions.legacy_order.is_empty() {
            from_legacy_order(&self.positions.legacy_order, rows, max_columns)
                .into_iter()
                .collect()
        } else {
            HashMap::new()
        };
        let mut occupied = HashSet::new();
        let mut cells: Vec<Option<Cell>> = vec![None; self.entries.len()];
        for (index, entry) in self.entries.iter().enumerate() {
            let Some(&saved_cell) = saved.get(&entry.name) else {
                continue;
            };
            let cell = clamp_cell(saved_cell, rows, max_columns);
            let cell = if occupied.insert(cell) {
                cell
            } else {
                let free = push_to_nearest_free(&occupied, cell, rows, max_columns)
                    .unwrap_or(cell);
                occupied.insert(free);
                free
            };
            cells[index] = Some(cell);
        }
        let unpositioned: Vec<String> = self
            .entries
            .iter()
            .zip(&cells)
            .filter(|(_, cell)| cell.is_none())
            .map(|(entry, _)| entry.name.clone())
            .collect();
        let mut appended = append_cells(&occupied, &unpositioned, rows, max_columns)
            .into_iter()
            .map(|(_, cell)| cell);
        self.cells = cells
            .into_iter()
            .map(|cell| {
                cell.or_else(|| appended.next())
                    .unwrap_or(Cell { column: 0, row: 0 })
            })
            .collect();
        self.cells_key = Some(key);
    }

    /// The cell the inline new-item editor occupies: the next append slot,
    /// after every positioned icon.
    fn new_entry_cell(&self, window: &Window) -> Cell {
        let grid = self.grid(window);
        let occupied: HashSet<Cell> = self.cells.iter().copied().collect();
        append_cells(&occupied, &[String::new()], grid.rows(), grid.max_columns())
            .first()
            .map(|(_, cell)| *cell)
            .unwrap_or(Cell { column: 0, row: 0 })
    }

    fn select_range(&mut self, index: usize) {
        let anchor = self
            .entries
            .iter()
            .position(|entry| Some(&entry.path) == self.selection_anchor.as_ref())
            .unwrap_or(index);
        self.selected_many = self.entries[anchor.min(index)..=anchor.max(index)]
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
        self.selected = Some(self.entries[index].path.clone());
        if self.selection_anchor.is_none() {
            self.selection_anchor = self.selected.clone();
        }
    }

    fn step(
        &mut self,
        direction: SelectionDirection,
        extend: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.rename.is_some()
            || self.new_entry.is_some()
            || self.inspector.is_some()
            || self.entries.is_empty()
        {
            return;
        }
        self.ensure_cells(window);
        let current = self
            .entries
            .iter()
            .position(|entry| Some(&entry.path) == self.selected.as_ref());
        let (dc, dr) = direction.delta();
        let index = current
            .map(|current| {
                nearest_in_direction(&self.cells, self.cells[current], dc, dr).unwrap_or(current)
            })
            .unwrap_or(0);
        if extend {
            self.select_range(index);
        } else {
            self.selected = Some(self.entries[index].path.clone());
            self.selection_anchor = self.selected.clone();
            self.selected_many = [self.entries[index].path.clone()].into();
        }
        let grid = self.grid(window);
        let bounds = grid.cell(self.cells[index]);
        let mut offset = self.scroll.offset();
        if bounds.top() + offset.y < px(0.) {
            offset.y = -bounds.top();
        } else if bounds.bottom() + offset.y > px(grid.height()) {
            offset.y = px(grid.height()) - bounds.bottom();
        }
        self.scroll.set_offset(offset);
        self.close_menu(cx);
        cx.notify();
    }

    fn update_marquee(&mut self, position: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        self.ensure_cells(window);
        let grid = self.grid(window);
        let offset = self.scroll.offset();
        let Some(marquee) = self.marquee.as_mut() else {
            return;
        };
        marquee.end = grid.local_position(position, offset);
        marquee.end.x = marquee.end.x.clamp(px(0.), px(grid.width()));
        marquee.end.y = marquee.end.y.clamp(px(0.), px(grid.height()));
        let bounds = marquee.bounds();
        self.selected_many = marquee.base.clone();
        if marquee.visible() {
            for (index, entry) in self.entries.iter().enumerate() {
                if bounds.intersects(&grid.tile(self.cells[index])) {
                    self.selected_many.insert(entry.path.clone());
                }
            }
        }
        self.selected = self
            .entries
            .iter()
            .rev()
            .find(|entry| self.selected_many.contains(&entry.path))
            .map(|entry| entry.path.clone());
        self.selection_anchor = self.selected.clone();
        cx.notify();
    }

    /// Files carried by a drag that starts on `pressed`. A selected item
    /// drags the whole selection; an unselected one drags only itself.
    fn drag_paths(&self, pressed: &Path) -> Vec<PathBuf> {
        if self.selected_many.contains(pressed) && self.selected_many.len() > 1 {
            self.entries
                .iter()
                .filter(|entry| self.selected_many.contains(&entry.path))
                .map(|entry| entry.path.clone())
                .collect()
        } else {
            vec![pressed.to_path_buf()]
        }
    }

    fn drag_icon_info(&self, pressed: &Path) -> (PathBuf, bool, Vec<String>) {
        self.entries
            .iter()
            .find(|entry| entry.path == pressed)
            .map(|entry| {
                (
                    entry.path.clone(),
                    entry.kind == EntryKind::Directory,
                    entry.tags.clone(),
                )
            })
            .unwrap_or_else(|| {
                (
                    pressed.to_path_buf(),
                    pressed.is_dir(),
                    crate::file_icons::tags(pressed),
                )
            })
    }

    /// Where a drop at `position` would land: a folder target first, then the
    /// grid cell for items dragged out of this desktop. `None, None` means the
    /// drop lands on the desktop background from another app.
    fn drag_drop_plan(
        &mut self,
        position: Point<Pixels>,
        window: &Window,
        paths: &[PathBuf],
    ) -> (Option<PathBuf>, Option<Cell>) {
        self.ensure_cells(window);
        let grid = self.grid(window);
        let local = grid.local_position(position, self.scroll.offset());
        for (index, entry) in self.entries.iter().enumerate() {
            if entry.kind != EntryKind::Directory || paths.iter().any(|path| path == &entry.path) {
                continue;
            }
            if grid.tile(self.cells[index]).contains(&local) {
                return (Some(entry.path.clone()), None);
            }
        }
        let internal = !paths.is_empty()
            && paths
                .iter()
                .all(|path| path.parent() == self.directory.as_deref());
        if !internal || !grid.contains(local) {
            return (None, None);
        }
        (None, Some(grid.cell_at(local)))
    }

    /// Place an internal drop on `target`. The dragged icons keep their relative
    /// cells; icons already in the destination cells are pushed to the nearest
    /// free cell, and the resulting layout is persisted.
    fn place_drop(
        &mut self,
        paths: &[PathBuf],
        primary: Option<&Path>,
        target: Cell,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_cells(window);
        let grid = self.grid(window);
        let dragged: HashSet<&PathBuf> = paths.iter().collect();
        let mut moving: Vec<String> = self
            .entries
            .iter()
            .filter(|entry| dragged.contains(&entry.path))
            .map(|entry| entry.name.clone())
            .collect();
        if moving.is_empty() {
            return;
        }
        // The icon under the pointer is the anchor; place_group keeps the
        // rest of the group at their offsets from it.
        if let Some(primary) = primary {
            if let Some(anchor) = self
                .entries
                .iter()
                .find(|entry| entry.path == primary && dragged.contains(&entry.path))
                .map(|entry| entry.name.clone())
            {
                moving.retain(|name| name != &anchor);
                moving.insert(0, anchor);
            }
        }
        let current: Vec<(String, Cell)> = self
            .entries
            .iter()
            .zip(&self.cells)
            .map(|(entry, cell)| (entry.name.clone(), *cell))
            .collect();
        let placed = place_group(
            &current,
            &moving,
            target,
            grid.rows(),
            grid.max_columns(),
        );
        let by_name: HashMap<&str, Cell> = placed
            .iter()
            .map(|(name, cell)| (name.as_str(), *cell))
            .collect();
        let next: Vec<Cell> = self
            .entries
            .iter()
            .map(|entry| {
                by_name
                    .get(entry.name.as_str())
                    .copied()
                    .unwrap_or(Cell { column: 0, row: 0 })
            })
            .collect();
        if next == self.cells {
            return;
        }
        self.cells = next;
        // Mirror the new layout into `positions` immediately so a later
        // `ensure_cells` (before the worker echoes the snapshot) keeps it.
        self.positions = DesktopPositions {
            placements: self
                .entries
                .iter()
                .zip(&self.cells)
                .map(|(entry, cell)| (entry.name.clone(), *cell))
                .collect(),
            legacy_order: Vec::new(),
        };
        let placements = self
            .entries
            .iter()
            .zip(&self.cells)
            .map(|(entry, cell)| (entry.name.clone(), *cell))
            .collect();
        self.enqueue(Work::SetPlacements(placements), cx);
        cx.notify();
    }

    /// A compositor file drop, either from another application or from this
    /// desktop's own native drag returning.
    fn drop_paths(
        &mut self,
        paths: &[PathBuf],
        primary: Option<&Path>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let target_folder = self.drop_target.clone();
        let drop_cell = self.drop_cell;
        self.drop_target = None;
        self.drop_cell = None;
        if self.preview || paths.is_empty() {
            cx.notify();
            return;
        }
        let Some(directory) = self.directory.clone() else {
            cx.notify();
            return;
        };
        let position = window.mouse_position();
        let (folder, planned_cell) = self.drag_drop_plan(position, window, paths);
        let folder = folder.or(target_folder);
        let cell = planned_cell.or(drop_cell);
        let internal = paths
            .iter()
            .all(|path| path.parent() == Some(directory.as_path()));
        if internal {
            if let Some(target) = folder.filter(|target| target != &directory) {
                self.enqueue(
                    Work::MoveInto {
                        paths: paths.to_vec(),
                        target,
                    },
                    cx,
                );
            } else if let Some(cell) = cell {
                self.place_drop(paths, primary, cell, window, cx);
            }
        } else {
            self.enqueue(
                Work::CopyInto {
                    paths: paths.to_vec(),
                    target: folder.unwrap_or(directory),
                },
                cx,
            );
        }
        cx.notify();
    }

    /// Forget the directory's custom cells so the next layout compacts back to
    /// the default directory-first alphabetical grid.
    pub fn auto_arrange(&mut self, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.positions = DesktopPositions::default();
        self.cells_key = None;
        self.enqueue(Work::AutoArrange, cx);
        cx.notify();
    }

    /// The desktop window has no compositor frost region of its own; the
    /// inline editor therefore borrows the context menu's tint and rules so the
    /// two controls read as one material.
    fn edit_field(&self, focused: bool) -> AnyElement {
        let colors = MenuColors::new(self.appearance, self.accent);
        let line = if focused {
            colors.text().opacity(0.30)
        } else {
            colors.line()
        };
        div()
            .debug_selector(|| "desktop-edit-field".into())
            .w_full()
            .h(px(DESKTOP_EDIT_FIELD_HEIGHT))
            .flex()
            .items_center()
            .rounded(px(DESKTOP_EDIT_FIELD_RADIUS))
            .bg(colors.surface())
            .border_1()
            .border_color(line)
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.input.clone())
            .into_any_element()
    }

    /// Type-matched artwork from the current icon theme, with the path's tags
    /// riding on it. `None` is the bare folder the "new folder" tile shows.
    fn file_icon(path: Option<&Path>, is_dir: bool, tags: &[String]) -> AnyElement {
        crate::file_icons::icon(path, is_dir, tags, DESKTOP_ICON_SIZE, 0.)
    }
}

impl Drop for DesktopView {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
    }
}
impl Focusable for DesktopView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl DesktopView {
    #[allow(dead_code)]
    fn wallpaper_layer(&mut self, window: &mut Window, width: f32, height: f32) -> AnyElement {
        let mut progress = self
            .wallpaper_transition_started
            .map(|started| {
                let duration = self.wallpaper_transition_duration.as_secs_f32().max(0.001);
                (started.elapsed().as_secs_f32() / duration).clamp(0., 1.)
            })
            .unwrap_or(1.);
        if progress >= 1. {
            self.wallpaper_previous = None;
            self.wallpaper_transition_started = None;
            progress = 1.;
        } else {
            window.request_animation_frame();
        }
        let mut layer = div().absolute().size_full();
        if let Some(previous) = self.wallpaper_previous.clone() {
            layer = layer.child(
                img(previous)
                    .absolute()
                    .size_full()
                    .object_fit(ObjectFit::Cover),
            );
        }
        let Some(next) = self.wallpaper.clone() else {
            return layer.into_any_element();
        };
        let transition = if self.wallpaper_transition == WallpaperTransition::Random {
            match Arc::as_ptr(&next) as usize % 4 {
                0 => WallpaperTransition::Left,
                1 => WallpaperTransition::Right,
                2 => WallpaperTransition::Top,
                _ => WallpaperTransition::Fade,
            }
        } else {
            self.wallpaper_transition
        };
        let new = match transition {
            WallpaperTransition::None => img(next)
                .absolute()
                .size_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            WallpaperTransition::Fade | WallpaperTransition::Random => img(next)
                .absolute()
                .size_full()
                .object_fit(ObjectFit::Cover)
                .opacity(progress)
                .into_any_element(),
            WallpaperTransition::Grow => div()
                .absolute()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    img(next)
                        .w(px((width * progress.max(0.001)).max(1.)))
                        .h(px((height * progress.max(0.001)).max(1.)))
                        .object_fit(ObjectFit::Cover),
                )
                .into_any_element(),
            WallpaperTransition::Left | WallpaperTransition::Wipe => div()
                .absolute()
                .left(px(0.))
                .top(px(0.))
                .w(px((width * progress).max(1.)))
                .h(px(height))
                .overflow_hidden()
                .child(
                    img(next)
                        .absolute()
                        .left(px(0.))
                        .top(px(0.))
                        .w(px(width))
                        .h(px(height))
                        .object_fit(ObjectFit::Cover),
                )
                .into_any_element(),
            WallpaperTransition::Right => div()
                .absolute()
                .left(px(width * (1. - progress)))
                .top(px(0.))
                .w(px((width * progress).max(1.)))
                .h(px(height))
                .overflow_hidden()
                .child(
                    img(next)
                        .absolute()
                        .left(px(-width * (1. - progress)))
                        .top(px(0.))
                        .w(px(width))
                        .h(px(height))
                        .object_fit(ObjectFit::Cover),
                )
                .into_any_element(),
            WallpaperTransition::Top => div()
                .absolute()
                .left(px(0.))
                .top(px(0.))
                .w(px(width))
                .h(px((height * progress).max(1.)))
                .overflow_hidden()
                .child(
                    img(next)
                        .absolute()
                        .left(px(0.))
                        .top(px(0.))
                        .w(px(width))
                        .h(px(height))
                        .object_fit(ObjectFit::Cover),
                )
                .into_any_element(),
            WallpaperTransition::Bottom => div()
                .absolute()
                .left(px(0.))
                .top(px(height * (1. - progress)))
                .w(px(width))
                .h(px((height * progress).max(1.)))
                .overflow_hidden()
                .child(
                    img(next)
                        .absolute()
                        .left(px(0.))
                        .top(px(-height * (1. - progress)))
                        .w(px(width))
                        .h(px(height))
                        .object_fit(ObjectFit::Cover),
                )
                .into_any_element(),
        };
        layer.child(new).into_any_element()
    }
}

impl Render for DesktopView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !cx.has_active_drag() {
            self.drop_target = None;
            self.drop_cell = None;
        }
        let viewport = window.viewport_size();
        let width = f32::from(viewport.width);
        let height = f32::from(viewport.height);
        let [top, bottom, _, _] = self.reserved_edges;
        let mut root = div()
            .id("clarion-desktop")
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(if self.external_wallpaper {
                rgba(0x20263400)
            } else {
                rgb(0x202634)
            })
            .text_color(rgb(0xf1f5fa))
            .font_family("Noto Sans")
            .key_context("ClarionDesktop")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &OpenSelection, window, cx| this.activate(window, cx)))
            .on_action(
                cx.listener(|this, _: &RenameSelection, window, cx| this.begin_rename(window, cx)),
            )
            .on_action(cx.listener(|this, _: &TrashSelection, _, cx| this.trash(cx)))
            .on_action(cx.listener(|this, _: &SelectAllEntries, _, cx| this.select_all(cx)))
            .on_action(cx.listener(|this, _: &CopySelection, _, cx| this.copy_selection(false, cx)))
            .on_action(cx.listener(|this, _: &CutSelection, _, cx| this.copy_selection(true, cx)))
            .on_action(cx.listener(|this, _: &PasteSelection, _, cx| this.paste(cx)))
            .on_action(cx.listener(|this, _: &GetInfo, _, cx| this.inspect(false, cx)))
            .on_action(cx.listener(|this, _: &QuickLook, _, cx| this.inspect(true, cx)))
            .on_action(
                cx.listener(|this, _: &NewFolder, window, cx| this.begin_new_folder(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Cancel, window, cx| this.cancel(window, cx)))
            .on_action(cx.listener(|this, _: &SelectUp, window, cx| {
                this.step(SelectionDirection::Up, false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectDown, window, cx| {
                this.step(SelectionDirection::Down, false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectLeft, window, cx| {
                this.step(SelectionDirection::Left, false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectRight, window, cx| {
                this.step(SelectionDirection::Right, false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ExtendUp, window, cx| {
                this.step(SelectionDirection::Up, true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ExtendDown, window, cx| {
                this.step(SelectionDirection::Down, true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ExtendLeft, window, cx| {
                this.step(SelectionDirection::Left, true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ExtendRight, window, cx| {
                this.step(SelectionDirection::Right, true, window, cx)
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let grid = this.grid(window);
                    let additive = event.modifiers.platform
                        || event.modifiers.control
                        || event.modifiers.shift;
                    let base = if additive {
                        this.selected_many.clone()
                    } else {
                        BTreeSet::new()
                    };
                    let start = grid.local_position(event.position, this.scroll.offset());
                    this.selected = None;
                    this.selection_anchor = None;
                    this.selected_many = base.clone();
                    this.close_menu(cx);
                    this.rename = None;
                    this.new_entry = None;
                    this.marquee = grid.contains(start).then_some(MarqueeSelection {
                        start,
                        end: start,
                        base,
                    });
                    window.focus(&this.focus, cx);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    this.update_marquee(event.position, window, cx);
                } else if this.marquee.take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    this.update_marquee(event.position, window, cx);
                    if this.marquee.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.marquee.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_drag_move::<gpui::ExternalPaths>(cx.listener(
                |this, event: &gpui::DragMoveEvent<gpui::ExternalPaths>, window, cx| {
                    let paths = event.drag(cx).paths().to_vec();
                    let (target, cell) = this.drag_drop_plan(event.event.position, window, &paths);
                    if this.drop_target != target || this.drop_cell != cell {
                        this.drop_target = target;
                        this.drop_cell = cell;
                        cx.notify();
                    }
                },
            ))
            .on_drop::<gpui::ExternalPaths>(cx.listener(
                |this, paths: &gpui::ExternalPaths, window, cx| {
                    this.drop_paths(paths.paths(), None, window, cx);
                },
            ))
            // A drag that started on this window keeps its in-process
            // `DesktopDrag` value even when the compositor routes the drop
            // back here, so the same surface needs these handlers too.
            .on_drag_move::<DesktopDrag>(cx.listener(
                |this, event: &gpui::DragMoveEvent<DesktopDrag>, window, cx| {
                    let paths = this.drag_paths(&event.drag(cx).path);
                    let (target, cell) = this.drag_drop_plan(event.event.position, window, &paths);
                    if this.drop_target != target || this.drop_cell != cell {
                        this.drop_target = target;
                        this.drop_cell = cell;
                        cx.notify();
                    }
                },
            ))
            .on_drop::<DesktopDrag>(cx.listener(|this, drag: &DesktopDrag, window, cx| {
                let paths = this.drag_paths(&drag.path);
                this.drop_paths(&paths, Some(&drag.path), window, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.selected = None;
                    this.selection_anchor = None;
                    this.selected_many.clear();
                    this.marquee = None;
                    this.rename = None;
                    this.new_entry = None;
                    window.focus(&this.focus, cx);
                    this.open_menu(event.position, window, cx);
                }),
            );
        if !self.external_wallpaper {
            root = root.child(
                div()
                    .absolute()
                    .top(px(-140.))
                    .right(px(-100.))
                    .size(px(width.min(900.)))
                    .rounded_full()
                    .bg(rgba(0x5d668328)),
            );
        }
        self.ensure_cells(window);
        let layout = self.grid(window);
        if self.labels.len() > MAX_ENTRIES * 2 {
            self.labels.clear();
        }
        let new_entry_cell = self.new_entry.map(|_| self.new_entry_cell(window));
        let drag_view = cx.entity();
        let mut content = div().relative().w_full().h(px(layout.content_height()));
        if let Some(marquee) = self.marquee.as_ref().filter(|marquee| marquee.visible()) {
            let bounds = marquee.bounds();
            content = content.child(
                div()
                    .absolute()
                    .left(bounds.left())
                    .top(bounds.top())
                    .w(bounds.size.width)
                    .h(bounds.size.height)
                    .border_1()
                    .border_color(rgba(0x92bfffcc))
                    .bg(rgba(0x3689e933)),
            );
        }
        if let Some((entry, cell)) = self.new_entry.zip(new_entry_cell) {
            let bounds = layout.tile(cell);
            let icon = match entry {
                NewEntry::Folder => Self::file_icon(None, true, &[]),
                NewEntry::File(kind) => Self::file_icon(Some(&kind.preview_path()), false, &[]),
            };
            content = content.child(
                div()
                    .absolute()
                    .left(bounds.left())
                    .top(bounds.top())
                    .w(bounds.size.width)
                    .h(bounds.size.height)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(3.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(icon),
            );
        }
        if let Some(drop) = self.drop_cell {
            let cell = layout.cell(drop);
            content = content.child(
                div()
                    .absolute()
                    .left(cell.left() - px(2.))
                    .top(cell.top())
                    .w(px(3.))
                    .h(px(DESKTOP_CELL_HEIGHT - 4.))
                    .rounded(px(2.))
                    .bg(rgba(0x92bfffdd)),
            );
        }
        for (index, entry) in self.entries.iter().enumerate() {
            let path = entry.path.clone();
            let drag_path = path.clone();
            let click_path = path.clone();
            let context_path = path.clone();
            let drag_view = drag_view.clone();
            let selected = self.selected_many.contains(&path);
            let editing = self.rename.as_ref() == Some(&path);
            let bounds = layout.tile(self.cells[index]);
            let label_width = (f32::from(bounds.size.width).min(DESKTOP_LABEL_WIDTH) - 6.).max(1.);
            let label = self
                .labels
                .entry((entry.name.clone(), label_width.to_bits()))
                .or_insert_with(|| {
                    desktop_label(&entry.name, label_width, |text| {
                        label_width_fn(text, window)
                    })
                })
                .clone();
            let mut icon = div()
                .id(("desktop-file", index))
                .absolute()
                .left(bounds.left())
                .top(bounds.top())
                .w(bounds.size.width)
                .h(bounds.size.height)
                .flex()
                .flex_col()
                .items_center()
                .gap(px(3.))
                .child(
                    div()
                        .size(px(DESKTOP_ICON_SIZE))
                        .rounded(px(7.))
                        .bg(if self.drop_target.as_ref() == Some(&path) {
                            rgba(0x3d8bfd99)
                        } else if selected {
                            rgba(0x6387ad66)
                        } else {
                            rgba(0xffffff00)
                        })
                        .child(Self::file_icon(
                            Some(&entry.path),
                            entry.kind == EntryKind::Directory,
                            &entry.tags,
                        )),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        window.focus(&this.focus, cx);
                        this.close_menu(cx);
                        this.marquee = None;
                        if this.rename.as_ref() != Some(&path) {
                            this.rename = None;
                        }
                        this.new_entry = None;
                        if event.modifiers.platform || event.modifiers.control {
                            if !this.selected_many.remove(&path) {
                                this.selected_many.insert(path.clone());
                                this.selected = Some(path.clone());
                            } else if this.selected.as_ref() == Some(&path) {
                                this.selected = this
                                    .entries
                                    .iter()
                                    .rev()
                                    .find(|entry| this.selected_many.contains(&entry.path))
                                    .map(|entry| entry.path.clone());
                            }
                            this.selection_anchor = this.selected.clone();
                        } else if event.modifiers.shift {
                            this.select_range(index);
                        } else if this.selected_many.contains(&path) && this.selected_many.len() > 1
                        {
                            // Keep the group so dragging one selected tile
                            // carries the whole selection.
                            this.selected = Some(path.clone());
                            this.selection_anchor = Some(path.clone());
                        } else {
                            this.selected = Some(path.clone());
                            this.selection_anchor = Some(path.clone());
                            this.selected_many = [path.clone()].into();
                        }
                        if event.click_count >= 2
                            && this.rename.is_none()
                            && !event.modifiers.shift
                            && !event.modifiers.platform
                            && !event.modifiers.control
                        {
                            this.send(DesktopAction::Open(path.clone()), cx);
                        }
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        window.focus(&this.focus, cx);
                        this.rename = None;
                        this.new_entry = None;
                        this.marquee = None;
                        this.selected = Some(context_path.clone());
                        this.selection_anchor = Some(context_path.clone());
                        if !this.selected_many.contains(&context_path) {
                            this.selected_many = [context_path.clone()].into();
                        }
                        this.open_menu(event.position, window, cx);
                    }),
                );
            if !editing {
                icon = icon
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        let modifiers = event.modifiers();
                        if !modifiers.platform
                            && !modifiers.control
                            && !modifiers.shift
                            && this.selected_many.len() > 1
                            && this.selected_many.contains(&click_path)
                        {
                            // A plain click without dragging collapses a group
                            // selection to the clicked tile.
                            this.selected = Some(click_path.clone());
                            this.selection_anchor = Some(click_path.clone());
                            this.selected_many = [click_path.clone()].into();
                            cx.notify();
                        }
                    }))
                    .on_drag(
                        DesktopDrag { path: drag_path },
                        move |drag, _offset, window, cx| {
                            let (paths, icon_path, is_dir, tags, preview) =
                                drag_view.read_with(cx, |view, _| {
                                    let (icon_path, is_dir, tags) = view.drag_icon_info(&drag.path);
                                    (
                                        view.drag_paths(&drag.path),
                                        icon_path,
                                        is_dir,
                                        tags,
                                        view.preview,
                                    )
                                });
                            // The shell owns the gesture: the desktop is a
                            // fullscreen layer surface, so the platform never
                            // sees the pointer leave the window on its own.
                            let native = !preview
                                && window.start_external_drag(&gpui::ExternalDragPayload::Files(
                                    gpui::FileDragPaths::new(paths.into_iter().map(|path| {
                                        let is_dir = path.is_dir();
                                        (path, is_dir)
                                    })),
                                ));
                            cx.new(|_| DesktopDragPreview {
                                path: icon_path,
                                is_dir,
                                tags,
                                hidden: native,
                            })
                        },
                    );
            }
            if !editing {
                let mut caption = div()
                    .max_w_full()
                    .px(px(3.))
                    .rounded(px(3.))
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_center()
                    .line_height(px(16.))
                    .when(selected, |label| label.bg(rgb(0x176fd2)));
                for line in label {
                    caption = caption.child(
                        div()
                            .relative()
                            .h(px(16.))
                            .whitespace_nowrap()
                            .child(
                                div()
                                    .absolute()
                                    .top(px(1.))
                                    .left(px(0.))
                                    .right(px(0.))
                                    .text_color(rgba(0x000000bb))
                                    .child(line.clone()),
                            )
                            .child(div().relative().text_color(rgb(0xffffff)).child(line)),
                    );
                }
                icon = icon.child(caption);
            }
            content = content.child(icon);
        }
        let editor_target = if let Some(path) = self.rename.as_ref() {
            self.entries
                .iter()
                .position(|entry| &entry.path == path)
                .map(|index| self.cells[index])
        } else {
            new_entry_cell
        };
        if let Some(cell) = editor_target {
            let popup = editor_popup(
                layout.tile(cell),
                layout.width(),
                layout.content_height(),
            );
            let colors = MenuColors::new(self.appearance, self.accent);
            let surface = colors.surface();
            content = content.child(
                div()
                    .debug_selector(|| "desktop-editor-arrow".into())
                    .absolute()
                    .left(popup.arrow.left())
                    .top(popup.arrow.top())
                    .w(popup.arrow.size.width)
                    .h(popup.arrow.size.height)
                    .child(canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let width = f32::from(bounds.size.width);
                        let height = f32::from(bounds.size.height);
                        let mut triangle = PathBuilder::fill();
                        if popup.above {
                            triangle.move_to(bounds.origin);
                            triangle.line_to(bounds.origin + point(px(width), px(0.)));
                            triangle.line_to(
                                bounds.origin + point(px(width / 2.), px(height)),
                            );
                        } else {
                            triangle.move_to(bounds.origin + point(px(width / 2.), px(0.)));
                            triangle.line_to(bounds.origin + point(px(width), px(height)));
                            triangle.line_to(bounds.origin + point(px(0.), px(height)));
                        }
                        if let Ok(path) = triangle.build() {
                            window.paint_path(path, surface);
                        }
                    },
                )
                .size_full()),
            );
            content = content.child(
                div()
                    .debug_selector(|| "desktop-editor-card".into())
                    .absolute()
                    .left(popup.card.left())
                    .top(popup.card.top())
                    .w(popup.card.size.width)
                    .h(popup.card.size.height)
                    .rounded(px(DESKTOP_EDITOR_RADIUS))
                    .bg(colors.surface())
                    .shadow(vec![BoxShadow {
                        inset: false,
                        color: colors.shadow(),
                        offset: point(px(0.), px(6.)),
                        blur_radius: px(20.),
                        spread_radius: px(0.),
                    }])
                    .px(px(10.))
                    .py(px(8.))
                    .flex()
                    .items_center()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(self.edit_field(self.input.read(cx).focused(window))),
            );
        }
        root = root.child(
            div()
                .id("desktop-grid")
                .absolute()
                .left(layout.origin().x)
                .top(layout.origin().y)
                .w(px(layout.width()))
                .h(px(layout.height()))
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(content),
        );
        if self.preview {
            root = root.child(
                div()
                    .absolute()
                    .bottom(px(12.))
                    .left(px(20.))
                    .text_xs()
                    .text_color(rgb(0xafbacb))
                    .child(format!(
                        "Clarion 桌面预览 · {} · 不读取或修改用户目录",
                        self.output
                    )),
            );
        }
        let colors = MenuColors::new(self.appearance, self.accent);
        if let Some(inspector) = &self.inspector {
            let panel_width = (width - 64.).clamp(220., 760.);
            let panel_height = (height - top - bottom - 32.).clamp(180., 640.);
            let mut content = div()
                .id("desktop-inspector-content")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_3()
                .p_5();
            for (label, value) in &inspector.rows {
                content = content.child(
                    div()
                        .flex()
                        .gap_4()
                        .text_sm()
                        .child(
                            div()
                                .w(px(82.))
                                .flex_none()
                                .text_color(rgb(0xaab6c7))
                                .child(label.clone()),
                        )
                        .child(div().flex_1().min_w_0().child(value.clone())),
                );
            }
            root = root.child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x00000032))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.inspector = None;
                            this.inspection_generation = this.inspection_generation.wrapping_add(1);
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .id("desktop-inspector")
                            .w(px(panel_width))
                            .max_h(px(panel_height))
                            .rounded(px(16.))
                            .overflow_hidden()
                            .bg(colors.surface())
                            .text_color(colors.text())
                            .border_1()
                            .border_color(colors.line())
                            .shadow(vec![BoxShadow {
                                inset: false,
                                color: colors.shadow(),
                                offset: point(px(0.), px(8.)),
                                blur_radius: px(24.),
                                spread_radius: px(0.),
                            }])
                            .flex()
                            .flex_col()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .px_4()
                                    .py_3()
                                    .border_b_1()
                                    .border_color(colors.line())
                                    .child(
                                        div()
                                            .id("desktop-inspector-close")
                                            .size(px(crate::view::POPUP_CLOSE_SIZE))
                                            .rounded_full()
                                            .bg(rgb(0xff5f57))
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.inspector = None;
                                                this.inspection_generation =
                                                    this.inspection_generation.wrapping_add(1);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .text_sm()
                                            .overflow_hidden()
                                            .child(inspector.title.clone()),
                                    ),
                            )
                            .child(content),
                    ),
            );
        }
        root
    }
}

fn available_folder_name(entries: &[DesktopEntry]) -> String {
    for index in 1..=MAX_ENTRIES + 1 {
        let name = if index == 1 {
            "未命名文件夹".into()
        } else {
            format!("未命名文件夹 {index}")
        };
        if !entries.iter().any(|entry| entry.name == name) {
            return name;
        }
    }
    unreachable!("the bounded entry list always leaves a candidate")
}

fn create_folder(directory: &Path, name: &str) -> Result<PathBuf> {
    validate_name(name)?;
    let path = directory.join(name);
    fs::create_dir(&path).context("创建文件夹失败，现有同名项目不会被覆盖")?;
    Ok(path)
}

/// Create one of the context menu's text formats. The extension comes from the
/// chosen kind, existing files are never overwritten (a ` (2)` suffix is used
/// instead), and scripts are made executable.
fn create_file(directory: &Path, name: &str, kind: NewFileKind) -> Result<PathBuf> {
    let stem = kind.stem(name);
    validate_name(&stem)?;
    let mode = if kind.executable() { 0o755 } else { 0o644 };
    for index in 1..=MAX_ENTRIES {
        let file_name = if index == 1 {
            kind.file_name(&stem)
        } else {
            kind.numbered_file_name(&stem, index)
        };
        let path = directory.join(file_name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&path)
        {
            Ok(mut file) => {
                file.write_all(kind.template(&stem).as_bytes())
                    .context("写入新文件失败")?;
                file.set_permissions(fs::Permissions::from_mode(mode))?;
                file.sync_all()?;
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error).context("创建文件失败"),
        }
    }
    anyhow::bail!("同名文件过多")
}

fn trash_entries(
    _directory: &Path,
    paths: &[PathBuf],
    environment: &HashMap<String, String>,
) -> Result<()> {
    anyhow::ensure!(
        !paths.is_empty() && paths.len() <= MAX_ENTRIES,
        "选择的项目数量无效"
    );
    // Validate the complete batch before handing literal paths to GIO. A single
    // bounded process avoids one service startup and timeout per selected file.
    for path in paths {
        anyhow::ensure!(
            path.is_absolute() && !path.as_os_str().as_bytes().contains(&0),
            "无效的项目路径"
        );
    }
    let mut child = Command::new("gio")
        .arg("trash")
        .arg("--")
        .args(paths)
        .env_clear()
        .envs(environment)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("无法启动废纸篓服务")?;
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        match child.try_wait()? {
            Some(status) => {
                anyhow::ensure!(
                    status.success(),
                    "部分项目可能已移到废纸篓，请刷新桌面检查；未使用直接删除"
                );
                return Ok(());
            }
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("废纸篓操作超时，请刷新检查项目是否已移走")
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

fn display_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} 字节")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB（{bytes} 字节）", bytes as f64 / 1024.)
    } else {
        format!("{:.1} MB（{bytes} 字节）", bytes as f64 / (1024. * 1024.))
    }
}

fn inspect_paths(directory: &Path, paths: &[PathBuf]) -> Result<Inspector> {
    anyhow::ensure!(
        !paths.is_empty() && paths.len() <= MAX_ENTRIES,
        "请选择桌面项目"
    );
    for path in paths {
        anyhow::ensure!(
            path.is_absolute() && !path.as_os_str().as_bytes().contains(&0),
            "无效的项目路径"
        );
    }
    let mut inspector = Inspector {
        title: "显示简介".into(),
        rows: Vec::new(),
        path: (paths.len() == 1).then(|| paths[0].clone()),
    };
    if paths.len() > 1 {
        let mut bytes = 0u64;
        let mut files = 0;
        let mut directories = 0;
        let mut links = 0;
        for path in paths {
            let metadata = fs::symlink_metadata(path)?;
            if metadata.is_symlink() {
                links += 1;
            } else if metadata.is_dir() {
                directories += 1;
            } else if metadata.is_file() {
                files += 1;
                bytes = bytes.saturating_add(metadata.len());
            }
        }
        inspector.title = format!("{} 个项目", paths.len());
        inspector.rows = vec![
            (
                "包含".into(),
                format!("{files} 个文件、{directories} 个文件夹、{links} 个符号链接"),
            ),
            ("文件大小".into(), display_size(bytes)),
            (
                "统计范围".into(),
                "仅统计选中文件，不递归读取文件夹内容".into(),
            ),
            ("位置".into(), directory.display().to_string()),
        ];
        return Ok(inspector);
    }
    let path = &paths[0];
    let metadata = fs::symlink_metadata(path)?;
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let kind = if metadata.is_symlink() {
        "符号链接"
    } else if metadata.is_dir() {
        "文件夹"
    } else if metadata.is_file() {
        "文件"
    } else {
        "特殊文件"
    };
    inspector.title = name;
    inspector.rows = vec![
        ("种类".into(), kind.into()),
        ("位置".into(), path.display().to_string()),
    ];
    if metadata.is_file() {
        inspector
            .rows
            .push(("大小".into(), display_size(metadata.len())));
    }
    if let Ok(modified) = metadata.modified() {
        let modified: chrono::DateTime<chrono::Local> = modified.into();
        inspector.rows.push((
            "修改时间".into(),
            modified.format("%Y年%m月%d日 %H:%M:%S").to_string(),
        ));
    }
    inspector.rows.push((
        "权限".into(),
        format!(
            "{:03o}{}",
            metadata.permissions().mode() & 0o777,
            if metadata.permissions().readonly() {
                "（只读）"
            } else {
                ""
            }
        ),
    ));
    if metadata.is_symlink() {
        inspector.rows.push((
            "链接目标".into(),
            fs::read_link(path)?.display().to_string(),
        ));
    }
    Ok(inspector)
}

fn read_regular(path: &Path, limit: u64) -> Result<Vec<u8>> {
    read_regular_with_flags(path, limit, 0)
}

fn read_regular_with_flags(path: &Path, limit: u64, flags: i32) -> Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | flags)
        .open(path)?;
    let metadata = file.metadata()?;
    anyhow::ensure!(
        metadata.is_file() && metadata.len() <= limit,
        "文件太大或不是普通文件"
    );
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() as u64 <= limit, "文件过大");
    Ok(bytes)
}

fn desktop_directory(environment: &HashMap<String, String>) -> Result<PathBuf> {
    let home = environment
        .get("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .context("缺少用户主目录")?;
    if let Some(path) = environment
        .get("XDG_DESKTOP_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return Ok(path);
    }
    Ok(clarion_xdg::UserDirs::load(environment)
        .and_then(|dirs| dirs.get("XDG_DESKTOP_DIR").map(Path::to_path_buf))
        .unwrap_or_else(|| home.join("Desktop")))
}

fn scan(directory: &Path) -> Result<Vec<DesktopEntry>> {
    let mut entries = Vec::new();
    let directory = match fs::read_dir(directory) {
        Ok(directory) => directory,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(entries),
        Err(error) => return Err(error.into()),
    };
    for entry in directory.take(MAX_VISITED).flatten() {
        if entries.len() >= MAX_ENTRIES {
            break;
        }
        let path = entry.path();
        let Some(raw_name) = path.file_name() else {
            continue;
        };
        if raw_name.as_bytes().starts_with(b".") {
            continue;
        }
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        let extension = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let kind = if metadata.is_dir() {
            EntryKind::Directory
        } else if matches!(extension.as_str(), "png" | "jpg" | "jpeg") {
            EntryKind::Image
        } else if extension == "desktop" {
            EntryKind::Application
        } else {
            EntryKind::File
        };
        entries.push(DesktopEntry {
            path: path.clone(),
            name: raw_name.to_string_lossy().into_owned(),
            kind,
            tags: crate::file_icons::tags(&path),
            modified: metadata.modified().ok(),
        });
    }
    entries.sort_by_key(|entry| {
        (
            entry.kind != EntryKind::Directory,
            entry.name.to_lowercase(),
            entry.path.clone(),
        )
    });
    Ok(entries)
}

fn validate_name(name: &str) -> Result<()> {
    anyhow::ensure!(
        !name.trim().is_empty()
            && !matches!(name, "." | "..")
            && !name.contains(['/', '\0'])
            && name.len() <= 255,
        "文件名不能为空，不能包含 /，且不能超过255字节"
    );
    Ok(())
}

fn validate_source(directory: &Path, path: &Path) -> Result<()> {
    anyhow::ensure!(
        path.parent() == Some(directory) && path.file_name().is_some(),
        "只能操作桌面文件夹中的项目"
    );
    fs::symlink_metadata(path).context("项目已被移动或删除")?;
    Ok(())
}

fn rename_entry(directory: &Path, path: &Path, name: &str) -> Result<()> {
    validate_source(directory, path)?;
    validate_name(name)?;
    let destination = directory.join(name);
    if destination == path {
        return Ok(());
    }
    let from = CString::new(path.as_os_str().as_bytes())?;
    let to = CString::new(destination.as_os_str().as_bytes())?;
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result != 0 {
        return Err(std::io::Error::last_os_error()).context("重命名失败，现有同名文件不会被覆盖");
    };
    Ok(())
}

fn desktop_order_path(environment: &HashMap<String, String>) -> Result<PathBuf> {
    Ok(crate::preferences::config_directory(environment)?.join(DESKTOP_ORDER_FILE))
}

fn desktop_order_key(directory: &Path) -> String {
    directory.to_string_lossy().into_owned()
}

/// Load the saved icon order for one desktop directory. Missing or damaged
/// files simply mean "use the default sort".
fn load_desktop_positions(environment: &HashMap<String, String>, directory: &Path) -> DesktopPositions {
    let Ok(file) = desktop_order_path(environment) else {
        return DesktopPositions::default();
    };
    let Ok(bytes) = read_regular(&file, CONFIG_LIMIT) else {
        return DesktopPositions::default();
    };
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return DesktopPositions::default();
    };
    let Some(value) = json.get("directories")
        .and_then(|directories| directories.get(desktop_order_key(directory)))
    else { return DesktopPositions::default() };
    if let Some(entries) = value.as_array() {
        return DesktopPositions { legacy_order: entries.iter().filter_map(|entry| entry.as_str().map(str::to_owned)).collect(), ..Default::default() };
    }
    let placements = value.as_object().map(|object| object.iter().filter_map(|(name, value)| {
        let pair = value.as_array()?;
        Some((name.clone(), Cell { column: pair.first()?.as_u64()? as usize, row: pair.get(1)?.as_u64()? as usize }))
    }).collect()).unwrap_or_default();
    DesktopPositions { placements, ..Default::default() }
}

fn save_desktop_positions(
    environment: &HashMap<String, String>,
    directory: &Path,
    placements: &[(String, Cell)],
) -> Result<()> {
    let config = crate::preferences::config_directory(environment)?;
    let file = config.join(DESKTOP_ORDER_FILE);
    let mut json = match read_regular(&file, CONFIG_LIMIT) {
        Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .filter(serde_json::Value::is_object)
            .unwrap_or_else(|| serde_json::json!({})),
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            serde_json::json!({})
        }
        Err(error) => return Err(error),
    };
    let object = json.as_object_mut().context("桌面位置配置格式无效")?;
    object.insert("version".into(), 2.into());
    let directories = object
        .entry("directories")
        .or_insert_with(|| serde_json::json!({}));
    if !directories.is_object() {
        *directories = serde_json::json!({});
    }
    let directories = directories
        .as_object_mut()
        .context("桌面位置目录格式无效")?;
    let key = desktop_order_key(directory);
    if placements.is_empty() {
        directories.remove(&key);
    } else {
        let entries = placements.iter().map(|(name, cell)| (name.clone(), serde_json::json!([cell.column, cell.row]))).collect();
        directories.insert(key, serde_json::Value::Object(entries));
    }
    fs::create_dir_all(&config)?;
    let mut temp = tempfile::NamedTempFile::new_in(&config)?;
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    serde_json::to_writer(&mut temp, &json)?;
    temp.write_all(b"\n")?;
    temp.as_file().sync_all()?;
    temp.persist(file)?;
    File::open(&config)?.sync_all()?;
    Ok(())
}


fn path_is_taken(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(_) => true,
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

fn unique_destination(target: &Path, name: &std::ffi::OsStr) -> Result<PathBuf> {
    let candidate = target.join(name);
    if !path_is_taken(&candidate) {
        return Ok(candidate);
    }
    let path = Path::new(name);
    let stem = path.file_stem().unwrap_or(name);
    let extension = path.extension();
    for index in 2..1000 {
        let mut unique = OsString::from(stem);
        unique.push(format!(" ({index})"));
        if let Some(extension) = extension {
            unique.push(".");
            unique.push(extension);
        }
        let candidate = target.join(&unique);
        if !path_is_taken(&candidate) {
            return Ok(candidate);
        }
    }
    anyhow::bail!("目标文件夹中同名项目过多")
}

/// Move desktop items into a folder. Used when a desktop drag lands on a
/// folder tile; the source must stay inside the desktop directory.
fn move_into(directory: &Path, paths: &[PathBuf], target: &Path) -> Result<()> {
    for path in paths {
        validate_source(directory, path)?;
    }
    move_any(paths, target)
}

/// The desktop grid restricts sources to its own directory, but the Dock's
/// folder menu can cut items from anywhere the user pinned.
fn move_any(paths: &[PathBuf], target: &Path) -> Result<()> {
    anyhow::ensure!(target.is_dir(), "目标不是文件夹");
    let target_canonical = target.canonicalize().context("无法定位目标文件夹")?;
    for path in paths {
        let source_canonical = path.canonicalize().context("无法定位要移动的项目")?;
        anyhow::ensure!(
            !target_canonical.starts_with(&source_canonical),
            "不能把文件夹移动到它自己里面"
        );
        let name = path.file_name().context("路径缺少文件名")?;
        let destination = unique_destination(target, name)?;
        fs::rename(path, &destination)
            .with_context(|| format!("无法移动到 {}", target.display()))?;
    }
    Ok(())
}

/// Copy dropped items into a folder or the desktop. Used for drops that come
/// from another application.
fn copy_into(paths: &[PathBuf], target: &Path) -> Result<()> {
    anyhow::ensure!(target.is_dir(), "目标不是文件夹");
    let target_canonical = target.canonicalize().context("无法定位目标文件夹")?;
    for path in paths {
        let name = path.file_name().context("路径缺少文件名")?;
        let source_canonical = path.canonicalize().context("无法定位要复制的项目")?;
        anyhow::ensure!(
            !target_canonical.starts_with(&source_canonical),
            "不能把文件夹复制到它自己里面"
        );
        let destination = unique_destination(target, name)?;
        copy_recursive(path, &destination)
            .with_context(|| format!("无法复制到 {}", target.display()))?;
    }
    Ok(())
}

fn copy_recursive(source: &Path, destination: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(source)?;
    if metadata.file_type().is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(source)?, destination)?;
    } else if metadata.is_dir() {
        fs::create_dir(destination)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &destination.join(entry.file_name()))?;
        }
    } else {
        fs::copy(source, destination)?;
    }
    Ok(())
}

#[cfg(test)]
fn trash_entry(directory: &Path, path: &Path, environment: &HashMap<String, String>) -> Result<()> {
    trash_entries(directory, &[path.to_path_buf()], environment)
}

#[cfg(test)]
fn image_data(path: &Path) -> Result<Arc<Image>> {
    decode_image(path, MAX_IMAGE_BYTES, 3840, 2160, 0)
}

#[cfg(test)]
fn decode_image(
    path: &Path,
    byte_limit: u64,
    width: u32,
    height: u32,
    flags: i32,
) -> Result<Arc<Image>> {
    anyhow::ensure!(path.is_absolute(), "图像必须使用绝对路径");
    let bytes = read_regular_with_flags(path, byte_limit, flags)?;
    let mut reader = ImageReader::new(Cursor::new(&bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().context("无法读取壁纸图像")?;
    anyhow::ensure!(
        u64::from(image.width()) * u64::from(image.height()) <= 32 * 1024 * 1024,
        "壁纸像素尺寸过大"
    );
    let image = image.thumbnail(width, height);
    let mut output = Cursor::new(Vec::new());
    image.write_to(&mut output, image::ImageFormat::Png)?;
    Ok(Arc::new(Image::from_bytes(
        ImageFormat::PNG,
        output.into_inner(),
    )))
}

type WallpaperKey = (PathBuf, u64, Option<SystemTime>);
#[cfg(test)]
fn wallpaper(
    environment: &HashMap<String, String>,
    cache: &mut Option<(WallpaperKey, Arc<Image>)>,
) -> Result<(Option<WallpaperKey>, Option<Arc<Image>>)> {
    let Some(state) = clarion_preferences::wallpaper::read(environment)? else {
        return Ok((None, None));
    };
    let path = state.current.context("壁纸配置缺少路径")?;
    let metadata = fs::metadata(&path)?;
    let key = (path.clone(), metadata.len(), metadata.modified().ok());
    if let Some((old, image)) = cache {
        if old == &key {
            return Ok((Some(key), Some(image.clone())));
        }
    }
    let image = image_data(&path)?;
    *cache = Some((key.clone(), image.clone()));
    Ok((Some(key), Some(image)))
}

fn validate_wallpaper(path: &Path) -> Result<()> {
    anyhow::ensure!(path.is_absolute(), "图像必须使用绝对路径");
    let bytes = read_regular_with_flags(path, MAX_IMAGE_BYTES, 0)?;
    let reader = ImageReader::new(Cursor::new(&bytes)).with_guessed_format()?;
    let (width, height) = reader.into_dimensions()?;
    anyhow::ensure!(
        u64::from(width) * u64::from(height) <= 32 * 1024 * 1024,
        "壁纸像素尺寸过大"
    );
    Ok(())
}

fn save_wallpaper(environment: &HashMap<String, String>, path: &Path) -> Result<()> {
    validate_wallpaper(path)?;
    clarion_preferences::wallpaper::save(environment, path)
}

fn worker(
    environment: HashMap<String, String>,
    preview: bool,
    defer_scan: bool,
    incoming: mpsc::Receiver<Work>,
    updates: Sender<Update>,
    alive: Arc<AtomicBool>,
) {
    if preview {
        let snapshot = DesktopSnapshot {
            directory: None,
            entries: vec![
                DesktopEntry {
                    path: PathBuf::from("/clarion-preview/Documents"),
                    name: "文档".into(),
                    kind: EntryKind::Directory,
                    tags: Vec::new(),
                    modified: None,
                },
                DesktopEntry {
                    path: PathBuf::from("/clarion-preview/Welcome.txt"),
                    name: "欢迎使用 Clarion.txt".into(),
                    kind: EntryKind::File,
                    tags: Vec::new(),
                    modified: None,
                },
            ],
            wallpaper: None,
            positions: DesktopPositions::default(),
            error: None,
        };
        let _ = updates.try_send(Update::Snapshot(snapshot));
        while alive.load(Ordering::Relaxed) {
            if incoming.recv_timeout(Duration::from_millis(100)).is_err()
                && matches!(incoming.try_recv(), Err(mpsc::TryRecvError::Disconnected))
            {
                break;
            }
        }
        return;
    }
    let directory = match desktop_directory(&environment) {
        Ok(directory) => directory,
        Err(error) => {
            let _ = updates.try_send(Update::Error(error.to_string()));
            return;
        }
    };
    if updates
        .try_send(Update::Snapshot(DesktopSnapshot {
            directory: Some(directory.clone()),
            entries: Vec::new(),
            wallpaper: None,
            error: None,
            positions: DesktopPositions::default(),
        }))
        .is_err_and(|error| matches!(error, async_channel::TrySendError::Closed(_)))
    {
        return;
    }
    // Do not walk the desktop directory while the startup chrome animates.
    // The wallpaper frame and the Ready signal have already been sent, so the
    // compositor can show the background while this worker waits out the beat.
    if defer_scan {
        std::thread::sleep(crate::startup::STARTUP_SCAN_DELAY);
    }
    // The wallpaper-only snapshot is not a complete desktop yet; force the
    // regular scan path to publish entries as soon as it finishes.
    let mut previous: Option<(Vec<DesktopEntry>, Option<WallpaperKey>, Option<String>)> = None;
    let mut forced = true;
    while alive.load(Ordering::Relaxed) {
        let mut operation_error = None;
        if !forced {
            match incoming.recv_timeout(Duration::from_secs(3)) {
                Ok(work) => {
                    let result = match work {
                        Work::Refresh => Ok(()),
                        Work::Rename { path, name } => rename_entry(&directory, &path, &name),
                        Work::Trash(paths) => trash_entries(&directory, &paths, &environment),
                        Work::SetPlacements(placements) => {
                            save_desktop_positions(&environment, &directory, &placements)
                        }
                        Work::AutoArrange => save_desktop_positions(&environment, &directory, &[]),
                        Work::MoveInto { paths, target } => move_into(&directory, &paths, &target),
                        Work::MoveAny { paths, target } => move_any(&paths, &target),
                        Work::CopyInto { paths, target } => copy_into(&paths, &target),
                        Work::CreateFolder(name) => create_folder(&directory, &name).map(|path| {
                            let _ = updates.send_blocking(Update::Created(path));
                        }),
                        Work::CreateFile { name, kind } => {
                            create_file(&directory, &name, kind).map(|path| {
                                let _ = updates.send_blocking(Update::Created(path));
                            })
                        }
                        Work::Inspect { generation, paths } => {
                            let result = inspect_paths(&directory, &paths)
                                .map_err(|error| format!("{error:#}"));
                            let _ = updates.send_blocking(Update::Inspector { generation, result });
                            continue;
                        }
                        Work::Wallpaper(path) => save_wallpaper(&environment, &path),
                    };
                    if let Err(error) = result {
                        operation_error = Some(error.to_string())
                    }
                    forced = true;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        let (entries, scan_error) = match scan(&directory) {
            Ok(entries) => (entries, None),
            Err(error) => (vec![], Some(format!("无法读取桌面文件夹：{error}"))),
        };
        let positions = load_desktop_positions(&environment, &directory);
        let error = operation_error.or(scan_error);
        let signature = (entries.clone(), None, error.clone());
        if forced || previous.as_ref() != Some(&signature) {
            let snapshot = DesktopSnapshot {
                directory: Some(directory.clone()),
                entries,
                wallpaper: None,
                error,
                positions,
            };
            match updates.try_send(Update::Snapshot(snapshot)) {
                Ok(()) => previous = Some(signature),
                Err(async_channel::TrySendError::Closed(_)) => break,
                Err(_) => {}
            }
        }
        forced = false;
    }
}

#[cfg(test)]
mod tests {
    use ::core::prelude::v1::test;

    use super::*;
    use crate::desktop_layout::{cell_of_rank, rank};
    fn env(root: &Path) -> HashMap<String, String> {
        [
            ("HOME".into(), root.to_string_lossy().into_owned()),
            (
                "XDG_CONFIG_HOME".into(),
                root.join("config").to_string_lossy().into_owned(),
            ),
        ]
        .into()
    }

    #[test]
    fn custom_icon_positions_roundtrip_and_auto_arrange_clears_them() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        for name in ["a.txt", "b.txt"] {
            fs::write(directory.join(name), b"").unwrap();
        }
        fs::create_dir(directory.join("Folder")).unwrap();
        let environment = env(root.path());
        save_desktop_positions(&environment, &directory, &[("b.txt".into(), Cell { column: 2, row: 1 }), ("Folder".into(), Cell { column: 0, row: 3 })]).unwrap();
        let positions = load_desktop_positions(&environment, &directory);
        assert_eq!(positions.placements["b.txt"], Cell { column: 2, row: 1 });
        assert_eq!(positions.placements["Folder"], Cell { column: 0, row: 3 });

        // Auto-arrange is the same file with no entry for this directory.
        save_desktop_positions(&environment, &directory, &[]).unwrap();
        assert!(load_desktop_positions(&environment, &directory).placements.is_empty());
    }

    #[test]
    fn desktop_positions_loads_v1_array_and_v2_object() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop"); fs::create_dir(&directory).unwrap();
        let environment = env(root.path()); let config = root.path().join("config/clarion-shell"); fs::create_dir_all(&config).unwrap();
        fs::write(config.join(DESKTOP_ORDER_FILE), serde_json::json!({"version":1,"directories":{desktop_order_key(&directory):["b","a"]}}).to_string()).unwrap();
        assert_eq!(load_desktop_positions(&environment, &directory).legacy_order, vec!["b", "a"]);
        fs::write(config.join(DESKTOP_ORDER_FILE), serde_json::json!({"version":2,"directories":{desktop_order_key(&directory):{"a":[4,2]}}}).to_string()).unwrap();
        assert_eq!(load_desktop_positions(&environment, &directory).placements["a"], Cell { column: 4, row: 2 });
    }

    #[test]
    fn desktop_positions_preserves_unknown_keys_and_removes_empty_directory() {
        let root = tempfile::tempdir().unwrap(); let directory = root.path().join("Desktop"); fs::create_dir(&directory).unwrap();
        let environment = env(root.path()); let config = root.path().join("config/clarion-shell"); fs::create_dir_all(&config).unwrap();
        fs::write(config.join(DESKTOP_ORDER_FILE), r#"{"version":7,"future":{"ok":true},"directories":{"other":{"x":[1,1]}}}"#).unwrap();
        save_desktop_positions(&environment, &directory, &[("a".into(), Cell { column: 1, row: 2 })]).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&fs::read(config.join(DESKTOP_ORDER_FILE)).unwrap()).unwrap();
        assert_eq!(json["future"]["ok"], true); assert_eq!(json["version"], 2); assert!(json["directories"]["other"].is_object());
        save_desktop_positions(&environment, &directory, &[]).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&fs::read(config.join(DESKTOP_ORDER_FILE)).unwrap()).unwrap();
        assert!(json["directories"].get(desktop_order_key(&directory)).is_none());
    }

    #[test]
    fn moving_and_copying_into_folders_is_collision_safe() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        let folder = directory.join("Folder");
        fs::create_dir(&folder).unwrap();
        fs::write(directory.join("note.txt"), b"note").unwrap();

        move_into(&directory, &[directory.join("note.txt")], &folder).unwrap();
        assert!(folder.join("note.txt").exists());
        fs::write(directory.join("note.txt"), b"again").unwrap();
        move_into(&directory, &[directory.join("note.txt")], &folder).unwrap();
        assert!(folder.join("note (2).txt").exists());

        let outside = root.path().join("outside.txt");
        fs::write(&outside, b"outside").unwrap();
        copy_into(&[outside.clone()], &folder).unwrap();
        copy_into(&[outside], &folder).unwrap();
        assert!(folder.join("outside.txt").exists());
        assert!(folder.join("outside (2).txt").exists());

        assert!(move_into(&directory, &[folder.clone()], &folder).is_err());
        assert!(copy_into(&[folder.clone()], &folder).is_err());
    }

    #[test]
    fn the_name_editor_popup_flips_above_the_last_row_and_clamps_to_the_grid() {
        let grid = DesktopGeometry::new(size(px(900.), px(900.)), [0.; 4]);
        let tile = grid.tile(Cell { column: 0, row: 1 });
        let popup = editor_popup(tile, grid.width(), grid.content_height());
        assert!(!popup.above);
        assert!(popup.card.top() >= tile.bottom());
        assert_eq!(popup.arrow.bottom(), popup.card.top());
        assert!(popup.arrow.center().x > popup.card.left());
        assert!(popup.arrow.center().x < popup.card.right());

        let narrow = DesktopGeometry::new(size(px(400.), px(400.)), [0.; 4]);
        let last = narrow.tile(Cell {
            column: 0,
            row: narrow.rows() - 1,
        });
        let popup = editor_popup(last, narrow.width(), narrow.content_height());
        assert!(popup.above, "the last row puts the card above the tile");
        assert!(popup.card.bottom() <= last.top());
        assert_eq!(popup.arrow.top(), popup.card.bottom());
        assert!(
            popup.card.right() <= px(narrow.width()),
            "the card never spills out of the grid: {popup:?}"
        );
    }

    #[test]
    fn dropped_points_map_to_column_major_cells() {
        let grid = DesktopGeometry::new(size(px(480.), px(360.)), [0.; 4]);
        let top_right = point(px(grid.width() - 1.), px(0.));
        assert_eq!(grid.cell_at(top_right), Cell { column: 0, row: 0 });
        let second_row = point(px(grid.width() - 1.), px(DESKTOP_CELL_HEIGHT + 1.));
        assert_eq!(grid.cell_at(second_row), Cell { column: 0, row: 1 });
        let left = point(px(0.), px(0.));
        assert_eq!(grid.cell_at(left), Cell { column: 3, row: 0 });
    }

    #[gpui::test]
    fn dragging_a_selected_tile_carries_the_whole_selection(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        for name in ["first.txt", "second.txt", "third.txt"] {
            fs::write(directory.join(name), name).unwrap();
        }
        let (view, visual, _actions, _work) = desktop_fixture(cx, &directory);
        let first = directory.join("first.txt");
        let second = directory.join("second.txt");
        let third = directory.join("third.txt");
        view.update(visual, |view, _| {
            view.selected_many = [first.clone(), second.clone()].into();
            assert_eq!(
                view.drag_paths(&first),
                vec![first.clone(), second.clone()],
                "a selected tile drags the group in display order"
            );
            assert_eq!(
                view.drag_paths(&third),
                vec![third.clone()],
                "an unselected tile drags only itself"
            );
        });
    }

    #[gpui::test]
    fn an_external_drop_copies_into_the_desktop(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("first.txt"), b"first").unwrap();
        let dropped = root.path().join("dropped.txt");
        fs::write(&dropped, b"outside").unwrap();
        let (view, visual, _actions, work) = desktop_fixture(cx, &directory);
        let empty = visual.update(|window, cx| {
            let grid = view.read(cx).grid(window);
            grid.origin() + point(px(2.), px(grid.content_height() - 8.))
        });
        visual.simulate_event(gpui::FileDropEvent::Entered {
            position: empty,
            paths: gpui::ExternalPaths::new([dropped.clone()]),
        });
        visual.run_until_parked();
        visual.simulate_event(gpui::FileDropEvent::Submit { position: empty });
        visual.run_until_parked();
        assert!(matches!(
            work.try_recv(),
            Ok(Work::CopyInto { paths, target })
                if paths == vec![dropped] && target == directory
        ));
    }

    #[gpui::test]
    fn an_internal_drop_on_a_folder_moves_the_file(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        let folder = directory.join("Folder");
        fs::create_dir(&folder).unwrap();
        let file = directory.join("note.txt");
        fs::write(&file, b"note").unwrap();
        let (view, visual, _actions, work) = desktop_fixture(cx, &directory);
        let index = view.read_with(visual, |view, _| {
            view.entries
                .iter()
                .position(|entry| entry.path == folder)
                .unwrap()
        });
        let position = tile_center(&view, visual, index);
        visual.simulate_event(gpui::FileDropEvent::Entered {
            position,
            paths: gpui::ExternalPaths::new([file.clone()]),
        });
        visual.run_until_parked();
        visual.simulate_event(gpui::FileDropEvent::Submit { position });
        visual.run_until_parked();
        assert!(matches!(
            work.try_recv(),
            Ok(Work::MoveInto { paths, target })
                if paths == vec![file] && target == folder
        ));
    }

    #[gpui::test]
    fn an_internal_drop_reorders_the_desktop(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        for name in ["first.txt", "second.txt"] {
            fs::write(directory.join(name), name).unwrap();
        }
        let second = directory.join("second.txt");
        let (view, visual, _actions, work) = desktop_fixture(cx, &directory);
        let first_cell = tile_center(&view, visual, 0);
        visual.simulate_event(gpui::FileDropEvent::Entered {
            position: first_cell,
            paths: gpui::ExternalPaths::new([second]),
        });
        visual.run_until_parked();
        visual.simulate_event(gpui::FileDropEvent::Submit {
            position: first_cell,
        });
        visual.run_until_parked();
        let Ok(Work::SetPlacements(placements)) = work.try_recv() else {
            panic!("dropping an icon on an occupied cell persists the new layout");
        };
        let cells: HashMap<&str, Cell> = placements
            .iter()
            .map(|(name, cell)| (name.as_str(), *cell))
            .collect();
        assert_eq!(cells["second.txt"], Cell { column: 0, row: 0 });
        assert_eq!(cells["first.txt"], Cell { column: 0, row: 1 });
        view.read_with(visual, |view, _| {
            assert_eq!(view.entries[0].name, "first.txt", "entries keep the default order");
            assert_eq!(view.cells[1], Cell { column: 0, row: 0 });
        });
    }

    #[gpui::test]
    fn saved_cells_keep_gaps_and_new_files_append_after_the_last_icon(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            fs::write(directory.join(name), name).unwrap();
        }
        let (view, visual, _actions, _work) = desktop_fixture(cx, &directory);
        view.update(visual, |view, _| {
            view.positions = DesktopPositions {
                placements: HashMap::from([
                    ("a.txt".into(), Cell { column: 1, row: 0 }),
                    ("c.txt".into(), Cell { column: 0, row: 2 }),
                ]),
                legacy_order: Vec::new(),
            };
            view.cells_key = None;
        });
        let (cells, rows) = visual.update(|window, cx| {
            view.update(cx, |view, _| view.ensure_cells(window));
            view.read_with(cx, |view, _| {
                (view.cells.clone(), view.grid(window).rows())
            })
        });
        assert_eq!(cells[0], Cell { column: 1, row: 0 }, "saved cells are kept");
        assert_eq!(cells[2], Cell { column: 0, row: 2 }, "gaps are allowed");
        let last = rank(cells[0], rows).max(rank(cells[2], rows));
        assert!(
            rank(cells[1], rows) > last,
            "an unsaved file appends after the last positioned icon, not into a gap"
        );
        assert_ne!(cells[1], Cell { column: 0, row: 0 });
    }

    #[gpui::test]
    fn a_v1_order_compacts_into_cells(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            fs::write(directory.join(name), name).unwrap();
        }
        let (view, visual, _actions, _work) = desktop_fixture(cx, &directory);
        view.update(visual, |view, _| {
            view.positions = DesktopPositions {
                placements: HashMap::new(),
                legacy_order: vec!["c.txt".into(), "a.txt".into(), "b.txt".into()],
            };
            view.cells_key = None;
        });
        let (cells, rows) = visual.update(|window, cx| {
            view.update(cx, |view, _| view.ensure_cells(window));
            view.read_with(cx, |view, _| (view.cells.clone(), view.grid(window).rows()))
        });
        assert_eq!(cells[2], cell_of_rank(0, rows), "the v1 order is compacted");
        assert_eq!(cells[0], cell_of_rank(1, rows));
        assert_eq!(cells[1], cell_of_rank(2, rows));
    }

    #[gpui::test]
    fn dragging_onto_a_free_cell_snaps_the_icon_there(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            fs::write(directory.join(name), name).unwrap();
        }
        let third = directory.join("c.txt");
        let (view, visual, _actions, work) = desktop_fixture(cx, &directory);
        let free = visual.update(|window, cx| {
            view.update(cx, |view, _| view.ensure_cells(window));
            let grid = view.read(cx).grid(window);
            grid.origin() + grid.tile(Cell { column: 1, row: 0 }).center()
        });
        visual.simulate_event(gpui::FileDropEvent::Entered {
            position: free,
            paths: gpui::ExternalPaths::new([third]),
        });
        visual.run_until_parked();
        visual.simulate_event(gpui::FileDropEvent::Submit { position: free });
        visual.run_until_parked();
        let Ok(Work::SetPlacements(placements)) = work.try_recv() else {
            panic!("dropping on a free cell persists the new layout");
        };
        let cells: HashMap<&str, Cell> = placements
            .iter()
            .map(|(name, cell)| (name.as_str(), *cell))
            .collect();
        assert_eq!(cells["c.txt"], Cell { column: 1, row: 0 });
        assert_eq!(cells["a.txt"], Cell { column: 0, row: 0 });
        assert_eq!(cells["b.txt"], Cell { column: 0, row: 1 });
    }

    #[gpui::test]
    fn dragging_a_selection_keeps_the_groups_relative_cells(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
            fs::write(directory.join(name), name).unwrap();
        }
        let paths: Vec<PathBuf> = ["a.txt", "b.txt"]
            .iter()
            .map(|name| directory.join(name))
            .collect();
        let (view, visual, _actions, work) = desktop_fixture(cx, &directory);
        let before = visual.update(|window, cx| {
            view.update(cx, |view, _| view.ensure_cells(window));
            view.read_with(cx, |view, _| view.cells.clone())
        });
        visual.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.selected_many = paths.iter().cloned().collect();
                view.place_drop(&paths, None, Cell { column: 1, row: 1 }, window, cx);
            });
        });
        let Ok(Work::SetPlacements(placements)) = work.try_recv() else {
            panic!("moving a group persists the new layout");
        };
        let cells: HashMap<&str, Cell> = placements
            .iter()
            .map(|(name, cell)| (name.as_str(), *cell))
            .collect();
        assert_eq!(cells["a.txt"], Cell { column: 1, row: 1 });
        assert_eq!(cells["b.txt"], Cell { column: 1, row: 2 }, "offsets are kept");
        assert_eq!(cells["c.txt"], before[2], "others stay put");
        assert_eq!(cells["d.txt"], before[3]);
    }

    #[gpui::test]
    fn auto_arrange_clears_the_saved_cells(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("a.txt"), b"a").unwrap();
        let (view, visual, _actions, work) = desktop_fixture(cx, &directory);
        view.update(visual, |view, cx| {
            view.positions = DesktopPositions {
                placements: HashMap::from([("a.txt".into(), Cell { column: 2, row: 1 })]),
                legacy_order: Vec::new(),
            };
            view.auto_arrange(cx);
        });
        assert!(matches!(work.try_recv(), Ok(Work::AutoArrange)));
        view.read_with(visual, |view, _| {
            assert!(view.positions.placements.is_empty());
        });
    }

    #[gpui::test]
    fn arrow_navigation_skips_empty_cells(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        for name in ["a.txt", "b.txt"] {
            fs::write(directory.join(name), name).unwrap();
        }
        let (view, visual, _actions, _work) = desktop_fixture(cx, &directory);
        view.update(visual, |view, _| {
            view.positions = DesktopPositions {
                placements: HashMap::from([
                    ("a.txt".into(), Cell { column: 0, row: 0 }),
                    ("b.txt".into(), Cell { column: 2, row: 1 }),
                ]),
                legacy_order: Vec::new(),
            };
            view.cells_key = None;
            view.selected = Some(directory.join("a.txt"));
            view.selection_anchor = view.selected.clone();
        });
        visual.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.step(SelectionDirection::Left, false, window, cx)
            });
        });
        view.read_with(visual, |view, _| {
            assert_eq!(view.selected, Some(directory.join("b.txt")));
        });
    }

    #[gpui::test]
    fn the_new_markdown_command_creates_the_file_through_the_inline_field(
        cx: &mut TestAppContext,
    ) {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("未命名.md"), b"x").unwrap();
        let (view, visual, _actions, work) = desktop_fixture(cx, &directory);
        visual.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.begin_new_file(NewFileKind::Markdown, window, cx)
            });
        });
        view.read_with(visual, |view, _| {
            assert_eq!(
                view.new_entry,
                Some(NewEntry::File(NewFileKind::Markdown))
            );
            assert_eq!(
                view.rename_name, "未命名 2",
                "the default stem skips names already on the desktop"
            );
        });

        // Only the stem is editable; a typed extension must not be duplicated.
        view.update(visual, |view, cx| {
            view.input
                .update(cx, |input, cx| input.set_text("笔记.md", true, cx));
        });
        visual.run_until_parked();
        visual.update(|window, cx| {
            view.update(cx, |view, cx| view.activate(window, cx));
        });
        assert!(matches!(
            work.try_recv(),
            Ok(Work::CreateFile { name, kind })
                if name == "笔记.md" && kind == NewFileKind::Markdown
        ));
        assert!(view.read_with(visual, |view, _| view.new_entry.is_none()));

        // Escape leaves no pending creation behind.
        visual.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.begin_new_file(NewFileKind::Python, window, cx)
            });
        });
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        assert!(view.read_with(visual, |view, _| view.new_entry.is_none()));
    }

    #[gpui::test]
    fn the_new_file_popup_takes_focus_after_the_menu_closes(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("a.txt"), b"a").unwrap();
        let (view, visual, _actions, _work) = desktop_fixture(cx, &directory);
        let position = visual.update(|window, cx| {
            let grid = view.read(cx).grid(window);
            grid.origin() + point(px(12.), px(12.))
        });
        visual.simulate_mouse_down(position, MouseButton::Right, Modifiers::default());
        visual.run_until_parked();
        let handle = view
            .read_with(visual, |view, _| view.menu_window)
            .expect("the desktop records its menu surface");
        let mut menu = VisualTestContext::from_window(*handle, &visual.cx);
        menu.run_until_parked();
        let parent = menu
            .debug_bounds("desktop-new")
            .expect("the new-item row is painted");
        menu.simulate_mouse_move(parent.center(), None, Modifiers::default());
        menu.run_until_parked();
        let markdown = menu
            .debug_bounds("desktop-new-markdown")
            .expect("the markdown row is in the flyout");
        menu.simulate_click(markdown.center(), Modifiers::default());
        visual.run_until_parked();

        // The click ran with the menu window; the desktop must own the
        // keyboard again and the name field must be the focused element.
        let input = view.read_with(visual, |view, cx| view.input.focus_handle(cx));
        let focused = visual.update(|window, cx| window.focused(cx));
        assert_eq!(
            focused,
            Some(input),
            "opening the editor from the menu focuses its input in the desktop window"
        );
        visual.simulate_input("报告");
        visual.run_until_parked();
        view.read_with(visual, |view, _| {
            assert_eq!(view.rename_name, "报告", "typing lands in the field at once");
            assert_eq!(
                view.new_entry,
                Some(NewEntry::File(NewFileKind::Markdown))
            );
        });

        let tile = visual.update(|window, cx| {
            let cell = view.update(cx, |view, _| {
                view.ensure_cells(window);
                view.new_entry_cell(window)
            });
            let grid = view.read(cx).grid(window);
            let bounds = grid.tile(cell);
            Bounds::new(grid.origin() + bounds.origin, bounds.size)
        });
        let card = visual
            .debug_bounds("desktop-editor-card")
            .expect("the floating editor is painted");
        assert!(
            card.top() >= tile.bottom(),
            "the card sits below the tile it edits: {card:?} vs {tile:?}"
        );
        assert!(
            visual.debug_bounds("desktop-editor-arrow").is_some(),
            "the popup points at the tile"
        );
    }

    #[gpui::test]
    fn the_new_group_lists_every_text_format_and_starts_the_chosen_one(
        cx: &mut TestAppContext,
    ) {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        let (view, visual, _actions, _work) = desktop_fixture(cx, &directory);
        let position = visual.update(|window, cx| {
            let grid = view.read(cx).grid(window);
            grid.origin() + point(px(12.), px(12.))
        });
        visual.simulate_mouse_down(position, MouseButton::Right, Modifiers::default());
        visual.run_until_parked();
        let handle = view
            .read_with(visual, |view, _| view.menu_window)
            .expect("the desktop records its menu surface");
        let mut menu = VisualTestContext::from_window(*handle, &visual.cx);
        menu.run_until_parked();
        let card = menu
            .debug_bounds("desktop-context-menu")
            .expect("the context menu is painted");
        assert_eq!(
            f32::from(card.size.height),
            crate::desktop_menu::context_menu_height(false, false, false, false),
            "the card height matches every painted row and separator"
        );
        assert!(
            menu.debug_bounds("desktop-new").is_some(),
            "the primary card carries one new-item parent row"
        );
        assert!(
            menu.debug_bounds("desktop-context-submenu").is_none(),
            "the format list stays closed until the parent row is hovered"
        );
        let last = menu
            .debug_bounds("desktop-settings")
            .expect("the last row is inside the card");
        assert!(
            last.bottom() <= card.bottom(),
            "the card grows to fit the whole menu: {last:?} vs {card:?}"
        );

        let parent = menu
            .debug_bounds("desktop-new")
            .expect("the new-item row is painted");
        menu.simulate_mouse_move(parent.center(), None, Modifiers::default());
        menu.run_until_parked();
        let flyout = menu
            .debug_bounds("desktop-context-submenu")
            .expect("hovering the new row reveals the format list");
        assert_eq!(
            f32::from(flyout.size.height),
            crate::desktop_menu::new_item_menu_height(),
            "the flyout fits the folder row, a rule and every format"
        );
        assert!(
            (f32::from(flyout.origin.y) - f32::from(parent.origin.y)).abs() <= 2.,
            "the flyout starts on the parent row: {flyout:?} vs {parent:?}"
        );
        for id in [
            "desktop-new-folder",
            "desktop-new-text",
            "desktop-new-markdown",
            "desktop-new-json",
            "desktop-new-shell",
            "desktop-new-html",
            "desktop-new-css",
            "desktop-new-python",
        ] {
            assert!(
                menu.debug_bounds(id).is_some(),
                "the new-item flyout paints {id}"
            );
        }

        let html = menu
            .debug_bounds("desktop-new-html")
            .expect("the HTML row is painted");
        menu.simulate_click(html.center(), Modifiers::default());
        visual.run_until_parked();
        view.read_with(visual, |view, _| {
            assert_eq!(view.new_entry, Some(NewEntry::File(NewFileKind::Html)));
            assert_eq!(view.rename_name, "未命名");
        });
    }

    #[gpui::test]
    fn copy_cut_and_paste_desktop_entries(cx: &mut TestAppContext) {
        set_desktop_clipboard(None);
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        for name in ["first.txt", "second.txt"] {
            fs::write(directory.join(name), name).unwrap();
        }
        let target = directory.join("Target");
        fs::create_dir(&target).unwrap();
        let first = directory.join("first.txt");
        let second = directory.join("second.txt");
        let (view, visual, _actions, work) = desktop_fixture(cx, &directory);

        view.update(visual, |view, cx| {
            view.selected = Some(first.clone());
            view.selection_anchor = Some(first.clone());
            view.selected_many = [first.clone(), second.clone()].into();
            view.copy_selection(false, cx);
        });
        let clipboard = desktop_clipboard().expect("copy fills the clipboard");
        assert_eq!(clipboard.paths, vec![first.clone(), second.clone()]);
        assert!(!clipboard.cut);

        view.update(visual, |view, cx| {
            view.selected = Some(target.clone());
            view.selection_anchor = Some(target.clone());
            view.selected_many = [target.clone()].into();
            view.paste(cx);
        });
        assert!(matches!(
            work.try_recv(),
            Ok(Work::CopyInto { paths, target: pasted })
                if paths == vec![first.clone(), second.clone()] && pasted == target
        ));

        // Cutting into the same directory is a no-op and keeps the clipboard
        // available for a folder target.
        view.update(visual, |view, cx| {
            view.selected = Some(first.clone());
            view.selection_anchor = Some(first.clone());
            view.selected_many = [first.clone()].into();
            view.copy_selection(true, cx);
            view.selected = None;
            view.selection_anchor = None;
            view.selected_many.clear();
            view.paste(cx);
        });
        assert!(work.try_recv().is_err());
        assert!(desktop_clipboard().is_some_and(|clipboard| clipboard.cut));

        view.update(visual, |view, cx| {
            view.selected = Some(target.clone());
            view.selection_anchor = Some(target.clone());
            view.selected_many = [target.clone()].into();
            view.paste(cx);
        });
        assert!(matches!(
            work.try_recv(),
            Ok(Work::MoveInto { paths, target: pasted })
                if paths == vec![first.clone()] && pasted == target
        ));
        assert!(desktop_clipboard().is_none());
        set_desktop_clipboard(None);
    }

    #[test]
    fn desktop_grid_fills_down_from_right_and_respects_each_outputs_logical_edges() {
        // A 3840x2400 output at scale 2 is presented to GPUI as 1920x1200.
        // No second multiplication by scale belongs in desktop geometry.
        for (viewport, edges) in [
            (size(px(1920.), px(1200.)), [28., 78., 0., 0.]),
            (size(px(1280.), px(720.)), [28., 0., 84., 0.]),
            (size(px(900.), px(600.)), [28., 0., 0., 84.]),
        ] {
            let grid = DesktopGeometry::new(viewport, edges);
            let first = grid.cell(Cell { column: 0, row: 0 });
            assert_eq!(first.top(), px(0.));
            assert_eq!(first.right(), px(grid.width()));
            assert_eq!(
                grid.cell(Cell { column: 0, row: 1 }).left(),
                first.left()
            );
            assert_eq!(
                grid.cell(Cell { column: 0, row: 1 }).top(),
                px(DESKTOP_CELL_HEIGHT)
            );
            assert!(
                grid.cell(Cell { column: 1, row: 0 }).left() < first.left()
            );
            assert_eq!(grid.cell(Cell { column: 1, row: 0 }).top(), px(0.));
            assert_eq!(grid.origin(), point(px(edges[2] + 16.), px(edges[0] + 16.)));
            assert_eq!(
                grid.origin().x + px(grid.width()),
                viewport.width - px(edges[3] + 16.)
            );
            assert_eq!(
                grid.origin().y + px(grid.height()),
                viewport.height - px(edges[1] + 16.)
            );
        }
    }

    #[test]
    fn arrows_follow_geometric_neighbors_without_wrapping_between_columns() {
        let grid = DesktopGeometry::new(size(px(700.), px(480.)), [0.; 4]);
        assert_eq!(grid.rows(), 4);
        let cells: Vec<Cell> = (0..14).map(|index| cell_of_rank(index, 4)).collect();
        let step = |index: usize, direction: SelectionDirection| {
            let (dc, dr) = direction.delta();
            nearest_in_direction(&cells, cells[index], dc, dr)
        };
        assert_eq!(step(0, SelectionDirection::Down), Some(1));
        assert_eq!(step(3, SelectionDirection::Down), None);
        assert_eq!(step(0, SelectionDirection::Up), None);
        assert_eq!(step(1, SelectionDirection::Left), Some(5));
        assert_eq!(step(5, SelectionDirection::Right), Some(1));
        assert_eq!(step(11, SelectionDirection::Left), Some(13));
        assert_eq!(step(13, SelectionDirection::Left), None);
        assert_eq!(step(13, SelectionDirection::Right), Some(9));
    }

    #[test]
    fn desktop_tiles_fill_the_grid_and_marquee_tracks_scroll_and_output_origin() {
        let grid = DesktopGeometry::new(size(px(480.), px(360.)), [28., 78., 0., 0.]);
        let capacity = grid.rows() * grid.max_columns();
        for index in 0..capacity {
            let bounds = grid.tile(cell_of_rank(index, grid.rows()));
            assert!(bounds.left() >= px(0.));
            assert!(bounds.right() <= px(grid.width()));
            assert!(bounds.bottom() <= px(grid.content_height()));
        }
        let bounds = grid.tile(cell_of_rank(3, grid.rows()));
        let offset = point(px(0.), -bounds.top());
        let screen_point = grid.origin() + bounds.origin + offset + point(px(4.), px(4.));
        let local = grid.local_position(screen_point, offset);
        assert!(grid.contains(local));
        assert!(bounds.contains(&local));
        let marquee = MarqueeSelection {
            start: bounds.origin,
            end: bounds.bottom_right(),
            base: BTreeSet::new(),
        };
        assert!(marquee.visible());
        assert!(marquee.bounds().intersects(&bounds));
        assert!(!marquee.bounds().intersects(&grid.tile(cell_of_rank(2, grid.rows()))));
    }

    #[test]
    fn two_line_names_keep_unicode_graphemes_and_distinguishing_filename_suffixes() {
        let measure = |text: &str| text.graphemes(true).count() as f32;
        assert_eq!(desktop_label("Home", 12., measure), ["Home"]);
        assert_eq!(
            desktop_label("small-file.txt", 8., measure),
            ["small-fi", "le.txt"]
        );
        let name = "春日漫剧-源代码-2026-10-18-作品18.mp4";
        let first = desktop_label(name, 12., measure);
        let second = desktop_label(&name.replace("作品18", "作品19"), 12., measure);
        assert_eq!(first.len(), 2);
        assert!(first.iter().all(|line| measure(line) <= 12.));
        assert!(first[1].contains('…'));
        assert!(first[1].ends_with("作品18.mp4"));
        assert_ne!(first, second);
        let complex = "👩🏽‍💻".repeat(40) + ".txt";
        let lines = desktop_label(&complex, 12., measure);
        assert!(lines.iter().all(|line| measure(line) <= 12.));
        assert!(lines[1].ends_with(".txt"));
        assert_eq!(
            desktop_label("file\nname\t.txt", 40., measure),
            ["file name .txt"]
        );
    }
    #[::core::prelude::v1::test]
    fn new_folder_is_literal_and_never_replaces_an_existing_entry() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        let first = create_folder(&directory, "未命名文件夹").unwrap();
        fs::write(first.join("keep.txt"), b"keep").unwrap();
        assert!(create_folder(&directory, "未命名文件夹").is_err());
        assert_eq!(
            available_folder_name(&scan(&directory).unwrap()),
            "未命名文件夹 2"
        );
        let literal = create_folder(&directory, "$(touch nothing) with spaces").unwrap();
        assert!(literal.is_dir());
        for name in ["", ".", "..", "../outside", "nested/folder"] {
            assert!(create_folder(&directory, name).is_err());
        }
        assert_eq!(fs::read(first.join("keep.txt")).unwrap(), b"keep");
        assert!(!root.path().join("outside").exists());
    }

    #[::core::prelude::v1::test]
    fn new_files_use_the_format_extension_template_and_permissions() {
        use std::os::unix::fs::PermissionsExt as _;

        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        let note = create_file(&directory, "笔记", NewFileKind::Markdown).unwrap();
        assert_eq!(note.file_name().unwrap(), "笔记.md");
        assert_eq!(fs::read_to_string(&note).unwrap(), "# 笔记\n\n");
        assert_eq!(
            fs::metadata(&note).unwrap().permissions().mode() & 0o777,
            0o644
        );

        let script = create_file(&directory, "run.py", NewFileKind::Python).unwrap();
        assert_eq!(script.file_name().unwrap(), "run.py", "one extension only");
        assert!(fs::read_to_string(&script)
            .unwrap()
            .starts_with("#!/usr/bin/env python3\n"));
        assert_eq!(
            fs::metadata(&script).unwrap().permissions().mode() & 0o777,
            0o755
        );

        let second = create_file(&directory, "笔记.md", NewFileKind::Markdown).unwrap();
        assert_eq!(second.file_name().unwrap(), "笔记 (2).md");
        assert_eq!(
            fs::read_to_string(&note).unwrap(),
            "# 笔记\n\n",
            "existing files are never overwritten"
        );
        assert!(create_file(&directory, ".md", NewFileKind::Markdown).is_err());
        assert!(create_file(&directory, "   ", NewFileKind::Text).is_err());
        assert!(create_file(&directory, "a/b", NewFileKind::Text).is_err());
    }

    #[::core::prelude::v1::test]
    fn info_is_read_only_and_does_not_follow_links_or_scan_directory_contents() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        let file = directory.join("hello.txt");
        fs::write(&file, "你好，Clarion").unwrap();
        let folder = create_folder(&directory, "folder").unwrap();
        fs::write(folder.join("not-counted"), b"nested bytes").unwrap();
        let link = directory.join("external link");
        std::os::unix::fs::symlink(root.path().join("missing target"), &link).unwrap();
        let info = inspect_paths(&directory, std::slice::from_ref(&link)).unwrap();
        assert!(info
            .rows
            .iter()
            .any(|(label, value)| label == "种类" && value == "符号链接"));
        assert!(info.rows.iter().any(|(label, _)| label == "链接目标"));
        let info = inspect_paths(&directory, &[file.clone(), folder, link.clone()]).unwrap();
        assert!(info
            .rows
            .iter()
            .any(|(_, value)| value == "1 个文件、1 个文件夹、1 个符号链接"));
        assert!(info
            .rows
            .iter()
            .any(|(label, value)| label == "文件大小" && value.starts_with("16 字节")));
        assert!(inspect_paths(&directory, &[root.path().join("outside")]).is_err());
        assert_eq!(fs::read_to_string(file).unwrap(), "你好，Clarion");
    }

    /// Screen-space center of the tile holding `index`, after deriving cells
    /// for the current grid.
    fn tile_center(
        view: &Entity<DesktopView>,
        visual: &mut VisualTestContext,
        index: usize,
    ) -> Point<Pixels> {
        visual.update(|window, cx| {
            let cell = view.update(cx, |view, _| {
                view.ensure_cells(window);
                view.cells
                    .get(index)
                    .copied()
                    .unwrap_or(Cell { column: 0, row: 0 })
            });
            let grid = view.read(cx).grid(window);
            grid.origin() + grid.tile(cell).center()
        })
    }

    fn desktop_fixture<'a>(
        cx: &'a mut TestAppContext,
        directory: &Path,
    ) -> (
        Entity<DesktopView>,
        &'a mut VisualTestContext,
        async_channel::Receiver<DesktopAction>,
        mpsc::Receiver<Work>,
    ) {
        desktop_fixture_with_catalog(cx, directory, Arc::new(AppCatalog::default()))
    }

    fn desktop_fixture_with_catalog<'a>(
        cx: &'a mut TestAppContext,
        directory: &Path,
        catalog: Arc<AppCatalog>,
    ) -> (
        Entity<DesktopView>,
        &'a mut VisualTestContext,
        async_channel::Receiver<DesktopAction>,
        mpsc::Receiver<Work>,
    ) {
        let entries = scan(directory).unwrap();
        let (actions, received_actions) = async_channel::unbounded();
        let (work, received_work) = mpsc::sync_channel(16);
        cx.update(|cx| {
            TextInput::bind_keys(cx);
            DesktopView::bind_keys(cx);
        });
        let (view, visual) = cx.add_window_view(|window, cx| {
            let input = cx.new(|cx| {
                TextInput::new(cx)
                    .with_placeholder("文件名称")
                    .with_capsule(true)
            });
            cx.subscribe(
                &input,
                |this: &mut DesktopView, _, QueryChanged(name), cx| {
                    this.rename_name = name.clone();
                    cx.notify();
                },
            )
            .detach();
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            window.activate_window();
            DesktopView {
                output: "isolated".into(),
                actions,
                catalog,
                preview: false,
                accent: crate::view::accent_color("#0a84ff"),
                entries,
                positions: DesktopPositions::default(),
                directory: Some(directory.to_path_buf()),
                wallpaper: None,
                external_wallpaper: false,
                wallpaper_previous: None,
                wallpaper_transition: WallpaperTransition::None,
                wallpaper_transition_duration: Duration::ZERO,
                wallpaper_transition_started: None,
                announced_ready: true,
                selected: None,
                selected_many: BTreeSet::new(),
                selection_anchor: None,
                marquee: None,
                labels: HashMap::new(),
                new_entry: None,
                inspector: None,
                inspection_generation: 0,
                menu: None,
                menu_target: None,
                menu_window: None,
                own_window: None,
                rename: None,
                rename_name: String::new(),
                input,
                focus,
                last_notice: None,
                busy: false,
                work,
                alive: Arc::new(AtomicBool::new(true)),
                scroll: ScrollHandle::new(),
                reserved_edges: [0.; 4],
                appearance: Default::default(),
                drop_target: None,
                drop_cell: None,
                cells: Vec::new(),
                cells_key: None,
            }
        });
        (view, visual, received_actions, received_work)
    }

    #[gpui::test]
    fn rename_and_context_menu_use_the_compact_shell_style(cx: &mut TestAppContext) {
        set_desktop_clipboard(None);
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("first.txt"), b"keep").unwrap();
        let (view, visual, _actions, _work) = desktop_fixture(cx, &directory);
        let tile = visual.update(|window, cx| {
            let grid = view.read(cx).grid(window);
            Bounds::new(
                grid.origin() + grid.tile(Cell { column: 0, row: 0 }).origin,
                grid.tile(Cell { column: 0, row: 0 }).size,
            )
        });

        visual.simulate_click(tile.center(), Modifiers::default());
        visual.simulate_keystrokes("f2");
        visual.run_until_parked();
        let rename = visual
            .debug_bounds("desktop-edit-field")
            .expect("the rename field is painted");
        assert!(
            f32::from(rename.size.height) <= 30.,
            "the rename field must stay compact inside a desktop tile: {:?}",
            rename
        );
        assert!(
            visual.debug_bounds("desktop-editor-card").is_some()
                && visual.debug_bounds("desktop-editor-arrow").is_some(),
            "rename uses the floating card with its arrow"
        );

        visual.simulate_keystrokes("escape");
        visual.simulate_keystrokes("super-shift-n");
        visual.run_until_parked();
        let new_folder = visual
            .debug_bounds("desktop-edit-field")
            .expect("the new-folder field is painted");
        assert_eq!(
            rename.size, new_folder.size,
            "rename and new folder share one field style"
        );
        visual.simulate_keystrokes("escape");

        let windows_before = visual.cx.windows();
        visual.simulate_mouse_down(tile.center(), MouseButton::Right, Modifiers::default());
        visual.run_until_parked();
        // A card painted into the desktop surface can never be frosted: the
        // compositor blurs what lies behind a surface, never its own icons.
        // The menu therefore has to be a surface of its own, like the
        // launcher's application menu.
        assert_eq!(
            visual.cx.windows().len(),
            windows_before.len() + 1,
            "the context menu must open its own overlay surface"
        );
        let handle = view
            .read_with(visual, |view, _| view.menu_window)
            .expect("the desktop records its menu surface");
        let menu_entity = handle
            .root(&mut visual.cx)
            .expect("the menu surface has a root view");
        let mut menu = VisualTestContext::from_window(*handle, &visual.cx);
        menu.run_until_parked();
        let card = menu
            .debug_bounds("desktop-context-menu")
            .expect("the context menu is painted in its own surface");
        assert!(
            f32::from(card.size.width) <= 220.,
            "the context menu stays compact: {card:?}"
        );
        let row = menu
            .debug_bounds("desktop-open")
            .expect("the open row is painted");
        assert!(
            f32::from(row.size.height) <= crate::desktop_menu::DESKTOP_MENU_ROW_H + 0.1,
            "menu rows stay at the shared row pitch: {row:?}"
        );
        assert!(
            f32::from(row.origin.x) - f32::from(card.origin.x) >= 6.,
            "menu content keeps an inset from the rounded edge: {row:?} vs {card:?}"
        );
        for id in [
            "desktop-copy",
            "desktop-cut",
            "desktop-menu-icon-desktop-copy",
            "desktop-menu-icon-desktop-cut",
            "desktop-menu-hint-desktop-copy",
            "desktop-menu-hint-desktop-cut",
            "desktop-menu-hint-desktop-trash",
        ] {
            assert!(
                menu.debug_bounds(id).is_some(),
                "the clipboard command {id} is painted"
            );
        }
        let hint = menu
            .debug_bounds("desktop-menu-hint-desktop-copy")
            .expect("the copy shortcut is painted");
        assert!(
            hint.right() <= card.right() - px(crate::desktop_menu::DESKTOP_MENU_PADDING + 10.)
                && hint.right()
                    >= card.right() - px(crate::desktop_menu::DESKTOP_MENU_PADDING + 14.),
            "shortcut hints are right aligned inside the card: {hint:?} vs {card:?}"
        );
        for id in [
            "desktop-menu-separator-0",
            "desktop-menu-separator-1",
            "desktop-menu-separator-2",
            "desktop-menu-separator-new",
            "desktop-menu-separator-3",
        ] {
            assert!(
                menu.debug_bounds(id).is_some(),
                "the context menu must group its actions with {id}"
            );
        }
        for id in [
            "desktop-menu-icon-desktop-open",
            "desktop-menu-icon-desktop-open-with",
            "desktop-menu-icon-desktop-info",
            "desktop-menu-icon-desktop-quick-look",
            "desktop-menu-icon-desktop-rename",
            "desktop-menu-icon-desktop-trash",
            "desktop-menu-icon-desktop-new",
            "desktop-menu-icon-desktop-refresh",
            "desktop-menu-icon-desktop-open-directory",
            "desktop-menu-icon-desktop-wallpaper",
            "desktop-menu-icon-desktop-settings",
        ] {
            assert!(
                menu.debug_bounds(id).is_some(),
                "the context menu row must carry the {id} prefix"
            );
        }
        let last = menu
            .debug_bounds("desktop-settings")
            .expect("the selected-state menu paints its last row");
        assert!(
            last.bottom() <= card.bottom(),
            "the selected-state card fits every row: {last:?} vs {card:?}"
        );
        assert_eq!(
            menu_entity.read_with(&menu, |menu, _| menu.glass.clone()),
            Some(vec![card]),
            "the frosted mask must be the exact painted card outline"
        );
        view.update(visual, |view, cx| {
            view.set_appearance(
                SurfaceAppearance {
                    frost: 0.,
                    ..view.appearance
                },
                cx,
            );
        });
        menu.run_until_parked();
        assert!(
            menu_entity.read_with(&menu, |menu, _| menu.glass.is_none()),
            "zero frost must drop the glass region instead of blurring the desktop"
        );

        // The inline editor lives in the desktop window, so a menu action has
        // to hand focus back there and take its own surface down.
        let new_group = menu
            .debug_bounds("desktop-new")
            .expect("the single new-item row is painted");
        menu.simulate_mouse_move(new_group.center(), None, Modifiers::default());
        menu.run_until_parked();
        let new_folder = menu
            .debug_bounds("desktop-new-folder")
            .expect("the new-folder row is in the flyout");
        menu.simulate_click(new_folder.center(), Modifiers::default());
        visual.run_until_parked();
        assert!(
            view.read_with(visual, |view, _| view.new_entry == Some(NewEntry::Folder)),
            "the menu action starts the inline new-folder field"
        );
        assert!(
            view.read_with(visual, |view, _| view.menu_window.is_none()),
            "the menu surface closes once its action has run"
        );
        assert!(
            visual.debug_bounds("desktop-edit-field").is_some(),
            "the field is painted back in the desktop window"
        );
        let input_focus = view.read_with(visual, |view, cx| view.input.focus_handle(cx));
        assert_eq!(
            visual.update(|window, cx| window.focused(cx)),
            Some(input_focus),
            "the inline field must own keyboard focus after the menu closes"
        );
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();

        visual.simulate_mouse_down(tile.center(), MouseButton::Right, Modifiers::default());
        visual.run_until_parked();
        let escape = view
            .read_with(visual, |view, _| view.menu_window)
            .expect("a fresh menu surface");
        let mut escape = VisualTestContext::from_window(*escape, &visual.cx);
        escape.simulate_keystrokes("escape");
        escape.run_until_parked();
        visual.run_until_parked();
        assert_eq!(
            visual.cx.windows().len(),
            windows_before.len(),
            "escape must dismiss the menu surface"
        );
    }

    fn open_entry_menu(
        view: &Entity<DesktopView>,
        visual: &mut VisualTestContext,
        path: &Path,
    ) -> VisualTestContext {
        let path = path.to_path_buf();
        visual.update(|window, cx| {
            let _ = view.update(cx, |view, cx| {
                view.open_entry_menu(path, point(px(240.), px(180.)), window, cx)
            });
        });
        visual.run_until_parked();
        let handle = view
            .read_with(visual, |view, _| view.menu_window)
            .expect("the entry menu opens its overlay");
        let menu = VisualTestContext::from_window(*handle, &visual.cx);
        menu.run_until_parked();
        menu
    }

    #[gpui::test]
    fn dock_folder_entries_offer_copy_cut_and_paste(cx: &mut TestAppContext) {
        set_desktop_clipboard(None);
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        let pinned = root.path().join("Pinned");
        let target = pinned.join("Target");
        fs::create_dir_all(&directory).unwrap();
        fs::create_dir_all(&target).unwrap();
        let source = pinned.join("notes.txt");
        fs::write(&source, b"notes").unwrap();
        let (view, visual, _actions, work) = desktop_fixture(cx, &directory);

        let mut menu = open_entry_menu(&view, visual, &source);
        for id in [
            "desktop-copy",
            "desktop-cut",
            "desktop-menu-hint-desktop-copy",
            "desktop-menu-hint-desktop-cut",
        ] {
            assert!(
                menu.debug_bounds(id).is_some(),
                "the Dock folder entry menu paints {id}"
            );
        }
        assert!(
            menu.debug_bounds("desktop-paste").is_none(),
            "paste is hidden while the Shell clipboard is empty"
        );
        let copy = menu
            .debug_bounds("desktop-copy")
            .expect("the copy row is painted");
        menu.simulate_click(copy.center(), Modifiers::default());
        visual.run_until_parked();
        let clipboard = desktop_clipboard().expect("copy fills the Shell clipboard");
        assert_eq!(clipboard.paths, vec![source.clone()]);
        assert!(!clipboard.cut);

        let mut menu = open_entry_menu(&view, visual, &source);
        let cut = menu
            .debug_bounds("desktop-cut")
            .expect("the cut row is painted");
        menu.simulate_click(cut.center(), Modifiers::default());
        visual.run_until_parked();
        assert!(
            desktop_clipboard().is_some_and(|clipboard| clipboard.cut),
            "cut marks the Shell clipboard"
        );

        let mut menu = open_entry_menu(&view, visual, &target);
        let paste = menu
            .debug_bounds("desktop-paste")
            .expect("paste appears once the clipboard has an entry");
        menu.simulate_click(paste.center(), Modifiers::default());
        visual.run_until_parked();
        match work.try_recv() {
            Ok(Work::MoveAny {
                paths,
                target: into,
            }) => {
                assert_eq!(paths, vec![source]);
                assert_eq!(into, target);
            }
            other => panic!("cut paste must move the entry: {other:?}"),
        }
        assert!(
            desktop_clipboard().is_none(),
            "a completed cut clears the Shell clipboard"
        );
        set_desktop_clipboard(None);
    }

    #[gpui::test]
    fn the_open_with_row_reveals_a_flyout_of_matching_apps(cx: &mut TestAppContext) {
        set_desktop_clipboard(None);
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("first.txt"), b"keep").unwrap();

        // Build a tiny catalog instead of reading the host's applications, so
        // the flyout contents and order are deterministic.
        let data = root.path().join("data");
        fs::create_dir_all(data.join("applications")).unwrap();
        for name in ["Reader", "Writer"] {
            fs::write(
                data.join("applications")
                    .join(format!("{}.desktop", name.to_lowercase())),
                format!(
                    "[Desktop Entry]\nType=Application\nName={name}\nExec=/bin/true\nMimeType=text/plain;\n"
                ),
            )
            .unwrap();
        }
        let mut catalog_environment = HashMap::new();
        catalog_environment.insert("XDG_DATA_HOME".into(), data.to_string_lossy().into_owned());
        catalog_environment.insert(
            "XDG_DATA_DIRS".into(),
            root.path().join("system").to_string_lossy().into_owned(),
        );
        let catalog = Arc::new(AppCatalog::load(&catalog_environment).unwrap());
        assert_eq!(catalog.apps().len(), 2, "the fixture owns the catalog");

        let (view, visual, actions, _work) = desktop_fixture_with_catalog(cx, &directory, catalog);
        let tile = visual.update(|window, cx| {
            let grid = view.read(cx).grid(window);
            Bounds::new(
                grid.origin() + grid.tile(Cell { column: 0, row: 0 }).origin,
                grid.tile(Cell { column: 0, row: 0 }).size,
            )
        });
        visual.simulate_click(tile.center(), Modifiers::default());
        visual.simulate_mouse_down(tile.center(), MouseButton::Right, Modifiers::default());
        visual.run_until_parked();

        let handle = view
            .read_with(visual, |view, _| view.menu_window)
            .expect("the desktop records its menu surface");
        let menu_entity = handle
            .root(&mut visual.cx)
            .expect("the menu surface has a root view");
        let mut menu = VisualTestContext::from_window(*handle, &visual.cx);
        menu.run_until_parked();
        let card = menu
            .debug_bounds("desktop-context-menu")
            .expect("the primary menu is painted");
        assert!(
            menu.debug_bounds("desktop-context-submenu").is_none(),
            "the flyout stays closed until the Open With row is hovered"
        );

        let open_with = menu
            .debug_bounds("desktop-open-with")
            .expect("the Open With row is painted");
        menu.simulate_mouse_move(open_with.center(), None, Modifiers::default());
        menu.run_until_parked();
        let flyout = menu
            .debug_bounds("desktop-context-submenu")
            .expect("hovering Open With reveals the flyout");
        assert!(
            flyout.left() >= card.right() + px(2.) || flyout.right() <= card.left() - px(2.),
            "the flyout sits beside the primary card: {flyout:?} vs {card:?}"
        );
        let reader = menu
            .debug_bounds("desktop-menu-open-with-0")
            .expect("the first matching application is listed");
        let writer = menu
            .debug_bounds("desktop-menu-open-with-1")
            .expect("the second matching application is listed");
        assert!(
            reader.origin.y < writer.origin.y,
            "the flyout keeps the catalog's alphabetical order"
        );
        assert!(
            menu.debug_bounds("desktop-open-with-other").is_some(),
            "the chooser escape hatch stays available"
        );
        assert_eq!(
            menu_entity.read_with(&menu, |menu, _| menu.glass.clone()),
            Some(vec![card, flyout]),
            "both rounded cards get a frost region"
        );

        menu.simulate_click(reader.center(), Modifiers::default());
        visual.run_until_parked();
        match actions.try_recv() {
            Ok(DesktopAction::LaunchWith { desktop_file, path }) => {
                assert_eq!(desktop_file, data.join("applications/reader.desktop"));
                assert_eq!(path, directory.join("first.txt"));
            }
            other => panic!("the app row must launch its desktop entry: {other:?}"),
        }
        assert!(
            view.read_with(visual, |view, _| view.menu_window.is_none()),
            "choosing an app closes the menu surface"
        );
    }

    #[gpui::test]
    fn desktop_hints_go_through_the_notification_service(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("first.txt"), b"keep").unwrap();
        let (_view, visual, actions, _work) = desktop_fixture(cx, &directory);

        // Nothing is selected, so rename is refused. The explanation belongs to
        // the session's notification service, not a banner over the files.
        visual.simulate_keystrokes("f2");
        visual.run_until_parked();
        assert!(
            matches!(
                actions.try_recv(),
                Ok(DesktopAction::Notify { body }) if body == "请选择一个项目进行重命名"
            ),
            "a refused rename must be reported as a system notification"
        );

        // Hitting the same refusal again is not worth a second toast.
        visual.simulate_keystrokes("f2");
        visual.run_until_parked();
        assert!(
            actions.try_recv().is_err(),
            "an identical hint must not be posted twice in a row"
        );

        // A different hint still gets through: dedupe is only about immediate
        // repeats, not about silencing the desktop for the rest of the session.
        visual.simulate_keystrokes("super-i");
        visual.run_until_parked();
        assert!(
            matches!(
                actions.try_recv(),
                Ok(DesktopAction::Notify { body }) if body == "请先选择桌面项目"
            ),
            "a new hint is posted even right after another one"
        );
        visual.simulate_keystrokes("f2");
        visual.run_until_parked();
        assert!(
            matches!(
                actions.try_recv(),
                Ok(DesktopAction::Notify { body }) if body == "请选择一个项目进行重命名"
            ),
            "the earlier hint may be repeated once something else was posted"
        );
    }

    #[gpui::test]
    fn forwarded_desktop_shortcuts_dispatch_real_actions_and_inline_folder_creation(
        cx: &mut TestAppContext,
    ) {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        for name in ["first.txt", "second.txt"] {
            fs::write(directory.join(name), name).unwrap();
        }
        let entries = scan(&directory).unwrap();
        let (actions, received_actions) = async_channel::unbounded();
        let (work, received_work) = mpsc::sync_channel(16);
        cx.update(|cx| {
            TextInput::bind_keys(cx);
            DesktopView::bind_keys(cx);
        });
        let (view, visual) = cx.add_window_view(|window, cx| {
            let input = cx.new(TextInput::new);
            cx.subscribe(
                &input,
                |this: &mut DesktopView, _, QueryChanged(name), cx| {
                    this.rename_name = name.clone();
                    cx.notify();
                },
            )
            .detach();
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            window.activate_window();
            DesktopView {
                output: "isolated".into(),
                actions,
                catalog: Arc::new(AppCatalog::default()),
                preview: false,
                accent: crate::view::accent_color("#0a84ff"),
                entries,
                positions: DesktopPositions::default(),
                directory: Some(directory.clone()),
                wallpaper: None,
                external_wallpaper: false,
                wallpaper_previous: None,
                wallpaper_transition: WallpaperTransition::None,
                wallpaper_transition_duration: Duration::ZERO,
                wallpaper_transition_started: None,
                announced_ready: true,
                selected: None,
                selected_many: BTreeSet::new(),
                selection_anchor: None,
                marquee: None,
                labels: HashMap::new(),
                new_entry: None,
                inspector: None,
                inspection_generation: 0,
                menu: None,
                menu_target: None,
                menu_window: None,
                own_window: None,
                rename: None,
                rename_name: String::new(),
                input,
                focus,
                last_notice: None,
                busy: false,
                work,
                alive: Arc::new(AtomicBool::new(true)),
                scroll: ScrollHandle::new(),
                reserved_edges: [0.; 4],
                appearance: Default::default(),
                drop_target: None,
                drop_cell: None,
                cells: Vec::new(),
                cells_key: None,
            }
        });
        let (first_bounds, second_bounds) = visual.update(|window, cx| {
            let grid = view.read(cx).grid(window);
            (
                Bounds::new(
                    grid.origin() + grid.tile(Cell { column: 0, row: 0 }).origin,
                    grid.tile(Cell { column: 0, row: 0 }).size,
                ),
                Bounds::new(
                    grid.origin() + grid.tile(Cell { column: 0, row: 1 }).origin,
                    grid.tile(Cell { column: 0, row: 1 }).size,
                ),
            )
        });
        visual.simulate_click(first_bounds.center(), Modifiers::default());
        assert_eq!(
            view.read_with(visual, |view, _| view.selected.clone()),
            Some(directory.join("first.txt"))
        );
        visual.simulate_keystrokes("down");
        assert_eq!(
            view.read_with(visual, |view, _| view.selected.clone()),
            Some(directory.join("second.txt"))
        );
        visual.simulate_keystrokes("up shift-down");
        assert_eq!(
            view.read_with(visual, |view, _| view.selected_many.len()),
            2
        );
        visual.simulate_keystrokes("shift-up");
        assert_eq!(
            view.read_with(visual, |view, _| view.selected_many.len()),
            1
        );
        visual.simulate_mouse_down(
            second_bounds.center(),
            MouseButton::Right,
            Modifiers::default(),
        );
        assert_eq!(
            view.read_with(visual, |view, _| view.selected.clone()),
            Some(directory.join("second.txt"))
        );
        assert!(view.read_with(visual, |view, _| view.menu.is_some()));
        visual.simulate_keystrokes("escape");
        let start = first_bounds.origin - point(px(2.), px(2.));
        let end = second_bounds.bottom_right() + point(px(1.), px(1.));
        visual.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
        assert_eq!(
            view.read_with(visual, |view, _| view.selected_many.len()),
            2
        );
        visual.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        assert!(view.read_with(visual, |view, _| view.marquee.is_none()));
        visual.simulate_keystrokes("super-a");
        assert_eq!(
            view.read_with(visual, |view, _| view.selected_many.len()),
            2
        );
        for shortcut in ["super-o", "super-down"] {
            visual.simulate_keystrokes(shortcut);
            for name in ["first.txt", "second.txt"] {
                assert!(
                    matches!(received_actions.try_recv(), Ok(DesktopAction::Open(path)) if path == directory.join(name))
                );
            }
        }
        visual.simulate_keystrokes("super-i");
        assert!(
            matches!(received_work.try_recv(), Ok(Work::Inspect { paths, .. }) if paths.len() == 2)
        );
        view.update(visual, |view, _| view.busy = false);
        visual.simulate_keystrokes("super-y");
        assert!(
            matches!(
                received_actions.try_recv(),
                Ok(DesktopAction::Notify { body }) if body == "快速查看一次只预览一个项目"
            ),
            "Quick Look previews one file at a time and says so through a notification"
        );
        assert!(
            received_actions.try_recv().is_err(),
            "Quick Look must not silently launch an app for a multi-selection"
        );
        visual.simulate_click(first_bounds.center(), Modifiers::default());
        visual.simulate_keystrokes("super-y");
        assert!(
            matches!(received_actions.try_recv(), Ok(DesktopAction::Preview(path)) if path == directory.join("first.txt")),
            "Quick Look hands the file to the system previewer"
        );
        assert!(
            received_work.try_recv().is_err(),
            "Quick Look never reads the file in the desktop worker"
        );
        visual.simulate_keystrokes("super-a");
        assert_eq!(
            view.read_with(visual, |view, _| view.selected_many.len()),
            2
        );
        view.update(visual, |view, _| view.busy = false);
        visual.simulate_keystrokes("super-backspace");
        assert!(matches!(received_work.try_recv(), Ok(Work::Trash(paths)) if paths.len() == 2));
        view.update(visual, |view, _| view.busy = false);
        visual.simulate_keystrokes("super-shift-n");
        assert!(view.read_with(visual, |view, _| view.new_entry.is_some()));
        visual.update(|window, cx| {
            let input = view.read(cx).input.clone();
            input.update(cx, |input, cx| {
                input.replace_and_mark_text_in_range(None, "资料", None, window, cx)
            });
        });
        visual.simulate_keystrokes("enter");
        assert!(view.read_with(visual, |view, _| view.new_entry.is_some()));
        assert!(
            received_work.try_recv().is_err(),
            "IME confirmation must not create a folder"
        );
        visual.update(|window, cx| {
            let input = view.read(cx).input.clone();
            input.update(cx, |input, cx| input.unmark_text(window, cx));
        });
        visual.simulate_keystrokes("ctrl-a");
        visual.simulate_input("新建工作资料");
        visual.simulate_keystrokes("enter");
        assert!(
            matches!(received_work.try_recv(), Ok(Work::CreateFolder(name)) if name == "新建工作资料")
        );
        assert!(
            !directory.join("新建工作资料").exists(),
            "headless test queues commands without a filesystem worker"
        );
    }

    #[::core::prelude::v1::test]
    fn localized_xdg_path_is_parsed_as_data_without_executing_shell() {
        let root = tempfile::tempdir().unwrap();
        let environment = env(root.path());
        fs::create_dir(root.path().join("config")).unwrap();
        fs::write(
            root.path().join("config/user-dirs.dirs"),
            "XDG_DESKTOP_DIR=\"$HOME/桌面\"\n",
        )
        .unwrap();
        assert_eq!(
            desktop_directory(&environment).unwrap(),
            root.path().join("桌面")
        );
        fs::write(
            root.path().join("config/user-dirs.dirs"),
            "XDG_DESKTOP_DIR=\"$(touch /tmp/not-run)\"\n",
        )
        .unwrap();
        assert_eq!(
            desktop_directory(&environment).unwrap(),
            root.path().join("Desktop")
        );
    }
    #[::core::prelude::v1::test]
    fn bounded_scan_and_rename_never_overwrite_or_modify_layout_files() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("a.txt"), b"a").unwrap();
        fs::write(directory.join("b.txt"), b"b").unwrap();
        fs::write(
            root.path().join("desktop-layout.json"),
            b"untouched positions",
        )
        .unwrap();
        assert!(rename_entry(&directory, &directory.join("a.txt"), "b.txt").is_err());
        assert_eq!(fs::read(directory.join("b.txt")).unwrap(), b"b");
        for name in ["", "..", "../escape", "a/b"] {
            assert!(rename_entry(&directory, &directory.join("a.txt"), name).is_err());
        }
        rename_entry(&directory, &directory.join("a.txt"), "中文文件.txt").unwrap();
        assert!(directory.join("中文文件.txt").exists());
        assert_eq!(
            fs::read(root.path().join("desktop-layout.json")).unwrap(),
            b"untouched positions"
        );
        for i in 0..550 {
            fs::write(directory.join(format!("fixture-{i}")), b"").unwrap();
        }
        assert_eq!(scan(&directory).unwrap().len(), MAX_ENTRIES);
    }
    #[::core::prelude::v1::test]
    fn trash_passes_a_literal_path_with_option_terminator_and_never_deletes_directly() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Desktop");
        let bin = root.path().join("bin");
        fs::create_dir(&directory).unwrap();
        fs::create_dir(&bin).unwrap();
        let path = directory.join("name $(echo should-not-run) with spaces.txt");
        fs::write(&path, b"original").unwrap();
        let capture = root.path().join("arguments.json");
        let gio = bin.join("gio");
        fs::write(&gio, b"#!/usr/bin/python3\nimport json, os, sys\nwith open(os.environ['CLARION_TEST_CAPTURE'], 'w') as output: json.dump(sys.argv[1:], output)\n").unwrap();
        fs::set_permissions(&gio, fs::Permissions::from_mode(0o700)).unwrap();
        let environment = [
            ("PATH".into(), bin.to_string_lossy().into_owned()),
            (
                "CLARION_TEST_CAPTURE".into(),
                capture.to_string_lossy().into_owned(),
            ),
        ]
        .into();
        trash_entry(&directory, &path, &environment).unwrap();
        let args: Vec<String> = serde_json::from_slice(&fs::read(&capture).unwrap()).unwrap();
        assert_eq!(
            args,
            vec![
                "trash".into(),
                "--".into(),
                path.to_string_lossy().into_owned()
            ]
        );
        assert_eq!(fs::read(&path).unwrap(), b"original");
        let second = directory.join("another literal --filename");
        fs::write(&second, b"second").unwrap();
        trash_entries(&directory, &[path.clone(), second.clone()], &environment).unwrap();
        let batch: Vec<String> = serde_json::from_slice(&fs::read(&capture).unwrap()).unwrap();
        assert_eq!(
            batch,
            vec![
                "trash".to_string(),
                "--".into(),
                path.to_string_lossy().into_owned(),
                second.to_string_lossy().into_owned()
            ]
        );
        let before = fs::read(&capture).unwrap();
        // Paths outside the desktop directory are allowed now that the same
        // menu serves Dock folder entries; only a malformed path is refused.
        assert!(trash_entries(
            &directory,
            &[path.clone(), PathBuf::from("relative")],
            &environment
        )
        .is_err());
        assert_eq!(
            fs::read(&capture).unwrap(),
            before,
            "the complete batch must validate before GIO starts"
        );
        assert_eq!(fs::read(second).unwrap(), b"second");
        assert!(trash_entry(&directory, &PathBuf::from("relative"), &environment).is_err());
    }

    #[::core::prelude::v1::test]
    fn wallpaper_schema_roundtrips_preserving_unknown_data_and_rejects_invalid_images() {
        let root = tempfile::tempdir().unwrap();
        let environment = env(root.path());
        let directory = crate::preferences::config_directory(&environment).unwrap();
        fs::create_dir_all(&directory).unwrap();
        let path = root.path().join("image.png");
        image::RgbaImage::from_pixel(4, 4, image::Rgba([20, 80, 100, 255]))
            .save(&path)
            .unwrap();
        fs::write(
            directory.join("wallpaper.json"),
            br#"{"version":1,"path":"/old","mode":"fill","unknown":{"a":1}}"#,
        )
        .unwrap();
        save_wallpaper(&environment, &path).unwrap();
        let saved = fs::read(directory.join("wallpaper.json")).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&saved).unwrap();
        assert_eq!(json["unknown"]["a"], 1);
        assert_eq!(json["history"][0], path.to_string_lossy().as_ref());
        assert_eq!(json["path"], path.to_string_lossy().as_ref());
        let mut cache = None;
        let (key, data) = wallpaper(&environment, &mut cache).unwrap();
        assert_eq!(key.unwrap().0, path);
        assert!(data.is_some());
        let bad = root.path().join("bad.png");
        fs::write(&bad, b"not an image").unwrap();
        assert!(save_wallpaper(&environment, &bad).is_err());
        assert_eq!(fs::read(directory.join("wallpaper.json")).unwrap(), saved);
    }
    #[::core::prelude::v1::test]
    fn preview_worker_never_reads_or_modifies_user_directory() {
        let root = tempfile::tempdir().unwrap();
        let environment = env(root.path());
        let path = root.path().join("secret");
        fs::write(&path, b"unchanged").unwrap();
        let (work, incoming) = mpsc::sync_channel(4);
        let (updates, received) = async_channel::bounded(4);
        let alive = Arc::new(AtomicBool::new(true));
        let worker_alive = alive.clone();
        let thread = std::thread::spawn(move || {
            worker(environment, true, false, incoming, updates, worker_alive)
        });
        work.send(Work::Trash(vec![path.clone()])).unwrap();
        work.send(Work::CreateFolder("must-not-exist".into()))
            .unwrap();
        work.send(Work::Inspect {
            generation: 1,
            paths: vec![path.clone()],
        })
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        let snapshot = loop {
            if let Ok(Update::Snapshot(snapshot)) = received.try_recv() {
                break snapshot;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5))
        };
        assert!(snapshot.directory.is_none());
        assert!(snapshot
            .entries
            .iter()
            .all(|entry| entry.path.starts_with("/clarion-preview")));
        assert_eq!(fs::read(path).unwrap(), b"unchanged");
        assert!(!root.path().join("config").exists());
        assert!(!root.path().join("must-not-exist").exists());
        alive.store(false, Ordering::Relaxed);
        drop(work);
        thread.join().unwrap();
    }
}
