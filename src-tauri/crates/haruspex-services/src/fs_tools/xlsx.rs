//! Spreadsheet read/write: XLSX (via rust_xlsxwriter) and ODS (hand-rolled
//! ODF zip). Both formats share the `XlsxSheet` wire shape — a name plus a
//! 2D Vec<Vec<String>> — because the Tauri command surface treats them as
//! interchangeable except for the output format.

use super::path::{
    ensure_parent_dir, refuse_if_exists, resolve_in_workdir, workdir_path_for_write,
    write_bytes_to_workdir,
};
use super::xml::escape_xml;

#[derive(serde::Deserialize)]
pub struct XlsxSheet {
    pub name: String,
    pub rows: Vec<Vec<String>>,
}

/// What a cell string becomes. The ODS and XLSX writers must agree on this,
/// so they both route through [`classify`].
#[derive(Debug, PartialEq)]
enum Cell<'a> {
    Number(f64),
    /// A formula, `=` included, as the tool's schema promises for a string
    /// that starts with "=".
    Formula(&'a str),
    Text(&'a str),
}

fn classify(cell: &str) -> Cell<'_> {
    // "NaN"/"inf" parse as f64 but are not representable spreadsheet
    // numbers — emitting office:value="NaN" produces an invalid document.
    if let Some(n) = cell.parse::<f64>().ok().filter(|n| n.is_finite()) {
        return Cell::Number(n);
    }
    // A lone "=" is text, not an empty formula.
    if cell.starts_with('=') && cell.len() > 1 {
        return Cell::Formula(cell);
    }
    Cell::Text(cell)
}

/// Build a minimal OpenDocument Spreadsheet (.ods) file from a slice of
/// sheets. Each `XlsxSheet` becomes a `<table:table>` with rows and cells.
/// Numeric strings are emitted as `office:value-type="float"` (same
/// number-vs-text detection as the xlsx writer); everything else is a
/// `string` cell. Same ODF first-entry-stored-mimetype requirement as
/// the deck writer (`odp.rs`).
pub fn build_ods(sheets: &[XlsxSheet]) -> Result<Vec<u8>, String> {
    use std::io::Write;

    let mut buf = Vec::new();
    {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
        let (stored, deflated) = super::odf::odf_options();

        zip.start_file("mimetype", stored)
            .map_err(|e| e.to_string())?;
        zip.write_all(b"application/vnd.oasis.opendocument.spreadsheet")
            .map_err(|e| e.to_string())?;

        zip.start_file("META-INF/manifest.xml", deflated)
            .map_err(|e| e.to_string())?;
        // ODS has no embedded images, so the prologue + close is the whole file.
        let manifest = format!(
            "{}</manifest:manifest>",
            super::odf::manifest_prologue("application/vnd.oasis.opendocument.spreadsheet")
        );
        zip.write_all(manifest.as_bytes())
            .map_err(|e| e.to_string())?;

        zip.start_file("meta.xml", deflated)
            .map_err(|e| e.to_string())?;
        zip.write_all(super::odf::ODF_META_XML)
            .map_err(|e| e.to_string())?;

        zip.start_file("styles.xml", deflated)
            .map_err(|e| e.to_string())?;
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-styles xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" office:version="1.2">
<office:styles/>
</office:document-styles>"#,
        )
        .map_err(|e| e.to_string())?;

        let mut body_xml = String::from(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:msoxl="http://schemas.microsoft.com/office/excel/formula" office:version="1.2">
<office:body><office:spreadsheet>"#,
        );
        for sheet in sheets {
            let num_cols = sheet.rows.iter().map(|r| r.len()).max().unwrap_or(0).max(1);
            body_xml.push_str(&format!(
                r#"<table:table table:name="{}"><table:table-column table:number-columns-repeated="{}"/>"#,
                escape_xml(&sheet.name),
                num_cols
            ));
            for row in &sheet.rows {
                body_xml.push_str("<table:table-row>");
                for cell in row {
                    match classify(cell) {
                        Cell::Number(n) => body_xml.push_str(&format!(
                            r#"<table:table-cell office:value-type="float" office:value="{}"><text:p>{}</text:p></table:table-cell>"#,
                            n,
                            escape_xml(cell)
                        )),
                        // `msoxl:` is Excel's own syntax (A1 references, `,`
                        // between arguments), which LibreOffice reads and
                        // works out on opening, so the formula goes as given.
                        Cell::Formula(f) => body_xml.push_str(&format!(
                            r#"<table:table-cell table:formula="msoxl:{}"/>"#,
                            escape_xml(f)
                        )),
                        Cell::Text(t) => body_xml.push_str(&format!(
                            r#"<table:table-cell office:value-type="string"><text:p>{}</text:p></table:table-cell>"#,
                            escape_xml(t)
                        )),
                    }
                }
                body_xml.push_str("</table:table-row>");
            }
            body_xml.push_str("</table:table>");
        }
        body_xml.push_str("</office:spreadsheet></office:body></office:document-content>");

        zip.start_file("content.xml", deflated)
            .map_err(|e| e.to_string())?;
        zip.write_all(body_xml.as_bytes())
            .map_err(|e| e.to_string())?;

        zip.finish().map_err(|e| e.to_string())?;
    }

    Ok(buf)
}

