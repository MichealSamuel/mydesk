//! The phone browser (`docs/BROWSE.md`): the phone's photos, videos, music
//! and shared folders, in the session's Files panel (screen sessions, with an
//! "expand" to a large view) or in the middle of a files-only session.
//!
//! Tabs Photos · Videos · Music · Files; an album picker (Files: folders with
//! breadcrumbs); pages of 100 loaded as the list scrolls; thumbnails fetched
//! lazily for what is on screen (a few at a time) and kept in an in-memory
//! LRU of textures. Click, Ctrl-click and Shift-click select; **Save to PC**
//! fetches the selection into the download folder through the normal file
//! queue (accepted without asking: this PC asked); double-click saves and
//! opens. Everything here is state + painting: requests go out as
//! [`BrowseCmd`]s, answers come back as [`BrowseEvent`]s.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, pos2, vec2, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2};
use mydesk_core::proto::{BrowseError, Category, MediaFolder, MediaItem};
use mydesk_core::BrowseFailure;

use crate::backend::BrowseCmd;
use crate::icons::{self, Icon};
use crate::session::{BrowseEvent, FileFailure, XferId};
use crate::theme::{alpha, mix, NavStyle, Theme};
use crate::widgets::{self, Btn, Kind};

/// Items per page (`docs/BROWSE.md`).
pub const PAGE: u32 = 100;
/// Thumbnail textures kept (about 250 KB each at 256 px).
const THUMB_CACHE: usize = 300;
/// Thumbnail requests in flight from the browser at once.
const THUMBS_AT_ONCE: usize = 8;
/// After this long without an answer, the loading state mentions the
/// phone's consent prompt.
const SLOW_ANSWER: Duration = Duration::from_secs(2);

/// Where the browser is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    /// The screen session's Files panel: compact, fixed height.
    Panel { height: f32 },
    /// A large view (files-only sessions, or expanded).
    Large,
}

#[derive(Debug, Clone)]
enum Load<T> {
    Idle,
    Loading { ticket: u64, since: Instant },
    Ready(T),
    Failed(BrowseFailure),
}

impl<T> Load<T> {
    fn loading(&self) -> bool {
        matches!(self, Load::Loading { .. })
    }
}

/// One tab's listing.
struct Tab {
    category: Category,
    /// Albums (photos, videos, music) or the shared roots (files).
    folders: Load<Vec<MediaFolder>>,
    /// Photos / videos / music: the album shown (`None` = all).
    album: Option<MediaFolder>,
    /// Files: the folders opened, from a shared root down (empty = the roots).
    crumbs: Vec<(String, String)>,
    items: Vec<MediaItem>,
    next: Option<u32>,
    total: Option<u32>,
    /// The page being loaded (or why it failed). `Ready` once the first page came.
    page: Load<()>,
}

impl Tab {
    fn new(category: Category) -> Self {
        Self { category, folders: Load::Idle, album: None, crumbs: Vec::new(), items: Vec::new(), next: None, total: None, page: Load::Idle }
    }

    /// The listing's folder argument: the album, or the folder opened.
    fn folder(&self) -> Option<String> {
        match self.category {
            Category::Files => self.crumbs.last().map(|(id, _)| id.clone()),
            _ => self.album.as_ref().map(|a| a.id.clone()),
        }
    }

    /// Files shows the shared roots (from `folders`) until one is opened.
    fn at_roots(&self) -> bool {
        self.category == Category::Files && self.crumbs.is_empty()
    }

    fn reset_list(&mut self) {
        self.items.clear();
        self.next = None;
        self.total = None;
        self.page = Load::Idle;
    }

    /// The failure to show instead of the list, if any.
    fn failure(&self) -> Option<&BrowseFailure> {
        match (&self.page, &self.folders) {
            (Load::Failed(e), _) => Some(e),
            // Without albums the list still works; without roots Files has nothing.
            (_, Load::Failed(e)) if self.at_roots() || matches!(e, BrowseFailure::Refused { code: BrowseError::Denied | BrowseError::Permission, .. }) => Some(e),
            _ => None,
        }
    }

    /// What the grid / list shows: the items, or (Files at the roots) the roots as folders.
    fn entries(&self) -> Vec<MediaItem> {
        if !self.at_roots() {
            return self.items.clone();
        }
        match &self.folders {
            Load::Ready(f) => f.iter().map(|f| MediaItem { id: f.id.clone(), name: f.name.clone(), is_dir: true, ..Default::default() }).collect(),
            _ => Vec::new(),
        }
    }
}

enum Thumb {
    /// Asked for.
    Waiting,
    /// Decoded, not uploaded yet (uploaded when first painted).
    Decoded(Arc<egui::ColorImage>),
    Ready { tex: TextureHandle, used: u64 },
    /// None could be made: the placeholder stays.
    Missing { used: u64 },
}

pub struct Browser {
    tab: Category,
    tabs: Vec<Tab>,
    ticket: u64,
    thumbs: HashMap<String, Thumb>,
    in_flight: usize,
    /// Frame counter for the LRU.
    clock: u64,
    selected: HashSet<String>,
    /// Index (in the current entries) of the last plain or Ctrl click, for Shift ranges.
    anchor: Option<usize>,
    /// Fetched transfers: item, open once saved.
    fetching: HashMap<XferId, (String, bool)>,
    /// Items asked for and not saved yet.
    saving: HashSet<String>,
    saved: HashMap<String, PathBuf>,
    /// A fetch that failed on the phone (shown under the list).
    notice: Option<String>,
    /// Requests for the backend, drained by the app each frame.
    out: Vec<BrowseCmd>,
    /// The user asked to browse (or it starts by itself).
    pub started: bool,
    /// Screen sessions: the large view replaces the stage.
    pub expanded: bool,
    /// A listing succeeded this session (the app remembers the device).
    pub succeeded: bool,
}

impl Default for Browser {
    fn default() -> Self {
        Self {
            tab: Category::Photos,
            tabs: Category::ALL.into_iter().map(Tab::new).collect(),
            ticket: 0,
            thumbs: HashMap::new(),
            in_flight: 0,
            clock: 0,
            selected: HashSet::new(),
            anchor: None,
            fetching: HashMap::new(),
            saving: HashSet::new(),
            saved: HashMap::new(),
            notice: None,
            out: Vec::new(),
            started: false,
            expanded: false,
            succeeded: false,
        }
    }
}

fn tab_label(c: Category) -> &'static str {
    match c {
        Category::Photos => "Photos",
        Category::Videos => "Videos",
        Category::Music => "Music",
        Category::Files => "Files",
    }
}

