//! 出版級編譯匯出：在純 Rust 內產生最小但完整的 EPUB 3 與 DOCX（OOXML）檔案，
//! 不依賴外部服務或額外套件。ZIP 採 stored（不壓縮）格式，內容以 UTF-8 寫入。

use super::*;

const MAX_EXPORT_CHAPTERS: usize = 500;
const MAX_EXPORT_CONTENT_BYTES: usize = 25 * 1024 * 1024;

#[derive(Deserialize)]
pub(crate) struct ExportChapter {
    #[serde(default)]
    title: String,
    #[serde(default)]
    content: String,
}

#[derive(Deserialize)]
pub(crate) struct CompileExportRequest {
    format: String,
    #[serde(default)]
    book_title: String,
    #[serde(default)]
    bible: String,
    #[serde(default)]
    include_bible: bool,
    #[serde(default)]
    indent: bool,
    #[serde(default)]
    chapters: Vec<ExportChapter>,
}

pub(crate) async fn compile_export(
    Json(request): Json<CompileExportRequest>,
) -> Result<Response, ApiError> {
    let format = request.format.trim().to_ascii_lowercase();
    if request.chapters.is_empty() {
        return Err(ApiError::bad_request("目前沒有章節可以編譯匯出。"));
    }
    if request.chapters.len() > MAX_EXPORT_CHAPTERS {
        return Err(ApiError::bad_request("章節數量超過匯出上限（500 章）。"));
    }
    let content_bytes: usize = request
        .chapters
        .iter()
        .map(|chapter| chapter.title.len() + chapter.content.len())
        .sum();
    if content_bytes > MAX_EXPORT_CONTENT_BYTES {
        return Err(ApiError::bad_request("稿件內容超過匯出上限（25 MB）。"));
    }
    let title = normalized_title(&request.book_title);
    let (bytes, content_type, extension) = match format.as_str() {
        "epub" => (
            build_epub(&request, &title),
            "application/epub+zip",
            "epub",
        ),
        "docx" => (
            build_docx(&request, &title),
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            "docx",
        ),
        _ => {
            return Err(ApiError::bad_request(
                "不支援的匯出格式，請選擇 EPUB 或 DOCX。",
            ));
        }
    };
    let filename = format!("{}.{}", filename_slug(&title, "manuscript"), extension);
    let disposition = format!(
        "attachment; filename=\"manuscript.{extension}\"; filename*=UTF-8''{}",
        percent_encode(&filename)
    );
    let mut response = bytes.into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&disposition).map_err(ApiError::internal)?,
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

fn normalized_title(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(120)
        .collect();
    if cleaned.is_empty() {
        "未命名作品".to_owned()
    } else {
        cleaned
    }
}

fn filename_slug(title: &str, fallback: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|ch| match ch {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            ch if ch.is_whitespace() => '-',
            ch => ch,
        })
        .take(48)
        .collect();
    let trimmed = cleaned.trim_matches(['-', '.', ' ']).to_owned();
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed
    }
}

fn percent_encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'.' | b'_' | b'~') {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}

/// 移除 XML 1.0 不接受的控制字元並跳脫五大特殊字元。
fn escape_xml(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 16);
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(ch),
            ch if ch.is_control() => {}
            ch => out.push(ch),
        }
    }
    out
}

