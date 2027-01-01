//! A synthetic phone media library for browsing (docs/BROWSE.md): photos
//! and videos in albums, music with tags, and a shared-folder tree. Images
//! (thumbnails and fetched photos) are generated JPEGs, so the PC browser
//! can be developed, screenshotted and tested without a phone.
//!
//! Ids: `img:<n>`, `vid:<n>`, `aud:<n>`, `f:<path>` (`f:Download/Telegram`).

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::Duration;

use image::{codecs::jpeg::JpegEncoder, Rgb, RgbImage};
use mydesk_core::proto::{BrowseError, Category, MediaFolder, MediaItem};
use mydesk_core::{BrowseRequest, Session};
use sha2::{Digest, Sha256};

/// 2026-12-24 18:00 UTC: the newest item; older ones go back from here.
const NEWEST_MS: i64 = 1_798_135_200_000;

/// How the fake phone answers (flags of the same names).
#[derive(Debug, Clone, Default)]
pub struct Behaviour {
    /// The user tapped "Don't allow": every request gets `Denied`.
    pub deny: bool,
    /// MyDesk lacks the media permission (photos, videos, music).
    pub no_permission: bool,
    /// No folder is shared: Files gets `NoFolders`.
    pub no_folders: bool,
    /// Answer lists this much later (to see loading states).
    pub delay: Duration,
    /// Answer pages of at most this many items (0 = what was asked), to
    /// see paging with a small library.
    pub max_page: u32,
    /// Scratch directory for fetched files.
    pub scratch: PathBuf,
}

#[derive(Clone)]
struct Entry {
    item: MediaItem,
    /// Album / folder id (`Folders` and `List { folder }`).
    album: String,
    /// Image style for its thumbnail; `None` = no thumbnail (some songs).
    art: Option<Art>,
}

#[derive(Clone, Copy)]
struct Art {
    hue: f32,
    kind: ArtKind,
}

#[derive(Clone, Copy, PartialEq)]
enum ArtKind {
    Landscape,
    Screenshot,
    Chat,
    Video,
    Cover,
}

pub struct Library {
    entries: Vec<(Category, Entry)>,
    /// Shared roots for Files (`f:Download`, `f:Documents`).
    roots: Vec<&'static str>,
}

fn item(id: String, name: &str, size: u64, mime: &str, i: usize) -> MediaItem {
    MediaItem { id, name: name.to_string(), size, mime: mime.to_string(), date_ms: NEWEST_MS - i as i64 * 5_400_000, ..Default::default() }
}