fn tab_icon(c: Category) -> Icon {
    match c {
        Category::Photos => Icon::Image,
        Category::Videos => Icon::Film,
        Category::Music => Icon::Music,
        Category::Files => Icon::Folder,
    }
}

/// "photos", "videos", "music", "files" in sentences.
fn noun(c: Category) -> &'static str {
    match c {
        Category::Photos => "photos",
        Category::Videos => "videos",
        Category::Music => "music",
        Category::Files => "shared files",
    }
}

/// "0:08", "12:22", "1:02:03".
pub fn duration_text(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

impl Browser {
    fn tab_mut(&mut self, c: Category) -> &mut Tab {
        self.tabs.iter_mut().find(|t| t.category == c).expect("every category has a tab")
    }

    fn tab_ref(&self, c: Category) -> &Tab {
        self.tabs.iter().find(|t| t.category == c).expect("every category has a tab")
    }

    fn next_ticket(&mut self) -> u64 {
        self.ticket += 1;
        self.ticket
    }

    /// Ask for what the current tab needs and doesn't have.
    fn ensure_loaded(&mut self) {
        let c = self.tab;
        if matches!(self.tab_ref(c).folders, Load::Idle) {
            let ticket = self.next_ticket();
            self.tab_mut(c).folders = Load::Loading { ticket, since: Instant::now() };
            self.out.push(BrowseCmd::Folders { ticket, category: c });
        }
        let tab = self.tab_ref(c);
        if !tab.at_roots() && matches!(tab.page, Load::Idle) {
            self.load_page(0);
        }
    }

    fn load_page(&mut self, offset: u32) {
        let c = self.tab;
        let ticket = self.next_ticket();
        let tab = self.tab_mut(c);
        let folder = tab.folder();
        tab.page = Load::Loading { ticket, since: Instant::now() };
        self.out.push(BrowseCmd::List { ticket, category: c, folder, offset, limit: PAGE });
    }

    /// "Ask again" / "Try again": forget every answer and start over (the
    /// phone may ask its user again).
    fn retry(&mut self) {
        for t in &mut self.tabs {
            let keep = (t.crumbs.clone(), t.album.clone());
            *t = Tab::new(t.category);
            if !matches!(t.category, Category::Files) {
                t.album = keep.1;
            }
            t.crumbs = keep.0;
        }
        self.thumbs.retain(|_, t| !matches!(t, Thumb::Missing { .. }));
        self.ensure_loaded();
    }

    fn select_tab(&mut self, c: Category) {
        if self.tab != c {
            self.tab = c;
            self.selected.clear();
            self.anchor = None;
        }
        self.ensure_loaded();
    }

    fn open_album(&mut self, album: Option<MediaFolder>) {
        let c = self.tab;
        let tab = self.tab_mut(c);
        tab.album = album;
        tab.reset_list();
        self.selected.clear();
        self.anchor = None;
        self.ensure_loaded();
    }

    /// Files: open folder `id` (from the current one), or go back to crumb `depth`.
    fn open_dir(&mut self, crumbs: Vec<(String, String)>) {
        let tab = self.tab_mut(Category::Files);
        tab.crumbs = crumbs;
        tab.reset_list();
        self.selected.clear();
        self.anchor = None;
        self.ensure_loaded();
    }

    /// Requests for the backend since the last call.
    pub fn take_commands(&mut self) -> Vec<BrowseCmd> {
        std::mem::take(&mut self.out)
    }

    /// An answer from the session.
    pub fn on_event(&mut self, ev: BrowseEvent) {
        match ev {
            BrowseEvent::Folders { ticket, category, result } => {
                let tab = self.tab_mut(category);
                if matches!(tab.folders, Load::Loading { ticket: t, .. } if t == ticket) {
                    tab.folders = match result {
                        Ok(f) => Load::Ready(f),
                        Err(e) => Load::Failed(e),
                    };
                }
                if category == Category::Files && matches!(self.tab_ref(category).folders, Load::Ready(_)) {
                    self.succeeded = true;
                }
            }
            BrowseEvent::Page { ticket, offset, result } => {
                let Some(tab) = self.tabs.iter_mut().find(|t| matches!(t.page, Load::Loading { ticket: x, .. } if x == ticket)) else {
                    return; // stale: the album or folder changed meanwhile
                };
                match result {
                    Ok(page) => {
                        if offset == 0 {
                            tab.items.clear();
                        }
                        // Never the same item twice, even if the library shifted between pages.
                        let have: HashSet<String> = tab.items.iter().map(|i| i.id.clone()).collect();
                        tab.items.extend(page.items.into_iter().filter(|i| !have.contains(&i.id)));
                        tab.next = page.next.filter(|n| *n > offset);
                        tab.total = page.total;
                        tab.page = Load::Ready(());
                        self.succeeded = true;
                    }
                    Err(e) => tab.page = Load::Failed(e),
                }
            }
            BrowseEvent::Thumb { id, result } => {
                self.in_flight = self.in_flight.saturating_sub(1);
                let entry = match result {
                    Ok(img) => Thumb::Decoded(img),
                    Err(e) => {
                        tracing::debug!("no thumbnail for {id}: {e}");
                        Thumb::Missing { used: self.clock }
                    }
                };
                self.thumbs.insert(id, entry);
                self.evict();
            }
            BrowseEvent::Fetching { item, xfer, open } => {
                self.fetching.insert(xfer, (item, open));
            }
            BrowseEvent::FetchFailed { message } => self.notice = Some(message),
        }
    }

    /// A transfer ended. Fetched ones are marked saved (and opened when the
    /// user double-clicked them).
    pub fn on_file_done(&mut self, xfer: XferId, result: &Result<Option<PathBuf>, FileFailure>) {
        let Some((item, open)) = self.fetching.remove(&xfer) else { return };
        self.saving.remove(&item);
        if let Ok(Some(path)) = result {
            if open {
                crate::config::open_folder(path);
            }
            self.saved.insert(item, path.clone());
        }
    }

    /// Keep at most [`THUMB_CACHE`] thumbnails: drop the least recently shown.
    fn evict(&mut self) {
        while self.thumbs.len() > THUMB_CACHE {
            let oldest = self
                .thumbs
                .iter()
                .filter_map(|(id, t)| match t {
                    Thumb::Ready { used, .. } | Thumb::Missing { used } => Some((*used, id.clone())),
                    Thumb::Decoded(_) => Some((0, id.clone())),
                    Thumb::Waiting => None,
                })
                .min();
            match oldest {
                Some((_, id)) => {
                    self.thumbs.remove(&id);
                }
                None => break,
            }
        }
    }

    /// The thumbnail for `id`, uploading it if it was just decoded. `want`
    /// collects visible items that have none yet.
    fn thumb(&mut self, ui: &Ui, id: &str, want: &mut Vec<String>) -> Option<TextureHandle> {
        let clock = self.clock;
        match self.thumbs.get_mut(id) {
            None => {
                want.push(id.to_string());
                None
            }
            Some(Thumb::Waiting) => None,
            Some(Thumb::Missing { used }) => {
                *used = clock;
                None
            }
            Some(t @ Thumb::Decoded(_)) => {
                let Thumb::Decoded(img) = std::mem::replace(t, Thumb::Waiting) else { unreachable!() };
                let tex = ui.ctx().load_texture(format!("thumb-{id}"), (*img).clone(), TextureOptions::LINEAR);
                *t = Thumb::Ready { tex: tex.clone(), used: clock };
                Some(tex)
            }
            Some(Thumb::Ready { tex, used }) => {
                *used = clock;
                Some(tex.clone())
            }
        }
    }

    /// Ask for the visible thumbnails that are missing, a few at a time
    /// (the newest scroll position first: older requests already went).
    fn request_thumbs(&mut self, want: Vec<String>) {
        for id in want {
            if self.in_flight >= THUMBS_AT_ONCE {
                break;
            }
            self.in_flight += 1;
            self.thumbs.insert(id.clone(), Thumb::Waiting);
            self.out.push(BrowseCmd::Thumb { id });
        }
    }

    /// Click handling for entry `idx` (Ctrl toggles, Shift selects a range).
    fn click(&mut self, ui: &Ui, entries: &[MediaItem], idx: usize) {
        let m = ui.input(|i| i.modifiers);
        let id = entries[idx].id.clone();
        if m.shift {
            let from = self.anchor.unwrap_or(idx).min(entries.len().saturating_sub(1));
            let (a, b) = (from.min(idx), from.max(idx));
            if !m.command {
                self.selected.clear();
            }
            for e in &entries[a..=b] {
                if !e.is_dir {
                    self.selected.insert(e.id.clone());
                }
            }
        } else if m.command {
            if !self.selected.remove(&id) {
                self.selected.insert(id);
            }
            self.anchor = Some(idx);
        } else {
            self.selected.clear();
            self.selected.insert(id);
            self.anchor = Some(idx);
        }
    }

    fn save(&mut self, ids: Vec<String>, open: bool) {
        let ids: Vec<String> = ids.into_iter().filter(|id| !self.saving.contains(id)).collect();
        if ids.is_empty() {
            return;
        }
        self.saving.extend(ids.iter().cloned());
        self.notice = None;
        self.out.push(BrowseCmd::Fetch { ids, open });
    }

    // ================================================================= UI

    /// Draw the browser. `auto`: start loading without the "Browse" button.
    pub fn show(&mut self, ui: &mut Ui, t: &Theme, peer: &str, mode: Mode, auto: bool, reduce: bool) {
        self.clock += 1;
        if auto && !self.started {
            self.started = true;
        }
        let large = mode == Mode::Large;
        ui.spacing_mut().item_spacing.y = 8.0;

        // Title row: "On Redmi 14C" and the expand / collapse control.
        let mut toggle = false;
        ui.horizontal(|ui| {
            if large {
                ui.label(t.ty.heading.rich(&format!("On {peer}"), t.ink));
            } else {
                ui.label(t.ty.label.rich(&format!("On {peer}"), t.ink3));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (icon, tip) = if self.expanded { (Icon::Collapse, "Back to the screen") } else { (Icon::Expand, "Open a large view") };
                if (!large || self.expanded) && widgets::icon_button(ui, t, icon, tip).clicked() {
                    toggle = true;
                }
                if let Some(n) = self.tab_ref(self.tab).total.filter(|_| self.started && !self.tab_ref(self.tab).at_roots()) {
                    ui.label(t.ty.small.rich(&format!("{n} {}", if n == 1 { "item" } else { "items" }), t.ink3));
                }
            });
        });
        if toggle {
            self.expanded = !self.expanded;
            self.started = true;
        }

        if !self.started {
            self.invite(ui, t, peer, mode);
            return;
        }
        self.ensure_loaded();

        // Tabs, then the album picker or the breadcrumbs.
        if let Some(c) = tabs(ui, t, self.tab, large) {
            self.select_tab(c);
        }
        self.picker(ui, t, peer, large);

        let bar_h = if self.selected.is_empty() && self.notice.is_none() { 0.0 } else { 44.0 };
        let body_h = match mode {
            Mode::Panel { height } => (height - 118.0 - bar_h).max(120.0),
            Mode::Large => (ui.available_height() - bar_h - 4.0).max(160.0),
        };
        let body = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), body_h));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body).layout(egui::Layout::top_down(egui::Align::Min)));
        self.body(&mut child, t, peer, large, reduce);
        ui.allocate_rect(body, Sense::hover());
        if bar_h > 0.0 {
            self.selection_bar(ui, t, large);
        }
    }

    /// Before the first request: what is here and a button (the phone may
    /// ask its user, so it doesn't start by itself in a screen session).
    fn invite(&mut self, ui: &mut Ui, t: &Theme, peer: &str, mode: Mode) {
        let h = match mode {
            Mode::Panel { height } => (height - 40.0).clamp(140.0, 220.0),
            Mode::Large => 240.0,
        };
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
        let p = ui.painter();
        let r = CornerRadius::same(t.shape.row_r);
        p.rect_filled(rect, r, t.sunk);
        // Four category tiles as a preview.
        let tile = 34.0;
        let gap = 10.0;
        let row_w = 4.0 * tile + 3.0 * gap;
        let top = rect.top() + 22.0;
        for (i, c) in Category::ALL.into_iter().enumerate() {
            let tr = Rect::from_min_size(pos2(rect.center().x - row_w / 2.0 + i as f32 * (tile + gap), top), Vec2::splat(tile));
            p.rect(tr, CornerRadius::same(10), t.surface, Stroke::new(1.0, t.rule), StrokeKind::Inside);
            icons::paint(p, tab_icon(c), tr.shrink(9.0), t.accent_ink);
        }
        let g = t.ty.row.sized(14.0).galley_centered(ui.ctx(), &format!("See {peer}'s photos, videos, music and shared folders"), t.ink, rect.width() - 40.0);
        let gy = top + tile + 14.0;
        let gh = g.size().y;
        p.galley(pos2(rect.center().x, gy), g, t.ink);
        let g2 = t.ty.small.galley_centered(ui.ctx(), &format!("{peer} asks before it shows them."), t.ink2, rect.width() - 40.0);
        let g2h = g2.size().y;
        p.galley(pos2(rect.center().x, gy + gh + 4.0), g2, t.ink2);
        let btn_top = gy + gh + g2h + 14.0;
        let mut b = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_center_size(pos2(rect.center().x, btn_top + 20.0), vec2(rect.width(), 44.0)))
                .layout(egui::Layout::top_down(egui::Align::Center)),
        );
        if Btn::new(Kind::Primary, &format!("Browse {peer}")).icon(Icon::Image).show(&mut b, t).clicked() {
            self.started = true;
        }
    }

    /// Album picker (photos, videos, music) or breadcrumbs (files).
    fn picker(&mut self, ui: &mut Ui, t: &Theme, peer: &str, large: bool) {
        let c = self.tab;
        if c == Category::Files {
            let crumbs = self.tab_ref(c).crumbs.clone();
            let mut go: Option<usize> = None;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let root = if crumbs.is_empty() { t.ink } else { t.link };
                if crumb(ui, t, "Shared folders", root, crumbs.is_empty()).clicked() {
                    go = Some(0);
                }
                for (i, (_, name)) in crumbs.iter().enumerate() {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    icons::paint(ui.painter(), Icon::ChevronRight, r, t.ink3);
                    let last = i + 1 == crumbs.len();
                    if crumb(ui, t, name, if last { t.ink } else { t.link }, last).clicked() {
                        go = Some(i + 1);
                    }
                }
            });
            if let Some(depth) = go {
                if depth != crumbs.len() {
                    self.open_dir(crumbs[..depth].to_vec());
                }
            }
            return;
        }
        let tab = self.tab_ref(c);
        let label = match &tab.album {
            Some(a) => format!("{} \u{b7} {}", a.name, a.count),
            None => format!("All {}", noun(c)),
        };
        let folders = match &tab.folders {
            Load::Ready(f) => f.clone(),
            _ => Vec::new(),
        };
        let current = tab.album.as_ref().map(|a| a.id.clone());
        let mut pick: Option<Option<MediaFolder>> = None;
        ui.horizontal(|ui| {
            let kind = if large { Kind::Secondary } else { Kind::Ghost };
            let resp = Btn::new(kind, &label).trailing(Icon::ChevronDown).enabled(!folders.is_empty()).show(ui, t);
            let resp = if folders.is_empty() { resp } else { resp.on_hover_text(format!("Albums on {peer}")) };
            egui::Popup::menu(&resp).show(|ui| {
                ui.set_min_width(220.0);
                let face = t.ty.ui.sized(13.0).weight(500);
                if ui.selectable_label(current.is_none(), face.rich(&format!("All {}", noun(c)), t.ink)).clicked() {
                    pick = Some(None);
                }
                ui.separator();
                for f in &folders {
                    let text = format!("{}  \u{b7}  {}", f.name, f.count);
                    if ui.selectable_label(current.as_deref() == Some(f.id.as_str()), face.rich(&text, t.ink)).clicked() {
                        pick = Some(Some(f.clone()));
                    }
                }
            });
        });
        if let Some(a) = pick {
            self.open_album(a);
        }
    }

    /// The list itself, or the state that stands in for it.
    fn body(&mut self, ui: &mut Ui, t: &Theme, peer: &str, large: bool, reduce: bool) {
        let c = self.tab;
        if let Some(e) = self.tab_ref(c).failure().cloned() {
            self.failure(ui, t, peer, &e);
            return;
        }
        let tab = self.tab_ref(c);
        let entries = tab.entries();
        let first_load = if tab.at_roots() { tab.folders.loading() } else { tab.page.loading() && tab.items.is_empty() };
        if first_load {
            let since = match (&tab.page, &tab.folders) {
                (Load::Loading { since, .. }, _) | (_, Load::Loading { since, .. }) => *since,
                _ => Instant::now(),
            };
            loading(ui, t, peer, c, since, large, reduce);
            return;
        }
        if entries.is_empty() {
            let (title, body) = match (c, tab.album.as_ref(), tab.crumbs.is_empty()) {
                (Category::Files, _, false) => ("This folder is empty".to_string(), String::new()),
                (_, Some(a), _) => (format!("Nothing in {}", a.name), String::new()),
                _ => (format!("No {} on {peer}", noun(c)), String::new()),
            };
            state(ui, t, tab_icon(c), &title, &body, None);
            return;
        }
        match c {
            Category::Photos | Category::Videos => self.grid(ui, t, &entries, large, reduce),
            Category::Music | Category::Files => self.rows(ui, t, &entries, reduce),
        }
    }

    /// Photos and videos: square tiles, cover-cropped thumbnails, a duration
    /// badge on videos.
    fn grid(&mut self, ui: &mut Ui, t: &Theme, entries: &[MediaItem], large: bool, reduce: bool) {
        let gap = if large { 8.0 } else { 6.0 };
        let w = ui.available_width();
        let target = if large { 148.0 } else { 72.0 };
        let cols = ((w + gap) / (target + gap)).floor().max(3.0) as usize;
        let tile = ((w - gap * (cols - 1) as f32) / cols as f32).floor();
        let rows = entries.len().div_ceil(cols);
        let more = self.tab_ref(self.tab).next.is_some();
        let total_rows = rows + usize::from(more);
        let mut want = Vec::new();
        let mut clicked: Option<(usize, bool)> = None;
        let mut near_end = false;
        let radius = if t.shape.lip > 0.0 { 12 } else { 8 };
        egui::ScrollArea::vertical().id_salt(("browse-grid", self.tab, large)).auto_shrink([false, false]).show_rows(ui, tile, total_rows, |ui, range| {
            ui.spacing_mut().item_spacing.y = gap;
            if range.end + 2 >= rows {
                near_end = true;
            }
            for row in range {
                let (line, _) = ui.allocate_exact_size(vec2(w, tile), Sense::hover());
                if row >= rows {
                    let mut s = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_center_size(line.center(), Vec2::splat(22.0))));
                    super::chrome::spinner(&mut s, t, 22.0, reduce);
                    continue;
                }
                for col in 0..cols {
                    let idx = row * cols + col;
                    let Some(item) = entries.get(idx) else { break };
                    let r = Rect::from_min_size(pos2(line.left() + col as f32 * (tile + gap), line.top()), Vec2::splat(tile));
                    let resp = ui.interact(r, ui.scope_id().with(("tile", &item.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    let resp = resp.on_hover_text(format!("{}\n{}", item.name, widgets::human_bytes(item.size)));
                    let tex = self.thumb(ui, &item.id, &mut want);
                    let p = ui.painter();
                    let cr = CornerRadius::same(radius);
                    p.rect_filled(r, cr, t.sunk);
                    match tex {
                        Some(tex) => {
                            let uv = cover_uv(tex.size_vec2());
                            egui::Image::from_texture((tex.id(), tex.size_vec2())).uv(uv).corner_radius(cr).paint_at(ui, r);
                        }
                        None => icons::paint(p, tab_icon(self.tab), Rect::from_center_size(r.center(), Vec2::splat(22.0)), t.ink3),
                    }
                    let p = ui.painter();
                    if item.duration_ms > 0 || item.mime.starts_with("video/") {
                        badge(p, t, r, &duration_text(item.duration_ms));
                    }
                    let selected = self.selected.contains(&item.id);
                    marks(p, t, r, cr, selected, resp.hovered(), self.saved.contains_key(&item.id), self.saving.contains(&item.id));
                    if resp.double_clicked() {
                        clicked = Some((idx, true));
                    } else if resp.clicked() {
                        clicked = Some((idx, false));
                    }
                }
            }
        });
        self.after_list(ui, entries, clicked, near_end, want);
    }

    /// Music (title, artist, duration) and files (folders first; open a
    /// folder with a click).
    fn rows(&mut self, ui: &mut Ui, t: &Theme, entries: &[MediaItem], reduce: bool) {
        let row_h = 48.0;
        let w = ui.available_width();
        let more = self.tab_ref(self.tab).next.is_some();
        let n = entries.len();
        let mut want = Vec::new();
        let mut clicked: Option<(usize, bool)> = None;
        let mut near_end = false;
        let mut open: Option<(String, String)> = None;
        let now_unix = crate::config::now_unix();
        egui::ScrollArea::vertical().id_salt(("browse-rows", self.tab)).auto_shrink([false, false]).show_rows(ui, row_h, n + usize::from(more), |ui, range| {
            ui.spacing_mut().item_spacing.y = 2.0;
            if range.end + 4 >= n {
                near_end = true;
            }
            for idx in range {
                let (r, _) = ui.allocate_exact_size(vec2(w, row_h), Sense::hover());
                let Some(item) = entries.get(idx) else {
                    let mut s = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_center_size(r.center(), Vec2::splat(20.0))));
                    super::chrome::spinner(&mut s, t, 20.0, reduce);
                    continue;
                };
                let resp = ui.interact(r, ui.scope_id().with(("row", &item.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                let selected = self.selected.contains(&item.id);
                let has_art = !item.is_dir && (self.tab == Category::Music || item.mime.starts_with("image/") || item.mime.starts_with("video/"));
                let tex = if has_art { self.thumb(ui, &item.id, &mut want) } else { None };
                let p = ui.painter();
                let cr = CornerRadius::same(t.shape.button_r);
                if selected {
                    p.rect_filled(r, cr, t.accent_tint);
                } else if resp.hovered() {
                    p.rect_filled(r, cr, mix(t.sunk, t.surface, 0.3));
                }
                let art = Rect::from_min_size(pos2(r.left() + 6.0, r.center().y - 17.0), Vec2::splat(34.0));
                p.rect_filled(art, CornerRadius::same(8), if item.is_dir { t.accent_tint } else { t.sunk });
                match tex {
                    Some(tex) => {
                        egui::Image::from_texture((tex.id(), tex.size_vec2())).uv(cover_uv(tex.size_vec2())).corner_radius(CornerRadius::same(8)).paint_at(ui, art);
                    }
                    None => {
                        let icon = if item.is_dir {
                            Icon::Folder
                        } else if self.tab == Category::Music || item.mime.starts_with("audio/") {
                            Icon::Music
                        } else if item.mime.starts_with("image/") {
                            Icon::Image
                        } else if item.mime.starts_with("video/") {
                            Icon::Film
                        } else {
                            Icon::File
                        };
                        icons::paint(ui.painter(), icon, art.shrink(8.0), if item.is_dir { t.accent_ink } else { t.ink2 });
                    }
                }
                let p = ui.painter();
                let x = art.right() + 12.0;
                let right_w = if item.is_dir { 24.0 } else { 70.0 };
                let text_w = (r.right() - x - right_w - 8.0).max(40.0);
                let (title, sub) = if self.tab == Category::Music {
                    let title = if item.title.is_empty() { item.name.clone() } else { item.title.clone() };
                    let sub = [item.artist.as_str(), item.album.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" \u{b7} ");
                    (title, if sub.is_empty() { item.folder.clone() } else { sub })
                } else if item.is_dir {
                    (item.name.clone(), "Folder".to_string())
                } else {
                    let when = if item.date_ms > 0 { format!(" \u{b7} {}", widgets::ago((item.date_ms / 1000) as u64, now_unix)) } else { String::new() };
                    (item.name.clone(), format!("{}{when}", widgets::human_bytes(item.size)))
                };
                let g1 = t.ty.row.sized(13.5).galley_trunc(ui.ctx(), &title, t.ink, text_w);
                let g2 = t.ty.small.galley_trunc(ui.ctx(), &sub, t.ink2, text_w);
                let top = r.center().y - (g1.size().y + g2.size().y + 1.0) / 2.0;
                let h1 = g1.size().y;
                p.galley(pos2(x, top), g1, t.ink);
                p.galley(pos2(x, top + h1 + 1.0), g2, t.ink2);
                if item.is_dir {
                    icons::paint(p, Icon::ChevronRight, Rect::from_center_size(pos2(r.right() - 16.0, r.center().y), Vec2::splat(16.0)), t.ink3);
                } else {
                    let right = if self.tab == Category::Music && item.duration_ms > 0 { duration_text(item.duration_ms) } else { String::new() };
                    let g = t.ty.mono_small.galley(ui.ctx(), &right, t.ink3, None);
                    p.galley(pos2(r.right() - 10.0 - g.size().x, r.center().y - g.size().y / 2.0), g, t.ink3);
                    let saved = self.saved.contains_key(&item.id);
                    let saving = self.saving.contains(&item.id);
                    if saved || saving {
                        let c = pos2(r.right() - 58.0, r.center().y);
                        p.circle_filled(c, 8.0, if saved { t.online_bg } else { t.sunk });
                        icons::paint(p, if saved { Icon::Check } else { Icon::Download }, Rect::from_center_size(c, Vec2::splat(10.0)), if saved { t.online_text } else { t.ink2 });
                    }
                }
                if item.is_dir {
                    if resp.clicked() {
                        open = Some((item.id.clone(), item.name.clone()));
                    }
                } else if resp.double_clicked() {
                    clicked = Some((idx, true));
                } else if resp.clicked() {
                    clicked = Some((idx, false));
                }
            }
        });
        if let Some(dir) = open {
            let mut crumbs = self.tab_ref(Category::Files).crumbs.clone();
            crumbs.push(dir);
            self.open_dir(crumbs);
            return;
        }
        self.after_list(ui, entries, clicked, near_end, want);
    }

    /// Clicks, the next page and thumbnails, after a list was drawn.
    fn after_list(&mut self, ui: &Ui, entries: &[MediaItem], clicked: Option<(usize, bool)>, near_end: bool, want: Vec<String>) {
        match clicked {
            Some((idx, true)) => {
                let id = entries[idx].id.clone();
                self.selected.clear();
                self.selected.insert(id.clone());
                self.anchor = Some(idx);
                self.save(vec![id], true);
            }
            Some((idx, false)) => self.click(ui, entries, idx),
            None => {}
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.selected.clear();
        }
        let tab = self.tab_ref(self.tab);
        if near_end && !tab.page.loading() && !tab.at_roots() {
            if let Some(next) = tab.next {
                self.load_page(next);
            }
        }
        self.request_thumbs(want);
    }

    /// "3 selected · 12.4 MB   [Clear] [Save to PC]", or a fetch failure.
    fn selection_bar(&mut self, ui: &mut Ui, t: &Theme, large: bool) {
        let entries = self.tab_ref(self.tab).entries();
        let chosen: Vec<&MediaItem> = entries.iter().filter(|i| self.selected.contains(&i.id)).collect();
        let bytes: u64 = chosen.iter().map(|i| i.size).sum();
        let mut save = false;
        let mut clear = false;
        let mut dismiss = false;
        ui.horizontal(|ui| {
            ui.set_min_height(40.0);
            if chosen.is_empty() {
                if let Some(n) = &self.notice {
                    ui.add(egui::Label::new(t.ty.small.rich(n, t.caution_text)).truncate());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::icon_button(ui, t, Icon::Close, "Dismiss").clicked() {
                            dismiss = true;
                        }
                    });
                }
                return;
            }
            let n = chosen.len();
            let text = if large || n < 100 { format!("{n} selected \u{b7} {}", widgets::human_bytes(bytes)) } else { format!("{n} selected") };
            ui.label(t.ty.caption.weight(600).rich(&text, t.ink));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if Btn::new(Kind::Primary, "Save to PC").icon(Icon::Download).show(ui, t).on_hover_text("Save into the download folder").clicked() {
                    save = true;
                }
                if Btn::new(Kind::Ghost, "Clear").show(ui, t).clicked() {
                    clear = true;
                }
            });
        });
        if dismiss {
            self.notice = None;
        }
        if save {
            let ids: Vec<String> = chosen.iter().map(|i| i.id.clone()).collect();
            self.save(ids, false);
            self.selected.clear();
        }
        if clear {
            self.selected.clear();
        }
    }

    /// Denied, no permission, nothing shared, an old phone, no answer.
    fn failure(&mut self, ui: &mut Ui, t: &Theme, peer: &str, e: &BrowseFailure) {
        let c = self.tab;
        let (icon, title, body, button) = match e {
            BrowseFailure::Refused { code: BrowseError::Denied, .. } => (
                Icon::Lock,
                format!("{peer} didn't allow browsing"),
                format!("Ask again, then tap Allow on {peer}."),
                Some("Ask again"),
            ),
            BrowseFailure::Refused { code: BrowseError::Permission, .. } => (
                tab_icon(c),
                format!("Allow MyDesk to see {} on {peer}", if c == Category::Music { "music" } else { "photos" }),
                format!("On {peer}, open MyDesk and allow access to photos and media. Then ask again."),
                Some("Ask again"),
            ),
            BrowseFailure::Refused { code: BrowseError::NoFolders, .. } => (
                Icon::Folder,
                format!("No folders shared on {peer}"),
                format!("On {peer}: MyDesk \u{2192} Settings \u{2192} Browsing \u{2192} Let other devices browse all files, or share only some folders."),
                Some("Check again"),
            ),
            BrowseFailure::Refused { code: BrowseError::NotFound, .. } if c == Category::Files => {
                let (icon, title, body) = (Icon::Folder, "This folder isn't there any more".to_string(), String::new());
                if state(ui, t, icon, &title, &body, Some("Back to shared folders")) {
                    self.open_dir(Vec::new());
                }
                return;
            }
            BrowseFailure::Unsupported => (Icon::Refresh, format!("{peer} needs a newer MyDesk"), format!("Update MyDesk on {peer} to browse it from here."), None),
            BrowseFailure::TimedOut => (Icon::Wifi, format!("{peer} didn't answer"), String::new(), Some("Try again")),
            BrowseFailure::Closed => (Icon::Wifi, "The session ended".to_string(), String::new(), None),
            BrowseFailure::Refused { message, .. } => (Icon::Close, format!("Couldn't load from {peer}"), message.clone(), Some("Try again")),
        };
        if state(ui, t, icon, &title, &body, button) {
            self.retry();
        }
    }
}

