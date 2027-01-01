//! What a new file holds: an empty but valid file of the kind its ending names (a drawing, a Word document, a
//! spreadsheet, a presentation of one slide, a PDF of one blank page), so it opens in its editor and in other
//! programs. Every other ending starts empty. The XML is written out here, so a new file holds nothing of the
//! computer or program that made it.

use std::io::{Cursor, Write};

/// The content of a new file called `name`.
pub fn content(name: &str) -> Vec<u8> {
    match crate::model::ext_of(name).as_str() {
        "docx" => zipped(DOCX),
        "xlsx" => zipped(XLSX),
        "pptx" => zipped(PPTX),
        "pdf" => pdf(),
        _ if fileflop_shared::api::is_drawing(name) => fileflop_shared::api::EMPTY_DRAWING.into(),
        _ => Vec::new(),
    }
}

/// The parts of an office file, as a zip. (Writing into memory, with names that differ: it can't fail.)
fn zipped(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, xml) in parts {
        zip.start_file(*name, options).expect("a part of a new file");
        zip.write_all(b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n").expect("a part of a new file");
        zip.write_all(xml.as_bytes()).expect("a part of a new file");
    }
    zip.finish().expect("a new file").into_inner()
}

/// One blank A4 page. The table at the end says where each object starts, counted here.
fn pdf() -> Vec<u8> {
    let objects = ["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [3 0 R] /Count 1 >>", "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << >> >>"];
    let mut out = String::from("%PDF-1.7\n");
    let mut starts = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        starts.push(out.len());
        out += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
    }
    let table = out.len();
    let size = objects.len() + 1;
    out += &format!("xref\n0 {size}\n0000000000 65535 f \n");
    for start in starts {
        out += &format!("{start:010} 00000 n \n");
    }
    out += &format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n");
    out.into_bytes()
}

macro_rules! rels {
    ($($id:literal $kind:literal $target:literal),+) => {
        concat!("<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
            $("<Relationship Id=\"", $id, "\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/", $kind, "\" Target=\"", $target, "\"/>",)+
            "</Relationships>")
    };
}

macro_rules! types {
    ($($part:literal $kind:literal),+) => {
        concat!("<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">",
            "<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>",
            "<Default Extension=\"xml\" ContentType=\"application/xml\"/>",
            $("<Override PartName=\"", $part, "\" ContentType=\"application/vnd.openxmlformats-officedocument.", $kind, "+xml\"/>",)+
            "</Types>")
    };
}

macro_rules! heading {
    ($n:literal, $level:literal, $size:literal) => {
        concat!("<w:style w:type=\"paragraph\" w:styleId=\"Heading", $n, "\"><w:name w:val=\"heading ", $n, "\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/>",
            "<w:pPr><w:keepNext/><w:spacing w:before=\"240\" w:after=\"80\"/><w:outlineLvl w:val=\"", $level, "\"/></w:pPr><w:rPr><w:b/><w:sz w:val=\"", $size, "\"/></w:rPr></w:style>")
    };
}

const DOCX: &[(&str, &str)] = &[
    ("[Content_Types].xml", types!("/word/document.xml" "wordprocessingml.document.main", "/word/styles.xml" "wordprocessingml.styles", "/word/settings.xml" "wordprocessingml.settings")),
    ("_rels/.rels", rels!("rId1" "officeDocument" "word/document.xml")),
    ("word/_rels/document.xml.rels", rels!("rId1" "styles" "styles.xml", "rId2" "settings" "settings.xml")),
    (
        "word/document.xml",
        "<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body><w:p/><w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\" w:header=\"708\" w:footer=\"708\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>",
    ),
    (
        // (Without a mode Word opens the file in "Compatibility Mode", which holds newer features back.)
        "word/settings.xml",
        "<w:settings xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:compat><w:compatSetting w:name=\"compatibilityMode\" w:uri=\"http://schemas.microsoft.com/office/word\" w:val=\"15\"/></w:compat></w:settings>",
    ),
    (
        "word/styles.xml",
        concat!(
            "<w:styles xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">",
            "<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\" w:cs=\"Calibri\"/><w:sz w:val=\"22\"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after=\"160\" w:line=\"259\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults>",
            "<w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:qFormat/></w:style>",
            "<w:style w:type=\"paragraph\" w:styleId=\"Title\"><w:name w:val=\"Title\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/><w:rPr><w:sz w:val=\"56\"/></w:rPr></w:style>",
            heading!("1", "0", "32"),
            heading!("2", "1", "28"),
            heading!("3", "2", "24"),
            "</w:styles>"
        ),
    ),
];

