//! CLI smoke test (Sprint 1): `parse` then `plan` on a self-built EPUB.
//! The EPUB is generated in-code (stored zip entries) — no binary fixture,
//! no copyrighted text, nothing to license-check.

use std::io::{Cursor, Write};
use std::process::Command;

fn minimal_epub() -> Vec<u8> {
    fn add(w: &mut zip::ZipWriter<Cursor<Vec<u8>>>, name: &str, content: &str) {
        w.start_file(
            name,
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored),
        )
        .unwrap();
        w.write_all(content.as_bytes()).unwrap();
    }
    // One chapter of ~1900 words across 19 paragraphs → 2 episodes at T=1000.
    let paras: String = (0..19)
        .map(|_| format!("<p>{}</p>\n", "word ".repeat(100)))
        .collect();
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    add(&mut w, "mimetype", "application/epub+zip");
    add(
        &mut w,
        "META-INF/container.xml",
        r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>
<rootfile full-path="content.opf" media-type="application/oebps-package+xml"/>
</rootfiles></container>"#,
    );
    add(
        &mut w,
        "content.opf",
        r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>CLI Fixture</dc:title><dc:creator>Tester</dc:creator>
</metadata>
<manifest><item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/></manifest>
<spine><itemref idref="c1"/></spine>
</package>"#,
    );
    add(
        &mut w,
        "c1.xhtml",
        &format!(
            r#"<?xml version="1.0"?>
<html xmlns="http://www.w3.org/1999/xhtml"><head><title>C</title></head><body>
<h1>Chapter 1</h1>
{paras}</body></html>"#
        ),
    );
    w.finish().unwrap().into_inner()
}

#[test]
fn cli_parse_then_plan() {
    let dir = std::env::temp_dir().join(format!("bookcast-cli-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let epub = dir.join("fixture.epub");
    std::fs::write(&epub, minimal_epub()).unwrap();
    let bin = env!("CARGO_BIN_EXE_bookcast");

    let json_path = dir.join("book.json");
    let parse_out = Command::new(bin)
        .args([
            "parse",
            epub.to_str().unwrap(),
            "-o",
            json_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        parse_out.status.success(),
        "parse failed: {}",
        String::from_utf8_lossy(&parse_out.stderr)
    );
    let json_text = std::fs::read_to_string(&json_path).unwrap();
    assert!(
        json_text.contains("CLI Fixture"),
        "book json: {json_text:.200}"
    );

    let plan_out = Command::new(bin)
        .args([
            "plan",
            epub.to_str().unwrap(),
            "--minutes",
            "6.45", // ~1000 words
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        plan_out.status.success(),
        "plan failed: {}",
        String::from_utf8_lossy(&plan_out.stderr)
    );
    let plan_text = String::from_utf8_lossy(&plan_out.stdout);
    let plan: serde_json::Value = serde_json::from_str(&plan_text).expect("plan json");
    let episodes = plan["episodes"].as_array().expect("episodes array");
    assert_eq!(
        episodes.len(),
        2,
        "1900w at ~1000w target → 2 episodes: {plan_text}"
    );
    assert_eq!(episodes[0]["title"], "Chapter 1 (Part 1 of 2)");

    // Table mode also works.
    let table_out = Command::new(bin)
        .args(["plan", json_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(table_out.status.success());
    let table = String::from_utf8_lossy(&table_out.stdout);
    assert!(table.contains("CLI Fixture"), "table header: {table:.200}");

    let _ = std::fs::remove_dir_all(&dir);
}