impl Library {
    pub fn new() -> Self {
        let mut entries = Vec::new();
        // Photos: Camera, Screenshots and WhatsApp Images, newest first, interleaved.
        let albums = [("camera", "Camera"), ("screenshots", "Screenshots"), ("whatsapp", "WhatsApp Images")];
        for n in 0..48usize {
            let a = match n % 6 {
                1 | 4 if n < 40 => 1,
                5 if n < 48 => 2,
                _ => 0,
            };
            let (album, folder) = albums[a];
            let (w, h, kind, name) = match a {
                0 => {
                    let portrait = n % 5 == 2;
                    let (w, h) = if portrait { (3000, 4000) } else { (4000, 3000) };
                    (w, h, ArtKind::Landscape, format!("IMG_20261224_{:06}.jpg", 180000 - n * 1234))
                }
                1 => (1080, 2400, ArtKind::Screenshot, format!("Screenshot_20261224-{:06}.png", 175000 - n * 977)),
                _ => (1600, 1200, ArtKind::Chat, format!("IMG-20261224-WA{:04}.jpg", 48 - n)),
            };
            let mime = if name.ends_with(".png") { "image/png" } else { "image/jpeg" };
            let mut it = item(format!("img:{n}"), &name, 1_800_000 + (n as u64 * 37_919) % 2_400_000, mime, n);
            (it.width, it.height, it.folder) = (w, h, folder.to_string());
            entries.push((Category::Photos, Entry { item: it, album: album.into(), art: Some(Art { hue: (n as f32 * 47.0) % 360.0, kind }) }));
        }
        // Videos: Camera 16, Movies 8.
        for n in 0..24usize {
            let (album, folder) = if n % 3 == 2 { ("movies", "Movies") } else { ("camera", "Camera") };
            let name = if album == "camera" { format!("VID_20261223_{:06}.mp4", 210000 - n * 3301) } else { format!("Holiday clip {}.mp4", n / 3 + 1) };
            let mut it = item(format!("vid:{n}"), &name, 12_000_000 + n as u64 * 3_100_000, "video/mp4", n * 2 + 1);
            (it.width, it.height, it.folder) = (1920, 1080, folder.to_string());
            it.duration_ms = [8_000, 34_000, 61_500, 125_000, 4_000, 742_000][n % 6] + n as u64 * 1000;
            entries.push((Category::Videos, Entry { item: it, album: album.into(), art: Some(Art { hue: (200.0 + n as f32 * 29.0) % 360.0, kind: ArtKind::Video }) }));
        }
        // Music: 30 songs and 6 recordings.
        let songs = [
            ("Northern Lights", "Aurora Fields", "Polar"),
            ("Harbour Lights", "The Quiet Tides", "Saltwater"),
            ("Paper Planes", "Juno Park", "Origami"),
            ("Late Train", "Mira Vale", "Night Lines"),
            ("Cobalt Sky", "The Fable", "Blue Hour"),
            ("Summer Static", "Lowtide", "Radio Days"),
        ];
        for n in 0..36usize {
            let (album, folder) = if n >= 30 { ("recordings", "Recordings") } else { ("music", "Music") };
            let mut it = if n >= 30 {
                let mut it = item(format!("aud:{n}"), &format!("Voice {:03}.m4a", 36 - n), 400_000 + n as u64 * 9_000, "audio/mp4", n * 3);
                it.title = format!("Voice {:03}", 36 - n);
                it
            } else {
                let (t, artist, alb) = songs[n % songs.len()];
                let title = if n < songs.len() { t.to_string() } else { format!("{t} ({})", ["Live", "Acoustic", "Remix", "Demo"][n / songs.len() % 4]) };
                let mut it = item(format!("aud:{n}"), &format!("{artist} - {title}.mp3"), 3_000_000 + n as u64 * 210_000, "audio/mpeg", n * 3);
                (it.title, it.artist, it.album) = (title, artist.to_string(), alb.to_string());
                it
            };
            it.duration_ms = 95_000 + (n as u64 * 37_123) % 240_000;
            it.folder = folder.to_string();
            // Some songs have no cover art (the PC shows a note glyph).
            let art = (n < 30 && n % 4 != 3).then_some(Art { hue: ((n % songs.len()) as f32 * 61.0) % 360.0, kind: ArtKind::Cover });
            entries.push((Category::Music, Entry { item: it, album: album.into(), art }));
        }
        // Files: the shared-folder tree.
        let tree: &[(&str, u64, &str)] = &[
            ("Download/Telegram/", 0, ""),
            ("Download/Boarding pass LIS-AMS.pdf", 182_000, "application/pdf"),
            ("Download/Invoice 2026-118.pdf", 96_000, "application/pdf"),
            ("Download/mydesk-1002.apk", 31_500_000, "application/vnd.android.package-archive"),
            ("Download/photos-export.zip", 84_000_000, "application/zip"),
            ("Download/sunset.jpg", 2_400_000, "image/jpeg"),
            ("Download/notes.txt", 2_100, "text/plain"),
            ("Download/Telegram/Sticker pack.zip", 1_200_000, "application/zip"),
            ("Download/Telegram/voice-note.ogg", 220_000, "audio/ogg"),
            ("Download/Telegram/IMG_4471.jpg", 1_100_000, "image/jpeg"),
            ("Documents/Work/", 0, ""),
            ("Documents/Receipts/", 0, ""),
            ("Documents/Scans/", 0, ""),
            ("Documents/CV 2026.pdf", 240_000, "application/pdf"),
            ("Documents/Budget.xlsx", 58_000, "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
            ("Documents/Work/Q4 review.pptx", 4_800_000, "application/vnd.openxmlformats-officedocument.presentationml.presentation"),
            ("Documents/Work/Roadmap.docx", 310_000, "application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
            ("Documents/Work/Whiteboard.jpg", 1_900_000, "image/jpeg"),
            ("Documents/Receipts/Groceries 12-20.jpg", 800_000, "image/jpeg"),
            ("Documents/Receipts/Train tickets.pdf", 120_000, "application/pdf"),
        ];
        for (i, (path, size, mime)) in tree.iter().enumerate() {
            let is_dir = path.ends_with('/');
            let path = path.trim_end_matches('/');
            let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
            let mut it = item(format!("f:{path}"), name, *size, mime, i);
            it.is_dir = is_dir;
            it.folder = parent.rsplit('/').next().unwrap_or("").to_string();
            let art = mime.starts_with("image/").then_some(Art { hue: (i as f32 * 83.0) % 360.0, kind: ArtKind::Landscape });
            if art.is_some() {
                (it.width, it.height) = (4000, 3000);
            }
            entries.push((Category::Files, Entry { item: it, album: format!("f:{parent}"), art }));
        }
        Self { entries, roots: vec!["Download", "Documents"] }
    }

    fn of(&self, c: Category) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(move |(k, _)| *k == c).map(|(_, e)| e)
    }

    fn find(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().map(|(_, e)| e).find(|e| e.item.id == id)
    }

    fn folders(&self, c: Category) -> Vec<MediaFolder> {
        if c == Category::Files {
            return self
                .roots
                .iter()
                .map(|r| {
                    let id = format!("f:{r}");
                    let count = self.of(c).filter(|e| e.album == id).count() as u32;
                    MediaFolder { id, name: r.to_string(), count, cover_id: None }
                })
                .collect();
        }
        let mut out: Vec<MediaFolder> = Vec::new();
        for e in self.of(c) {
            match out.iter_mut().find(|f| f.id == e.album) {
                Some(f) => f.count += 1,
                None => out.push(MediaFolder {
                    id: e.album.clone(),
                    name: e.item.folder.clone(),
                    count: 1,
                    cover_id: e.art.is_some().then(|| e.item.id.clone()),
                }),
            }
        }
        out
    }

    /// Items of `c` in `folder` (files: the directory's children, folders first).
    fn list(&self, c: Category, folder: Option<&str>) -> Vec<MediaItem> {
        if c == Category::Files {
            let dir = folder.unwrap_or("");
            let mut items: Vec<MediaItem> = match dir {
                // The roots themselves, as folders.
                "" => self
                    .folders(c)
                    .into_iter()
                    .map(|f| MediaItem { id: f.id, name: f.name, is_dir: true, date_ms: NEWEST_MS, ..Default::default() })
                    .collect(),
                d => self.of(c).filter(|e| e.album == d).map(|e| e.item.clone()).collect(),
            };
            items.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
            return items;
        }
        self.of(c).filter(|e| folder.is_none_or(|f| e.album == f)).map(|e| e.item.clone()).collect()
    }

    fn has_category(&self, c: Category, folder: Option<&str>) -> bool {
        c != Category::Files || folder.is_none_or(|f| f.is_empty() || self.roots.iter().any(|r| f == format!("f:{r}") || f.starts_with(&format!("f:{r}/"))))
    }

    /// The thumbnail of `id`, at most `px` on its long side.
    pub fn thumb(&self, id: &str, px: u16) -> Option<Vec<u8>> {
        let e = self.find(id)?;
        let art = e.art?;
        let (w, h) = fit(e.item.width.max(1), e.item.height.max(1), u32::from(px).clamp(16, 1024), art.kind);
        Some(jpeg(&paint(art, w, h, id), 80))
    }

    /// The full file for a fetched item: a big JPEG for images, filler
    /// bytes of the listed size (capped at 4 MB) for anything else.
    pub fn content(&self, id: &str) -> Option<(MediaItem, Vec<u8>)> {
        let e = self.find(id)?;
        if e.item.is_dir {
            return None;
        }
        let mut item = e.item.clone();
        let bytes = match e.art {
            Some(art) if item.mime.starts_with("image/") => {
                let (w, h) = fit(item.width.max(1), item.height.max(1), 1600, art.kind);
                // A generated JPEG, whatever the listed format (PNG screenshots too).
                if item.mime == "image/png" {
                    item.name = format!("{}.jpg", item.name.trim_end_matches(".png"));
                    item.mime = "image/jpeg".into();
                }
                jpeg(&paint(art, w, h, id), 88)
            }
            _ => {
                let n = item.size.min(4 << 20) as usize;
                let mut h = Sha256::new();
                h.update(id.as_bytes());
                let seed = h.finalize();
                (0..n).map(|i| seed[i % 32] ^ (i as u8).wrapping_mul(31)).collect()
            }
        };
        item.size = bytes.len() as u64;
        Some((item, bytes))
    }
}

/// `w`×`h` scaled so the long side is `px` (square for album covers).
fn fit(w: u32, h: u32, px: u32, kind: ArtKind) -> (u32, u32) {
    if kind == ArtKind::Cover {
        return (px, px);
    }
    if w >= h {
        (px, (px * h / w).max(1))
    } else {
        ((px * w / h).max(1), px)
    }
}

fn jpeg(img: &RgbImage, quality: u8) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    JpegEncoder::new_with_quality(&mut out, quality).encode_image(img).expect("encoding an in-memory JPEG");
    out.into_inner()
}