const XLSX: &[(&str, &str)] = &[
    ("[Content_Types].xml", types!("/xl/workbook.xml" "spreadsheetml.sheet.main", "/xl/worksheets/sheet1.xml" "spreadsheetml.worksheet", "/xl/styles.xml" "spreadsheetml.styles")),
    ("_rels/.rels", rels!("rId1" "officeDocument" "xl/workbook.xml")),
    ("xl/_rels/workbook.xml.rels", rels!("rId1" "worksheet" "worksheets/sheet1.xml", "rId2" "styles" "styles.xml")),
    (
        "xl/workbook.xml",
        "<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets><sheet name=\"Sheet1\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>",
    ),
    ("xl/worksheets/sheet1.xml", "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData/></worksheet>"),
    (
        "xl/styles.xml",
        "<styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><fonts count=\"1\"><font><sz val=\"11\"/><name val=\"Calibri\"/></font></fonts><fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill></fills><borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs><cellXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/></cellXfs><cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles></styleSheet>",
    ),
];

macro_rules! slide_part {
    ($root:literal, $attrs:literal, $background:literal, $shapes:expr, $after:expr) => {
        concat!("<p:", $root, " xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"", $attrs, ">",
            "<p:cSld>", $background, "<p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>", $shapes, "</p:spTree></p:cSld>", $after, "</p:", $root, ">")
    };
}

/// A placeholder; `place` is where it sits and `list` how its lines look, both empty on the slide (it takes the
/// layout's).
macro_rules! holder {
    ($id:literal, $name:literal, $ph:literal, $place:expr, $list:expr) => {
        concat!("<p:sp><p:nvSpPr><p:cNvPr id=\"", $id, "\" name=\"", $name, "\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph ", $ph, "/></p:nvPr></p:nvSpPr><p:spPr>", $place, "</p:spPr><p:txBody><a:bodyPr/><a:lstStyle>", $list, "</a:lstStyle><a:p><a:endParaRPr/></a:p></p:txBody></p:sp>")
    };
}

macro_rules! at {
    ($x:literal, $y:literal, $w:literal, $h:literal) => {
        concat!("<a:xfrm><a:off x=\"", $x, "\" y=\"", $y, "\"/><a:ext cx=\"", $w, "\" cy=\"", $h, "\"/></a:xfrm>")
    };
}

macro_rules! title_and_subtitle {
    ($title:expr, $sub:expr, $centred:expr, $plain:expr) => {
        concat!(holder!("2", "Title", "type=\"ctrTitle\"", $title, $centred), holder!("3", "Subtitle", "type=\"subTitle\" idx=\"1\"", $sub, $plain))
    };
}

macro_rules! three {
    ($x:expr) => {
        concat!($x, $x, $x)
    };
}