pub async fn fs_write_xlsx(
    workdir: String,
    rel_path: String,
    sheets: Vec<XlsxSheet>,
    overwrite: Option<bool>,
) -> Result<(), String> {
    let workdir = workdir_path_for_write(&workdir)?;
    let resolved = resolve_in_workdir(&workdir, &rel_path)?;

    if sheets.is_empty() {
        return Err("At least one sheet is required".to_string());
    }

    refuse_if_exists(&resolved, overwrite, &rel_path)?;

    // rust_xlsxwriter saves straight to the path (no write_bytes_to_workdir
    // tail), so create any missing parent directories here.
    ensure_parent_dir(&resolved).await?;

    let resolved_str = resolved.to_string_lossy().to_string();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        use rust_xlsxwriter::Workbook;

        let mut workbook = Workbook::new();
        for sheet_data in &sheets {
            let worksheet = workbook.add_worksheet();
            worksheet
                .set_name(&sheet_data.name)
                .map_err(|e| format!("Failed to set sheet name: {}", e))?;
            // No stored result rather than 0, so LibreOffice works each
            // formula out on opening too (Excel always does).
            worksheet.set_formula_result_default("");
            for (row_idx, row) in sheet_data.rows.iter().enumerate() {
                for (col_idx, cell) in row.iter().enumerate() {
                    let (r, c) = (row_idx as u32, col_idx as u16);
                    match classify(cell) {
                        Cell::Number(n) => worksheet.write_number(r, c, n).map(|_| ()),
                        Cell::Formula(f) => worksheet
                            .write_formula(r, c, rust_xlsxwriter::Formula::new(f))
                            .map(|_| ()),
                        Cell::Text(t) => worksheet.write_string(r, c, t).map(|_| ()),
                    }
                    .map_err(|e| format!("Failed to write cell: {}", e))?;
                }
            }
        }
        workbook
            .save(&resolved_str)
            .map_err(|e| format!("Failed to save xlsx: {}", e))?;
        Ok(())
    })
    .await
    .map_err(|e| format!("xlsx write task failed: {}", e))??;

    Ok(())
}

pub async fn fs_write_ods(
    workdir: String,
    rel_path: String,
    sheets: Vec<XlsxSheet>,
    overwrite: Option<bool>,
) -> Result<(), String> {
    let workdir = workdir_path_for_write(&workdir)?;
    let resolved = resolve_in_workdir(&workdir, &rel_path)?;

    if sheets.is_empty() {
        return Err("At least one sheet is required".to_string());
    }

    refuse_if_exists(&resolved, overwrite, &rel_path)?;

    let bytes =
        tokio::task::spawn_blocking(move || -> Result<Vec<u8>, String> { build_ods(&sheets) })
            .await
            .map_err(|e| format!("ods build task failed: {}", e))??;

    write_bytes_to_workdir(&resolved, &bytes).await
}