fn hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    let c = v * s;
    let hp = (h.rem_euclid(360.0)) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    [r + m, g + m, b + m]
}

fn px(c: [f32; 3]) -> Rgb<u8> {
    Rgb(c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8))
}

fn lerp(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// A small generated picture: a landscape (sky, sun, hills), a phone
/// screenshot, a chat photo, a video still or an album cover.
fn paint(art: Art, w: u32, h: u32, id: &str) -> RgbImage {
    let seed = id.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(u32::from(b)));
    let hue = art.hue;
    let (wf, hf) = (w as f32, h as f32);
    match art.kind {
        ArtKind::Landscape | ArtKind::Chat | ArtKind::Video => {
            let top = hsv(hue, 0.55, 0.95);
            let bottom = hsv(hue + 40.0, 0.35, 1.0);
            let hill1 = hsv(hue + 140.0, 0.5, 0.55);
            let hill2 = hsv(hue + 160.0, 0.6, 0.35);
            let sun = hsv(hue + 20.0, 0.25, 1.0);
            let (sx, sy, sr) = (wf * (0.25 + (seed % 50) as f32 / 100.0), hf * 0.38, wf.min(hf) * 0.12);
            let phase = (seed % 628) as f32 / 100.0;
            RgbImage::from_fn(w, h, |x, y| {
                let (xf, yf) = (x as f32, y as f32);
                let mut c = lerp(top, bottom, yf / hf);
                let d = ((xf - sx).powi(2) + (yf - sy).powi(2)).sqrt();
                if d < sr {
                    c = sun;
                } else if d < sr * 1.6 {
                    c = lerp(sun, c, (d - sr) / (sr * 0.6));
                }
                let ridge1 = hf * (0.62 + 0.06 * (xf / wf * 6.0 + phase).sin());
                let ridge2 = hf * (0.76 + 0.05 * (xf / wf * 9.0 + phase * 1.7).cos());
                if yf > ridge2 {
                    c = hill2;
                } else if yf > ridge1 {
                    c = hill1;
                }
                if art.kind == ArtKind::Chat && yf > hf * 0.9 {
                    c = lerp(c, [1.0, 1.0, 1.0], 0.5);
                }
                if art.kind == ArtKind::Video {
                    // Letterbox bars: reads as a film still.
                    let bar = hf * 0.08;
                    if yf < bar || yf > hf - bar {
                        c = [0.05, 0.05, 0.06];
                    }
                }
                px(c)
            })
        }
        ArtKind::Screenshot => {
            let bg = hsv(hue, 0.08, 0.98);
            let card = hsv(hue, 0.5, 0.85);
            let bar = hsv(hue, 0.6, 0.55);
            RgbImage::from_fn(w, h, |x, y| {
                let (xf, yf) = (x as f32 / wf, y as f32 / hf);
                let c = if yf < 0.035 {
                    [0.1, 0.1, 0.12]
                } else if yf < 0.12 {
                    bar
                } else if (0.06..0.94).contains(&xf) && ((yf - 0.15) % 0.17) < 0.13 && yf < 0.92 {
                    let row = ((yf - 0.15) / 0.17) as u32;
                    if row.wrapping_add(seed).is_multiple_of(3) {
                        card
                    } else {
                        lerp(bg, card, 0.25)
                    }
                } else {
                    bg
                };
                px(c)
            })
        }
        ArtKind::Cover => {
            let a = hsv(hue, 0.7, 0.75);
            let b = hsv(hue + 70.0, 0.6, 0.35);
            let ring = hsv(hue + 180.0, 0.3, 0.95);
            RgbImage::from_fn(w, h, |x, y| {
                let (xf, yf) = (x as f32 / wf - 0.5, y as f32 / hf - 0.5);
                let d = (xf * xf + yf * yf).sqrt();
                let mut c = lerp(a, b, (xf + yf + 1.0) / 2.0);
                if (0.26..0.29).contains(&d) || (0.12..0.13).contains(&d) {
                    c = ring;
                }
                px(c)
            })
        }
    }
}