const PPTX: &[(&str, &str)] = &[
    (
        "[Content_Types].xml",
        types!(
            "/ppt/presentation.xml" "presentationml.presentation.main",
            "/ppt/slideMasters/slideMaster1.xml" "presentationml.slideMaster",
            "/ppt/slideLayouts/slideLayout1.xml" "presentationml.slideLayout",
            "/ppt/slides/slide1.xml" "presentationml.slide",
            "/ppt/theme/theme1.xml" "theme"
        ),
    ),
    ("_rels/.rels", rels!("rId1" "officeDocument" "ppt/presentation.xml")),
    ("ppt/_rels/presentation.xml.rels", rels!("rId1" "slideMaster" "slideMasters/slideMaster1.xml", "rId2" "slide" "slides/slide1.xml", "rId3" "theme" "theme/theme1.xml")),
    (
        "ppt/presentation.xml",
        "<p:presentation xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"><p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rId1\"/></p:sldMasterIdLst><p:sldIdLst><p:sldId id=\"256\" r:id=\"rId2\"/></p:sldIdLst><p:sldSz cx=\"12192000\" cy=\"6858000\"/><p:notesSz cx=\"6858000\" cy=\"9144000\"/></p:presentation>",
    ),
    ("ppt/slideMasters/_rels/slideMaster1.xml.rels", rels!("rId1" "slideLayout" "../slideLayouts/slideLayout1.xml", "rId2" "theme" "../theme/theme1.xml")),
    (
        "ppt/slideMasters/slideMaster1.xml",
        slide_part!(
            "sldMaster",
            "",
            "<p:bg><p:bgPr><a:solidFill><a:schemeClr val=\"bg1\"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>",
            concat!(holder!("2", "Title", "type=\"title\"", at!("838200", "365125", "10515600", "1325563"), ""), holder!("3", "Text", "type=\"body\" idx=\"1\"", at!("838200", "1825625", "10515600", "4351338"), "")),
            concat!(
                "<p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/>",
                "<p:sldLayoutIdLst><p:sldLayoutId id=\"2147483649\" r:id=\"rId1\"/></p:sldLayoutIdLst>",
                "<p:txStyles><p:titleStyle><a:lvl1pPr><a:defRPr sz=\"4400\"><a:solidFill><a:schemeClr val=\"tx1\"/></a:solidFill><a:latin typeface=\"+mj-lt\"/></a:defRPr></a:lvl1pPr></p:titleStyle>",
                "<p:bodyStyle><a:lvl1pPr marL=\"228600\" indent=\"-228600\"><a:buChar char=\"&#8226;\"/><a:defRPr sz=\"2800\"><a:solidFill><a:schemeClr val=\"tx1\"/></a:solidFill><a:latin typeface=\"+mn-lt\"/></a:defRPr></a:lvl1pPr></p:bodyStyle>",
                "<p:otherStyle/></p:txStyles>"
            )
        ),
    ),
    ("ppt/slideLayouts/_rels/slideLayout1.xml.rels", rels!("rId1" "slideMaster" "../slideMasters/slideMaster1.xml")),
    (
        "ppt/slideLayouts/slideLayout1.xml",
        slide_part!(
            "sldLayout",
            " type=\"title\"",
            "",
            title_and_subtitle!(
                at!("1524000", "1122363", "9144000", "2387600"),
                at!("1524000", "3602038", "9144000", "1655762"),
                "<a:lvl1pPr algn=\"ctr\"/>",
                "<a:lvl1pPr marL=\"0\" indent=\"0\" algn=\"ctr\"><a:buNone/></a:lvl1pPr>"
            ),
            "<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>"
        ),
    ),
    ("ppt/slides/_rels/slide1.xml.rels", rels!("rId1" "slideLayout" "../slideLayouts/slideLayout1.xml")),
    ("ppt/slides/slide1.xml", slide_part!("sld", "", "", title_and_subtitle!("", "", "", ""), "<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>")),
    (
        "ppt/theme/theme1.xml",
        concat!(
            "<a:theme xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" name=\"Plain\"><a:themeElements>",
            "<a:clrScheme name=\"Plain\"><a:dk1><a:srgbClr val=\"000000\"/></a:dk1><a:lt1><a:srgbClr val=\"FFFFFF\"/></a:lt1><a:dk2><a:srgbClr val=\"1F2937\"/></a:dk2><a:lt2><a:srgbClr val=\"F3F4F6\"/></a:lt2>",
            "<a:accent1><a:srgbClr val=\"2563EB\"/></a:accent1><a:accent2><a:srgbClr val=\"D97706\"/></a:accent2><a:accent3><a:srgbClr val=\"059669\"/></a:accent3><a:accent4><a:srgbClr val=\"DC2626\"/></a:accent4><a:accent5><a:srgbClr val=\"7C3AED\"/></a:accent5><a:accent6><a:srgbClr val=\"0891B2\"/></a:accent6>",
            "<a:hlink><a:srgbClr val=\"2563EB\"/></a:hlink><a:folHlink><a:srgbClr val=\"7C3AED\"/></a:folHlink></a:clrScheme>",
            "<a:fontScheme name=\"Plain\"><a:majorFont><a:latin typeface=\"Calibri\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/></a:majorFont><a:minorFont><a:latin typeface=\"Calibri\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/></a:minorFont></a:fontScheme>",
            "<a:fmtScheme name=\"Plain\">",
            "<a:fillStyleLst>", three!("<a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>"), "</a:fillStyleLst>",
            "<a:lnStyleLst>", three!("<a:ln w=\"9525\"><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:ln>"), "</a:lnStyleLst>",
            "<a:effectStyleLst>", three!("<a:effectStyle><a:effectLst/></a:effectStyle>"), "</a:effectStyleLst>",
            "<a:bgFillStyleLst>", three!("<a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>"), "</a:bgFillStyleLst>",
            "</a:fmtScheme></a:themeElements></a:theme>"
        ),
    ),
];

