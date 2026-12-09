//! PDF pages as pictures, drawn by PDFium: what the window draws with
//! pdf.js (`src/lib/agent/pdfRender.ts`), for a turn with no window.
//!
//! - [`render_pages`]: the first pages, one picture each, for
//!   `fs_read_pdf_pages`.
//! - [`render_sheets`]: the pages small, numbered, in a grid
//!   (`src/lib/slides/sheets.ts`), for the preview a model sees of a
//!   document or deck it wrote.

use std::io::Cursor;

use base64::Engine;
use image::{imageops, DynamicImage, Rgb, RgbImage};
use pdfium_render::prelude::{PdfDocument, PdfRenderConfig, Pdfium};

/// Pages `fs_read_pdf_pages` draws, and how: a page's long side at most
/// 1536 px, from twice its size in points (`MAX_PAGES`, `RENDER_SCALE`,
/// `MAX_DIMENSION`, `JPEG_QUALITY`).
const MAX_PAGES: usize = 3;
const RENDER_SCALE: f32 = 2.0;
const MAX_DIMENSION: f32 = 1536.0;
const PAGE_QUALITY: u8 = 92;
const SHEET_QUALITY: u8 = 85;

/// How pages sit on a sheet: how many, how many across, and a cell's long
/// side in pixels (`SheetLayout`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SheetLayout {
    pub per_sheet: usize,
    pub columns: usize,
    pub cell_long: u32,
}

/// A deck: nine slides a sheet, three across.
pub const SLIDE_SHEETS: SheetLayout = SheetLayout {
    per_sheet: 9,
    columns: 3,
    cell_long: 512,
};

/// A document: a Letter page 700 px tall, four a sheet.
pub const DOCUMENT_SHEETS: SheetLayout = SheetLayout {
    per_sheet: 4,
    columns: 2,
    cell_long: 700,
};

/// Sheets in one preview.
pub const MAX_SHEETS: usize = 2;

/// Space around and between cells, in pixels.
pub const SHEET_GAP: u32 = 12;

/// One sheet: the first page on it (from 0), how many, and its grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SheetPlan {
    pub first: usize,
    pub count: usize,
    pub cols: usize,
    pub rows: usize,
    pub width: u32,
    pub height: u32,
}

/// A preview's sheets: one cell's size, the sheets, and how many pages they
/// show of how many there are.
#[derive(Clone, Debug, PartialEq)]
pub struct Sheets {
    pub cell: (u32, u32),
    pub sheets: Vec<SheetPlan>,
    pub shown: usize,
    pub total: usize,
}

/// Lay out `pages` pages whose width is `aspect` times their height (`planSheets`).
pub fn plan_sheets(pages: usize, aspect: f64, layout: SheetLayout) -> Sheets {
    let long = layout.cell_long;
    let cell = if aspect >= 1.0 {
        (long, (long as f64 / aspect).round() as u32)
    } else {
        ((long as f64 * aspect).round() as u32, long)
    };
    let shown = pages.min(layout.per_sheet * MAX_SHEETS);
    let mut sheets = Vec::new();
    let mut first = 0;
    while first < shown {
        let count = layout.per_sheet.min(shown - first);
        let cols = layout.columns.min(count);
        let rows = count.div_ceil(cols);
        sheets.push(SheetPlan {
            first,
            count,
            cols,
            rows,
            width: cols as u32 * cell.0 + (cols as u32 + 1) * SHEET_GAP,
            height: rows as u32 * cell.1 + (rows as u32 + 1) * SHEET_GAP,
        });
        first += layout.per_sheet;
    }
    Sheets {
        cell,
        sheets,
        shown,
        total: pages,
    }
}

/// Where page `i` of a sheet sits on it, in pixels (`cellOrigin`).
pub fn cell_origin(plan: &SheetPlan, cell: (u32, u32), i: usize) -> (u32, u32) {
    let col = (i % plan.cols) as u32;
    let row = (i / plan.cols) as u32;
    (
        SHEET_GAP + col * (cell.0 + SHEET_GAP),
        SHEET_GAP + row * (cell.1 + SHEET_GAP),
    )
}

/// A picture as a JPEG data URL.
fn jpeg_url(img: &RgbImage, quality: u8) -> Result<String, String> {
    let mut out = Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
        .encode_image(img)
        .map_err(|e| format!("can't encode the page: {e}"))?;
    Ok(format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(out.into_inner())
    ))
}

/// One page drawn `width` pixels wide, on white.
fn draw(doc: &PdfDocument, index: usize, width: u32) -> Result<RgbImage, String> {
    let page = doc
        .pages()
        .get(index as i32)
        .map_err(|e| format!("can't read page {}: {e}", index + 1))?;
    let config = PdfRenderConfig::new().set_target_width(width.max(1) as i32);
    let bitmap = page
        .render_with_config(&config)
        .map_err(|e| format!("can't draw page {}: {e}", index + 1))?;
    let image: DynamicImage = bitmap
        .as_image()
        .map_err(|e| format!("can't draw page {}: {e}", index + 1))?;
    Ok(image.to_rgb8())
}

/// A page's width and height in points.
fn page_size(doc: &PdfDocument, index: usize) -> Result<(f32, f32), String> {
    let page = doc
        .pages()
        .get(index as i32)
        .map_err(|e| format!("can't read page {}: {e}", index + 1))?;
    Ok((page.width().value, page.height().value))
}

