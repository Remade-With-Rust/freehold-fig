//! Freehold (Tim, 2026-11-07 and 2026-11-08): names in saved files, the file type and the URL scheme
//! move to Freehold. A save writes only the new names; a file the old app saved still opens, and Save
//! writes it under the new extension beside the old one, which is never changed. Old links still
//! read. The old names are spelled in pieces here, so no brand rule can rewrite both sides of a test.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use figcraft_engine::Session;
use serde_json::{Value, json};

const OLD_EXT: &str = concat!("fig", "craft");
const OLD_SCHEME: &str = concat!("fig", "craft://");

fn ex(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("freehold-names-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The members of a saved file.
fn members(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    (0..z.len())
        .map(|i| {
            let mut f = z.by_index(i).unwrap();
            let mut out = Vec::new();
            f.read_to_end(&mut out).unwrap();
            (f.name().to_string(), out)
        })
        .collect()
}

fn format_of(path: &Path) -> String {
    let doc = members(&std::fs::read(path).unwrap()).into_iter().find(|(n, _)| n == "document.json").unwrap().1;
    serde_json::from_slice::<Value>(&doc).unwrap()["format"].as_str().unwrap().to_string()
}

/// A file as the old app saved it: the same archive with the old format id.
fn as_figcraft_saved(bytes: &[u8]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, mut data) in members(bytes) {
        if name == "document.json" {
            let mut v: Value = serde_json::from_slice(&data).unwrap();
            v["format"] = json!(OLD_EXT);
            data = serde_json::to_vec(&v).unwrap();
        }
        z.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(&data).unwrap();
    }
    z.finish().unwrap().into_inner()
}

/// A small document saved by the old app as `<dir>/<stem>.figcraft`.
fn old_file(d: &Path, stem: &str) -> PathBuf {
    let mut s = Session::new();
    ex(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 30}));
    let bytes = figcraft_format::save_bytes(s.doc().unwrap(), None).unwrap();
    let path = d.join(format!("{stem}.{OLD_EXT}"));
    std::fs::write(&path, as_figcraft_saved(&bytes)).unwrap();
    path
}

#[test]
fn the_new_names_and_the_old_ones() {
    assert_eq!(figcraft_format::EXTENSION, "free-fig");
    assert_eq!(figcraft_format::FORMAT, "freehold-fig");
    assert_eq!(figcraft_format::OLD_EXTENSION, OLD_EXT);
}

#[test]
fn a_fresh_save_carries_only_the_new_names() {
    let d = dir("fresh");
    let mut s = Session::new();
    ex(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 30}));
    let r = ex(&mut s, "file.saveAs", json!({"path": d.join("Poster").to_string_lossy()}));
    let path = PathBuf::from(r["path"].as_str().unwrap());
    assert_eq!(path.extension().and_then(|e| e.to_str()), Some("free-fig"), "no extension adds Freehold's");
    assert_eq!(format_of(&path), "freehold-fig");
    for (name, data) in members(&std::fs::read(&path).unwrap()) {
        assert!(!String::from_utf8_lossy(&data).contains(&format!("\"{OLD_EXT}\"")), "{name} names the old format");
    }
    // A download (no path) is named the new way too.
    let r = ex(&mut s, "file.saveAs", json!({"data": true}));
    assert!(r["name"].as_str().unwrap().ends_with(".free-fig"), "{r}");
}

#[test]
fn a_file_figcraft_saved_opens_and_save_writes_the_new_name_beside_it() {
    let d = dir("beside");
    let old = old_file(&d, "Poster");
    let before = std::fs::read(&old).unwrap();
    let mut s = Session::new();
    ex(&mut s, "file.open", json!({"path": old.to_string_lossy()}));
    assert_eq!(s.doc().unwrap().node_count(), {
        let mut t = Session::new();
        ex(&mut t, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 30}));
        t.doc().unwrap().node_count()
    });
    ex(&mut s, "shape.rectangle", json!({"x": 100, "y": 0, "width": 10, "height": 10}));
    let r = ex(&mut s, "file.save", json!({}));
    let new = d.join("Poster.free-fig");
    assert_eq!(PathBuf::from(r["path"].as_str().unwrap()), new, "{r}");
    assert_eq!(format_of(&new), "freehold-fig");
    assert_eq!(std::fs::read(&old).unwrap(), before, "the file the old app saved is untouched");
    // The tab follows the new file: the next save goes there too.
    ex(&mut s, "shape.rectangle", json!({"x": 200, "y": 0, "width": 10, "height": 10}));
    assert_eq!(PathBuf::from(ex(&mut s, "file.save", json!({}))["path"].as_str().unwrap()), new);
    assert_eq!(std::fs::read(&old).unwrap(), before);
    // And the new file opens again.
    let mut t = Session::new();
    ex(&mut t, "file.open", json!({"path": new.to_string_lossy()}));
    assert_eq!(t.doc().unwrap().node_count(), s.doc().unwrap().node_count());
}