#[cfg(test)]
mod tests {
    use super::content;
    use std::io::Read;

    /// Every part is well-formed XML, every relationship points at a part that is there, and every part named
    /// in the list of types is there.
    #[test]
    fn the_office_files_hang_together() {
        for name in ["a.docx", "A.XLSX", "a.pptx"] {
            let mut zip = zip::ZipArchive::new(std::io::Cursor::new(content(name))).unwrap();
            let names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
            for part in &names {
                let mut xml = String::new();
                zip.by_name(part).unwrap().read_to_string(&mut xml).unwrap();
                let doc = roxmltree::Document::parse(&xml).unwrap_or_else(|e| panic!("{name} {part}: {e}"));
                for node in doc.descendants() {
                    if let Some(target) = node.attribute("Target") {
                        // ("ppt/slides/_rels/slide1.xml.rels" speaks from "ppt/slides/".)
                        let mut at: Vec<&str> = part.split("_rels/").next().unwrap().split('/').filter(|s| !s.is_empty()).collect();
                        for step in target.split('/') {
                            if step == ".." {
                                at.pop();
                            } else {
                                at.push(step);
                            }
                        }
                        assert!(names.contains(&at.join("/")), "{name} {part}: {target}");
                    }
                    if let Some(listed) = node.attribute("PartName") {
                        assert!(names.iter().any(|n| n == &listed[1..]), "{name}: {listed}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_pdf_says_where_its_objects_are() {
        let pdf = String::from_utf8(content("a.pdf")).unwrap();
        assert!(pdf.starts_with("%PDF-") && pdf.ends_with("%%EOF\n"));
        let table: usize = pdf.split("startxref\n").nth(1).unwrap().lines().next().unwrap().parse().unwrap();
        assert!(pdf[table..].starts_with("xref\n0 4\n"));
        for (i, line) in pdf[table..].lines().skip(3).take(3).enumerate() {
            let start: usize = line.split(' ').next().unwrap().parse().unwrap();
            assert!(pdf[start..].starts_with(&format!("{} 0 obj", i + 1)));
        }
    }

    #[test]
    fn a_drawing_is_one_and_other_files_start_empty() {
        assert_eq!(content("a.excalidraw"), fileflop_shared::api::EMPTY_DRAWING.as_bytes());
        for name in ["a.txt", "a.md", "a.csv", "a.odt", "a", "docx"] {
            assert!(content(name).is_empty(), "{name}");
        }
    }
}
