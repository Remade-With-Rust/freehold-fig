//! Freehold, FH-21: nothing in a file runs on open. Freehold Fig's plugins are WebAssembly a person
//! installs; a file can name a widget's plugin and keep its state, but carries no code. Opening such a
//! file runs nothing; a click on the widget runs the installed plugin, once. Counted by what the
//! plugin does: every run adds a rectangle to the document.

use serde_json::json;

use crate::Session;
use crate::components::tests::{ex, idv};
use crate::plugins_tests::install;
use crate::widgets_tests::{W, widget_manifest};

/// A widget plugin that adds a rectangle to the document on every run, then draws itself.
fn counting_plugin() -> Vec<u8> {
    let mut w = W::default();
    let add = w.call("shape.rectangle", &json!({"x": 400, "y": 400, "width": 10, "height": 10}));
    let draw = w.render(&json!({"state": {"n": 1}, "root": {"type": "frame", "name": "Counter", "fill": "#FFFFFF", "children": [
        {"type": "rectangle", "target": "inc", "width": 20, "height": 20, "fill": "#0D99FF"}
    ]}}));
    w.build(&format!("{add} {draw}"))
}

fn with_plugin() -> Session {
    let mut s = Session::new();
    install(&mut s, widget_manifest("org.test.counter", "write"), &counting_plugin());
    s
}

fn nodes(s: &Session) -> usize {
    s.doc().unwrap().node_count()
}

#[test]
fn opening_a_file_with_a_widget_runs_no_plugin_and_a_click_runs_it_once() {
    let dir = std::env::temp_dir().join(format!("freehold-nothing-runs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("widget.free-fig");
    let path = path.to_string_lossy();

    let mut s = with_plugin();
    let empty = nodes(&s);
    let w = idv(&ex(&mut s, "widget.insert", json!({"plugin": "org.test.counter", "x": 0, "y": 0})));
    let inserted = nodes(&s);
    assert!(inserted > empty + 1, "inserting runs the plugin: the widget's layers and its rectangle");
    ex(&mut s, "file.saveAs", json!({"path": path}));

    // Opened where the plugin is installed: nothing ran.
    let mut t = with_plugin();
    ex(&mut t, "file.open", json!({"path": path}));
    assert_eq!(nodes(&t), inserted, "opening the file ran the plugin");
    // The same file does run it when a person clicks the widget: one more rectangle.
    ex(&mut t, "widget.click", json!({"id": w, "target": "inc"}));
    assert_eq!(nodes(&t), inserted + 1, "a click runs the plugin once");

    // Opened where it isn't installed: it opens, and the widget is only its layers.
    let mut u = Session::new();
    ex(&mut u, "file.open", json!({"path": path}));
    assert_eq!(nodes(&u), inserted);
    let _ = std::fs::remove_dir_all(&dir);
}
