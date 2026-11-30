// PDF book reader (picture-in-picture style) with a library.
// Rendering: PDFium (Chrome's engine) loaded from pdfium.dll next to the exe.
// UI: egui/eframe, styled after Apple Books: reading themes, tap to hide controls,
// progress scrubber, zoom, library of books found in chosen folders.
// Select text by dragging; copy, highlight, and note. Highlights and notes are
// saved into the PDF as real annotations.
// Usage: pdfbook.exe [file.pdf]   (or drop a PDF on the window)
//        pdfbook.exe --selftest <file.pdf>   (headless annotation check)

#![windows_subsystem = "windows"]

use eframe::egui::{self, Align2, Color32, Pos2, Rect, RichText, Sense};
use pdfium_render::prelude::*;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

fn main() -> eframe::Result {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.first().map(String::as_str) == Some("--selftest") {
        let report = match argv.get(1) {
            Some(p) => selftest(p).unwrap_or_else(|e| format!("SELFTEST FAILED: {e}")),
            None => "usage: --selftest <file.pdf>".into(),
        };
        // The exe is a GUI binary, so results go to a file in the temp dir.
        let _ = std::fs::write(std::env::temp_dir().join("pdfbook_selftest.txt"), &report);
        return Ok(());
    }

    if argv.first().map(String::as_str) == Some("--inspect") {
        let report = match argv.get(1) {
            Some(p) => inspect(p).unwrap_or_else(|e| format!("INSPECT FAILED: {e}")),
            None => "usage: --inspect <file.pdf>".into(),
        };
        let _ = std::fs::write(std::env::temp_dir().join("pdfbook_inspect.txt"), &report);
        return Ok(());
    }
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("PDF Book")
            .with_inner_size([380.0, 560.0])
            .with_min_inner_size([240.0, 260.0])
            .with_always_on_top()
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "pdfbook",
        opts,
        Box::new(|cc| {
            let mut app = App::new(cc);
            if let Some(p) = argv.first() {
                app.open(PathBuf::from(p));
            }
            Ok(Box::new(app))
        }),
    )
}

// ---------- reading themes (Apple Books style: Light / Sepia / Night) ----------

#[derive(Clone, Copy, PartialEq)]
enum Theme {
    Light,
    Sepia,
    Night,
}

impl Theme {
    fn next(self) -> Self {
        match self {
            Theme::Light => Theme::Sepia,
            Theme::Sepia => Theme::Night,
            Theme::Night => Theme::Light,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Theme::Light => "Light",
            Theme::Sepia => "Sepia",
            Theme::Night => "Night",
        }
    }
    fn surround(self) -> Color32 {
        match self {
            Theme::Light => Color32::from_gray(232),
            Theme::Sepia => Color32::from_rgb(226, 214, 186),
            Theme::Night => Color32::from_gray(12),
        }
    }
    fn is_dark(self) -> bool {
        self == Theme::Night
    }
    fn tint(self, rgba: &mut [u8]) {
        match self {
            Theme::Light => {}
            Theme::Sepia => {
                for px in rgba.chunks_exact_mut(4) {
                    px[0] = (px[0] as u32 * 245 / 255) as u8;
                    px[1] = (px[1] as u32 * 232 / 255) as u8;
                    px[2] = (px[2] as u32 * 204 / 255) as u8;
                }
            }
            Theme::Night => {
                for px in rgba.chunks_exact_mut(4) {
                    px[0] = 255 - px[0];
                    px[1] = 255 - px[1];
                    px[2] = 255 - px[2];
                }
            }
        }
    }
}

// ---------- library: books and the folders they were found in ----------
// File: %APPDATA%\pdfbook\library.txt, one record per line, tab separated:
//   B<TAB>opened_unix<TAB>page<TAB>pages<TAB>path
//   F<TAB>folder
// The older progress.txt ("page<TAB>path") is migrated on first load.

#[derive(Clone)]
struct Book {
    path: PathBuf,
    opened: u64, // unix seconds of last open, 0 = never opened
    page: usize, // last page read (0-based)
    pages: usize,
}

impl Book {
    fn title(&self) -> String {
        self.path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default()
    }
}

#[derive(Default)]
struct Library {
    books: Vec<Book>,
    folders: Vec<PathBuf>,
}