/// One of the four tabs, in the theme's nav style. Returns the tab clicked.
fn tabs(ui: &mut Ui, t: &Theme, current: Category, large: bool) -> Option<Category> {
    let mut picked = None;
    let w = ui.available_width();
    let h = if large { 34.0 } else { 30.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(if large { w.min(460.0) } else { w }, h), Sense::hover());
    let p = ui.painter();
    if t.nav == NavStyle::Segmented {
        p.rect_filled(rect, CornerRadius::same(12), t.sunk);
    } else if t.nav == NavStyle::Underline {
        p.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, t.rule));
    }
    let n = Category::ALL.len() as f32;
    let inset = if t.nav == NavStyle::Segmented { 3.0 } else { 0.0 };
    let seg = (rect.width() - 2.0 * inset) / n;
    for (i, c) in Category::ALL.into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(rect.left() + inset + i as f32 * seg, rect.top() + inset), vec2(seg, h - 2.0 * inset));
        let resp = ui.interact(r, ui.scope_id().with(("browse-tab", c)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let active = c == current;
        let p = ui.painter();
        match t.nav {
            NavStyle::Underline => {
                if active {
                    p.rect_filled(Rect::from_min_max(pos2(r.left() + 6.0, r.bottom() - 2.0), pos2(r.right() - 6.0, r.bottom())), CornerRadius::ZERO, t.accent);
                }
            }
            NavStyle::Pill => {
                if active || resp.hovered() {
                    p.rect_filled(r.shrink2(vec2(2.0, 1.0)), CornerRadius::same(8), if active { t.overlay } else { t.raised });
                }
            }
            NavStyle::Segmented => {
                if active {
                    p.rect_filled(r.translate(vec2(0.0, 2.0)), CornerRadius::same(10), t.rule_strong);
                    p.rect_filled(r, CornerRadius::same(10), t.surface);
                } else if resp.hovered() {
                    p.rect_filled(r, CornerRadius::same(10), t.rule);
                }
            }
        }
        let col = if active || resp.hovered() { t.ink } else { t.ink2 };
        let face = if active { t.ty.ui.sized(13.0) } else { t.ty.ui.sized(13.0).weight(500) };
        let g = face.galley(ui.ctx(), tab_label(c), col, None);
        let icon_w = if seg > 84.0 { 18.0 } else { 0.0 };
        let total = g.size().x + icon_w;
        let x = r.center().x - total / 2.0;
        if icon_w > 0.0 {
            let ic = if active { t.accent_ink } else { col };
            icons::paint(p, tab_icon(c), Rect::from_min_size(pos2(x, r.center().y - 7.0), Vec2::splat(14.0)), ic);
        }
        p.galley(pos2(x + icon_w, r.center().y - g.size().y / 2.0), g, col);
        if resp.clicked() {
            picked = Some(c);
        }
    }
    picked
}

