//! One folder view (a tab): its listing, selection, history and the file operations started from it.

mod layout;
mod listing;
mod marquee;
mod menu;
mod ops;
mod selection;
mod sizes;
mod view;

use std::{
    collections::HashSet,
    ops::Range,
    path::{Path, PathBuf},
    time::Instant,
};

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    menu::ContextMenuExt as _,
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::{
    drag::DropFiles as _,
    fs::underway::Direction,
    fs::{self, Entry},
    permissions::{self, Permission, Permissions, Status},
    places::Places,
    quicklook,
    settings::Settings,
    thumbnails::Cache,
    underway::{Stopped, Underway, Watch},
    workspace::{
        TabEvent,
        actions::{SHIFTED_DIGITS, ShowPlace},
    },
};

use layout::Layout;
use listing::{AfterLoad, Listing, Prefetch};
use marquee::{Marquee, SelectArea};
pub use menu::sort_menu;
use ops::{CutFiles, RenameState};
use selection::Selection;
use view::{HEADER_HEIGHT, Mode, TILE_ICON};

gpui_kit::actions!(
    mu,
    [
        SelectPrev,
        SelectNext,
        ExtendPrev,
        ExtendNext,
        SelectLeft,
        SelectRight,
        ExtendLeft,
        ExtendRight,
        SelectFirst,
        SelectLast,
        ExtendFirst,
        ExtendLast,
        PageUp,
        PageDown,
        SelectAll,
        ClearSelection,
        Open,
        OpenInNewTab,
        OpenInNewWindow,
        ShowPackageContents,
        Uninstall,
        Rename,
        CancelRename,
        Trash,
        DeleteImmediately,
        PutBack,
        Copy,
        Cut,
        Paste,
        Duplicate,
        Compress,
        DownloadNow,
        RemoveDownload,
        NewFolder,
        CopyPath,
        QuickLook,
        OpenInTerminal,
        OpenInEditor,
        AddToSidebar,
        Refresh,
        Undo,
        Redo,
    ]
);

pub fn init(cx: &mut App) {
    cx.set_global(CutFiles::default());
    // While a name is being edited, keys belong to the text field.
    let list = Some("FileList && !renaming");
    let grid = Some("FileList && grid && !renaming");
    cx.bind_keys([
        KeyBinding::new("up", SelectPrev, list),
        KeyBinding::new("down", SelectNext, list),
        KeyBinding::new("shift-up", ExtendPrev, list),
        KeyBinding::new("shift-down", ExtendNext, list),
        KeyBinding::new("left", SelectLeft, grid),
        KeyBinding::new("right", SelectRight, grid),
        KeyBinding::new("shift-left", ExtendLeft, grid),
        KeyBinding::new("shift-right", ExtendRight, grid),
        KeyBinding::new("home", SelectFirst, list),
        KeyBinding::new("end", SelectLast, list),
        KeyBinding::new("alt-up", SelectFirst, list),
        KeyBinding::new("alt-down", SelectLast, list),
        KeyBinding::new("shift-home", ExtendFirst, list),
        KeyBinding::new("shift-end", ExtendLast, list),
        KeyBinding::new("pageup", PageUp, list),
        KeyBinding::new("pagedown", PageDown, list),
        KeyBinding::new("cmd-a", SelectAll, list),
        KeyBinding::new("escape", ClearSelection, list),
        KeyBinding::new("enter", Open, list),
        KeyBinding::new("cmd-down", Open, list),
        KeyBinding::new("cmd-o", Open, list),
        KeyBinding::new("cmd-enter", OpenInNewTab, list),
        KeyBinding::new("cmd-e", OpenInEditor, list),
        // The later one is what menus show.
        KeyBinding::new("f2", Rename, list),
        KeyBinding::new("shift-enter", Rename, list),
        KeyBinding::new("delete", Trash, list),
        KeyBinding::new("cmd-backspace", Trash, list),
        KeyBinding::new("alt-cmd-backspace", DeleteImmediately, list),
        KeyBinding::new("cmd-c", Copy, list),
        KeyBinding::new("cmd-x", Cut, list),
        KeyBinding::new("cmd-v", Paste, list),
        KeyBinding::new("cmd-d", Duplicate, list),
        KeyBinding::new("cmd-shift-n", NewFolder, list),
        KeyBinding::new("alt-cmd-c", CopyPath, list),
        KeyBinding::new("space", QuickLook, list),
        KeyBinding::new("cmd-r", Refresh, list),
        KeyBinding::new("cmd-z", Undo, list),
        KeyBinding::new("cmd-shift-z", Redo, list),
        // In the Trash, like Finder.
        KeyBinding::new("cmd-backspace", PutBack, Some("FileList && trash && !renaming")),
        KeyBinding::new("escape", CancelRename, Some("Rename")),
    ]);
}