fn data_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("APPDATA")?).join("pdfbook");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Library {
    fn load() -> Self {
        let mut lib = Library::default();
        let Some(dir) = data_dir() else { return lib };
        let file = dir.join("library.txt");
        if let Ok(text) = std::fs::read_to_string(&file) {
            for line in text.lines() {
                let parts: Vec<&str> = line.splitn(5, '\t').collect();
                match parts.as_slice() {
                    ["B", opened, page, pages, path] => lib.books.push(Book {
                        path: PathBuf::from(path),
                        opened: opened.parse().unwrap_or(0),
                        page: page.parse().unwrap_or(0),
                        pages: pages.parse().unwrap_or(0),
                    }),
                    ["F", folder] => lib.folders.push(PathBuf::from(folder)),
                    _ => {}
                }
            }
        } else if let Ok(text) = std::fs::read_to_string(dir.join("progress.txt")) {
            // Migrate the old reading-position file.
            for line in text.lines() {
                if let Some((page, path)) = line.split_once('\t') {
                    lib.books.push(Book {
                        path: PathBuf::from(path),
                        opened: 0,
                        page: page.parse().unwrap_or(0),
                        pages: 0,
                    });
                }
            }
        }
        lib
    }

    fn save(&self) {
        let Some(dir) = data_dir() else { return };
        let mut text = String::new();
        for b in &self.books {
            text.push_str(&format!("B\t{}\t{}\t{}\t{}\n", b.opened, b.page, b.pages, b.path.display()));
        }
        for f in &self.folders {
            text.push_str(&format!("F\t{}\n", f.display()));
        }
        let _ = std::fs::write(dir.join("library.txt"), text);
    }

    fn get(&self, path: &Path) -> Option<&Book> {
        self.books.iter().find(|b| b.path == path)
    }

    // Record that a book was opened or read to a page.
    fn touch(&mut self, path: &Path, page: usize, pages: usize) {
        let now = now_unix();
        match self.books.iter_mut().find(|b| b.path == path) {
            Some(b) => {
                b.page = page;
                b.pages = pages;
                b.opened = now;
            }
            None => self.books.push(Book { path: path.to_path_buf(), opened: now, page, pages }),
        }
    }

    // Add PDFs found in the library folders (recursive, bounded).
    fn scan(&mut self) {
        let mut found = Vec::new();
        for folder in self.folders.clone() {
            collect_pdfs(&folder, 0, &mut found);
        }
        let mut changed = false;
        for path in found {
            if !self.books.iter().any(|b| b.path == path) {
                self.books.push(Book { path, opened: 0, page: 0, pages: 0 });
                changed = true;
            }
        }
        if changed {
            self.save();
        }
    }

    // Recently read first, then never-opened books by title.
    fn sorted(&self) -> Vec<Book> {
        let mut v = self.books.clone();
        v.sort_by(|a, b| b.opened.cmp(&a.opened).then_with(|| a.title().to_lowercase().cmp(&b.title().to_lowercase())));
        v
    }
}

fn collect_pdfs(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 5 || out.len() > 5000 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_pdfs(&path, depth + 1, out);
        } else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
            out.push(path);
        }
    }
}

// ---------- text selection ----------

#[derive(Clone)]
struct Selection {
    text: String,
    rects: Vec<PdfRect>, // one per line, PDF points
}

// Index of the character whose box is nearest to the point (0 distance if inside a box).
fn nearest_char(chars: &PdfPageTextChars<'_>, p: (f32, f32)) -> Option<usize> {
    let mut best: Option<(f32, usize)> = None;
    for i in 0..chars.len() {
        let Ok(c) = chars.get(i) else { continue };
        let Ok(r) = c.loose_bounds() else { continue };
        let dx = (r.left().value - p.0).max(0.0).max(p.0 - r.right().value);
        let dy = (r.bottom().value - p.1).max(0.0).max(p.1 - r.top().value);
        let d = dx * dx + dy * dy;
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, i));
            if d == 0.0 {
                break;
            }
        }
    }
    best.map(|(_, i)| i)
}

// Build a selection between two points in PDF page coordinates (origin bottom-left).
fn build_selection(page: &PdfPage, a: (f32, f32), b: (f32, f32)) -> Option<Selection> {
    let text = page.text().ok()?;
    let chars = text.chars();
    let ia = nearest_char(&chars, a)?;
    let ib = nearest_char(&chars, b)?;
    let (lo, hi) = (ia.min(ib), ia.max(ib));

    let mut out = String::new();
    let mut lines: Vec<(f32, f32, f32, f32)> = Vec::new(); // left, bottom, right, top
    for i in lo..=hi {
        let Ok(c) = chars.get(i) else { continue };
        let ch = c.unicode_char().unwrap_or(' ');
        let Ok(r) = c.loose_bounds() else { continue };
        let (l, bt, rt, tp) = (r.left().value, r.bottom().value, r.right().value, r.top().value);
        if ch.is_whitespace() {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            continue;
        }
        let cy = (bt + tp) / 2.0;
        let h = (tp - bt).max(1.0);
        match lines.last_mut() {
            Some(last) if (cy - (last.1 + last.3) / 2.0).abs() < h * 0.5 => {
                last.0 = last.0.min(l);
                last.1 = last.1.min(bt);
                last.2 = last.2.max(rt);
                last.3 = last.3.max(tp);
            }
            _ => {
                if !out.is_empty() && !out.ends_with(' ') {
                    out.push(' '); // new line: keep words apart
                }
                lines.push((l, bt, rt, tp));
            }
        }
        out.push(ch);
    }
    if lines.is_empty() {
        return None;
    }
    let rects = lines
        .into_iter()
        .map(|(l, b, r, t)| PdfRect::new_from_values(b, l, t, r))
        .collect();
    Some(Selection { text: out.trim().to_string(), rects })
}