fn crumb(ui: &mut Ui, t: &Theme, text: &str, color: Color32, current: bool) -> egui::Response {
    let face = if current { t.ty.caption.weight(600) } else { t.ty.caption };
    let r = ui.add(egui::Label::new(face.rich(text, color)).sense(if current { Sense::hover() } else { Sense::click() }));
    if current {
        r
    } else {
        r.on_hover_cursor(egui::CursorIcon::PointingHand)
    }
}

/// The part of a thumbnail that fills a square tile (centre crop).
fn cover_uv(size: Vec2) -> Rect {
    if size.x <= 0.0 || size.y <= 0.0 {
        return Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    }
    if size.x > size.y {
        let f = size.y / size.x;
        Rect::from_min_max(pos2((1.0 - f) / 2.0, 0.0), pos2((1.0 + f) / 2.0, 1.0))
    } else {
        let f = size.x / size.y;
        Rect::from_min_max(pos2(0.0, (1.0 - f) / 2.0), pos2(1.0, (1.0 + f) / 2.0))
    }
}

/// A video's duration at the tile's bottom-right.
fn badge(p: &egui::Painter, t: &Theme, tile: Rect, text: &str) {
    let g = t.ty.mono_small.weight(600).galley(&p.ctx().clone(), text, Color32::WHITE, None);
    let r = Rect::from_min_size(tile.max - g.size() - vec2(14.0, 10.0), g.size() + vec2(10.0, 4.0));
    p.rect_filled(r, CornerRadius::same(6), Color32::from_black_alpha(165));
    p.galley(r.min + vec2(5.0, 2.0), g, Color32::WHITE);
}

