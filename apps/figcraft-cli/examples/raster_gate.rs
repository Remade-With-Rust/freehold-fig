//! Rasteriser gate for the tiny-skia -> rusty_raster move (Freehold Fig round).
//!
//! `raster_gate hash <file>...` renders every page of every document at four scales on one thread
//! and prints one FNV-1a hash of the premultiplied RGBA bytes per render. Run it on a build with each
//! rasteriser and diff the output.
//!
//! `raster_gate time <secs> <file>...` renders every page at scale 1 in a loop for about `secs`
//! seconds and prints the minimum frame time in ms (in-process `Instant`). The workspace forbids
//! `unsafe`, so the runner pins the process and reads the affinity back.

// The shipping allocator, as in figcraft-cli and the desktop app: a gate on the system allocator
// measures a different program (allocation-heavy paths such as Pixmap::new differ by several times).
#[global_allocator]
static ALLOC: rusty_alloc_api::RustyAlloc = rusty_alloc_api::RustyAlloc;

use figcraft_doc::Document;
use figcraft_render::View;
use std::process::ExitCode;
use std::time::Instant;

const SCALES: [f64; 4] = [0.5, 1.0, 2.0, 3.3];

fn fnv(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn load(path: &str) -> Option<Document> {
    match figcraft_engine::cmd::file::load(path) {
        Ok((doc, _)) => Some(doc),
        Err(e) => {
            eprintln!("can't open {path}: {e}");
            None
        }
    }
}

/// Every page's render at `scale`, framed on its content like `figcraft-cli render`.
fn renders(doc: &Document, scale: f64) -> Vec<(String, Option<figcraft_render::Pixmap>)> {
    let mut out = Vec::new();
    for &page in &doc.pages {
        let name = doc.node(page).map_or_else(String::new, |n| n.name.clone());
        let Some(b) = doc.page_content_bounds(page) else {
            out.push((name, None));
            continue;
        };
        let side = b.width().max(b.height()).max(1e-6);
        let s = scale.min(4096.0 / side);
        let view =
            View { origin: (b.x0, b.y0), scale: s, width: (b.width() * s).ceil().max(1.0) as u32, height: (b.height() * s).ceil().max(1.0) as u32 };
        out.push((name, figcraft_render::render_view_single(doc, page, &view, &Default::default())));
    }
    out
}

fn main() -> ExitCode {
    figcraft_text::scan_system_fonts_on_demand();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("time") => {
            let secs: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1.0);
            let docs: Vec<Document> = args.iter().skip(2).filter_map(|p| load(p)).collect();
            let frame = || docs.iter().map(|d| renders(d, 1.0).iter().filter(|r| r.1.is_some()).count()).sum::<usize>();
            let n_pages = frame();
            let start = Instant::now();
            let mut best = f64::INFINITY;
            let mut n = 0u32;
            while start.elapsed().as_secs_f64() < secs || n < 3 {
                let t = Instant::now();
                let k = frame();
                best = best.min(t.elapsed().as_secs_f64() * 1e3);
                if k != n_pages {
                    println!("ERROR pages {k} != {n_pages}");
                    return ExitCode::from(5);
                }
                n += 1;
            }
            println!("time\tmin_ms\t{best:.4}\tframes\t{n}\tpages\t{n_pages}");
        }
        Some("hash") => {
            for path in args.iter().skip(1) {
                let Some(doc) = load(path) else {
                    println!("{path}\t-\t-\tLOAD-ERROR");
                    continue;
                };
                let file = std::path::Path::new(path).file_name().map_or_else(|| path.clone(), |f| f.to_string_lossy().into_owned());
                for scale in SCALES {
                    for (page, pix) in renders(&doc, scale) {
                        match pix {
                            Some(p) => println!("{file}\t{page}\t{scale}\t{}x{}\t{:016x}", p.width(), p.height(), fnv(p.data())),
                            None => println!("{file}\t{page}\t{scale}\t-\tEMPTY"),
                        }
                    }
                }
            }
        }
        _ => {
            eprintln!("usage: raster_gate hash <file>... | raster_gate time <secs> <file>...");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