pub struct Browser {
    path: PathBuf,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    listing: Listing,
    error: Option<SharedString>,
    /// Set while macOS's privacy protection keeps this folder closed, with the permission that
    /// opens it.
    blocked: Option<(Permission, permissions::Watch)>,
    filter: SharedString,
    selection: Selection,
    rename: Option<RenameState>,
    after_load: AfterLoad,
    type_ahead: String,
    type_ahead_at: Instant,
    loading: bool,
    /// The folder got ready to open next.
    prefetch: Option<Prefetch>,
    /// The divider being dragged and the column widths it has made so far, saved once it's let go.
    resizing: Option<(usize, [Pixels; 4])>,
    marquee: Option<Marquee>,
    focus_handle: FocusHandle,
    scroll: UniformListScrollHandle,
    /// How far the list's header and rows are scrolled sideways, together.
    columns_scroll: ScrollHandle,
    /// The listing's width as of the last frame, which the grid's columns and the list's rows follow.
    width: Pixels,
    /// Its height as of the last frame, which the list fills by expanding the folders in it.
    height: Pixels,
    /// The rooms, in rows, the listing would be the same in, so it's only expanded again once its
    /// room leaves them.
    fits: Range<usize>,
    /// Quick Look's pictures for the grid's tiles.
    tiles: Cache,
    /// How Finder lays out this folder, when it gives it a picture, as with a disk image.
    layout: Option<Layout>,
    /// Where each visible item's icon is centered in the layout.
    spots: Vec<Point<Pixels>>,
    /// The Trashes as `Places` last had them, to tell when disks change them.
    trash_dirs: Vec<PathBuf>,
    /// The apps' folders as `Places` last had them, to tell when iCloud changes them.
    app_folders: Vec<PathBuf>,
    /// The folders listed with something in them that's only in iCloud, as far as it's been found.
    cloud_inside: HashSet<PathBuf>,
    _check_cloud: Task<()>,
    /// The folders' and apps' sizes, added up while it's sorted by size.
    sizes: sizes::Sizes,
    _load: Task<()>,
    _watch: Task<()>,
    /// Watches the folders expanded in the listing along with it.
    _watch_expanded: Task<()>,
    /// Hears what's being copied, downloaded or uploaded in the folders it shows.
    underway: Option<Watch>,
    /// Whether anything it shows was underway as of the last time that changed anywhere.
    busy: bool,
    _settings: Subscription,
    _in_window: [Subscription; 5],
}

impl EventEmitter<TabEvent> for Browser {}