/// Selection ring and check, hover dimming, and the saved / saving mark.
#[allow(clippy::too_many_arguments)]
fn marks(p: &egui::Painter, t: &Theme, r: Rect, cr: CornerRadius, selected: bool, hovered: bool, saved: bool, saving: bool) {
    if hovered && !selected {
        p.rect_filled(r, cr, Color32::from_black_alpha(28));
    }
    let c = pos2(r.right() - 14.0, r.top() + 14.0);
    if selected {
        p.rect_stroke(r.shrink(1.5), cr, Stroke::new(3.0, t.accent), StrokeKind::Inside);
        p.circle_filled(c, 10.0, t.accent);
        icons::paint(p, Icon::Check, Rect::from_center_size(c, Vec2::splat(12.0)), if t.dark { t.bg } else { Color32::WHITE });
    } else if hovered {
        p.circle_filled(c, 10.0, Color32::from_black_alpha(70));
        p.circle_stroke(c, 9.0, Stroke::new(1.5, Color32::WHITE));
    }
    if saved || saving {
        let c = pos2(r.left() + 14.0, r.bottom() - 14.0);
        p.circle_filled(c, 9.0, if saved { t.online_bg } else { alpha(Color32::BLACK, 0.55) });
        let icon = if saved { Icon::Check } else { Icon::Download };
        icons::paint(p, icon, Rect::from_center_size(c, Vec2::splat(11.0)), if saved { t.online_text } else { Color32::WHITE });
    }
}