// Quad points in the order the PDF spec expects for markup annotations:
// (x1,y1) top-left, (x2,y2) top-right, (x3,y3) bottom-left, (x4,y4) bottom-right.
// Any other order draws a self-crossing shape that fills only thin slivers.
fn quad_of(r: &PdfRect) -> PdfQuadPoints {
    let (l, b, rt, t) = (r.left(), r.bottom(), r.right(), r.top());
    PdfQuadPoints::new(l, t, rt, t, l, b, rt, b)
}

// Add a highlight over the selection, plus an optional sticky note at its start.
fn write_annotations(doc: &PdfDocument<'static>, page_idx: usize, sel: &Selection, note: Option<&str>) -> Result<(), String> {
    let mut page = doc.pages().get(page_idx as u16).map_err(|e| format!("page: {e}"))?;

    let (mut l, mut b, mut r, mut t) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for rect in &sel.rects {
        l = l.min(rect.left().value);
        b = b.min(rect.bottom().value);
        r = r.max(rect.right().value);
        t = t.max(rect.top().value);
    }

    {
        let mut hl = page
            .annotations_mut()
            .create_highlight_annotation()
            .map_err(|e| format!("highlight: {e}"))?;
        let yellow = PdfColor::new(255, 221, 60, 255);
        let _ = hl.set_stroke_color(yellow);
        let _ = hl.set_fill_color(yellow);
        hl.set_bounds(PdfRect::new_from_values(b, l, t, r))
            .map_err(|e| format!("highlight bounds: {e}"))?;
        for rect in &sel.rects {
            hl.attachment_points_mut()
                .create_attachment_point_at_end(quad_of(rect))
                .map_err(|e| format!("highlight quad: {e}"))?;
        }
    }

    if let Some(text) = note {
        let mut ann = page
            .annotations_mut()
            .create_text_annotation(text)
            .map_err(|e| format!("note: {e}"))?;
        let s = 18.0; // sticky-note icon at the top-left of the selection
        ann.set_bounds(PdfRect::new_from_values(t - s, l, t, l + s))
            .map_err(|e| format!("note bounds: {e}"))?;
    }
    Ok(())
}

// ---------- app state ----------

const ZOOM_STEPS: [f32; 6] = [0.75, 1.0, 1.25, 1.5, 1.75, 2.0];

#[derive(Clone, Copy, PartialEq)]
enum View {
    Reader,
    Library,
}

struct App {
    // Leaked once at startup so documents can borrow it for 'static.
    pdfium: Option<&'static Pdfium>,
    init_error: Option<String>,
    doc: Option<PdfDocument<'static>>,
    path: Option<PathBuf>,
    page: usize,
    page_count: usize,
    theme: Theme,
    zoom_idx: usize,
    chrome: bool, // tap the page to show/hide controls
    view: View,
    lib: Library,
    search: String,
    // (page, target width px, theme) -> texture
    cache_key: Option<(usize, u32, Theme)>,
    texture: Option<egui::TextureHandle>,
    reset_scroll: bool,
    status: String,
    // Selection on the current page, and the drag anchor in PDF points.
    sel: Option<Selection>,
    anchor: Option<(f32, f32)>,
    note_draft: Option<String>,
}