/// The first pages of the PDF in `bytes`, each a JPEG data URL, and how
/// many pages it has.
pub fn render_pages(pdfium: &Pdfium, bytes: &[u8]) -> Result<(Vec<String>, usize), String> {
    let doc = pdfium
        .load_pdf_from_byte_slice(bytes, None)
        .map_err(|e| format!("Failed to open PDF: {e}"))?;
    let total = doc.pages().len() as usize;
    let mut pages = Vec::new();
    for i in 0..total.min(MAX_PAGES) {
        let (w, h) = page_size(&doc, i)?;
        let mut scale = RENDER_SCALE;
        if w.max(h) * scale > MAX_DIMENSION {
            scale = MAX_DIMENSION / w.max(h);
        }
        let img = draw(&doc, i, (w * scale).ceil() as u32)?;
        pages.push(jpeg_url(&img, PAGE_QUALITY)?);
    }
    Ok((pages, total))
}

/// The PDF in `bytes` as contact sheets (`renderPdfSheets`): each page small
/// in a numbered grid on grey, as JPEG data URLs.
pub fn render_sheets(
    pdfium: &Pdfium,
    bytes: &[u8],
    layout: SheetLayout,
) -> Result<(Vec<String>, usize, usize), String> {
    let doc = pdfium
        .load_pdf_from_byte_slice(bytes, None)
        .map_err(|e| format!("Failed to open PDF: {e}"))?;
    let total = doc.pages().len() as usize;
    if total == 0 {
        return Err("The PDF has no pages.".into());
    }
    let (w, h) = page_size(&doc, 0)?;
    let plan = plan_sheets(total, (w / h) as f64, layout);
    let mut sheets = Vec::new();
    for sheet in &plan.sheets {
        let mut canvas = RgbImage::from_pixel(sheet.width, sheet.height, Rgb([128, 128, 128]));
        for i in 0..sheet.count {
            let num = sheet.first + i;
            let page = draw(&doc, num, plan.cell.0)?;
            // The page drawn to the cell's width, cut or padded to its height.
            let mut cell = RgbImage::from_pixel(plan.cell.0, plan.cell.1, Rgb([255, 255, 255]));
            imageops::replace(&mut cell, &page, 0, 0);
            let (x, y) = cell_origin(sheet, plan.cell, i);
            imageops::replace(&mut canvas, &cell, x as i64, y as i64);
            // The page's number, so the model can say which one is wrong.
            crate::pixel_digits::draw_number(&mut canvas, x, y, num + 1, 3);
        }
        sheets.push(jpeg_url(&canvas, SHEET_QUALITY)?);
    }
    Ok((sheets, plan.shown, plan.total))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn sheets_are_laid_out_as_the_window_lays_them() {
        let deck = plan_sheets(12, 16.0 / 9.0, SLIDE_SHEETS);
        assert_eq!(deck.cell, (512, 288));
        assert_eq!((deck.shown, deck.total, deck.sheets.len()), (12, 12, 2));
        assert_eq!(
            deck.sheets[0],
            SheetPlan {
                first: 0,
                count: 9,
                cols: 3,
                rows: 3,
                width: 3 * 512 + 4 * 12,
                height: 3 * 288 + 4 * 12
            }
        );
        assert_eq!((deck.sheets[1].first, deck.sheets[1].count), (9, 3));
        let long = plan_sheets(30, 16.0 / 9.0, SLIDE_SHEETS);
        assert_eq!((long.shown, long.total), (18, 30));
        let doc = plan_sheets(3, 8.5 / 11.0, DOCUMENT_SHEETS);
        assert_eq!(doc.cell, (541, 700));
        assert_eq!((doc.sheets[0].cols, doc.sheets[0].rows), (2, 2));
        assert_eq!(
            cell_origin(&doc.sheets[0], doc.cell, 3),
            (12 + 541 + 12, 12 + 700 + 12)
        );
    }

    /// PDFium, where `scripts/fetch-pdfium.sh` has fetched it; tests that
    /// need it skip otherwise, as CI has none.
    fn pdfium() -> Option<Pdfium> {
        let lib = Pdfium::pdfium_platform_library_name_at_path(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("binaries")
                .join("libs"),
        );
        Pdfium::bind_to_library(lib).ok().map(Pdfium::new)
    }

    fn pdf(pdfium: &Pdfium, pages: usize) -> Vec<u8> {
        use pdfium_render::prelude::PdfPagePaperSize;
        let mut doc = pdfium.create_new_pdf().unwrap();
        for _ in 0..pages {
            doc.pages_mut()
                .create_page_at_end(PdfPagePaperSize::a4())
                .unwrap();
        }
        doc.save_to_bytes().unwrap()
    }

    #[test]
    fn pages_and_sheets_are_drawn_by_pdfium() {
        let Some(pdfium) = pdfium() else {
            return;
        };
        let bytes = pdf(&pdfium, 5);
        let (pages, total) = render_pages(&pdfium, &bytes).unwrap();
        assert_eq!((pages.len(), total), (3, 5));
        assert!(pages[0].starts_with("data:image/jpeg;base64,"));
        let (sheets, shown, total) = render_sheets(&pdfium, &bytes, DOCUMENT_SHEETS).unwrap();
        assert_eq!((sheets.len(), shown, total), (2, 5, 5));
        assert!(render_pages(&pdfium, b"not a pdf").is_err());
    }
}