/// Skeleton tiles while the first page loads; after a moment, a note that
/// the phone may be asking its user.
fn loading(ui: &mut Ui, t: &Theme, peer: &str, c: Category, since: Instant, large: bool, reduce: bool) {
    let w = ui.available_width();
    let gap = 6.0;
    let p = ui.painter();
    let top = ui.cursor().top();
    if matches!(c, Category::Photos | Category::Videos) {
        let cols = ((w + gap) / (if large { 148.0 } else { 72.0 } + gap)).floor().max(3.0) as usize;
        let tile = (w - gap * (cols - 1) as f32) / cols as f32;
        for i in 0..cols * 2 {
            let r = Rect::from_min_size(pos2(ui.max_rect().left() + (i % cols) as f32 * (tile + gap), top + (i / cols) as f32 * (tile + gap)), Vec2::splat(tile));
            p.rect_filled(r, CornerRadius::same(if t.shape.lip > 0.0 { 12 } else { 8 }), t.sunk);
        }
        ui.add_space(2.0 * (tile + gap));
    } else {
        for i in 0..4 {
            let r = Rect::from_min_size(pos2(ui.max_rect().left(), top + i as f32 * 50.0), vec2(w, 46.0));
            p.rect_filled(Rect::from_min_size(r.min + vec2(6.0, 6.0), Vec2::splat(34.0)), CornerRadius::same(8), t.sunk);
            p.rect_filled(Rect::from_min_size(r.min + vec2(52.0, 12.0), vec2((w * 0.5).min(220.0), 9.0)), CornerRadius::same(4), t.sunk);
            p.rect_filled(Rect::from_min_size(r.min + vec2(52.0, 27.0), vec2((w * 0.3).min(140.0), 8.0)), CornerRadius::same(4), t.sunk);
        }
        ui.add_space(200.0);
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        super::chrome::spinner(ui, t, 16.0, reduce);
        let waited = since.elapsed();
        let text = if waited >= SLOW_ANSWER {
            format!("Waiting for {peer}\u{2026} Check {peer}: it may be asking to allow browsing.")
        } else {
            format!("Loading from {peer}\u{2026}")
        };
        ui.add(egui::Label::new(t.ty.small.rich(&text, t.ink2)).wrap());
        if waited < SLOW_ANSWER {
            ui.ctx().request_repaint_after(SLOW_ANSWER - waited);
        }
    });
}