fn content_paragraphs(content: &str) -> Vec<String> {
    content
        .lines()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

fn chapter_title(chapter: &ExportChapter, index: usize) -> String {
    let title = chapter.title.trim();
    if title.is_empty() {
        format!("第 {} 章", index + 1)
    } else {
        title.to_owned()
    }
}

// ---------------------------------------------------------------------------
// 最小 ZIP writer（stored，支援 UTF-8 檔名）
// ---------------------------------------------------------------------------

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = if crc & 1 == 1 { 0xEDB8_8320 } else { 0 };
            crc = (crc >> 1) ^ mask;
        }
    }
    !crc
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn build_zip(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    const FLAGS_UTF8: u16 = 0x0800;
    const DOS_TIME: u16 = 0;
    const DOS_DATE: u16 = 0x0021;
    let mut out = Vec::new();
    let mut central = Vec::new();
    let mut count = 0u16;
    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        let size = data.len() as u32;
        let offset = out.len() as u32;
        push_u32(&mut out, 0x0403_4b50);
        push_u16(&mut out, 20);
        push_u16(&mut out, FLAGS_UTF8);
        push_u16(&mut out, 0);
        push_u16(&mut out, DOS_TIME);
        push_u16(&mut out, DOS_DATE);
        push_u32(&mut out, crc);
        push_u32(&mut out, size);
        push_u32(&mut out, size);
        push_u16(&mut out, name_bytes.len() as u16);
        push_u16(&mut out, 0);
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        push_u32(&mut central, 0x0201_4b50);
        push_u16(&mut central, 20);
        push_u16(&mut central, 20);
        push_u16(&mut central, FLAGS_UTF8);
        push_u16(&mut central, 0);
        push_u16(&mut central, DOS_TIME);
        push_u16(&mut central, DOS_DATE);
        push_u32(&mut central, crc);
        push_u32(&mut central, size);
        push_u32(&mut central, size);
        push_u16(&mut central, name_bytes.len() as u16);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u32(&mut central, 0);
        push_u32(&mut central, offset);
        central.extend_from_slice(name_bytes);
        count += 1;
    }
    let central_offset = out.len() as u32;
    let central_size = central.len() as u32;
    out.extend_from_slice(&central);
    push_u32(&mut out, 0x0605_4b50);
    push_u16(&mut out, 0);
    push_u16(&mut out, 0);
    push_u16(&mut out, count);
    push_u16(&mut out, count);
    push_u32(&mut out, central_size);
    push_u32(&mut out, central_offset);
    push_u16(&mut out, 0);
    out
}

