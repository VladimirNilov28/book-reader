// PDF Book: picture-in-picture PDF reader with a library, built with Dioxus (desktop).
// Engine: PDFium (pdf.rs). Library: library.rs. Highlights and notes are written into the PDF.
// Usage: pdfbook_dx.exe [file.pdf]
//        pdfbook_dx.exe --selftest <file.pdf>
//        pdfbook_dx.exe --inspect <file.pdf>

#![windows_subsystem = "windows"]

mod library;
mod pdf;

use dioxus::desktop::{Config, LogicalSize, WindowBuilder};
use dioxus::html::{MountedData, MountedEvent};
use dioxus::prelude::*;
use icons::{
    ArrowLeft, ChevronLeft, ChevronRight, Copy as CopyIcon, FolderPlus, Highlighter,
    Library as LibraryIcon, Moon, Palette, Pencil, Search, StickyNote, Sun, Trash2, Upload, X, ZoomIn, ZoomOut,
};
use library::{Book, Library};
use pdf::{Selection, Theme};
use pdfium_render::prelude::*;
use std::path::PathBuf;
use std::rc::Rc;

const ZOOM_STEPS: [f64; 6] = [0.75, 1.0, 1.25, 1.5, 1.75, 2.0];

#[derive(Clone, Copy, PartialEq)]
enum View {
    Reader,
    Library,
}

// All app state. Signals are Copy, so handlers capture this struct by value.
#[derive(Clone, Copy, PartialEq)]
struct St {
    pd: Signal<Result<&'static Pdfium, String>>,
    lib: Signal<Library>,
    view: Signal<View>,
    search: Signal<String>,
    status: Signal<String>,
    doc: Signal<Option<Rc<PdfDocument<'static>>>>,
    path: Signal<Option<PathBuf>>,
    page: Signal<usize>,
    count: Signal<usize>,
    theme: Signal<Theme>,
    zoom: Signal<usize>,
    chrome: Signal<bool>,
    img: Signal<String>,
    psize: Signal<(f32, f32)>,
    sel: Signal<Option<Selection>>,
    anchor: Signal<Option<(f32, f32)>>,
    down: Signal<Option<(f64, f64)>>,
    moved: Signal<bool>,
    note: Signal<Option<String>>,
    confirm: Signal<Option<PathBuf>>,
    rename: Signal<Option<(PathBuf, String)>>,
    box_size: Signal<(f64, f64)>,
    box_mount: Signal<Option<Rc<MountedData>>>,
}

impl St {
    fn render_width(self) -> u32 {
        (900.0 * ZOOM_STEPS[*self.zoom.peek()]) as u32
    }

    // Re-render the current page image (after page, theme, or zoom changes).
    fn refresh(self) {
        let doc = self.doc.peek().clone();
        let Some(doc) = doc else { return };
        let page = *self.page.peek();
        let theme = *self.theme.peek();
        match pdf::render_page(&doc, page, self.render_width(), theme) {
            Ok((url, size)) => {
                self.img.clone().set(url);
                self.psize.clone().set(size);
            }
            Err(e) => self.status.clone().set(e),
        }
    }

    fn remember(self) {
        let path = self.path.peek().clone();
        if let Some(p) = path {
            let (page, count) = (*self.page.peek(), *self.count.peek());
            let mut lib = self.lib;
            lib.write().touch(&p, page, count);
            lib.peek().save();
        }
    }

    fn scroll_top(self) {
        let _ = document::eval("const r=document.querySelector('.reader'); if (r) r.scrollTop = 0;");
    }