impl Focusable for Browser {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Browser {
    pub fn new(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            path: shown(path, cx),
            back: Vec::new(),
            forward: Vec::new(),
            listing: Listing::new(cx),
            error: None,
            blocked: None,
            filter: SharedString::default(),
            selection: Selection::default(),
            rename: None,
            after_load: AfterLoad::default(),
            type_ahead: String::new(),
            type_ahead_at: Instant::now(),
            loading: false,
            prefetch: None,
            resizing: None,
            marquee: None,
            focus_handle: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            columns_scroll: ScrollHandle::new(),
            width: px(0.),
            height: px(0.),
            fits: 0..usize::MAX,
            tiles: Cache::framed(TILE_ICON),
            layout: None,
            spots: Vec::new(),
            trash_dirs: cx.global::<Places>().trash_dirs.clone(),
            app_folders: cx.global::<Places>().app_folders.clone(),
            cloud_inside: HashSet::new(),
            _check_cloud: Task::ready(()),
            sizes: sizes::Sizes::default(),
            _load: Task::ready(()),
            _watch: Task::ready(()),
            _watch_expanded: Task::ready(()),
            underway: None,
            busy: false,
            _settings: cx.observe_global::<Settings>(|this, cx| this.follow_settings(cx)),
            _in_window: Self::observe_in_window(window, cx),
        };
        cx.on_release(|this, cx| {
            this.tiles.clear(None, cx);
            if let Some(layout) = this.layout.take() {
                cx.drop_image(layout.picture, None);
            }
        })
        .detach();
        this.open_current(Vec::new(), window, cx);
        this
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn title(&self) -> SharedString {
        fs::display_name(&self.path).into()
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    /// The selected item under the cursor, for the preview pane.
    pub fn preview_target(&self) -> Option<Entry> {
        self.selected_cursor_entry().cloned()
    }

    /// (items shown, items selected, bytes in the selected files)
    pub fn status(&self) -> (usize, usize, u64) {
        let selected = self.selection.keys.iter().filter_map(|key| self.listing.position(key));
        let size = selected.map(|ix| self.listing[ix].size).sum();
        (self.listing.len(), self.selection.len(), size)
    }

    // Navigation

    pub fn navigate(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let came_from = self.path.clone();
        self.go(path, vec![came_from], window, cx);
    }

    /// Shows `paths`, which are all in one folder, selected there.
    pub fn reveal(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(first) = paths.first() else { return };
        let Some(parent) = fs::icloud::enclosing(first).map(|parent| shown(parent, cx)) else {
            return self.navigate(first.clone(), window, cx);
        };
        if parent == self.path {
            // Already there: another look selects them.
            self.reload_selecting(paths, false, window, cx);
        } else {
            // They may be newer than a listing got ready ahead.
            self.prefetch = None;
            self.go(parent, paths, window, cx);
        }
    }

    /// Goes to `path`, selecting whichever of `select` are in it.
    fn go(&mut self, path: PathBuf, select: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let path = shown(path, cx);
        if path == self.path {
            return;
        }
        let previous = std::mem::replace(&mut self.path, path);
        self.back.push(previous);
        self.forward.clear();
        self.open_current(select, window, cx);
    }

    /// Goes back, or forward, through the folders this tab has shown.
    pub fn travel(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (from, to) =
            if forward { (&mut self.forward, &mut self.back) } else { (&mut self.back, &mut self.forward) };
        if let Some(path) = from.pop() {
            let previous = std::mem::replace(&mut self.path, path);
            to.push(previous.clone());
            self.open_current(vec![previous], window, cx);
        }
    }

    pub fn go_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(parent) = fs::icloud::enclosing(&self.path) {
            self.navigate(parent, window, cx);
        }
    }

    /// Shows `self.path`, selecting whichever of `select` are in it, like the folder we came out of.
    fn open_current(&mut self, select: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.selection = Selection::default();
        // Leaving with a name half-typed keeps it, as a click elsewhere would.
        self.commit_rename(window, cx);
        self.filter = SharedString::default();
        self.error = None;
        self.tiles.trim(Some(&self.path), Some(window), cx);
        self.after_load = AfterLoad { select, rename: false };
        // Through the handle a layout tracks too, which scrolling the list to its first row misses.
        self.scroll_handle().set_offset(Point::default());
        self.arrive(window, cx);
        cx.emit(TabEvent::Navigated(self.path.clone()));
        cx.notify();
    }

    /// What it keeps up with in the window it's in.
    fn observe_in_window(window: &mut Window, cx: &mut Context<Self>) -> [Subscription; 5] {
        [
            // Opens the folder as soon as the permission it's missing is switched on.
            cx.observe_in(&Permissions::global(cx), window, |this, permissions, window, cx| {
                if this.blocked.as_ref().is_some_and(|(p, _)| permissions.read(cx).status(*p) == Status::Granted) {
                    this.load(window, cx);
                }
            }),
            cx.observe_in(&cx.entity(), window, |this, _, window, cx| {
                if this.focus_handle.contains_focused(window, cx) {
                    quicklook::follow(|| this.selected_paths());
                }
                this.prefetch_cursor(window, cx);
            }),
            // The Trash shows each disk's, which come and go with the disks, and iCloud Drive the
            // apps' folders, which come and go with iCloud.
            cx.observe_global_in::<Places>(window, |this, window, cx| {
                let places = cx.global::<Places>();
                if places.trash_dirs != this.trash_dirs || places.app_folders != this.app_folders {
                    (this.trash_dirs, this.app_folders) = (places.trash_dirs.clone(), places.app_folders.clone());
                    // It may have got either ready to open, as it was.
                    this.prefetch = None;
                    if this.in_trash() || this.path == fs::icloud_drive() {
                        this.watch(listing::watcher(listing::shown_dirs(&this.path, cx), cx), window, cx);
                        this.load(window, cx);
                    }
                }
            }),
            // Drawn again as what's underway in it goes along, and once more as it stops.
            cx.observe_in(&Underway::global(cx), window, |this, underway, _, cx| {
                let busy = this.underway.as_ref().is_some_and(|watch| underway.read(cx).any_for(watch));
                if busy || this.busy {
                    cx.notify();
                }
                this.busy = busy;
            }),
            // An upload that's done changes nothing the folder's watcher sees, but it's in sync now.
            cx.subscribe_in(&Underway::global(cx), window, |this, _, Stopped(transfer), window, cx| {
                let watched = this.underway.as_ref().map_or(&[][..], |watch| watch.dirs());
                if transfer.direction == Direction::Upload
                    && transfer.path.parent().is_some_and(|dir| watched.iter().any(|watched| watched == dir))
                {
                    this.load(window, cx);
                }
            }),
        ]
    }