impl App {
    fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let (pdfium, init_error) = match bind_pdfium() {
            Ok(p) => (Some(&*Box::leak(Box::new(p))), None),
            Err(e) => (None, Some(e)),
        };
        let mut lib = Library::load();
        lib.scan();
        Self {
            pdfium,
            init_error,
            doc: None,
            path: None,
            page: 0,
            page_count: 0,
            theme: Theme::Night,
            zoom_idx: 1,
            chrome: true,
            view: View::Library,
            lib,
            search: String::new(),
            cache_key: None,
            texture: None,
            reset_scroll: false,
            status: String::new(),
            sel: None,
            anchor: None,
            note_draft: None,
        }
    }

    fn open(&mut self, path: PathBuf) {
        let Some(pdfium) = self.pdfium else { return };
        match pdfium.load_pdf_from_file(&path, None) {
            Ok(doc) => {
                self.page_count = doc.pages().len() as usize;
                self.page = self
                    .lib
                    .get(&path)
                    .map(|b| b.page)
                    .unwrap_or(0)
                    .min(self.page_count.saturating_sub(1));
                self.doc = Some(doc);
                self.path = Some(path);
                self.cache_key = None;
                self.reset_scroll = true;
                self.sel = None;
                self.anchor = None;
                self.status.clear();
                self.view = View::Reader;
                self.remember();
            }
            Err(e) => self.status = format!("Cannot open: {e}"),
        }
    }

    // Save the reading position and bring the book to the top of the library.
    fn remember(&mut self) {
        if let Some(p) = self.path.clone() {
            self.lib.touch(&p, self.page, self.page_count);
            self.lib.save();
        }
    }

    fn jump(&mut self, page: usize) {
        if self.doc.is_none() {
            return;
        }
        let new = page.min(self.page_count.saturating_sub(1));
        if new != self.page {
            self.page = new;
            self.reset_scroll = true;
            self.sel = None;
            self.anchor = None;
            self.note_draft = None;
            self.remember();
        }
    }

    fn go(&mut self, delta: i64) {
        self.jump((self.page as i64 + delta).max(0) as usize);
    }

    fn zoom(&self) -> f32 {
        ZOOM_STEPS[self.zoom_idx]
    }

    fn page_size(&self) -> Option<(f32, f32)> {
        let doc = self.doc.as_ref()?;
        let page = doc.pages().get(self.page as u16).ok()?;
        Some((page.width().value, page.height().value))
    }

    // Re-render the page only when page, width, or theme changed.
    fn ensure_texture(&mut self, ctx: &egui::Context, width_px: u32) {
        let key = (self.page, width_px, self.theme);
        if self.cache_key == Some(key) {
            return;
        }
        let Some(doc) = self.doc.as_ref() else { return };
        let theme = self.theme;
        let page_idx = self.page;
        let rendered = (|| -> Result<egui::ColorImage, PdfiumError> {
            let page = doc.pages().get(page_idx as u16)?;
            let cfg = PdfRenderConfig::new()
                .set_target_width(width_px as i32)
                .set_maximum_height(10000)
                .render_annotations(true); // show saved highlights and notes
            let bitmap = page.render_with_config(&cfg)?;
            let (w, h) = (bitmap.width() as usize, bitmap.height() as usize);
            let mut rgba = bitmap.as_rgba_bytes();
            theme.tint(&mut rgba);
            Ok(egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba))
        })();
        match rendered {
            Ok(img) => {
                self.texture = Some(ctx.load_texture("page", img, egui::TextureOptions::LINEAR));
                self.cache_key = Some(key);
            }
            Err(e) => self.status = format!("Render error: {e}"),
        }
    }

    fn apply_visuals(&self, ctx: &egui::Context) {
        let mut v = if self.theme.is_dark() { egui::Visuals::dark() } else { egui::Visuals::light() };
        let chrome = match self.theme {
            Theme::Night => Color32::from_gray(28),
            Theme::Sepia => Color32::from_rgb(240, 232, 212),
            Theme::Light => Color32::from_gray(248),
        };
        v.panel_fill = chrome;
        v.window_fill = chrome;
        ctx.set_visuals(v);
    }

    // Write highlight (and note) into the PDF file on disk.
    // pdfium holds the file open, so save a temp copy, close the document, replace
    // the file, and reopen at the same page.
    fn persist(&mut self) -> Result<(), String> {
        let path = self.path.clone().ok_or("no book open")?;
        let page = self.page;
        let tmp = path.with_extension("pdf.tmp");
        {
            let doc = self.doc.as_ref().ok_or("no book open")?;
            doc.save_to_file(&tmp).map_err(|e| format!("save failed: {e}"))?;
        }
        self.remember();
        self.doc = None;
        let renamed = std::fs::rename(&tmp, &path);
        self.open(path);
        self.jump(page);
        renamed.map_err(|e| format!("could not replace the PDF (is it open elsewhere?): {e}"))
    }

    fn commit(&mut self, note: Option<&str>) {
        let Some(sel) = self.sel.clone() else { return };
        let result = match self.doc.as_ref() {
            Some(doc) => write_annotations(doc, self.page, &sel, note),
            None => Err("no book open".to_string()),
        }
        .and_then(|_| self.persist());
        self.status = match result {
            Ok(()) => match note {
                Some(_) => "Highlight and note saved to PDF".into(),
                None => "Highlight saved to PDF".into(),
            },
            Err(e) => e,
        };
        self.sel = None;
    }

    fn add_folder(&mut self) {
        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
            if !self.lib.folders.contains(&folder) {
                self.lib.folders.push(folder);
            }
            self.lib.scan();
            self.lib.save();
        }
    }
}