    fn open(self, path: PathBuf) {
        let pd = match self.pd.peek().clone() {
            Ok(p) => p,
            Err(e) => {
                self.status.clone().set(e);
                return;
            }
        };
        match pdf::open_doc(pd, &path) {
            Ok(doc) => {
                let count = doc.pages().len() as usize;
                let saved = self.lib.peek().get(&path).map(|b| b.page).unwrap_or(0);
                self.count.clone().set(count);
                self.page.clone().set(saved.min(count.saturating_sub(1)));
                self.doc.clone().set(Some(Rc::new(doc)));
                self.path.clone().set(Some(path));
                self.sel.clone().set(None);
                self.anchor.clone().set(None);
                self.status.clone().set(String::new());
                self.view.clone().set(View::Reader);
                self.remember();
                self.refresh();
                self.scroll_top();
            }
            Err(e) => self.status.clone().set(e),
        }
    }

    fn jump(self, p: usize) {
        if self.doc.peek().is_none() {
            return;
        }
        let count = *self.count.peek();
        let new = p.min(count.saturating_sub(1));
        if new != *self.page.peek() {
            self.page.clone().set(new);
            self.sel.clone().set(None);
            self.anchor.clone().set(None);
            self.note.clone().set(None);
            self.remember();
            self.refresh();
            self.scroll_top();
        }
    }

    fn go(self, delta: i64) {
        let cur = *self.page.peek() as i64;
        self.jump((cur + delta).max(0) as usize);
    }

    // Path of the most recently read book, if any.
    fn last_read(self) -> Option<PathBuf> {
        self.lib.peek().sorted().into_iter().find(|b| b.opened > 0).map(|b| b.path)
    }

    // Back from the library: return to the open book, or reopen the last one read.
    fn back(self) {
        if self.doc.peek().is_some() {
            self.view.clone().set(View::Reader);
        } else if let Some(p) = self.last_read() {
            self.open(p);
        }
    }

    // Write highlight (and note) into the PDF file. pdfium keeps the file open, so:
    // save a temp copy, close the document, replace the file, reopen at the same page.
    fn commit(self, note: Option<String>) {
        let sel = self.sel.peek().clone();
        let Some(sel) = sel else { return };
        let doc = self.doc.peek().clone();
        let Some(doc) = doc else { return };
        let path = self.path.peek().clone();
        let Some(path) = path else { return };
        let page = *self.page.peek();
        let tmp = path.with_extension("pdf.tmp");

        let result = pdf::write_annotations(&doc, page, &sel, note.as_deref())
            .and_then(|_| doc.save_to_file(&tmp).map_err(|e| format!("save failed: {e}")));
        if let Err(e) = result {
            self.status.clone().set(e);
            return;
        }
        drop(doc);
        self.doc.clone().set(None);
        let renamed = std::fs::rename(&tmp, &path);
        self.open(path);
        self.jump(page);
        self.status.clone().set(match (renamed, note.is_some()) {
            (Err(e), _) => format!("Could not replace the PDF (open elsewhere?): {e}"),
            (Ok(()), true) => "Highlight and note saved to PDF".into(),
            (Ok(()), false) => "Highlight saved to PDF".into(),
        });
        self.sel.clone().set(None);
    }

    async fn measure_box(self) {
        let m = self.box_mount.peek().clone();
        if let Some(m) = m {
            if let Ok(r) = m.get_client_rect().await {
                self.box_size.clone().set((r.size.width, r.size.height));
            }
        }
    }
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match argv.first().map(String::as_str) {
        Some("--selftest") => {
            let report = match argv.get(1) {
                Some(p) => pdf::selftest(p).unwrap_or_else(|e| format!("SELFTEST FAILED: {e}")),
                None => "usage: --selftest <file.pdf>".into(),
            };
            let _ = std::fs::write(std::env::temp_dir().join("pdfbook_selftest.txt"), &report);
            return;
        }
        Some("--inspect") => {
            let report = match argv.get(1) {
                Some(p) => pdf::inspect(p).unwrap_or_else(|e| format!("INSPECT FAILED: {e}")),
                None => "usage: --inspect <file.pdf>".into(),
            };
            let _ = std::fs::write(std::env::temp_dir().join("pdfbook_inspect.txt"), &report);
            return;
        }
        _ => {}
    }

