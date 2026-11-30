// PDF engine: PDFium rendering, text selection, highlight/note annotations, self-tests.
// pdfium.dll must sit next to the exe (or in the current dir).

use pdfium_render::prelude::*;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Theme {
    Light,
    Sepia,
    Night,
}

impl Theme {
    pub fn next(self) -> Self {
        match self {
            Theme::Light => Theme::Sepia,
            Theme::Sepia => Theme::Night,
            Theme::Night => Theme::Light,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Theme::Light => "Light",
            Theme::Sepia => "Sepia",
            Theme::Night => "Night",
        }
    }
    pub fn class(self) -> &'static str {
        match self {
            Theme::Light => "theme-light",
            Theme::Sepia => "theme-sepia",
            Theme::Night => "theme-night",
        }
    }
    // Pixel-level tint applied to rendered pages (Apple Books-style reading themes).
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
                    // Inverted yellow highlight (0,34,195) becomes a dim yellow, so highlights
                    // still read as highlights in Night mode.
                    let (r, g, b) = (255 - px[0], 255 - px[1], 255 - px[2]);
                    if r < 40 && (g as i32 - 34).abs() < 40 && (b as i32 - 195).abs() < 40 {
                        px[0] = 110;
                        px[1] = 92;
                        px[2] = 20;
                    } else {
                        px[0] = r;
                        px[1] = g;
                        px[2] = b;
                    }
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct Selection {
    pub text: String,
    pub rects: Vec<PdfRect>, // one per line, PDF points (origin bottom-left)
}

pub fn bind_pdfium() -> Result<Pdfium, String> {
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

pub fn open_doc(pd: &'static Pdfium, path: &Path) -> Result<PdfDocument<'static>, String> {
    pd.load_pdf_from_file(path, None).map_err(|e| format!("Cannot open: {e}"))
}

// Render one page (with saved annotations) as a PNG data URL, tinted for the theme.
// Returns the data URL and the page size in PDF points.
pub fn render_page(doc: &PdfDocument<'static>, idx: usize, width_px: u32, theme: Theme) -> Result<(String, (f32, f32)), String> {
    let page = doc.pages().get(idx as u16).map_err(|e| format!("page: {e}"))?;
    let size = (page.width().value, page.height().value);
    let cfg = PdfRenderConfig::new()
        .set_target_width(width_px as i32)
        .set_maximum_height(12000)
        .render_annotations(true);
    let bitmap = page.render_with_config(&cfg).map_err(|e| format!("render: {e}"))?;
    let (w, h) = (bitmap.width() as u32, bitmap.height() as u32);
    let mut rgba = bitmap.as_rgba_bytes();
    theme.tint(&mut rgba);

    let mut png = Vec::new();
    image::ImageEncoder::write_image(
        image::codecs::png::PngEncoder::new(&mut png),
        &rgba,
        w,
        h,
        image::ExtendedColorType::Rgba8,
    )
    .map_err(|e| format!("png: {e}"))?;
    let url = format!("data:image/png;base64,{}", base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &png));
    Ok((url, size))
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

// Selection between two points in PDF page coordinates.
pub fn build_selection(page: &PdfPage, a: (f32, f32), b: (f32, f32)) -> Option<Selection> {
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
                    out.push(' ');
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
pub fn write_annotations(doc: &PdfDocument<'static>, page_idx: usize, sel: &Selection, note: Option<&str>) -> Result<(), String> {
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
        let s = 18.0;
        ann.set_bounds(PdfRect::new_from_values(t - s, l, t, l + s))
            .map_err(|e| format!("note bounds: {e}"))?;
    }
    Ok(())
}

// Lists highlight and note annotations per page of a saved PDF.
pub fn inspect(path: &str) -> Result<String, String> {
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

// Headless check: select text on the first page with enough text, write a highlight
// and a note, save, reopen, and confirm the annotations exist and render.
pub fn selftest(path: &str) -> Result<String, String> {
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