    /// Follows its tab into another window, which it keeps up with and loads into from then on.
    pub fn moved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._in_window = Self::observe_in_window(window, cx);
        self.watch(listing::watcher(listing::shown_dirs(&self.path, cx), cx), window, cx);
        self.watch_expanded(window, cx);
        self.load(window, cx);
    }
}

/// Where `path` shows: any disk's Trash shows in the Trash, with the others.
fn shown(path: PathBuf, cx: &App) -> PathBuf {
    if cx.global::<Places>().trash_dirs.contains(&path) { fs::trash_dir() } else { path }
}

impl Render for Browser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let empty_message = match (&self.error, self.listing.is_empty(), self.filter.is_empty()) {
            (Some(error), _, _) => Some(error.clone()),
            (None, true, true) if self.loading => None,
            (None, true, true) => Some("This folder is empty".into()),
            (None, true, false) => Some(format!("Nothing here matches “{}”", self.filter).into()),
            _ => None,
        };
        let entity = cx.entity();
        let current_dir = self.path.clone();
        let mode = self.mode(cx);
        let mut key_context = KeyContext::new_with_defaults();
        key_context.add("FileList");
        // A layout's arrows go through its items in order, as in the grid.
        if !matches!(mode, Mode::List) {
            key_context.add("grid");
        }
        if self.in_trash() {
            key_context.add("trash");
        }
        if self.rename.is_some() {
            key_context.add("renaming");
        }
        div()
            .id("file-list")
            .relative()
            .size_full()
            .min_h_0()
            .bg(cx.theme().background)
            .track_focus(&self.focus_handle)
            .key_context(key_context)
            .on_action(cx.listener(|this, _: &SelectPrev, _, cx| this.move_rows(-1, false, cx)))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.move_rows(1, false, cx)))
            .on_action(cx.listener(|this, _: &ExtendPrev, _, cx| this.move_rows(-1, true, cx)))
            .on_action(cx.listener(|this, _: &ExtendNext, _, cx| this.move_rows(1, true, cx)))
            .on_action(cx.listener(|this, _: &SelectLeft, _, cx| this.move_cursor(-1, false, cx)))
            .on_action(cx.listener(|this, _: &SelectRight, _, cx| this.move_cursor(1, false, cx)))
            .on_action(cx.listener(|this, _: &ExtendLeft, _, cx| this.move_cursor(-1, true, cx)))
            .on_action(cx.listener(|this, _: &ExtendRight, _, cx| this.move_cursor(1, true, cx)))
            .on_action(cx.listener(|this, _: &SelectFirst, _, cx| this.select_end(false, false, cx)))
            .on_action(cx.listener(|this, _: &SelectLast, _, cx| this.select_end(true, false, cx)))
            .on_action(cx.listener(|this, _: &ExtendFirst, _, cx| this.select_end(false, true, cx)))
            .on_action(cx.listener(|this, _: &ExtendLast, _, cx| this.select_end(true, true, cx)))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| this.move_page(false, cx)))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| this.move_page(true, cx)))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| this.select_all(cx)))
            .on_action(cx.listener(|this, _: &ClearSelection, _, cx| this.clear_selection(cx)))
            .on_action(cx.listener(|this, _: &Open, window, cx| this.open(window, cx)))
            .on_action(cx.listener(|this, _: &OpenInNewTab, _, cx| this.open_in_new_tab(cx)))
            .on_action(cx.listener(|this, _: &OpenInNewWindow, _, cx| this.open_in_new_window(cx)))
            .on_action(cx.listener(|this, _: &ShowPackageContents, window, cx| this.show_package_contents(window, cx)))
            .on_action(cx.listener(|this, _: &Uninstall, _, cx| this.uninstall(cx)))
            .on_action(cx.listener(|this, _: &OpenInTerminal, _, cx| this.open_in_terminal(cx)))
            .on_action(cx.listener(|this, _: &OpenInEditor, _, cx| this.open_in_editor(cx)))
            .on_action(cx.listener(|this, _: &QuickLook, _, cx| {
                if this.typing_ahead() {
                    this.extend_type_ahead(" ", cx);
                } else {
                    quicklook::toggle(this.selected_paths());
                }
            }))
            // Like Space, a symbol typed with ⇧ and a digit goes on with a name being typed.
            .on_action(cx.listener(|this, &ShowPlace(ix): &ShowPlace, _, cx| {
                if this.typing_ahead() {
                    this.extend_type_ahead(SHIFTED_DIGITS[ix], cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &Rename, window, cx| this.start_rename(window, cx)))
            .on_action(cx.listener(|this, _: &Trash, window, cx| this.trash(window, cx)))
            .on_action(cx.listener(|this, _: &DeleteImmediately, window, cx| this.delete_immediately(window, cx)))
            .on_action(cx.listener(|this, _: &PutBack, window, cx| this.put_back(window, cx)))
            .on_action(cx.listener(|this, _: &Undo, window, cx| this.take_back(false, window, cx)))
            .on_action(cx.listener(|this, _: &Redo, window, cx| this.take_back(true, window, cx)))
            .on_action(cx.listener(|this, _: &Copy, _, cx| this.copy(false, cx)))
            .on_action(cx.listener(|this, _: &Cut, _, cx| this.copy(true, cx)))
            .on_action(cx.listener(|this, _: &Paste, window, cx| this.paste(window, cx)))
            .on_action(cx.listener(|this, _: &Duplicate, window, cx| this.duplicate(window, cx)))
            .on_action(cx.listener(|this, _: &Compress, window, cx| this.compress(window, cx)))
            .on_action(cx.listener(|this, _: &DownloadNow, window, cx| this.download_now(window, cx)))
            .on_action(cx.listener(|this, _: &RemoveDownload, window, cx| this.remove_download(window, cx)))
            .on_action(cx.listener(|this, _: &NewFolder, window, cx| this.new_folder(window, cx)))
            .on_action(cx.listener(|this, _: &CopyPath, _, cx| this.copy_path(cx)))
            .on_action(cx.listener(|this, _: &AddToSidebar, _, cx| this.add_to_sidebar(cx)))
            .on_action(cx.listener(|this, _: &Refresh, window, cx| this.load(window, cx)))
            .on_key_down(cx.listener(Self::type_ahead))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press_listing))
            .on_drag(SelectArea, |_, _, _, cx| cx.new(|_| SelectArea))
            .on_drag_move(cx.listener(Self::drag_marquee))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::end_marquee))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::end_marquee))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::press_listing_right))
            .on_drop_files(cx.listener(move |this, paths: &[PathBuf], window, cx| {
                this.drop_paths(paths, current_dir.clone(), window, cx)
            }))
            .child({
                let entity = entity.clone();
                canvas(
                    move |bounds, window, cx| {
                        entity.update(cx, |this, cx| {
                            if this.width != bounds.size.width {
                                this.width = bounds.size.width;
                                cx.notify();
                            }
                            this.height = bounds.size.height;
                            // With more room, or less, as many folders expand as fit in it, a listing
                            // at a time, which a resize can outpace.
                            if !this.loading && !this.fits.contains(&this.room(cx)) {
                                this.load(window, cx);
                            }
                        })
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full()
            })
            .child(match mode {
                Mode::Layout(layout) => self.render_layout(layout, window, cx),
                Mode::List | Mode::Grid => self.render_listing(cx),
            })
            .children(empty_message.map(|message| {
                let fix = self
                    .blocked
                    .as_ref()
                    .map(|(permission, _)| *permission)
                    .filter(|p| Permissions::global(cx).read(cx).status(*p) != Status::Granted);
                v_flex()
                    .absolute()
                    .inset_0()
                    .when(matches!(mode, Mode::List), |el| el.top(HEADER_HEIGHT))
                    .gap_3()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(message)
                    .when_some(fix, |el, permission| {
                        el.child(
                            Button::new("allow-access")
                                .primary()
                                .small()
                                .label(format!("Allow {}", permission.name()))
                                .on_click(move |_, _, cx| {
                                    Permissions::global(cx).update(cx, |p, cx| p.allow(&[permission], cx))
                                }),
                        )
                    })
            }))
            .context_menu(move |menu, window, cx| Browser::context_menu(&entity, menu, window, cx))
    }
}