/// Answer browse requests until the session ends. Prints `FETCH_SENT <item>
/// <name> <bytes> <sha256>` for each fetched file delivered.
pub async fn serve(session: Session, lib: std::sync::Arc<Library>, how: Behaviour) {
    let _ = std::fs::create_dir_all(&how.scratch);
    while let Ok(req) = session.recv_browse().await {
        let (s, lib, how) = (session.clone(), lib.clone(), how.clone());
        tokio::spawn(async move {
            if let Err(e) = answer(&s, &lib, &how, req).await {
                eprintln!("browse answer failed: {e:#}");
            }
        });
    }
}

async fn answer(s: &Session, lib: &std::sync::Arc<Library>, how: &Behaviour, req: BrowseRequest) -> anyhow::Result<()> {
    let refused = |c: Category| -> Option<(BrowseError, &'static str)> {
        if how.deny {
            Some((BrowseError::Denied, "Not allowed on the phone"))
        } else if how.no_permission && c != Category::Files {
            Some((BrowseError::Permission, "MyDesk can't see photos and media on the phone yet"))
        } else if how.no_folders && c == Category::Files {
            Some((BrowseError::NoFolders, "No folders are shared yet"))
        } else {
            None
        }
    };
    match req {
        BrowseRequest::Folders { req, category } => {
            tokio::time::sleep(how.delay).await;
            match refused(category) {
                Some((code, msg)) => s.browse_error(req, code, msg).await,
                None => s.browse_folders_reply(req, lib.folders(category)).await,
            }
        }
        BrowseRequest::List { req, category, folder, offset, limit } => {
            tokio::time::sleep(how.delay).await;
            if let Some((code, msg)) = refused(category) {
                return s.browse_error(req, code, msg).await;
            }
            if !lib.has_category(category, folder.as_deref()) {
                return s.browse_error(req, BrowseError::NotFound, "That folder isn't shared").await;
            }
            let limit = if how.max_page > 0 { limit.min(how.max_page) } else { limit };
            let all = lib.list(category, folder.as_deref());
            let page: Vec<MediaItem> = all.iter().skip(offset as usize).take(limit as usize).cloned().collect();
            let end = offset as usize + page.len();
            let next = (end < all.len()).then_some(end as u32);
            s.browse_items(req, page, next, Some(all.len() as u32)).await
        }
        BrowseRequest::Thumb { req, id, px } => {
            if how.deny {
                return s.browse_error(req, BrowseError::Denied, "Not allowed on the phone").await;
            }
            let lib = lib.clone();
            let jpeg = tokio::task::spawn_blocking(move || lib.thumb(&id, px)).await?;
            s.send_thumb(req, jpeg.as_deref()).await
        }
        BrowseRequest::Fetch { fetch, ids } => {
            if how.deny {
                return s.browse_error(fetch, BrowseError::Denied, "Not allowed on the phone").await;
            }
            for id in ids {
                let l = lib.clone();
                let lookup = id.clone();
                let Some((item, bytes)) = tokio::task::spawn_blocking(move || l.content(&lookup)).await? else {
                    s.browse_error(fetch, BrowseError::NotFound, &format!("{id} is not on the phone")).await?;
                    continue;
                };
                let path = scratch_path(&how.scratch, &item.id);
                std::fs::write(&path, &bytes)?;
                let sha: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
                let file = std::fs::File::open(&path)?;
                let s = s.clone();
                // One task each: the core sends them one at a time, in order.
                tokio::spawn(async move {
                    let fid = s.new_file_id();
                    match s.send_fetched(fetch, &item.id, fid, file, &item.name, item.size, &item.mime, &|_| {}).await {
                        Ok(()) => crate::out(format!("FETCH_SENT {} {} {} {sha}", item.id, item.name.replace(' ', "_"), item.size)),
                        Err(e) => eprintln!("fetch {} failed: {e:#}", item.id),
                    }
                    let _ = std::fs::remove_file(&path);
                });
            }
            Ok(())
        }
    }
}