fn bind_pdfium() -> Result<Pdfium, String> {
    // Look for pdfium.dll next to the exe first, then in the current dir.
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            dirs.push(d.to_path_buf());
        }
    }
    dirs.push(PathBuf::from("."));
    let mut last_err = String::new();
    for d in dirs {
        let lib = Pdfium::pdfium_platform_library_name_at_path(&d);
        match Pdfium::bind_to_library(&lib) {
            Ok(b) => return Ok(Pdfium::new(b)),
            Err(e) => last_err = format!("{}: {e}", lib.display()),
        }
    }
    Err(format!("pdfium.dll not found next to the exe ({last_err})"))
}

// Screen position -> PDF page coordinates, given the rect the page image occupies.
fn screen_to_pdf(p: Pos2, img: Rect, pw: f32, ph: f32) -> (f32, f32) {
    let x = (p.x - img.left()) / img.width() * pw;
    let y = ph - (p.y - img.top()) / img.height() * ph;
    (x, y)
}

// PDF rect -> screen rect within the page image.
fn pdf_to_screen(r: &PdfRect, img: Rect, pw: f32, ph: f32) -> Rect {
    let x0 = img.left() + r.left().value / pw * img.width();
    let x1 = img.left() + r.right().value / pw * img.width();
    let y0 = img.top() + (ph - r.top().value) / ph * img.height();
    let y1 = img.top() + (ph - r.bottom().value) / ph * img.height();
    Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1))
}

#[derive(Clone, Copy)]
enum PageEvent {
    Start((f32, f32)),
    Drag((f32, f32)),
    Tap,
}

