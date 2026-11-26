//! Resource budgets for what an SVG expands into while it is parsed: compressed (SVGZ) input,
//! and SVG documents embedded in `<image>` data URIs (themselves possibly compressed or nested).
//! rusty_svgtree reads data URIs itself, with limits of its own (eight documents deep, an element
//! count they share, no gunzip here: its `svgz` feature is off) but no byte budget, so Fig's
//! budgets are applied before it sees the document: a bounded gunzip of the document, and every
//! embedded SVG document unpacked, checked and written back as a plain data URI, or dropped
//! ([`embedded`]). The budgets are the ones Fig's usvg resolver applied.

use std::io::Read;
use std::ops::Range;

use base64::Engine as _;

/// Largest document, once decompressed.
const MAX_DOCUMENT_BYTES: usize = 64 << 20;
/// Largest total of all embedded SVG documents, once decompressed.
const MAX_EMBEDDED_BYTES: usize = 32 << 20;
/// Most SVG documents embedded inside one another.
const MAX_EMBEDDED_DEPTH: usize = 4;

#[derive(Clone, Copy)]
pub(super) struct Limits {
    pub document: usize,
    pub embedded: usize,
    pub depth: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { document: MAX_DOCUMENT_BYTES, embedded: MAX_EMBEDDED_BYTES, depth: MAX_EMBEDDED_DEPTH }
    }
}

fn gzipped(data: &[u8]) -> bool {
    data.starts_with(&[0x1f, 0x8b])
}

/// `data` as plain text bytes: gunzipped when compressed, never past `limit` bytes.
fn inflate(data: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    if !gzipped(data) {
        return if data.len() > limit { Err(format!("SVG larger than {} MiB", limit >> 20)) } else { Ok(data.to_vec()) };
    }
    let mut out = Vec::new();
    let cap = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
    flate2::read::GzDecoder::new(data).take(cap).read_to_end(&mut out).map_err(|_| "malformed compressed SVG".to_string())?;
    if out.len() > limit {
        return Err(format!("compressed SVG expands past {} MiB", limit >> 20));
    }
    // One layer is unpacked here, within the budget, and what comes out must be the document
    // itself (usvg would have unpacked a second layer with no limit; rusty_svgtree refuses it).
    if gzipped(&out) {
        return Err("compressed SVG holds another compressed file, not a document".into());
    }
    Ok(out)
}

/// The document `data` (SVG or SVGZ) as plain bytes, within the document budget.
pub(super) fn document(data: &[u8], limits: &Limits) -> Result<Vec<u8>, String> {
    // The caller already holds a plain document; only what compression expands to is bounded.
    if gzipped(data) { inflate(data, limits.document) } else { Ok(data.to_vec()) }
}

/// What the embedded SVGs of one import have used so far.
struct Used {
    bytes: usize,
}

fn raster(data: &[u8]) -> bool {
    data.starts_with(b"\x89PNG")
        || data.starts_with(&[0xff, 0xd8, 0xff])
        || data.starts_with(b"GIF8")
        || (data.len() > 12 && data.get(8..12) == Some(b"WEBP"))
}

/// A `data:` URI's media type (lower case, `text/plain` when it names none, as the data-url crate
/// behind usvg read it) and its decoded bytes; `None` when `href` isn't a data URI.
fn data_uri(href: &str) -> Option<(String, Vec<u8>)> {
    let href = href.trim();
    let rest = href.get(..5).filter(|p| p.eq_ignore_ascii_case("data:")).and_then(|_| href.get(5..))?;
    let (meta, payload) = rest.split_once(',')?;
    let mut parts = meta.split(';');
    let mime = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    let mime = if mime.is_empty() { "text/plain".to_string() } else { mime };
    let base64 = parts.any(|p| p.trim().eq_ignore_ascii_case("base64"));
    let bytes = percent_decode(payload.as_bytes());
    let bytes = if base64 {
        let text: Vec<u8> = bytes.into_iter().filter(|b| !b.is_ascii_whitespace()).collect();
        LENIENT_BASE64.decode(text).ok()?
    } else {
        bytes
    };
    Some((mime, bytes))
}

/// Base64 as data URIs write it: padding optional, stray bits after the last group ignored.
const LENIENT_BASE64: base64::engine::GeneralPurpose = base64::engine::GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    base64::engine::GeneralPurposeConfig::new()
        .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

fn percent_decode(text: &[u8]) -> Vec<u8> {
    let hex = |b: u8| char::from(b).to_digit(16).and_then(|d| u8::try_from(d).ok());
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while let Some(&b) = text.get(i) {
        if b == b'%'
            && let (Some(h), Some(l)) = (text.get(i + 1).copied().and_then(hex), text.get(i + 2).copied().and_then(hex))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(b);
        i += 1;
    }
    out
}

/// What an embedded image's `href` becomes.
enum Href {
    /// Left as it is: a raster picture rusty_svgtree reads by its media type.
    Keep,
    /// Replaced by another data URI.
    Plain(String),
    /// Dropped: refused by a budget, or something Fig's resolver never read.
    Drop,
}