fn format_iso_utc(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let (year, month, day) = civil_from_days(days);
    let rem = seconds % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

// ---------------------------------------------------------------------------
// EPUB 3
// ---------------------------------------------------------------------------

fn build_epub(request: &CompileExportRequest, title: &str) -> Vec<u8> {
    let now = now_seconds();
    let total_words: usize = request
        .chapters
        .iter()
        .map(|chapter| count_word_units(&chapter.content))
        .sum();
    let indent_class = if request.indent { " class=\"indent\"" } else { "" };
    let mut chapter_entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut manifest_chapters = String::new();
    let mut spine_chapters = String::new();
    let mut nav_items = String::new();
    let mut chapter_files: Vec<(String, String)> = Vec::new();

    for (index, chapter) in request.chapters.iter().enumerate() {
        let number = index + 1;
        let id = format!("chap{number:03}");
        let file = format!("text/chapter-{number:03}.xhtml");
        let heading = chapter_title(chapter, index);
        let paragraphs: String = content_paragraphs(&chapter.content)
            .into_iter()
            .map(|text| format!("<p{indent_class}>{}</p>", escape_xml(&text)))
            .collect::<Vec<_>>()
            .join("\n");
        let body = format!(
            "<section class=\"chapter\" epub:type=\"chapter\"><p class=\"chapter-kicker\">CHAPTER {number:02}</p><h2>{}</h2>\n{paragraphs}\n</section>",
            escape_xml(&heading)
        );
        let xhtml = render_xhtml(&heading, &body, "../style.css");
        chapter_files.push((file.clone(), xhtml));
        manifest_chapters.push_str(&format!(
            "<item id=\"{id}\" href=\"{file}\" media-type=\"application/xhtml+xml\"/>"
        ));
        spine_chapters.push_str(&format!("<itemref idref=\"{id}\"/>"));
        nav_items.push_str(&format!(
            "<li><a href=\"{file}\">{}</a></li>",
            escape_xml(&heading)
        ));
    }
    for (file, content) in &chapter_files {
        chapter_entries.push((format!("OEBPS/{file}"), content.as_bytes().to_vec()));
    }

    let mut manifest_extra = String::new();
    let mut spine_extra = String::new();
    let mut nav_appendix = String::new();
    let appendix_text = request.bible.trim();
    if request.include_bible && !appendix_text.is_empty() {
        let appendix_body = format!(
            "<section class=\"chapter appendix\" epub:type=\"appendix\"><h2>附錄・故事聖經</h2><pre class=\"bible-pre\">{}</pre></section>",
            escape_xml(appendix_text)
        );
        let appendix = render_xhtml("附錄・故事聖經", &appendix_body, "../style.css");
        chapter_entries.push((
            "OEBPS/text/appendix.xhtml".to_owned(),
            appendix.into_bytes(),
        ));
        manifest_extra.push_str(
            "<item id=\"appendix\" href=\"text/appendix.xhtml\" media-type=\"application/xhtml+xml\"/>",
        );
        spine_extra.push_str("<itemref idref=\"appendix\"/>");
        nav_appendix.push_str("<li><a href=\"text/appendix.xhtml\">附錄・故事聖經</a></li>");
    }

    let title_body = format!(
        "<section class=\"title-page\" epub:type=\"titlepage\"><h1>{}</h1><p class=\"book-meta\">共 {} 章 · {} 字</p><p class=\"book-meta\">紙鳶 Studio 編譯</p></section>",
        escape_xml(title),
        request.chapters.len(),
        total_words.to_locale()
    );
    let title_xhtml = render_xhtml(title, &title_body, "style.css");
    let nav_body = format!(
        "<nav epub:type=\"toc\" id=\"toc\"><h1>目錄</h1><ol>{}{}</ol></nav>",
        nav_items, nav_appendix
    );
    let nav_xhtml = render_xhtml("目錄", &nav_body, "style.css");

    let opf = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="book-id" xml:lang="zh-Hant">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="book-id">urn:kite-studio:{now}</dc:identifier>
    <dc:title>{title}</dc:title>
    <dc:language>zh-Hant</dc:language>
    <dc:creator>紙鳶 Studio</dc:creator>
    <meta property="dcterms:modified">{modified}</meta>
  </metadata>
  <manifest>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="css" href="style.css" media-type="text/css"/>
    <item id="titlepage" href="text/title.xhtml" media-type="application/xhtml+xml"/>
    {manifest_chapters}
    {manifest_extra}
  </manifest>
  <spine toc="nav">
    <itemref idref="titlepage"/>
    {spine_chapters}
    {spine_extra}
  </spine>
</package>"#,
        title = escape_xml(title),
        modified = format_iso_utc(now),
    );

    let container = r#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;

    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    entries.push(("mimetype".to_owned(), b"application/epub+zip".to_vec()));
    entries.push((
        "META-INF/container.xml".to_owned(),
        container.as_bytes().to_vec(),
    ));
    entries.push(("OEBPS/content.opf".to_owned(), opf.into_bytes()));
    entries.push(("OEBPS/nav.xhtml".to_owned(), nav_xhtml.into_bytes()));
    entries.push((
        "OEBPS/style.css".to_owned(),
        EPUB_CSS.as_bytes().to_vec(),
    ));
    entries.push((
        "OEBPS/text/title.xhtml".to_owned(),
        title_xhtml.into_bytes(),
    ));
    entries.extend(chapter_entries);
    build_zip(&entries)
}

fn render_xhtml(title: &str, body: &str, css_href: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops" xml:lang="zh-Hant" lang="zh-Hant">
<head>
  <meta charset="utf-8"/>
  <title>{title}</title>
  <link rel="stylesheet" type="text/css" href="{css_href}"/>
</head>
<body>
{body}
</body>
</html>"#,
        title = escape_xml(title),
    )
}