#[test]
fn save_keeps_to_the_old_file_when_the_new_name_is_taken() {
    let d = dir("taken");
    let old = old_file(&d, "Poster");
    let taken = d.join("Poster.free-fig");
    std::fs::write(&taken, b"someone else's file").unwrap();
    let mut s = Session::new();
    ex(&mut s, "file.open", json!({"path": old.to_string_lossy()}));
    ex(&mut s, "shape.rectangle", json!({"x": 100, "y": 0, "width": 10, "height": 10}));
    let r = ex(&mut s, "file.save", json!({}));
    assert_eq!(PathBuf::from(r["path"].as_str().unwrap()), old, "{r}");
    assert_eq!(std::fs::read(&taken).unwrap(), b"someone else's file");
    assert_eq!(format_of(&old), "freehold-fig", "saved in Freehold's format");
}

#[test]
fn auto_save_writes_the_new_name_beside_an_old_file_too() {
    let d = dir("auto");
    let old = old_file(&d, "Poster");
    let before = std::fs::read(&old).unwrap();
    let mut s = Session::new();
    ex(&mut s, "file.open", json!({"path": old.to_string_lossy()}));
    ex(&mut s, "shape.rectangle", json!({"x": 100, "y": 0, "width": 10, "height": 10}));
    let tab = figcraft_engine::branches::file_tab(&s);
    let snapshot = figcraft_engine::cmd::file::FileSnapshot::of(&s.docs[tab]);
    let bytes = snapshot.encode().unwrap();
    assert!(snapshot.save(&mut s, &bytes).unwrap(), "auto-save wrote the file");
    assert_eq!(format_of(&d.join("Poster.free-fig")), "freehold-fig");
    assert_eq!(std::fs::read(&old).unwrap(), before, "the file the old app saved is untouched");
    assert_eq!(s.docs[tab].path.as_deref().map(PathBuf::from), Some(d.join("Poster.free-fig")));
}

#[test]
fn a_name_a_person_types_with_the_old_extension_is_honoured_in_the_new_format() {
    let d = dir("typed");
    let mut s = Session::new();
    ex(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 30}));
    let path = d.join(format!("Typed.{OLD_EXT}"));
    let r = ex(&mut s, "file.saveAs", json!({"path": path.to_string_lossy()}));
    assert_eq!(PathBuf::from(r["path"].as_str().unwrap()), path);
    assert_eq!(format_of(&path), "freehold-fig");
}

#[test]
fn links_are_written_new_and_old_ones_still_read() {
    use figcraft_engine::cmd::comment::{link, parse_link};
    assert!(link(5).starts_with("freehold-fig://comment/"), "{}", link(5));
    assert_eq!(parse_link(&format!("{OLD_SCHEME}comment/5")), Some(5));
    assert_eq!(parse_link(&link(7)), Some(7));
    let local = figcraft_collab::code::Local::new(std::net::Ipv4Addr::new(192, 168, 1, 20), 47900, 0x123_4567_89ab);
    let new = local.link();
    assert!(new.starts_with("freehold-fig://join?"), "{new}");
    let old = new.replacen("freehold-fig://", OLD_SCHEME, 1);
    assert_eq!(figcraft_collab::code::Local::from_link(&old), Some(local), "an invite the old app made still joins");
    assert_eq!(figcraft_collab::code::Local::from_link(&new), Some(local));
}

#[test]
fn there_is_no_collaboration_server_unless_a_person_names_one() {
    assert!(figcraft_engine::live::DEFAULT_SERVER.is_empty(), "{}", figcraft_engine::live::DEFAULT_SERVER);
    let mut s = Session::new();
    assert!(s.prefs.publish_server.is_empty(), "a new session shares online nowhere: {}", s.prefs.publish_server);
    let r = ex(&mut s, "pref.publishServer", json!({}));
    assert_eq!((r["url"].as_str(), r["default"].as_str()), (Some(""), Some("")), "{r}");
}