/// A centred state: icon tile, title, body and an optional button. True if
/// the button was clicked.
fn state(ui: &mut Ui, t: &Theme, icon: Icon, title: &str, body: &str, button: Option<&str>) -> bool {
    let full = ui.max_rect();
    let w = full.width().min(360.0);
    let mut col = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_size(pos2(full.center().x - w / 2.0, full.top() + (full.height() * 0.18).min(80.0)), vec2(w, full.height())))
            .layout(egui::Layout::top_down(egui::Align::Center)),
    );
    col.spacing_mut().item_spacing.y = 6.0;
    let (tile, _) = col.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
    col.painter().rect_filled(tile, CornerRadius::same(12), t.accent_tint);
    icons::paint(col.painter(), icon, tile.shrink(11.0), t.accent_ink);
    col.add_space(4.0);
    let g = t.ty.row.sized(15.0).galley_centered(col.ctx(), title, t.ink, w);
    let (r, _) = col.allocate_exact_size(g.size(), Sense::hover());
    col.painter().galley(pos2(r.center().x, r.top()), g, t.ink);
    if !body.is_empty() {
        let g = t.ty.small.galley_centered(col.ctx(), body, t.ink2, w);
        let (r, _) = col.allocate_exact_size(g.size(), Sense::hover());
        col.painter().galley(pos2(r.center().x, r.top()), g, t.ink2);
    }
    let mut clicked = false;
    if let Some(label) = button {
        col.add_space(8.0);
        clicked = Btn::new(Kind::Secondary, label).show(&mut col, t).clicked();
    }
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;
    use mydesk_core::BrowsePage;

    fn item(id: &str) -> MediaItem {
        MediaItem { id: id.into(), name: format!("{id}.jpg"), size: 10, mime: "image/jpeg".into(), ..Default::default() }
    }

    fn page(ids: &[&str], next: Option<u32>) -> BrowsePage {
        BrowsePage { items: ids.iter().map(|i| item(i)).collect(), next, total: Some(250) }
    }

    /// The ticket of the List request the browser just sent.
    fn list_ticket(b: &mut Browser) -> (u64, u32) {
        b.take_commands()
            .into_iter()
            .find_map(|c| match c {
                BrowseCmd::List { ticket, offset, .. } => Some((ticket, offset)),
                _ => None,
            })
            .expect("a List request")
    }

    #[test]
    fn pages_append_and_stale_answers_are_dropped() {
        let mut b = Browser { started: true, ..Default::default() };
        b.ensure_loaded();
        let cmds = b.take_commands();
        assert!(cmds.iter().any(|c| matches!(c, BrowseCmd::Folders { category: Category::Photos, .. })));
        let (t1, o) = cmds.iter().find_map(|c| if let BrowseCmd::List { ticket, offset, .. } = c { Some((*ticket, *offset)) } else { None }).unwrap();
        assert_eq!(o, 0);
        b.on_event(BrowseEvent::Page { ticket: t1, offset: 0, result: Ok(page(&["a", "b"], Some(2))) });
        b.load_page(2);
        let (t2, o) = list_ticket(&mut b);
        assert_eq!(o, 2);
        // A duplicate across pages is kept once.
        b.on_event(BrowseEvent::Page { ticket: t2, offset: 2, result: Ok(page(&["b", "c"], None)) });
        let ids: Vec<_> = b.tab_ref(Category::Photos).items.iter().map(|i| i.id.clone()).collect();
        assert_eq!(ids, ["a", "b", "c"]);
        // An answer for a request that was superseded (album changed) is ignored.
        b.open_album(Some(MediaFolder { id: "cam".into(), name: "Camera".into(), count: 1, cover_id: None }));
        let (t3, _) = list_ticket(&mut b);
        b.on_event(BrowseEvent::Page { ticket: t2, offset: 0, result: Ok(page(&["zzz"], None)) });
        assert!(b.tab_ref(Category::Photos).items.is_empty());
        b.on_event(BrowseEvent::Page { ticket: t3, offset: 0, result: Ok(page(&["x"], None)) });
        assert_eq!(b.tab_ref(Category::Photos).items[0].id, "x");
        assert!(b.succeeded);
    }

    #[test]
    fn denied_then_ask_again_reloads() {
        let mut b = Browser { started: true, ..Default::default() };
        b.ensure_loaded();
        let (t1, _) = list_ticket(&mut b);
        let denied = BrowseFailure::Refused { code: BrowseError::Denied, message: String::new() };
        b.on_event(BrowseEvent::Page { ticket: t1, offset: 0, result: Err(denied.clone()) });
        assert_eq!(b.tab_ref(Category::Photos).failure(), Some(&denied));
        b.retry();
        let cmds = b.take_commands();
        assert!(cmds.iter().any(|c| matches!(c, BrowseCmd::List { offset: 0, .. })));
        assert!(b.tab_ref(Category::Photos).failure().is_none());
    }

    #[test]
    fn thumbnails_are_limited_and_evicted() {
        let mut b = Browser::default();
        b.request_thumbs((0..20).map(|i| format!("i{i}")).collect());
        let asked = b.take_commands().len();
        assert_eq!(asked, THUMBS_AT_ONCE);
        for i in 0..THUMB_CACHE + 50 {
            b.clock += 1;
            b.thumbs.insert(format!("m{i}"), Thumb::Missing { used: b.clock });
            b.evict();
        }
        assert!(b.thumbs.len() <= THUMB_CACHE);
        // The oldest went first; waiting ones are never dropped.
        assert!(!b.thumbs.contains_key("m0") && b.thumbs.contains_key(&format!("m{}", THUMB_CACHE + 49)));
        assert!(b.thumbs.contains_key("i0"));
    }

    #[test]
    fn fetched_files_are_marked_saved() {
        let mut b = Browser::default();
        b.save(vec!["a".into(), "b".into()], false);
        assert!(matches!(&b.take_commands()[..], [BrowseCmd::Fetch { ids, open: false }] if ids.len() == 2));
        // Asking again for items already on their way sends nothing.
        b.save(vec!["a".into()], false);
        assert!(b.take_commands().is_empty());
        b.on_event(BrowseEvent::Fetching { item: "a".into(), xfer: XferId::In(7), open: false });
        b.on_file_done(XferId::In(7), &Ok(Some(PathBuf::from("/tmp/a.jpg"))));
        assert!(b.saved.contains_key("a") && !b.saving.contains("a") && b.saving.contains("b"));
    }

    #[test]
    fn durations() {
        assert_eq!(duration_text(8_000), "0:08");
        assert_eq!(duration_text(742_000), "12:22");
        assert_eq!(duration_text(3_723_000), "1:02:03");
    }

    #[test]
    fn cover_crop_is_centred() {
        let uv = cover_uv(vec2(320.0, 240.0));
        assert!((uv.width() - 0.75).abs() < 1e-6 && (uv.center().x - 0.5).abs() < 1e-6 && uv.height() == 1.0);
        let uv = cover_uv(vec2(120.0, 240.0));
        assert!((uv.height() - 0.5).abs() < 1e-6 && uv.width() == 1.0);
    }
}