// ---------- UI ----------

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.apply_visuals(ctx);

        // Keyboard shortcuts (Apple Books-like)
        let k = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowLeft) || i.key_pressed(egui::Key::PageUp),
                i.key_pressed(egui::Key::ArrowRight) || i.key_pressed(egui::Key::PageDown) || i.key_pressed(egui::Key::Space),
                i.modifiers.command && i.key_pressed(egui::Key::O),
                i.key_pressed(egui::Key::T),
                i.key_pressed(egui::Key::H) && !i.modifiers.command,
                i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals),
                i.key_pressed(egui::Key::Minus),
                i.key_pressed(egui::Key::Home),
                i.key_pressed(egui::Key::End),
                i.modifiers.command && i.key_pressed(egui::Key::C),
                i.modifiers.command && i.key_pressed(egui::Key::N),
                i.key_pressed(egui::Key::Escape),
                i.modifiers.command && i.key_pressed(egui::Key::L),
            )
        });
        let (prev_key, next_key, open_key, theme_key, chrome_key, zoom_in, zoom_out, home, end, copy_key, note_key, esc_key, lib_key) = k;
        if self.view == View::Reader {
            if prev_key {
                self.go(-1);
            }
            if next_key {
                self.go(1);
            }
            if home {
                self.jump(0);
            }
            if end && self.page_count > 0 {
                self.jump(self.page_count - 1);
            }
            if chrome_key {
                self.chrome = !self.chrome;
            }
            if zoom_in && self.zoom_idx + 1 < ZOOM_STEPS.len() {
                self.zoom_idx += 1;
            }
            if zoom_out && self.zoom_idx > 0 {
                self.zoom_idx -= 1;
            }
            if copy_key {
                if let Some(sel) = &self.sel {
                    ctx.copy_text(sel.text.clone());
                    self.status = "Copied".into();
                }
            }
            if note_key && self.sel.is_some() {
                self.note_draft = Some(String::new());
            }
        }
        if theme_key {
            self.theme = self.theme.next();
        }
        if esc_key {
            self.sel = None;
            self.note_draft = None;
        }
        if lib_key {
            self.view = if self.view == View::Library { View::Reader } else { View::Library };
            if self.view == View::Library {
                self.lib.scan();
            }
        }

        // Drag & drop a PDF anywhere on the window.
        let dropped = ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone()));
        if let Some(p) = dropped {
            if p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
                self.open(p);
            }
        }

        let mut open_clicked = open_key;
        let mut library_clicked = false;
        let mut do_highlight = false;
        let mut do_note = false;
        let mut add_folder_clicked = false;

        // ----- top bar -----
        if self.view == View::Library {
            egui::TopBottomPanel::top("top").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if self.doc.is_some() && ui.button("< Back").clicked() {
                        self.view = View::Reader;
                    }
                    ui.label(RichText::new("Library").strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Open file").clicked() {
                            open_clicked = true;
                        }
                        if ui.button("Add folder").clicked() {
                            add_folder_clicked = true;
                        }
                    });
                });
                ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("Search books")
                        .desired_width(f32::INFINITY),
                );
            });
        } else if self.chrome {
            egui::TopBottomPanel::top("top").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Open").on_hover_text("Ctrl+O").clicked() {
                        open_clicked = true;
                    }
                    if ui.button("Library").on_hover_text("Ctrl+L").clicked() {
                        library_clicked = true;
                    }
                    let title = self.path.as_ref().map(|p| Book { path: p.clone(), opened: 0, page: 0, pages: 0 }.title()).unwrap_or_else(|| "No book".into());
                    // Leave room on the right for the +, -, and theme buttons.
                    let w = (ui.available_width() - 210.0).max(40.0);
                    ui.add_sized([w, 18.0], egui::Label::new(RichText::new(title).strong()).truncate());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("+").on_hover_text("Larger text (+)").clicked() && self.zoom_idx + 1 < ZOOM_STEPS.len() {
                            self.zoom_idx += 1;
                        }
                        if ui.button("-").on_hover_text("Smaller text (-)").clicked() && self.zoom_idx > 0 {
                            self.zoom_idx -= 1;
                        }
                        if ui.button(self.theme.name()).on_hover_text("Theme (T)").clicked() {
                            self.theme = self.theme.next();
                        }
                    });
                });
                // Selection actions
                if self.sel.is_some() {
                    ui.horizontal(|ui| {
                        if ui.button("Copy").on_hover_text("Ctrl+C").clicked() {
                            if let Some(sel) = &self.sel {
                                ctx.copy_text(sel.text.clone());
                                self.status = "Copied".into();
                            }
                        }
                        if ui.button("Highlight").clicked() {
                            do_highlight = true;
                        }
                        if ui.button("Note").on_hover_text("Ctrl+N").clicked() {
                            do_note = true;
                        }
                        if ui.button("Clear").on_hover_text("Esc").clicked() {
                            self.sel = None;
                        }
                    });
                }
            });

            // Progress scrubber and page counter (Apple Books' "page x of y").
            egui::TopBottomPanel::bottom("bottom").show(ctx, |ui| {
                if self.page_count > 0 {
                    let mut p = self.page;
                    let pct = (self.page + 1) as f32 * 100.0 / self.page_count as f32;
                    ui.horizontal(|ui| {
                        if ui.button("<").on_hover_text("Previous (Left)").clicked() {
                            p = p.saturating_sub(1);
                        }
                        ui.spacing_mut().slider_width = (ui.available_width() - 60.0).max(40.0);
                        ui.add(egui::Slider::new(&mut p, 0..=self.page_count - 1).show_value(false));
                        if ui.button(">").on_hover_text("Next (Right)").clicked() {
                            p = (p + 1).min(self.page_count - 1);
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("Page {} of {}", self.page + 1, self.page_count)).small());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(format!("{pct:.0}%")).small());
                        });
                    });
                    if p != self.page {
                        self.jump(p);
                    }
                }
                if !self.status.is_empty() {
                    ui.label(RichText::new(&self.status).small().weak());
                }
            });
        } else if !self.status.is_empty() {
            egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
                ui.label(RichText::new(&self.status).small().weak());
            });
        }

        if library_clicked {
            self.view = View::Library;
            self.lib.scan();
        }
        if add_folder_clicked {
            self.add_folder();
        }
        if open_clicked {
            if let Some(p) = rfd::FileDialog::new().add_filter("PDF", &["pdf"]).pick_file() {
                self.open(p);
            }
        }
        if do_highlight {
            self.commit(None);
        }
        if do_note {
            self.note_draft = Some(String::new());
        }

        // ----- note dialog -----
        if let Some(mut draft) = self.note_draft.take() {
            let mut keep = true;
            let mut save = false;
            egui::Window::new("Note on selection")
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    if let Some(sel) = &self.sel {
                        ui.label(RichText::new(format!("\"{}\"", preview(&sel.text, 90))).small().italics());
                    }
                    ui.add(
                        egui::TextEdit::multiline(&mut draft)
                            .desired_rows(4)
                            .desired_width(280.0)
                            .hint_text("Write your note"),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Save").clicked() {
                            save = true;
                        }
                        if ui.button("Cancel").clicked() {
                            keep = false;
                        }
                    });
                });
            if save && !draft.trim().is_empty() {
                let text = draft.trim().to_string();
                self.commit(Some(&text));
                keep = false;
            }
            if keep && self.sel.is_some() {
                self.note_draft = Some(draft);
            }
        }

        // ----- central panel -----
        match self.view {
            View::Library => self.library_view(ctx),
            View::Reader => self.reader_view(ctx),
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.remember();
    }
}