fn scratch_path(dir: &Path, id: &str) -> PathBuf {
    let safe: String = id.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    dir.join(format!("fetch-{safe}-{}", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_has_every_category_and_valid_jpegs() {
        let lib = Library::new();
        for c in Category::ALL {
            assert!(!lib.list(c, None).is_empty(), "{c:?}");
            assert!(!lib.folders(c).is_empty(), "{c:?}");
        }
        assert_eq!(lib.list(Category::Photos, None).len(), 48);
        // Newest first.
        let photos = lib.list(Category::Photos, None);
        assert!(photos.windows(2).all(|w| w[0].date_ms >= w[1].date_ms));
        // Files: roots, then children with folders first.
        let roots: Vec<_> = lib.list(Category::Files, None).into_iter().map(|i| i.name).collect();
        assert_eq!(roots, ["Documents", "Download"]);
        let dl = lib.list(Category::Files, Some("f:Download"));
        assert!(dl[0].is_dir && dl[0].name == "Telegram");
        assert_eq!(lib.list(Category::Files, Some("f:Download/Telegram")).len(), 3);
        // Thumbnails are JPEGs within the size asked.
        let t = lib.thumb("img:0", 320).unwrap();
        assert_eq!(&t[..2], &[0xFF, 0xD8]);
        let img = image::load_from_memory(&t).unwrap();
        assert_eq!((img.width(), img.height()), (320, 240));
        let cover = image::load_from_memory(&lib.thumb("aud:0", 160).unwrap()).unwrap();
        assert_eq!((cover.width(), cover.height()), (160, 160));
        assert!(lib.thumb("aud:3", 160).is_none(), "some songs have no cover");
        assert!(lib.thumb("nope", 160).is_none());
        let (item, bytes) = lib.content("img:1").unwrap();
        assert_eq!((item.size, item.mime.as_str()), (bytes.len() as u64, "image/jpeg"));
        assert!(item.name.ends_with(".jpg"));
        let (item, bytes) = lib.content("vid:0").unwrap();
        assert_eq!(item.size, bytes.len() as u64);
    }
}