    let window = WindowBuilder::new()
        .with_title("PDF Book")
        .with_inner_size(LogicalSize::new(380.0, 560.0))
        .with_min_inner_size(LogicalSize::new(260.0, 300.0))
        .with_always_on_top(true);
    dioxus::LaunchBuilder::desktop()
        .with_cfg(Config::new().with_window(window).with_menu(None))
        .launch(App);
}

#[component]
fn App() -> Element {
    let st = St {
        pd: use_signal(|| {
            pdf::bind_pdfium().map(|p| {
                let leaked: &'static Pdfium = Box::leak(Box::new(p));
                leaked
            })
        }),
        lib: use_signal(|| {
            let mut lib = Library::load();
            lib.scan();
            lib
        }),
        view: use_signal(|| View::Library),
        search: use_signal(String::new),
        status: use_signal(String::new),
        doc: use_signal(|| None),
        path: use_signal(|| None),
        page: use_signal(|| 0usize),
        count: use_signal(|| 0usize),
        theme: use_signal(|| Theme::Night),
        zoom: use_signal(|| 1usize),
        chrome: use_signal(|| true),
        img: use_signal(String::new),
        psize: use_signal(|| (612.0f32, 792.0f32)),
        sel: use_signal(|| None),
        anchor: use_signal(|| None),
        down: use_signal(|| None),
        moved: use_signal(|| false),
        note: use_signal(|| None),
        confirm: use_signal(|| None),
        rename: use_signal(|| None),
        box_size: use_signal(|| (1.0f64, 1.0f64)),
        box_mount: use_signal(|| None),
    };

    // Open a PDF given on the command line.
    use_hook(move || {
        if let Some(p) = std::env::args().nth(1) {
            if p.to_lowercase().ends_with(".pdf") {
                spawn(async move { st.open(PathBuf::from(p)) });
            }
        }
    });

    let theme = *st.theme.read();
    let view = *st.view.read();
    let chrome = *st.chrome.read();
    let zoom_idx = *st.zoom.read();
    let zoom_pct = ZOOM_STEPS[zoom_idx] * 100.0;
    let has_doc = st.doc.read().is_some();
    let has_last = st.lib.read().books.iter().any(|b| b.opened > 0);
    let page = *st.page.read();
    let count = *st.count.read();
    let status = st.status.read().clone();
    let title = st
        .path
        .read()
        .as_ref()
        .map(|p| st.lib.read().title_for(p))
        .unwrap_or_else(|| "No book".into());
    let sel = st.sel.read().clone();
    let confirm = st.confirm.read().clone();
    let rename_now = st.rename.read().clone();
    let confirm_name = confirm
        .as_ref()
        .map(|p| st.lib.read().title_for(p))
        .unwrap_or_default();
    let pct = if count > 0 { (page + 1) as f64 * 100.0 / count as f64 } else { 0.0 };

    // Selection rectangles as percentages of the page image.
    let (pw, ph) = *st.psize.read();
    let overlays: Vec<(f32, f32, f32, f32)> = sel
        .as_ref()
        .map(|s| {
            s.rects
                .iter()
                .map(|r| {
                    let l = r.left().value / pw * 100.0;
                    let rt = r.right().value / pw * 100.0;
                    let top = (ph - r.top().value) / ph * 100.0;
                    let bot = (ph - r.bottom().value) / ph * 100.0;
                    (l, top, rt - l, bot - top)
                })
                .collect()
        })
        .unwrap_or_default();

    rsx! {
        style { {CSS} }
        div {
            class: "app {theme.class()}",
            tabindex: "0",
            autofocus: true,
            onkeydown: move |e: KeyboardEvent| {
                let ctrl = e.modifiers().ctrl() || e.modifiers().meta();
                let key = e.key();
                // While a dialog is open, keys belong to it.
                if st.rename.peek().is_some() {
                    if key == Key::Escape {
                        st.rename.clone().set(None);
                    }
                    return;
                }
                if st.confirm.peek().is_some() {
                    if key == Key::Escape {
                        st.confirm.clone().set(None);
                    }
                    return;
                }
                // While the note dialog is open, keys belong to the text box.
                if st.note.peek().is_some() {
                    if key == Key::Escape {
                        st.note.clone().set(None);
                    }
                    return;
                }
                if *st.view.peek() == View::Reader {
                    match key {
                        Key::ArrowLeft | Key::PageUp => st.go(-1),
                        Key::ArrowRight | Key::PageDown => st.go(1),
                        Key::Home => st.jump(0),
                        Key::End => {
                            let c = *st.count.peek();
                            if c > 0 {
                                st.jump(c - 1);
                            }
                        }
                        Key::Escape => {
                            st.sel.clone().set(None);
                            st.note.clone().set(None);
                        }
                        Key::Character(ref c) if c == " " => st.go(1),
                        Key::Character(ref c) if c == "h" && !ctrl => {
                            let v = *st.chrome.peek();
                            st.chrome.clone().set(!v);
                        }
                        Key::Character(ref c) if c == "t" => {
                            let t = *st.theme.peek();
                            st.theme.clone().set(t.next());
                            st.refresh();
                        }
                        Key::Character(ref c) if c == "+" || c == "=" => zoom_step(st, 1),
                        Key::Character(ref c) if c == "-" => zoom_step(st, -1),
                        Key::Character(ref c) if c == "c" && ctrl => copy_selection(st),
                        Key::Character(ref c) if c == "n" && ctrl => {
                            if st.sel.peek().is_some() {
                                st.note.clone().set(Some(String::new()));
                            }
                        }
                        Key::Character(ref c) if c == "l" && ctrl => st.view.clone().set(View::Library),
                        Key::Character(ref c) if c == "o" && ctrl => open_dialog(st),
                        _ => {}
                    }
                } else if key == Key::Escape {
                    st.view.clone().set(View::Reader);
                }
            },

            // ----- library view -----
            if view == View::Library {
                div { class: "bar",
                    if has_last {
                        button { class: "icon-btn", title: "Back to reading", onclick: move |_| st.back(), ArrowLeft { class: "ic" } }
                    }
                    span { class: "title", "Library" }
                    button { class: "icon-btn", title: "Add folder", onclick: move |_| add_folder(st), FolderPlus { class: "ic" } }
                    button { class: "icon-btn", title: "Open file", onclick: move |_| open_dialog(st), Upload { class: "ic" } }
                }
                div { class: "search",
                    span { class: "search-ic", Search { class: "ic" } }
                    input {
                        r#type: "text",
                        placeholder: "Search books",
                        value: "{st.search}",
                        oninput: move |e: FormEvent| st.search.clone().set(e.value()),
                    }
                }
                LibraryList { st }
            }

            // ----- reader view -----
            if view == View::Reader {
                if chrome {
                    div { class: "bar",
                        button { class: "icon-btn", title: "Library", onclick: move |_| st.view.clone().set(View::Library), LibraryIcon { class: "ic" } }
                        span { class: "title", "{title}" }
                        button { class: "icon-btn", title: "Smaller text", onclick: move |_| zoom_step(st, -1), ZoomOut { class: "ic" } }
                        button { class: "icon-btn", title: "Larger text", onclick: move |_| zoom_step(st, 1), ZoomIn { class: "ic" } }
                        button {
                            class: "icon-btn",
                            title: "Theme: {theme.name()}",
                            onclick: move |_| {
                                let t = *st.theme.peek();
                                st.theme.clone().set(t.next());
                                st.refresh();
                            },
                            match theme {
                                pdf::Theme::Light => rsx! { Sun { class: "ic" } },
                                pdf::Theme::Sepia => rsx! { Palette { class: "ic" } },
                                pdf::Theme::Night => rsx! { Moon { class: "ic" } },
                            }
                        }
                    }
                    if sel.is_some() {
                        div { class: "bar selbar",
                            button { class: "icon-btn", title: "Copy", onclick: move |_| copy_selection(st), CopyIcon { class: "ic" } }
                            button { class: "icon-btn", title: "Highlight", onclick: move |_| st.commit(None), Highlighter { class: "ic" } }
                            button { class: "icon-btn", title: "Add note", onclick: move |_| st.note.clone().set(Some(String::new())), StickyNote { class: "ic" } }
                            button { class: "icon-btn", title: "Clear selection", onclick: move |_| st.sel.clone().set(None), X { class: "ic" } }
                        }
                    }
                }

                div { class: "reader",
                    if has_doc {
                        div {
                            class: "page-box",
                            style: "width: {zoom_pct}%",
                            onmounted: move |e: MountedEvent| st.box_mount.clone().set(Some(e.data())),
                            onmousedown: move |e: MouseEvent| {
                                let c = e.element_coordinates();
                                st.down.clone().set(Some((c.x, c.y)));
                                st.moved.clone().set(false);
                                spawn(async move {
                                    st.measure_box().await;
                                    let (bw, bh) = *st.box_size.peek();
                                    let (pw, ph) = *st.psize.peek();
                                    let x = c.x / bw * pw as f64;
                                    let y = ph as f64 - c.y / bh * ph as f64;
                                    st.anchor.clone().set(Some((x as f32, y as f32)));
                                });
                            },
                            onmousemove: move |e: MouseEvent| {
                                let Some((sx, sy)) = *st.down.peek() else { return };
                                let c = e.element_coordinates();
                                if (c.x - sx).abs() + (c.y - sy).abs() > 4.0 {
                                    st.moved.clone().set(true);
                                }
                                if !*st.moved.peek() {
                                    return;
                                }
                                let anchor = *st.anchor.peek();
                                let doc = st.doc.peek().clone();
                                if let (Some(a), Some(doc)) = (anchor, doc) {
                                    let (bw, bh) = *st.box_size.peek();
                                    let (pw, ph) = *st.psize.peek();
                                    let p = (
                                        (c.x / bw * pw as f64) as f32,
                                        (ph as f64 - c.y / bh * ph as f64) as f32,
                                    );
                                    if let Ok(page) = doc.pages().get(*st.page.peek() as u16) {
                                        st.sel.clone().set(pdf::build_selection(&page, a, p));
                                    }
                                }
                            },
                            onmouseup: move |_| {
                                let down = st.down.peek().is_some();
                                if down && !*st.moved.peek() {
                                    // A plain tap: clear the selection first, otherwise toggle controls.
                                    if st.sel.peek().is_some() {
                                        st.sel.clone().set(None);
                                    } else {
                                        let v = *st.chrome.peek();
                                        st.chrome.clone().set(!v);
                                    }
                                }
                                st.down.clone().set(None);
                                st.anchor.clone().set(None);
                            },
                            onmouseleave: move |_| {
                                st.down.clone().set(None);
                                st.anchor.clone().set(None);
                            },
                            img { src: "{st.img}", draggable: "false" }
                            for (l, t, w, h) in overlays.iter().copied() {
                                div {
                                    class: "hl-rect",
                                    style: "left: {l}%; top: {t}%; width: {w}%; height: {h}%",
                                }
                            }
                        }
                    } else {
                        div { class: "empty", "Pick a book from the Library, or press Open" }
                    }
                }

                if has_doc && chrome {
                    div { class: "bottom",
                        div { class: "bar",
                            button { class: "icon-btn", title: "Previous page", onclick: move |_| st.go(-1), ChevronLeft { class: "ic" } }
                            input {
                                r#type: "range",
                                min: "0",
                                max: "{count.saturating_sub(1)}",
                                value: "{page}",
                                oninput: move |e: FormEvent| {
                                    if let Ok(p) = e.value().parse::<usize>() {
                                        st.jump(p);
                                    }
                                },
                            }
                            button { class: "icon-btn", title: "Next page", onclick: move |_| st.go(1), ChevronRight { class: "ic" } }
                        }
                        div { class: "meta",
                            span { "Page {page + 1} of {count}" }
                            span { "{pct:.0}%" }
                        }
                    }
                }
            }

            if !status.is_empty() {
                div { class: "status", "{status}" }
            }

            // ----- rename dialog -----
            if let Some((_, draft)) = rename_now.clone() {
                div { class: "modal-back",
                    div { class: "modal",
                        p { strong { "Rename in library" } }
                        p { class: "muted", "Only the name shown in the library changes. The file keeps its name." }
                        input {
                            r#type: "text",
                            autofocus: true,
                            value: "{draft}",
                            oninput: move |e: FormEvent| {
                                let mut r = st.rename;
                                let current = r.peek().clone();
                                if let Some((p, _)) = current {
                                    r.set(Some((p, e.value())));
                                }
                            },
                            onkeydown: move |e: KeyboardEvent| {
                                if e.key() == Key::Enter {
                                    save_rename(st);
                                }
                            },
                        }
                        div { class: "bar",
                            button { onclick: move |_| save_rename(st), "Save" }
                            button { onclick: move |_| st.rename.clone().set(None), "Cancel" }
                        }
                    }
                }
            }

            // ----- remove-from-library confirmation -----
            if let Some(path) = confirm.clone() {
                div { class: "modal-back",
                    div { class: "modal",
                        p { strong { "Remove from library?" } }
                        p { class: "quote name", title: "{confirm_name}", "\"{confirm_name}\"" }
                        p { class: "muted", "The PDF file is not deleted. You can add it back with Open file." }
                        div { class: "bar",
                            button {
                                onclick: move |_| {
                                    let mut lib = st.lib;
                                    lib.write().remove(&path);
                                    st.confirm.clone().set(None);
                                },
                                "Remove"
                            }
                            button { onclick: move |_| st.confirm.clone().set(None), "Cancel" }
                        }
                    }
                }
            }

            // ----- note dialog -----
            if let Some(draft) = st.note.read().clone() {
                div { class: "modal-back",
                    div { class: "modal",
                        if let Some(s) = st.sel.read().clone() {
                            p { class: "quote", "\"{preview(&s.text, 110)}\"" }
                        }
                        textarea {
                            placeholder: "Write your note",
                            autofocus: true,
                            value: "{draft}",
                            oninput: move |e: FormEvent| st.note.clone().set(Some(e.value())),
                        }
                        div { class: "bar",
                            button {
                                onclick: move |_| {
                                    let text = st.note.peek().clone().unwrap_or_default();
                                    let text = text.trim().to_string();
                                    if !text.is_empty() {
                                        st.note.clone().set(None);
                                        st.commit(Some(text));
                                    }
                                },
                                "Save"
                            }
                            button { onclick: move |_| st.note.clone().set(None), "Cancel" }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn LibraryList(st: St) -> Element {
    let query = st.search.read().trim().to_lowercase();
    // (book, name shown in the library)
    let books: Vec<(Book, String)> = {
        let lib = st.lib.read();
        lib.sorted()
            .into_iter()
            .map(|b| {
                let name = lib.title_for(&b.path);
                (b, name)
            })
            .filter(|(_, name)| query.is_empty() || name.to_lowercase().contains(&query))
            .collect()
    };
    let total = st.lib.read().books.len();
    let folders = st.lib.read().folders.len();
    let counts = format!(
        "{total} {} · {folders} {}",
        if total == 1 { "book" } else { "books" },
        if folders == 1 { "folder" } else { "folders" }
    );

    rsx! {
        if total == 0 {
            div { class: "empty",
                p { strong { "No books yet." } }
                p { class: "muted", "Click Add folder to scan a folder of PDFs, or Open file." }
            }
        } else {
            div { class: "count", "{counts}" }
            div { class: "list",
                if books.is_empty() {
                    div { class: "empty muted", "No matches" }
                }
                for (b, library_title) in books {
                    div {
                        key: "{b.path.display()}",
                        class: "row",
                        onclick: {
                            let p = b.path.clone();
                            move |_| st.open(p.clone())
                        },
                        div { class: "row-text",
                            div { class: "t", "{library_title}" }
                            div { class: "s",
                                if b.pages > 0 && b.page > 0 {
                                    "Page {b.page + 1} of {b.pages} · {(b.page + 1) as f64 * 100.0 / b.pages as f64:.0}%"
                                } else if b.opened > 0 {
                                    "Opened"
                                } else {
                                    "Not started"
                                }
                            }
                        }
                        button {
                            class: "icon-btn row-del",
                            title: "Rename in library (the file is not renamed)",
                            onclick: {
                                let p = b.path.clone();
                                let current = library_title.clone();
                                move |e: MouseEvent| {
                                    e.stop_propagation();
                                    st.rename.clone().set(Some((p.clone(), current.clone())));
                                }
                            },
                            Pencil { class: "ic" }
                        }
                        button {
                            class: "icon-btn row-del",
                            title: "Remove from library (the file is kept)",
                            onclick: {
                                let p = b.path.clone();
                                move |e: MouseEvent| {
                                    e.stop_propagation();
                                    st.confirm.clone().set(Some(p.clone()));
                                }
                            },
                            Trash2 { class: "ic" }
                        }
                    }
                }
            }
        }
    }
}

fn zoom_step(st: St, delta: i64) {
    let cur = *st.zoom.peek() as i64;
    let next = (cur + delta).clamp(0, ZOOM_STEPS.len() as i64 - 1) as usize;
    if next as i64 != cur {
        st.zoom.clone().set(next);
        st.refresh();
    }
}

fn copy_selection(st: St) {
    let sel = st.sel.peek().clone();
    if let Some(sel) = sel {
        match arboard::Clipboard::new().and_then(|mut c| c.set_text(sel.text.clone())) {
            Ok(()) => st.status.clone().set("Copied".into()),
            Err(e) => st.status.clone().set(format!("Copy failed: {e}")),
        }
    }
}

// Save the name typed in the rename dialog (Enter or Save button).
fn save_rename(st: St) {
    let current = st.rename.peek().clone();
    if let Some((p, name)) = current {
        let mut lib = st.lib;
        lib.write().rename(&p, &name);
    }
    st.rename.clone().set(None);
}

fn open_dialog(st: St) {
    // Parent the dialog to our window so it opens on top of the always-on-top reader.
    let win = dioxus::desktop::window();
    if let Some(p) = rfd::FileDialog::new()
        .add_filter("PDF", &["pdf"])
        .set_parent(&*win.window)
        .pick_file()
    {
        st.open(p);
    }
}

fn add_folder(st: St) {
    let win = dioxus::desktop::window();
    if let Some(folder) = rfd::FileDialog::new().set_parent(&*win.window).pick_folder() {
        let mut lib = st.lib;
        lib.write().add_folder(folder);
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

const CSS: &str = r#"
* { box-sizing: border-box; }
html, body { margin: 0; height: 100%; overflow: hidden; }
.app { height: 100vh; display: flex; flex-direction: column; font: 13px "Segoe UI", system-ui, sans-serif; outline: none; }
.theme-night { --chrome:#1c1c1e; --fg:#f2f2f7; --surround:#0c0c0c; --muted:#8e8e93; --border:#2c2c2e; --btn:#2c2c2e; --accent:#0a84ff; }
.theme-light { --chrome:#f8f8f8; --fg:#1d1d1f; --surround:#e8e8e8; --muted:#6e6e73; --border:#d2d2d7; --btn:#ffffff; --accent:#0a84ff; }
.theme-sepia { --chrome:#f0e8d4; --fg:#3b2f1e; --surround:#e2d6ba; --muted:#7a6a52; --border:#d6c9a8; --btn:#f7f0de; --accent:#8a5a2b; }
.app { background: var(--chrome); color: var(--fg); }
button { background: var(--btn); color: var(--fg); border: 1px solid var(--border); border-radius: 6px; padding: 4px 9px; font-size: 12px; cursor: pointer; white-space: nowrap; }
button:hover { border-color: var(--accent); }
input[type=text], input:not([type]), textarea { background: var(--btn); color: var(--fg); border: 1px solid var(--border); border-radius: 6px; padding: 5px 8px; font: inherit; }
textarea { width: 100%; min-height: 90px; resize: vertical; }
input[type=range] { flex: 1; accent-color: var(--accent); }
.bar { display: flex; gap: 6px; align-items: center; padding: 6px 8px; border-bottom: 1px solid var(--border); }
.title { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-weight: 600; }
.selbar { background: var(--btn); }
.search { padding: 6px 8px; border-bottom: 1px solid var(--border); }
.search input { width: 100%; }
.count { padding: 6px 10px; color: var(--muted); font-size: 11px; border-bottom: 1px solid var(--border); }
.list { flex: 1; overflow-y: auto; }
.row { padding: 9px 10px; border-bottom: 1px solid var(--border); cursor: pointer; display: flex; align-items: center; gap: 8px; }
.row-text { flex: 1; min-width: 0; }
.row-del { opacity: 0.5; flex-shrink: 0; }
.row:hover .row-del { opacity: 1; }
.row-del:hover { color: #e5484d; border-color: #e5484d; }
.row:hover { background: var(--btn); }
.row .t { font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.row .s, .muted { color: var(--muted); font-size: 11px; }
.empty { padding: 24px 14px; text-align: center; }
.reader { flex: 1; overflow: auto; background: var(--surround); padding: 12px; }
.page-box { position: relative; margin: 0 auto; user-select: none; cursor: text; }
.page-box img { display: block; width: 100%; height: auto; pointer-events: none; }
.hl-rect { position: absolute; background: rgba(70,130,255,0.35); pointer-events: none; border-radius: 2px; }
.bottom { border-top: 1px solid var(--border); }
.bottom .bar { border-bottom: none; }
.meta { display: flex; justify-content: space-between; padding: 0 10px 6px; color: var(--muted); font-size: 11px; }
.status { padding: 4px 10px; color: var(--muted); font-size: 11px; border-top: 1px solid var(--border); }
.modal-back { position: fixed; inset: 0; background: rgba(0,0,0,0.45); display: flex; align-items: center; justify-content: center; }
.modal { background: var(--chrome); border: 1px solid var(--border); border-radius: 10px; padding: 14px; width: 300px; display: flex; flex-direction: column; gap: 8px; }
.quote { margin: 0; color: var(--muted); font-style: italic; font-size: 12px; }
.quote.name { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; min-width: 0; max-width: 100%; }
.icon-btn { display: inline-flex; align-items: center; justify-content: center; width: 30px; height: 26px; padding: 0; }
.icon-btn .ic { width: 15px; height: 15px; }
.ic { width: 15px; height: 15px; stroke: currentColor; fill: none; stroke-width: 2; stroke-linecap: round; stroke-linejoin: round; flex-shrink: 0; }
.search { display: flex; align-items: center; gap: 6px; position: relative; }
.search input { flex: 1; padding-left: 28px; }
.search-ic { position: absolute; left: 16px; color: var(--muted); display: inline-flex; pointer-events: none; }
.search-ic .ic { width: 14px; height: 14px; }

/* Slim, rounded scrollbars that follow the reading theme */
* { scrollbar-width: thin; scrollbar-color: var(--border) transparent; }
::-webkit-scrollbar { width: 10px; height: 10px; }
::-webkit-scrollbar-track { background: transparent; }
::-webkit-scrollbar-thumb { background: var(--border); border-radius: 10px; border: 3px solid transparent; background-clip: padding-box; min-height: 40px; }
::-webkit-scrollbar-thumb:hover { background: var(--muted); background-clip: padding-box; border: 3px solid transparent; }
::-webkit-scrollbar-corner { background: transparent; }
"#;