impl App {
    fn library_view(&mut self, ctx: &egui::Context) {
        let mut open_path: Option<PathBuf> = None;
        let query = self.search.trim().to_lowercase();
        let rows: Vec<(PathBuf, String, String)> = self
            .lib
            .sorted()
            .into_iter()
            .filter(|b| query.is_empty() || b.title().to_lowercase().contains(&query))
            .map(|b| {
                let sub = if b.pages > 0 && b.page > 0 {
                    format!("Page {} of {} · {:.0}%", b.page + 1, b.pages, (b.page + 1) as f32 * 100.0 / b.pages as f32)
                } else if b.opened > 0 {
                    "Opened".to_string()
                } else {
                    "Not started".to_string()
                };
                (b.path.clone(), b.title(), sub)
            })
            .collect();
        let total = self.lib.books.len();
        let folders = self.lib.folders.len();

        egui::CentralPanel::default().show(ctx, |ui| {
            if total == 0 {
                ui.add_space(20.0);
                ui.label(RichText::new("No books yet.").strong());
                ui.label(RichText::new("Click Add folder to scan a folder of PDFs, or Open file.").small().weak());
                return;
            }
            ui.label(RichText::new(format!("{} books · {} folders", total, folders)).small().weak());
            ui.separator();
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                if rows.is_empty() {
                    ui.label(RichText::new("No matches").weak());
                }
                for (path, title, sub) in rows {
                    let resp = ui.add(egui::Label::new(RichText::new(title).strong()).sense(Sense::click()).truncate());
                    ui.label(RichText::new(sub).small().weak());
                    ui.add_space(4.0);
                    ui.separator();
                    if resp.clicked() {
                        open_path = Some(path);
                    }
                }
            });
        });

        if let Some(p) = open_path {
            self.open(p);
        }
    }

    fn reader_view(&mut self, ctx: &egui::Context) {
        if let Some(e) = self.init_error.clone() {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.colored_label(Color32::RED, e);
            });
            return;
        }

        let mut page_events: Vec<PageEvent> = Vec::new();
        let page_size = self.page_size();
        let sel_rects: Vec<PdfRect> = self.sel.as_ref().map(|s| s.rects.clone()).unwrap_or_default();

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(self.theme.surround()))
            .show(ctx, |ui| {
                if self.doc.is_none() {
                    ui.centered_and_justified(|ui| {
                        ui.label(RichText::new("Pick a book from the Library, or press Open").weak());
                    });
                    return;
                }

                // Render at on-screen width * zoom, in physical pixels, for sharp text.
                let ppp = ctx.pixels_per_point();
                let margin = 12.0;
                let page_w = (ui.available_width() - 2.0 * margin).max(80.0) * self.zoom();
                let width_px = (page_w * ppp).max(100.0) as u32;
                self.ensure_texture(ctx, width_px);

                let reset = std::mem::take(&mut self.reset_scroll);
                if let (Some(tex), Some((pw, ph))) = (self.texture.clone(), page_size) {
                    let mut area = egui::ScrollArea::both()
                        .auto_shrink([false, false])
                        .drag_to_scroll(false); // drag selects text instead
                    if reset {
                        area = area.vertical_scroll_offset(0.0).horizontal_scroll_offset(0.0);
                    }
                    area.show(ui, |ui| {
                        ui.add_space(margin);
                        ui.horizontal(|ui| {
                            ui.add_space(margin);
                            let size = tex.size_vec2();
                            let h = page_w * size.y / size.x;
                            let resp = ui.add(
                                egui::Image::new((tex.id(), egui::vec2(page_w, h))).sense(Sense::click_and_drag()),
                            );
                            let img = resp.rect;
                            if resp.drag_started() {
                                if let Some(p) = resp.interact_pointer_pos() {
                                    page_events.push(PageEvent::Start(screen_to_pdf(p, img, pw, ph)));
                                }
                            } else if resp.dragged() {
                                if let Some(p) = resp.interact_pointer_pos() {
                                    page_events.push(PageEvent::Drag(screen_to_pdf(p, img, pw, ph)));
                                }
                            } else if resp.clicked() {
                                page_events.push(PageEvent::Tap);
                            }
                            for r in &sel_rects {
                                let sr = pdf_to_screen(r, img, pw, ph);
                                ui.painter().rect_filled(sr, 2.0, Color32::from_rgba_unmultiplied(70, 130, 255, 90));
                            }
                        });
                        ui.add_space(margin);
                    });
                }
            });

        // Apply page interactions after the UI pass.
        for ev in page_events {
            match ev {
                PageEvent::Start(p) => {
                    self.anchor = Some(p);
                    self.sel = None;
                }
                PageEvent::Drag(p) => {
                    if let (Some(a), Some(doc)) = (self.anchor, self.doc.as_ref()) {
                        if let Ok(page) = doc.pages().get(self.page as u16) {
                            self.sel = build_selection(&page, a, p);
                        }
                    }
                }
                PageEvent::Tap => {
                    if self.sel.is_some() {
                        self.sel = None; // tap clears the selection first
                    } else {
                        self.chrome = !self.chrome; // then tap toggles controls
                    }
                }
            }
        }
    }
}

fn preview(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max).collect();
        format!("{cut}...")
    }
}

