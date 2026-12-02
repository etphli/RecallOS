use std::{
    collections::{BTreeSet, HashSet},
    io::{Cursor, ErrorKind, Write},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use image::{ImageFormat, ImageReader};

use crate::{Error, MAX_TEXT_BYTES, Result, document::read_bounded};

const MAX_PAGES: u32 = 8;
const MAX_PDF_INFO_BYTES: usize = 64 * 1024;
const RENDER_EDGE: usize = 2400;
const MAX_RENDER_BYTES: usize = RENDER_EDGE * RENDER_EDGE + 1024;
const MAX_IMAGE_EDGE: u32 = 8192;
const MAX_IMAGE_PIXELS: u64 = 16_000_000;
const OCR_TIME: Duration = Duration::from_secs(60);
const INSTALL_POPPLER: &str = "install poppler-utils on the Pi to read scanned PDFs";
const INSTALL_TESSERACT: &str = "install tesseract-ocr and tesseract-ocr-eng on the Pi";

pub(super) fn pdf(data: &[u8], mut text_layer: String) -> Result<(String, Option<Error>)> {
    let deadline = Instant::now() + OCR_TIME;
    if text_layer.trim().is_empty() {
        let pages = pdf_page_count(data, deadline)?;
        let recognized = recognize_pdf(data, 1..=pages, "", MAX_TEXT_BYTES, deadline)?;
        return Ok((require_text(recognized)?, None));
    }

    // PDF imports with selectable text can succeed without the optional OCR tools.
    let limit = MAX_TEXT_BYTES.saturating_sub(text_layer.len() + 2);
    let additional = match recognize_pdf_images(data, limit, deadline) {
        Ok(additional) => additional,
        Err(error) => return Ok((text_layer, Some(error))),
    };
    if !additional.is_empty() {
        text_layer.push_str("\n\n");
        text_layer.push_str(&additional);
    }
    Ok((text_layer, None))
}

fn recognize_pdf_images(data: &[u8], limit: usize, deadline: Instant) -> Result<String> {
    let last_page = MAX_PAGES.to_string();
    let images = run(
        Command::new("pdfimages"),
        &["-list", "-l", &last_page, "-"],
        data,
        MAX_PDF_INFO_BYTES,
        deadline,
        INSTALL_POPPLER,
    )?;
    let pages: BTreeSet<u32> = std::str::from_utf8(&images)
        .map_err(|_| Error::Format)?
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let page = fields.next()?.parse().ok()?;
            fields.next()?; // Image number
            ((1..=MAX_PAGES).contains(&page) && matches!(fields.next()?, "image" | "stencil"))
                .then_some(page)
        })
        .collect();
    if pages.is_empty() {
        return Ok(String::new());
    }
    if limit == 0 {
        return Err(Error::Limit);
    }
    // Poppler delimits the text of each page with a form feed. Use it only
    // to identify OCR lines that are already present on the same page.
    let native = run(
        Command::new("pdftotext"),
        &["-enc", "UTF-8", "-l", &last_page, "-", "-"],
        data,
        MAX_TEXT_BYTES,
        deadline,
        INSTALL_POPPLER,
    )?;
    let native = std::str::from_utf8(&native).map_err(|_| Error::Format)?;
    recognize_pdf(data, pages, native, limit, deadline)
}

fn pdf_page_count(data: &[u8], deadline: Instant) -> Result<u32> {
    let info = run(
        Command::new("pdfinfo"),
        &["-enc", "UTF-8", "-"],
        data,
        MAX_PDF_INFO_BYTES,
        deadline,
        INSTALL_POPPLER,
    )?;
    let pages = std::str::from_utf8(&info)
        .map_err(|_| Error::Format)?
        .lines()
        .filter_map(|line| line.strip_prefix("Pages:"))
        .next_back()
        .and_then(|count| count.trim().parse().ok())
        .filter(|&count| count > 0)
        .ok_or(Error::Format)?;
    if pages > MAX_PAGES {
        return Err(Error::Ocr("split scans into PDFs of at most 8 pages"));
    }
    Ok(pages)
}