/// A formula as calamine reads it, without its `=` and, from an ODS, without
/// its namespace (`of:=`, `msoxl:=`).
fn formula_text(raw: &str) -> &str {
    let bare = match raw.split_once(":=") {
        Some((ns, rest)) if !ns.is_empty() && ns.chars().all(|c| c.is_ascii_alphanumeric()) => rest,
        _ => raw,
    };
    bare.trim_start_matches('=')
}

pub async fn fs_read_xlsx(
    workdir: String,
    rel_path: String,
    sheet: Option<String>,
) -> Result<String, String> {
    let csv = super::read_document_blocking(workdir, rel_path, "xlsx", move |resolved| {
        use calamine::{open_workbook_auto, Data, Reader};

        let mut workbook =
            open_workbook_auto(resolved).map_err(|e| format!("Failed to open xlsx: {}", e))?;

        let sheet_names = workbook.sheet_names().to_vec();
        if sheet_names.is_empty() {
            return Err("xlsx has no sheets".to_string());
        }

        // Exact match first; fall back to a trimmed, ASCII-case-insensitive
        // match so a model asking for "summary" still hits "Summary".
        let target_sheet = match sheet {
            Some(name) => match sheet_names.iter().find(|s| *s == &name).or_else(|| {
                sheet_names
                    .iter()
                    .find(|s| s.trim().eq_ignore_ascii_case(name.trim()))
            }) {
                Some(found) => found.clone(),
                None => {
                    return Err(format!(
                        "Sheet '{}' not found. Available sheets: {}",
                        name,
                        sheet_names.join(", ")
                    ));
                }
            },
            None => sheet_names[0].clone(),
        };

        let range = workbook
            .worksheet_range(&target_sheet)
            .map_err(|e| format!("Failed to read sheet '{}': {}", target_sheet, e))?;

        let mut out = String::new();
        if sheet_names.len() > 1 {
            out.push_str(&format!("# Sheet: {}\n", target_sheet));
            out.push_str(&format!(
                "# Available sheets: {}\n\n",
                sheet_names.join(", ")
            ));
        }

        // A formula nobody has worked out yet (as Haruspex writes them) has
        // no value: show the formula itself rather than a blank.
        let formulas = workbook.worksheet_formula(&target_sheet).ok();
        let (top, left) = range.start().unwrap_or((0, 0));
        let formula_at = |r: usize, c: usize| {
            let at = (top + r as u32, left + c as u32);
            formulas
                .as_ref()
                .and_then(|f| f.get_value(at))
                .map(|f| formula_text(f))
                .filter(|f| !f.is_empty())
                .map(|f| format!("={f}"))
        };
        let quoted = |s: &str| {
            if s.contains(',') || s.contains('"') || s.contains('\n') {
                format!("\"{}\"", s.replace('"', "\"\""))
            } else {
                s.to_string()
            }
        };

        for (r, row) in range.rows().enumerate() {
            let row_text: Vec<String> = row
                .iter()
                .enumerate()
                .map(|(c, cell)| match cell {
                    Data::Empty => formula_at(r, c).map(|f| quoted(&f)).unwrap_or_default(),
                    Data::String(s) if s.is_empty() => {
                        formula_at(r, c).map(|f| quoted(&f)).unwrap_or_default()
                    }
                    Data::String(s) => quoted(s),
                    Data::Float(f) => f.to_string(),
                    Data::Int(i) => i.to_string(),
                    Data::Bool(b) => b.to_string(),
                    Data::DateTime(dt) => dt.to_string(),
                    Data::DateTimeIso(s) => s.clone(),
                    Data::DurationIso(s) => s.clone(),
                    Data::Error(e) => format!("#ERR:{:?}", e),
                })
                .collect();
            out.push_str(&row_text.join(","));
            out.push('\n');
        }

        Ok(out)
    })
    .await?;

    if let Some(truncated) =
        crate::text_util::truncate_with_note(&csv, crate::text_util::MAX_EXTRACTED_TEXT_CHARS)
    {
        return Ok(truncated);
    }

    Ok(csv)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs_tools::test_support::{assert_odf_mimetype, read_zip_entry};
    use crate::test_util::temp_dir;

    fn budget() -> Vec<XlsxSheet> {
        let row = |a: &str, b: &str| vec![a.to_string(), b.to_string()];
        vec![XlsxSheet {
            name: "Budget".to_string(),
            rows: vec![
                row("Item", "Cost"),
                row("Boat", "80"),
                row("Ice", "25"),
                row("Total", "=SUM(B2:B3)"),
                row("=", "=B4*2"),
            ],
        }]
    }

    #[test]
    fn a_read_formula_loses_its_namespace_and_equals() {
        assert_eq!(formula_text("SUM(B2:B3)"), "SUM(B2:B3)");
        assert_eq!(formula_text("of:=SUM([.B2:.B3])"), "SUM([.B2:.B3])");
        assert_eq!(formula_text("msoxl:=SUM(B2:B3)"), "SUM(B2:B3)");
        assert_eq!(formula_text("=A1"), "A1");
        assert_eq!(formula_text("IF(A1=\"x:=\",1,2)"), "IF(A1=\"x:=\",1,2)");
    }

    #[test]
    fn a_string_starting_with_equals_is_a_formula() {
        assert_eq!(classify("=SUM(B2:B3)"), Cell::Formula("=SUM(B2:B3)"));
        assert_eq!(classify("="), Cell::Text("="));
        assert_eq!(classify("42"), Cell::Number(42.0));
        assert_eq!(classify("NaN"), Cell::Text("NaN"));
        assert_eq!(classify("Total"), Cell::Text("Total"));
    }

    #[test]
    fn ods_writes_formulas_in_excel_syntax() {
        let content = read_zip_entry(&build_ods(&budget()).unwrap(), "content.xml");
        assert!(
            content.contains(r#"xmlns:msoxl="http://schemas.microsoft.com/office/excel/formula""#)
        );
        assert!(
            content.contains(r#"<table:table-cell table:formula="msoxl:=SUM(B2:B3)"/>"#),
            "{content}"
        );
        // A lone "=" stays text.
        assert!(content.contains(r#"<text:p>=</text:p>"#), "{content}");
    }

    #[tokio::test]
    async fn an_ods_reads_back_with_its_formulas() {
        let dir = temp_dir("ods_formula");
        fs_write_ods(dir.to_string_lossy().into(), "b.ods".into(), budget(), None)
            .await
            .unwrap();
        let read = fs_read_xlsx(dir.to_string_lossy().into(), "b.ods".into(), None)
            .await
            .unwrap();
        assert!(read.contains("Boat,80"), "{read}");
        assert!(read.contains("Total,=SUM(B2:B3)"), "{read}");
    }

    #[tokio::test]
    async fn xlsx_writes_formulas_as_formulas() {
        let dir = temp_dir("xlsx_formula");
        fs_write_xlsx(
            dir.to_string_lossy().into(),
            "b.xlsx".into(),
            budget(),
            None,
        )
        .await
        .unwrap();
        let bytes = std::fs::read(dir.join("b.xlsx")).unwrap();
        let sheet = read_zip_entry(&bytes, "xl/worksheets/sheet1.xml");
        assert!(sheet.contains("<f>SUM(B2:B3)</f>"), "{sheet}");
        assert!(sheet.contains("<f>"), "{sheet}");
        assert!(!sheet.contains("<f>=</f>"), "{sheet}");

        // Read back before anyone opened it: the formula, not a blank.
        let read = fs_read_xlsx(dir.to_string_lossy().into(), "b.xlsx".into(), None)
            .await
            .unwrap();
        assert!(read.contains("Total,=SUM(B2:B3)"), "{read}");
        assert!(read.contains("=,=B4*2"), "{read}");
    }

    /// Writes both files to `$HX_SHEETS_OUT`, to open in LibreOffice by hand.
    #[tokio::test]
    #[ignore = "writes files for a person to open"]
    async fn write_formula_samples() {
        let out = std::env::var("HX_SHEETS_OUT").unwrap();
        fs_write_xlsx(out.clone(), "budget.xlsx".into(), budget(), Some(true))
            .await
            .unwrap();
        fs_write_ods(out, "budget.ods".into(), budget(), Some(true))
            .await
            .unwrap();
    }

    #[test]
    fn build_ods_produces_valid_odf_zip() {
        let sheets = vec![XlsxSheet {
            name: "Report".to_string(),
            rows: vec![
                vec!["Name".to_string(), "Count".to_string()],
                vec!["alpha".to_string(), "42".to_string()],
                vec!["beta".to_string(), "3.14".to_string()],
            ],
        }];
        let bytes = build_ods(&sheets).unwrap();
        assert_odf_mimetype(&bytes, "application/vnd.oasis.opendocument.spreadsheet");

        let content = read_zip_entry(&bytes, "content.xml");
        assert!(content.contains(r#"table:name="Report""#));
        assert!(content.contains(r#"office:value-type="float""#));
        assert!(content.contains(r#"office:value="42""#));
        assert!(content.contains(r#"office:value="3.14""#));
        assert!(content.contains(r#"office:value-type="string""#));
        assert!(content.contains("<text:p>Name</text:p>"));
        assert!(content.contains("<text:p>alpha</text:p>"));
    }

    #[test]
    fn build_ods_handles_multiple_sheets_and_ragged_rows() {
        let sheets = vec![
            XlsxSheet {
                name: "A".to_string(),
                rows: vec![
                    vec!["x".to_string(), "y".to_string(), "z".to_string()],
                    vec!["1".to_string(), "2".to_string()],
                ],
            },
            XlsxSheet {
                name: "B".to_string(),
                rows: vec![vec!["only".to_string()]],
            },
        ];
        let bytes = build_ods(&sheets).unwrap();
        let content = read_zip_entry(&bytes, "content.xml");
        assert!(content.contains(r#"table:name="A""#));
        assert!(content.contains(r#"table:name="B""#));
        assert!(content.contains(r#"table:number-columns-repeated="3""#));
        assert!(content.contains(r#"table:number-columns-repeated="1""#));
    }

    #[tokio::test]
    async fn fs_write_then_read_xlsx_round_trip() {
        let dir = temp_dir("roundtrip");
        let wd = dir.to_string_lossy().to_string();
        let sheets = vec![XlsxSheet {
            name: "Data".to_string(),
            rows: vec![
                vec!["Name".to_string(), "Count".to_string()],
                vec!["alpha, beta".to_string(), "42".to_string()],
            ],
        }];
        fs_write_xlsx(wd.clone(), "t.xlsx".to_string(), sheets, None)
            .await
            .expect("write xlsx");
        let csv = fs_read_xlsx(wd, "t.xlsx".to_string(), None)
            .await
            .expect("read xlsx");
        assert!(csv.contains("Name,Count"));
        // Comma-bearing cell is CSV-quoted; "42" round-trips as a number.
        assert!(csv.contains("\"alpha, beta\",42"));
    }

    #[tokio::test]
    async fn fs_write_xlsx_creates_missing_workdir_and_parent_dirs() {
        // Fresh-chat scenario: the workdir itself doesn't exist on disk
        // yet AND the target path nests in a not-yet-existing directory.
        let root = temp_dir("missing_wd");
        let dir = root.join("wd");
        let wd = dir.to_string_lossy().to_string();
        let sheets = vec![XlsxSheet {
            name: "S".to_string(),
            rows: vec![vec!["v".to_string()]],
        }];
        fs_write_xlsx(wd.clone(), "output/nested/t.xlsx".to_string(), sheets, None)
            .await
            .expect("write into missing dirs");
        let csv = fs_read_xlsx(wd, "output/nested/t.xlsx".to_string(), None)
            .await
            .expect("read back");
        assert!(csv.contains('v'));
    }

    #[tokio::test]
    async fn fs_read_xlsx_sheet_lookup_is_case_insensitive() {
        let dir = temp_dir("sheet_ci");
        let wd = dir.to_string_lossy().to_string();
        let sheets = vec![
            XlsxSheet {
                name: "Summary".to_string(),
                rows: vec![vec!["from-summary".to_string()]],
            },
            XlsxSheet {
                name: "Data".to_string(),
                rows: vec![vec!["from-data".to_string()]],
            },
        ];
        fs_write_xlsx(wd.clone(), "s.xlsx".to_string(), sheets, None)
            .await
            .expect("write xlsx");

        // Exact match still wins.
        let exact = fs_read_xlsx(wd.clone(), "s.xlsx".to_string(), Some("Data".to_string()))
            .await
            .expect("exact sheet read");
        assert!(exact.contains("from-data"));

        // Wrong case + surrounding whitespace falls back to the CI match.
        let ci = fs_read_xlsx(
            wd.clone(),
            "s.xlsx".to_string(),
            Some(" summary ".to_string()),
        )
        .await
        .expect("case-insensitive sheet read");
        assert!(ci.contains("from-summary"));

        // True misses keep the helpful "Available sheets" error.
        let err = fs_read_xlsx(wd, "s.xlsx".to_string(), Some("Nope".to_string()))
            .await
            .expect_err("missing sheet must error");
        assert!(err.contains("Available sheets: Summary, Data"));
    }

    #[tokio::test]
    async fn fs_read_xlsx_truncates_multibyte_content_on_char_boundary() {
        const MAX: usize = crate::text_util::MAX_EXTRACTED_TEXT_CHARS;
        // One 3-byte header row ("ab\n") shifts every following row to an
        // odd byte offset; rows of 2-byte chars then guarantee the even
        // truncation index lands mid-codepoint. A raw `&csv[..MAX]` slice
        // would panic here — the char-boundary backoff must kick in.
        let cell = "é".repeat(30_000); // 60_000 bytes per cell
        let mut rows = vec![vec!["ab".to_string()]];
        for _ in 0..9 {
            rows.push(vec![cell.clone()]);
        }
        // Reconstruct the CSV fs_read_xlsx will produce and verify the
        // premise: the cap index is NOT a char boundary.
        let mut expected_csv = String::from("ab\n");
        for _ in 0..9 {
            expected_csv.push_str(&cell);
            expected_csv.push('\n');
        }
        assert!(expected_csv.len() > MAX);
        assert!(
            !expected_csv.is_char_boundary(MAX),
            "fixture must straddle the cap with a multibyte char"
        );

        let dir = temp_dir("truncate_multibyte");
        let wd = dir.to_string_lossy().to_string();
        let sheets = vec![XlsxSheet {
            name: "Big".to_string(),
            rows,
        }];
        fs_write_xlsx(wd.clone(), "big.xlsx".to_string(), sheets, None)
            .await
            .expect("write xlsx");
        let out = fs_read_xlsx(wd, "big.xlsx".to_string(), None)
            .await
            .expect("read xlsx must not panic on multibyte truncation");
        assert!(out.contains("[... truncated:"));
        assert!(out.starts_with("ab\n"));
        // Truncated body is capped at MAX bytes (minus the backed-off char).
        let body = out.split("\n\n[... truncated:").next().unwrap();
        assert!(body.len() <= MAX);
        assert!(body.len() >= MAX - 4);
    }
}