const EPUB_CSS: &str = r#"@charset "UTF-8";
body { margin: 0; padding: 0; font-family: "Noto Serif TC", "PMingLiU", Georgia, serif; line-height: 1.9; color: #26221e; }
.title-page { padding: 26% 8% 0; text-align: center; }
.title-page h1 { margin: 0 0 18px; font-size: 2em; letter-spacing: .06em; }
.title-page .book-meta { margin: 6px 0; color: #6e6358; font-size: .9em; }
.chapter { margin: 0; padding: 0 4%; }
.chapter-kicker { margin: 0 0 8px; text-align: center; color: #8c7b6b; font-family: sans-serif; font-size: .72em; letter-spacing: .2em; }
.chapter h2 { margin: 0 0 1.4em; text-align: center; font-size: 1.45em; }
p { margin: 0 0 .85em; text-align: justify; }
p.indent { text-indent: 2em; }
.bible-pre { white-space: pre-wrap; font-family: inherit; font-size: .92em; line-height: 1.8; color: #433c35; }
"#;

trait LocaleNumber {
    fn to_locale(&self) -> String;
}

impl LocaleNumber for usize {
    fn to_locale(&self) -> String {
        let raw = self.to_string();
        let mut out = String::new();
        for (index, ch) in raw.chars().enumerate() {
            if index > 0 && (raw.len() - index) % 3 == 0 {
                out.push(',');
            }
            out.push(ch);
        }
        out
    }
}

// ---------------------------------------------------------------------------
// DOCX（Office Open XML）
// ---------------------------------------------------------------------------

fn docx_run(text: &str, bold: bool, size_half_points: u16) -> String {
    let bold_tag = if bold { "<w:b/>" } else { "" };
    format!(
        "<w:r><w:rPr>{bold_tag}<w:sz w:val=\"{size_half_points}\"/><w:szCs w:val=\"{size_half_points}\"/></w:rPr><w:t xml:space=\"preserve\">{}</w:t></w:r>",
        escape_xml(text)
    )
}

fn docx_title_paragraph(text: &str, size: u16, bold: bool) -> String {
    format!(
        "<w:p><w:pPr><w:jc w:val=\"center\"/></w:pPr>{}</w:p>",
        docx_run(text, bold, size)
    )
}

fn docx_chapter_heading(text: &str) -> String {
    format!(
        "<w:p><w:pPr><w:pageBreakBefore/><w:jc w:val=\"center\"/><w:spacing w:after=\"360\"/></w:pPr>{}</w:p>",
        docx_run(text, true, 32)
    )
}

fn docx_body_paragraph(text: &str, indent: bool) -> String {
    let ind = if indent {
        "<w:ind w:firstLine=\"480\"/>"
    } else {
        ""
    };
    format!(
        "<w:p><w:pPr>{ind}<w:spacing w:after=\"140\" w:line=\"360\" w:lineRule=\"auto\"/></w:pPr>{}</w:p>",
        docx_run(text, false, 24)
    )
}

fn build_docx(request: &CompileExportRequest, title: &str) -> Vec<u8> {
    let total_words: usize = request
        .chapters
        .iter()
        .map(|chapter| count_word_units(&chapter.content))
        .sum();
    let mut body = String::new();
    body.push_str(&docx_title_paragraph(title, 44, true));
    body.push_str(&docx_title_paragraph(
        &format!("共 {} 章 · {} 字", request.chapters.len(), total_words),
        22,
        false,
    ));
    body.push_str(&docx_title_paragraph("紙鳶 Studio 編譯", 22, false));

    for (index, chapter) in request.chapters.iter().enumerate() {
        let heading = chapter_title(chapter, index);
        body.push_str(&docx_chapter_heading(&heading));
        for paragraph in content_paragraphs(&chapter.content) {
            body.push_str(&docx_body_paragraph(&paragraph, request.indent));
        }
    }
    let appendix_text = request.bible.trim();
    if request.include_bible && !appendix_text.is_empty() {
        body.push_str(&docx_chapter_heading("附錄・故事聖經"));
        for line in appendix_text.lines() {
            let trimmed = line.trim_end();
            if trimmed.trim().is_empty() {
                continue;
            }
            body.push_str(&docx_body_paragraph(trimmed, false));
        }
    }

    let document = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    {body}
    <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1320" w:bottom="1440" w:left="1320" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>
  </w:body>
</w:document>"#
    );

    let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
  <Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
</Types>"#;
    let root_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#;
    let document_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;
    let styles = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:docDefaults>
    <w:rPrDefault><w:rPr><w:rFonts w:ascii="Georgia" w:hAnsi="Georgia" w:eastAsia="PMingLiU"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr></w:rPrDefault>
    <w:pPrDefault><w:pPr><w:spacing w:line="360" w:lineRule="auto"/></w:pPr></w:pPrDefault>
  </w:docDefaults>
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style>
</w:styles>"#;

    let entries: Vec<(String, Vec<u8>)> = vec![
        (
            "[Content_Types].xml".to_owned(),
            content_types.as_bytes().to_vec(),
        ),
        ("_rels/.rels".to_owned(), root_rels.as_bytes().to_vec()),
        ("word/document.xml".to_owned(), document.into_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            document_rels.as_bytes().to_vec(),
        ),
        ("word/styles.xml".to_owned(), styles.as_bytes().to_vec()),
    ];
    build_zip(&entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip_entries(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
        let mut entries = Vec::new();
        let mut offset = 0usize;
        while offset + 30 <= bytes.len() {
            let signature = u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
            if signature != 0x0403_4b50 {
                break;
            }
            let method = u16::from_le_bytes(bytes[offset + 8..offset + 10].try_into().unwrap());
            assert_eq!(method, 0, "entries should be stored");
            let compressed = u32::from_le_bytes(bytes[offset + 18..offset + 22].try_into().unwrap()) as usize;
            let uncompressed = u32::from_le_bytes(bytes[offset + 22..offset + 26].try_into().unwrap()) as usize;
            assert_eq!(compressed, uncompressed);
            let name_len = u16::from_le_bytes(bytes[offset + 26..offset + 28].try_into().unwrap()) as usize;
            let extra_len = u16::from_le_bytes(bytes[offset + 28..offset + 30].try_into().unwrap()) as usize;
            let name_start = offset + 30;
            let name = String::from_utf8(bytes[name_start..name_start + name_len].to_vec()).unwrap();
            let data_start = name_start + name_len + extra_len;
            let data = bytes[data_start..data_start + compressed].to_vec();
            entries.push((name, data));
            offset = data_start + compressed;
        }
        entries
    }

    fn text_of(data: &[u8]) -> String {
        String::from_utf8(data.to_vec()).unwrap()
    }

    fn sample_request(format: &str) -> CompileExportRequest {
        CompileExportRequest {
            format: format.to_owned(),
            book_title: "星圖 & 潮聲".to_owned(),
            bible: "## 世界觀\n燈塔 <北方> 的規則。".to_owned(),
            include_bible: true,
            indent: true,
            chapters: vec![
                ExportChapter {
                    title: "第一話・<序>".to_owned(),
                    content: "星盤在潮聲裡微微發亮。\n\n「你聽見了嗎？」她問。".to_owned(),
                },
                ExportChapter {
                    title: "".to_owned(),
                    content: "第二章的內容 & 結尾。".to_owned(),
                },
            ],
        }
    }

    #[test]
    fn zip_round_trip_and_crc_are_valid() {
        let entries = vec![
            ("a.txt".to_owned(), b"hello".to_vec()),
            ("b/c.txt".to_owned(), "中文".as_bytes().to_vec()),
        ];
        let zip = build_zip(&entries);
        let parsed = zip_entries(&zip);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].0, "a.txt");
        assert_eq!(parsed[0].1, b"hello");
        assert_eq!(parsed[1].0, "b/c.txt");
        assert_eq!(text_of(&parsed[1].1), "中文");
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn epub_contains_valid_opf_nav_and_escaped_chapters() {
        let bytes = build_epub(&sample_request("epub"), "星圖 & 潮聲");
        let entries = zip_entries(&bytes);
        assert_eq!(entries[0].0, "mimetype");
        assert_eq!(text_of(&entries[0].1), "application/epub+zip");
        let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
        assert!(names.contains(&"META-INF/container.xml"));
        assert!(names.contains(&"OEBPS/content.opf"));
        assert!(names.contains(&"OEBPS/nav.xhtml"));
        assert!(names.contains(&"OEBPS/text/chapter-001.xhtml"));
        assert!(names.contains(&"OEBPS/text/chapter-002.xhtml"));
        assert!(names.contains(&"OEBPS/text/appendix.xhtml"));

        let opf = text_of(&entries.iter().find(|(n, _)| n == "OEBPS/content.opf").unwrap().1);
        assert!(opf.contains("version=\"3.0\""));
        assert!(opf.contains("星圖 &amp; 潮聲"));
        assert!(opf.contains("dcterms:modified"));
        assert!(opf.contains("text/appendix.xhtml"));

        let nav = text_of(&entries.iter().find(|(n, _)| n == "OEBPS/nav.xhtml").unwrap().1);
        assert!(nav.contains("第一話・&lt;序&gt;"));
        assert!(nav.contains("text/chapter-002.xhtml"));

        let chapter = text_of(
            &entries
                .iter()
                .find(|(n, _)| n == "OEBPS/text/chapter-001.xhtml")
                .unwrap()
                .1,
        );
        assert!(chapter.contains("第一話・&lt;序&gt;"));
        assert!(chapter.contains("<p class=\"indent\">星盤在潮聲裡微微發亮。</p>"));
        assert!(chapter.contains("「你聽見了嗎？」她問。"));

        let appendix = text_of(
            &entries
                .iter()
                .find(|(n, _)| n == "OEBPS/text/appendix.xhtml")
                .unwrap()
                .1,
        );
        assert!(appendix.contains("燈塔 &lt;北方&gt; 的規則。"));
    }

    #[test]
    fn docx_contains_required_parts_and_indented_paragraphs() {
        let bytes = build_docx(&sample_request("docx"), "星圖 & 潮聲");
        let entries = zip_entries(&bytes);
        let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
        assert!(names.contains(&"[Content_Types].xml"));
        assert!(names.contains(&"_rels/.rels"));
        assert!(names.contains(&"word/document.xml"));
        assert!(names.contains(&"word/styles.xml"));
        let document = text_of(
            &entries
                .iter()
                .find(|(n, _)| n == "word/document.xml")
                .unwrap()
                .1,
        );
        assert!(document.contains("星圖 &amp; 潮聲"));
        assert!(document.contains("w:firstLine=\"480\""));
        assert!(document.contains("星盤在潮聲裡微微發亮。"));
        assert!(document.contains("第二章的內容 &amp; 結尾。"));
        assert!(document.contains("附錄・故事聖經"));
        assert!(document.contains("燈塔 &lt;北方&gt; 的規則。"));
        assert!(document.contains("w:pageBreakBefore"));
    }

    #[tokio::test]
    async fn compile_export_rejects_empty_and_unsupported_requests() {
        let empty = CompileExportRequest {
            format: "epub".to_owned(),
            book_title: String::new(),
            bible: String::new(),
            include_bible: false,
            indent: false,
            chapters: Vec::new(),
        };
        assert!(compile_export(Json(empty)).await.is_err());

        let unknown = CompileExportRequest {
            format: "pdf".to_owned(),
            ..sample_request("pdf")
        };
        assert!(compile_export(Json(unknown)).await.is_err());
    }

    #[tokio::test]
    async fn compile_export_returns_binary_headers() {
        let response = compile_export(Json(sample_request("epub"))).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/epub+zip"
        );
        let disposition = response
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(disposition.starts_with("attachment; filename=\"manuscript.epub\""));
        assert!(disposition.contains("filename*=UTF-8''"));
    }
}