// ---------- self-test ----------
// Lists highlight and note annotations per page of a saved PDF.
fn inspect(path: &str) -> Result<String, String> {
    let pdfium: &'static Pdfium = Box::leak(Box::new(bind_pdfium()?));
    let doc = pdfium.load_pdf_from_file(path, None).map_err(|e| format!("open: {e}"))?;
    let mut out = format!("file: {path}\npages: {}\n", doc.pages().len());
    let (mut total_hl, mut total_notes) = (0, 0);
    for idx in 0..doc.pages().len() {
        let page = doc.pages().get(idx).map_err(|e| format!("page: {e}"))?;
        let (mut hl, mut notes) = (0, 0);
        let mut texts = Vec::new();
        for ann in page.annotations().iter() {
            match ann.annotation_type() {
                PdfPageAnnotationType::Highlight => hl += 1,
                PdfPageAnnotationType::Text => {
                    notes += 1;
                    if let Some(c) = ann.contents() {
                        texts.push(c);
                    }
                }
                _ => {}
            }
        }
        if hl + notes > 0 {
            out.push_str(&format!("page {}: highlights={hl} notes={notes} note_text={:?}\n", idx + 1, texts));
        }
        total_hl += hl;
        total_notes += notes;
    }
    out.push_str(&format!("TOTAL highlights={total_hl} notes={total_notes}\n"));
    Ok(out)
}

// Self-test: select text on the first page with enough text, writes a highlight and a note,
// saves, reopens, and checks the annotations are there and render (yellow pixels).
fn selftest(path: &str) -> Result<String, String> {
    let pdfium: &'static Pdfium = Box::leak(Box::new(bind_pdfium()?));
    let work = std::env::temp_dir().join("pdfbook_selftest_in.pdf");
    let saved = std::env::temp_dir().join("pdfbook_selftest_out.pdf");
    std::fs::copy(path, &work).map_err(|e| format!("copy: {e}"))?;

    let doc = pdfium.load_pdf_from_file(&work, None).map_err(|e| format!("open: {e}"))?;
    let mut target = None;
    for idx in 0..doc.pages().len().min(40) {
        let page = doc.pages().get(idx).map_err(|e| format!("page: {e}"))?;
        if page.text().map(|t| t.chars().len() > 60).unwrap_or(false) {
            target = Some(idx as usize);
            break;
        }
    }
    let target = target.ok_or("no page with text found")?;

    let sel = {
        let page = doc.pages().get(target as u16).map_err(|e| format!("page: {e}"))?;
        let text = page.text().map_err(|e| format!("text: {e}"))?;
        let chars = text.chars();
        let b0 = chars.get(0).and_then(|c| c.loose_bounds()).map_err(|e| format!("char0: {e}"))?;
        let b1 = chars.get(40).and_then(|c| c.loose_bounds()).map_err(|e| format!("char40: {e}"))?;
        let a = (b0.left().value, b0.bottom().value + 1.0);
        let b = (b1.right().value, b1.top().value - 1.0);
        build_selection(&page, a, b).ok_or("no selection built")?
    };
    let mut report = format!("page: {}\nselected text: {:?}\nlines: {}\n", target + 1, sel.text, sel.rects.len());

    write_annotations(&doc, target, &sel, Some("selftest note")).map_err(|e| format!("write: {e}"))?;
    doc.save_to_file(&saved).map_err(|e| format!("save: {e}"))?;
    drop(doc);

    let doc2 = pdfium.load_pdf_from_file(&saved, None).map_err(|e| format!("reopen: {e}"))?;
    let page2 = doc2.pages().get(target as u16).map_err(|e| format!("page2: {e}"))?;
    let (mut hl, mut notes) = (0, 0);
    for ann in page2.annotations().iter() {
        match ann.annotation_type() {
            PdfPageAnnotationType::Highlight => hl += 1,
            PdfPageAnnotationType::Text => notes += 1,
            _ => {}
        }
    }
    report.push_str(&format!("reopened: highlights={hl} notes={notes}\n"));

    let bmp = page2
        .render_with_config(&PdfRenderConfig::new().set_target_width(800).set_maximum_height(4000).render_annotations(true))
        .map_err(|e| format!("render: {e}"))?;
    let rgba = bmp.as_rgba_bytes();
    let yellow = rgba
        .chunks_exact(4)
        .filter(|p| p[0] > 200 && p[1] > 180 && p[2] < 170 && p[0] as i32 - p[2] as i32 > 60)
        .count();
    report.push_str(&format!("rendered yellow pixels with annotations: {yellow}\n"));
    let text2 = page2.text().map(|t| t.all()).unwrap_or_default();
    report.push_str(&format!("text still extractable: {}\n", !text2.is_empty()));
    report.push_str(&format!("output: {}\n", saved.display()));

    if hl == 0 || notes == 0 || yellow == 0 {
        return Err(format!("annotations missing or not rendered\n{report}"));
    }
    Ok(format!("SELFTEST OK\n{report}"))
}
