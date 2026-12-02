use std::{
    io::{Cursor, Read},
    path::Path,
};

use crate::{Error, MAX_FILE_BYTES, Result};

mod ocr;

pub(crate) fn extract_with_ocr(name: &Path, data: &[u8]) -> Result<(String, Option<Error>)> {
    if data.len() > MAX_FILE_BYTES {
        return Err(Error::Limit);
    }
    let extension = extension(name);
    if matches!(extension.as_str(), "png" | "jpg" | "jpeg") {
        return Ok((ocr::image(&extension, data)?, None));
    }
    let text = extract(name, "", data)?;
    if extension == "pdf" {
        return ocr::pdf(data, text);
    }
    Ok((text, None))
}

pub(crate) fn supported(path: &Path) -> bool {
    matches!(
        extension(path).as_str(),
        "md" | "markdown"
            | "txt"
            | "pdf"
            | "docx"
            | "csv"
            | "tsv"
            | "json"
            | "toml"
            | "yaml"
            | "yml"
            | "html"
            | "htm"
    )
}

pub(crate) fn extract(name: &Path, mime: &str, data: &[u8]) -> Result<String> {
    if data.len() > MAX_FILE_BYTES {
        return Err(Error::Limit);
    }
    let mime = mime.split(';').next().unwrap_or_default().trim();
    let extension = extension(name);
    match mime {
        "application/pdf" => pdf(data),
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => docx(data),
        "text/html" => html(std::str::from_utf8(data).map_err(|_| Error::Format)?),
        _ if extension == "pdf" => pdf(data),
        _ if extension == "docx" => docx(data),
        _ if matches!(extension.as_str(), "html" | "htm") => {
            html(std::str::from_utf8(data).map_err(|_| Error::Format)?)
        }
        _ if mime.starts_with("text/") || supported(name) => {
            let data = data.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(data);
            String::from_utf8(data.to_vec()).map_err(|_| Error::Format)
        }
        _ => Err(Error::Format),
    }
}

pub(crate) fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

pub(crate) fn html(input: &str) -> Result<String> {
    html2text::from_read(input.as_bytes(), 100).map_err(|_| Error::Format)
}

fn pdf(data: &[u8]) -> Result<String> {
    pdf_extract::extract_text_from_mem(data).map_err(|_| Error::Format)
}

fn docx(data: &[u8]) -> Result<String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(data)).map_err(|_| Error::Format)?;
    let entry = zip
        .by_name("word/document.xml")
        .map_err(|_| Error::Format)?;
    let xml = read_bounded(entry, MAX_FILE_BYTES)?;
    let xml = std::str::from_utf8(&xml).map_err(|_| Error::Format)?;
    let doc = roxmltree::Document::parse(xml).map_err(|_| Error::Format)?;
    let mut text = String::new();
    for paragraph in doc.descendants().filter(|node| node.has_tag_name("p")) {
        for node in paragraph.descendants() {
            if node.has_tag_name("t") {
                text.push_str(node.text().unwrap_or_default());
            } else if node.has_tag_name("tab") {
                text.push('\t');
            } else if node.has_tag_name("br") {
                text.push('\n');
            }
        }
        text.push('\n');
    }
    Ok(text)
}

pub(crate) fn read_bounded(reader: impl Read, max: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Io)?;
    if bytes.len() > max {
        return Err(Error::Limit);
    }
    Ok(bytes)
}