/// What `href` (in a document `depth` deep) becomes: rasters as they are, SVGs within `limits`;
/// nothing else, as Fig's usvg resolver read them.
fn resolve(href: &str, limits: &Limits, used: &mut Used, depth: usize) -> Href {
    let Some((mime, data)) = data_uri(href) else { return Href::Keep };
    match mime.as_str() {
        "image/jpg" | "image/jpeg" | "image/png" | "image/gif" | "image/webp" => Href::Keep,
        "image/svg+xml" => svg(&data, limits, used, depth),
        // rusty_svgtree sniffs `text/plain` with stricter signatures than this: say what it is.
        "text/plain" if raster(&data) => {
            let mime = match data.first() {
                Some(0x89) => "image/png",
                Some(0xff) => "image/jpeg",
                Some(b'G') => "image/gif",
                _ => "image/webp",
            };
            Href::Plain(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(&data)))
        }
        "text/plain" => svg(&data, limits, used, depth),
        _ => Href::Drop,
    }
}

/// An embedded SVG document, unpacked and rewritten, if the budgets allow it.
fn svg(data: &[u8], limits: &Limits, used: &mut Used, depth: usize) -> Href {
    if depth >= limits.depth {
        return Href::Drop;
    }
    let left = limits.embedded.saturating_sub(used.bytes);
    let plain = match inflate(data, left) {
        Ok(plain) => plain,
        // What a refused document unpacked before it was refused was work too: it uses up what is
        // left, so the next image can't repeat it.
        Err(_) => {
            used.bytes = used.bytes.saturating_add(left);
            return Href::Drop;
        }
    };
    used.bytes = used.bytes.saturating_add(plain.len());
    if super::too_deep(&plain) {
        return Href::Drop;
    }
    let inner = rewrite(plain, limits, used, depth + 1);
    Href::Plain(format!("data:image/svg+xml;base64,{}", base64::engine::general_purpose::STANDARD.encode(inner)))
}

/// The `href` (and `xlink:href`) values that hold data URIs, on any element: each value as parsed
/// (character references resolved) and the byte range it is written in.
fn data_hrefs<'a>(xml: &'a roxmltree::Document) -> Vec<(Range<usize>, &'a str)> {
    let mut out = Vec::new();
    for n in xml.descendants().filter(|n| n.is_element()) {
        for a in n.attributes().filter(|a| a.name() == "href") {
            let v = a.value();
            if v.trim_start().get(..5).is_some_and(|p| p.eq_ignore_ascii_case("data:")) {
                out.push((a.range_value(), v));
            }
        }
    }
    out
}

/// Document `data`, `depth` documents deep, with its embedded documents resolved.
fn rewrite(data: Vec<u8>, limits: &Limits, used: &mut Used, depth: usize) -> Vec<u8> {
    // Most documents embed nothing: no second parse for them.
    if !data.windows(5).any(|w| w.eq_ignore_ascii_case(b"data:")) {
        return data;
    }
    rewritten(&data, limits, used, depth).unwrap_or(data)
}

/// [`rewrite`]'s new text; `None` when nothing changes, or when roxmltree can't read the document
/// (not UTF-8, say): it then goes on as it is, and rusty_svgtree loads what it embeds within its
/// own limits (with its `svgz` feature off it unpacks nothing).
fn rewritten(data: &[u8], limits: &Limits, used: &mut Used, depth: usize) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(data).ok()?;
    let opt = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let xml = roxmltree::Document::parse_with_options(text, opt).ok()?;
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    for (range, value) in data_hrefs(&xml) {
        match resolve(value, limits, used, depth) {
            Href::Keep => {}
            Href::Plain(uri) => edits.push((range, uri)),
            Href::Drop => edits.push((range, String::new())),
        }
    }
    if edits.is_empty() {
        return None;
    }
    edits.sort_by_key(|(r, _)| r.start);
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (r, with) in edits {
        // Ranges never overlap, unless two elements came from one entity's text: a later one is
        // then skipped, and rusty_svgtree loads it within its own limits.
        let Some(before) = text.get(at..r.start) else { continue };
        out.push_str(before);
        out.push_str(&with);
        at = r.end;
    }
    out.push_str(text.get(at..).unwrap_or_default());
    Some(out.into_bytes())
}

/// Document `data` with every embedded SVG document (an `<image>` or `feImage` data URI of
/// `image/svg+xml`, or `text/plain` that isn't a picture) unpacked within the byte budget it
/// shares with the others, checked for nesting, itself rewritten, and written back as a plain
/// data URI; one that a budget refuses, and a data URI of another media type, are dropped (an
/// empty `href`, which loads nothing). Pictures stay as they are.
pub(super) fn embedded(data: Vec<u8>, limits: &Limits) -> Vec<u8> {
    let mut used = Used { bytes: 0 };
    rewrite(data, limits, &mut used, 0)
}