fn recognize_pdf(
    data: &[u8],
    pages: impl IntoIterator<Item = u32>,
    native: &str,
    limit: usize,
    deadline: Instant,
) -> Result<String> {
    let native_pages: Vec<_> = native.split('\x0c').take(MAX_PAGES as usize).collect();
    let mut text = String::new();
    let edge = RENDER_EDGE.to_string();
    for page in pages {
        let native = native_pages.get((page - 1) as usize).copied().unwrap_or("");
        let page = page.to_string();
        let raster = run(
            Command::new("pdftoppm"),
            &[
                "-f",
                &page,
                "-l",
                &page,
                "-singlefile",
                "-scale-to",
                &edge,
                "-gray",
                "-",
            ],
            data,
            MAX_RENDER_BYTES,
            deadline,
            INSTALL_POPPLER,
        )?;
        let recognized = recognize(&raster, deadline)?;
        let page_text = if native.trim().is_empty() {
            recognized
        } else {
            let native_lines: HashSet<_> = native.lines().map(normalize_line).collect();
            recognized
                .lines()
                .filter(|line| !native_lines.contains(&normalize_line(line)))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let page_text = page_text.trim();
        if !page_text.is_empty() {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            if text.len() + page_text.len() > limit {
                return Err(Error::Limit);
            }
            text.push_str(page_text);
        }
    }
    Ok(text)
}

fn normalize_line(line: &str) -> String {
    line.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub(super) fn image(extension: &str, data: &[u8]) -> Result<String> {
    let format = if extension == "png" {
        ImageFormat::Png
    } else {
        ImageFormat::Jpeg
    };
    let (width, height) = ImageReader::with_format(Cursor::new(data), format)
        .into_dimensions()
        .map_err(|_| Error::Format)?;
    if width > MAX_IMAGE_EDGE
        || height > MAX_IMAGE_EDGE
        || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS
    {
        return Err(Error::Ocr(
            "resize the scan to at most 16 megapixels and 8192 pixels on each side",
        ));
    }
    require_text(recognize(data, Instant::now() + OCR_TIME)?)
}

fn recognize(data: &[u8], deadline: Instant) -> Result<String> {
    let mut command = Command::new("tesseract");
    command.env("OMP_THREAD_LIMIT", "1");
    let text = run(
        command,
        &["stdin", "stdout", "-l", "eng"],
        data,
        MAX_TEXT_BYTES,
        deadline,
        INSTALL_TESSERACT,
    )?;
    Ok(std::str::from_utf8(&text)
        .map_err(|_| Error::Format)?
        .trim()
        .to_owned())
}

fn require_text(text: String) -> Result<String> {
    if text.is_empty() {
        return Err(Error::Ocr(
            "no text was recognized; try a clearer scan or a searchable export",
        ));
    }
    Ok(text)
}

fn run(
    mut command: Command,
    args: &[&str],
    input: &[u8],
    limit: usize,
    deadline: Instant,
    install: &'static str,
) -> Result<Vec<u8>> {
    if Instant::now() >= deadline {
        return Err(timeout());
    }
    // Pipe the selected bytes and discard tool diagnostics, which can contain document data.
    let mut child = command
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| match error.kind() {
            ErrorKind::NotFound | ErrorKind::PermissionDenied => Error::Ocr(install),
            _ => Error::Io,
        })?;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    thread::scope(|scope| {
        // Drain output while writing input so neither pipe blocks the other.
        let writer = scope.spawn(move || stdin.write_all(input));
        let reader = scope.spawn(move || read_bounded(stdout, limit));
        let status = wait(&mut child, deadline);
        if status.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let status = status?;
        let output = reader.join().map_err(|_| Error::Io)??;
        if !status.success() {
            return Err(Error::Ocr(match install {
                INSTALL_TESSERACT => {
                    "Tesseract could not read the scan. Check tesseract-ocr-eng or try a new export"
                }
                _ => "Poppler could not read the scanned PDF. Try a new export",
            }));
        }
        writer
            .join()
            .map_err(|_| Error::Io)?
            .map_err(|_| Error::Io)?;
        Ok(output)
    })
}

fn wait(child: &mut Child, deadline: Instant) -> Result<ExitStatus> {
    loop {
        if let Some(status) = child.try_wait().map_err(|_| Error::Io)? {
            return Ok(status);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(timeout());
        }
        thread::sleep(remaining.min(Duration::from_millis(20)));
    }
}

fn timeout() -> Error {
    Error::Ocr("timed out after 60 seconds. Try a smaller scan")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn tool_output_has_a_hard_byte_limit() {
        let result = run(
            Command::new("/bin/sh"),
            &["-c", "printf 'too much'"],
            b"",
            4,
            Instant::now() + Duration::from_secs(5),
            INSTALL_TESSERACT,
        );
        assert!(matches!(result, Err(Error::Limit)));
    }

    #[test]
    fn tool_is_stopped_when_deadline_expires() {
        let started = Instant::now();
        let result = run(
            Command::new("/bin/sleep"),
            &["15"],
            b"",
            1024,
            started + Duration::from_millis(100),
            INSTALL_TESSERACT,
        );
        assert!(matches!(result, Err(Error::Ocr(message)) if message.starts_with("timed out")));
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
