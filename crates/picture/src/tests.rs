//! The house codecs against `image` 0.25's own (a dev-dependency with its PNG, GIF and WebP
//! codecs): same `DynamicImage` variants, pixels, frames and profiles.

use std::io::Cursor;

use image::codecs::gif::{GifDecoder, GifEncoder, Repeat};
use image::codecs::png::PngEncoder;
use image::codecs::webp::WebPEncoder;
use image::{AnimationDecoder, ColorType, DynamicImage, ExtendedColorType, ImageEncoder, ImageFormat, Limits, RgbaImage};

use super::*;

/// A busy test picture (gradients, noise, a partly transparent corner) of `w` × `h`.
fn rgba(w: u32, h: u32) -> RgbaImage {
    let mut seed = 0x1234_5678u32;
    RgbaImage::from_fn(w, h, |x, y| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let n = (seed & 0x1f) as u8;
        let a = if x < w / 3 && y < h / 3 { (x * 255 / w.max(1)) as u8 } else { 255 };
        image::Rgba([(x * 255 / w.max(1)) as u8 ^ n, (y * 255 / h.max(1)) as u8, ((x + y) % 256) as u8, a])
    })
}

fn image_png(img: &DynamicImage, icc: Option<Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = PngEncoder::new(&mut out);
    if let Some(icc) = icc {
        enc.set_icc_profile(icc).unwrap();
    }
    enc.write_image(img.as_bytes(), img.width(), img.height(), img.color().into()).unwrap();
    out
}

fn same(a: &DynamicImage, b: &DynamicImage) {
    assert_eq!(a.color(), b.color());
    assert_eq!((a.width(), a.height()), (b.width(), b.height()));
    assert!(a.as_bytes() == b.as_bytes(), "pixels differ");
}

#[test]
fn png_decodes_as_image_did_for_every_colour_type() {
    let base = DynamicImage::ImageRgba8(rgba(61, 37));
    let variants = [
        DynamicImage::ImageLuma8(base.to_luma8()),
        DynamicImage::ImageLumaA8(base.to_luma_alpha8()),
        DynamicImage::ImageRgb8(base.to_rgb8()),
        base.clone(),
        DynamicImage::ImageLuma16(base.to_luma16()),
        DynamicImage::ImageLumaA16(base.to_luma_alpha16()),
        DynamicImage::ImageRgb16(base.to_rgb16()),
        DynamicImage::ImageRgba16(base.to_rgba16()),
    ];
    for v in &variants {
        let png = image_png(v, None);
        let want = image::load_from_memory(&png).unwrap();
        let got = load(&png).unwrap();
        same(&got, &want);
        assert_eq!(dimensions(&png).unwrap(), (61, 37));
        // And what we write reads back identically in image.
        let ours = png_bytes(v.width(), v.height(), v.color().into(), v.as_bytes(), None).unwrap();
        same(&image::load_from_memory(&ours).unwrap(), v);
    }
}

#[test]
fn palette_and_one_bit_pngs_expand_as_image_did() {
    let (w, h) = (19u32, 7u32);
    for (ct, depth, palette, trns, row) in [
        (
            rusty_png::ColorType::Indexed,
            rusty_png::BitDepth::Eight,
            Some(vec![0, 0, 0, 255, 0, 0, 0, 255, 0, 9, 9, 200]),
            Some(vec![255, 128]),
            w as usize,
        ),
        (
            rusty_png::ColorType::Indexed,
            rusty_png::BitDepth::Two,
            Some(vec![1, 2, 3, 40, 50, 60, 70, 80, 90, 200, 100, 0]),
            None,
            (w as usize * 2).div_ceil(8),
        ),
        (rusty_png::ColorType::Grayscale, rusty_png::BitDepth::One, None, None, (w as usize).div_ceil(8)),
    ] {
        let mut out = Vec::new();
        {
            let mut enc = rusty_png::Encoder::new(&mut out, w, h);
            enc.set_color(ct);
            enc.set_depth(depth);
            if let Some(p) = palette {
                enc.set_palette(p);
            }
            if let Some(t) = trns {
                enc.set_trns(t);
            }
            let data: Vec<u8> = (0..row * h as usize)
                .map(|i| if ct == rusty_png::ColorType::Indexed && depth == rusty_png::BitDepth::Eight { (i % 4) as u8 } else { (i * 37) as u8 })
                .collect();
            enc.write_header().unwrap().write_image_data(&data).unwrap();
        }
        same(&load(&out).unwrap(), &image::load_from_memory(&out).unwrap());
    }
}

#[test]
fn icc_profiles_are_read_and_written() {
    // Not a valid profile: the codecs carry the bytes, they don't parse them.
    let icc: Vec<u8> = (0..700u32).map(|i| (i * 7 % 251) as u8).collect();
    let img = DynamicImage::ImageRgba8(rgba(20, 10));
    let png = image_png(&img, Some(icc.clone()));
    assert_eq!(icc_profile(&png).as_deref(), Some(icc.as_slice()));
    let (got, got_icc) = decode_with_icc(&png, &Limits::default()).unwrap();
    same(&got, &img);
    assert_eq!(got_icc.as_deref(), Some(icc.as_slice()));
    let ours = png_bytes(20, 10, ExtendedColorType::Rgba8, img.as_bytes(), Some(&icc)).unwrap();
    assert_eq!(icc_profile(&ours).as_deref(), Some(icc.as_slice()));
    let mut dec = image::codecs::png::PngDecoder::new(Cursor::new(&ours)).unwrap();
    assert_eq!(image::ImageDecoder::icc_profile(&mut dec).unwrap().as_deref(), Some(icc.as_slice()));

    let webp = webp_bytes(20, 10, ExtendedColorType::Rgba8, img.as_bytes(), Some(&icc)).unwrap();
    assert_eq!(icc_profile(&webp).as_deref(), Some(icc.as_slice()));
    let mut dec = image::codecs::webp::WebPDecoder::new(Cursor::new(&webp)).unwrap();
    assert_eq!(image::ImageDecoder::icc_profile(&mut dec).unwrap().as_deref(), Some(icc.as_slice()));
    assert_eq!(icc_profile(&image_png(&img, None)), None);
}

#[test]
fn webp_decodes_and_encodes_like_image() {
    for img in [DynamicImage::ImageRgba8(rgba(33, 21)), DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(rgba(33, 21)).to_rgb8())] {
        let mut theirs = Vec::new();
        WebPEncoder::new_lossless(&mut theirs).write_image(img.as_bytes(), 33, 21, img.color().into()).unwrap();
        same(&load(&theirs).unwrap(), &image::load_from_memory(&theirs).unwrap());
        assert_eq!(dimensions(&theirs).unwrap(), (33, 21));
        let ours = webp_bytes(33, 21, img.color().into(), img.as_bytes(), None).unwrap();
        same(&image::load_from_memory(&ours).unwrap(), &img);
        same(&load(&ours).unwrap(), &img);
    }
}

/// A GIF with offset sub-frames, transparency and every disposal method.
fn offset_gif() -> Vec<u8> {
    let mut out = Vec::new();
    {
        let palette = [0u8, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
        let mut enc = rusty_gif::Encoder::new(&mut out, 12, 9, &palette).unwrap();
        enc.set_repeat(rusty_gif::Repeat::Infinite).unwrap();
        for (i, dispose) in [
            rusty_gif::DisposalMethod::Keep,
            rusty_gif::DisposalMethod::Background,
            rusty_gif::DisposalMethod::Previous,
            rusty_gif::DisposalMethod::Any,
        ]
        .into_iter()
        .enumerate()
        {
            let (w, h) = (6 + i as u16, 4 + i as u16);
            let mut f = rusty_gif::Frame {
                left: i as u16 * 2,
                top: i as u16,
                width: w,
                height: h,
                delay: 3 + i as u16 * 7,
                dispose,
                transparent: Some(4),
                buffer: std::borrow::Cow::Owned((0..usize::from(w * h)).map(|k| ((k + i) % 5) as u8).collect()),
                ..rusty_gif::Frame::default()
            };
            f.palette = None;
            enc.write_frame(&f).unwrap();
        }
    }
    out
}

#[test]
fn gif_first_frame_and_frames_match_image() {
    let mut encoded = Vec::new();
    {
        let mut enc = GifEncoder::new(&mut encoded);
        enc.set_repeat(Repeat::Infinite).unwrap();
        let frames = (0..3).map(|i| image::Frame::from_parts(rgba(16 + i, 10), 0, 0, image::Delay::from_numer_denom_ms(40 * (i + 1), 1)));
        enc.encode_frames(frames).unwrap();
    }
    for gif in [encoded, offset_gif()] {
        same(&load(&gif).unwrap(), &image::load_from_memory(&gif).unwrap());
        let dec = GifDecoder::new(Cursor::new(&gif)).unwrap();
        let want: Vec<_> = dec.into_frames().map(|f| f.unwrap()).collect();
        let frames = gif_frames(&gif).unwrap();
        assert_eq!(frames.dimensions(), (want[0].buffer().width(), want[0].buffer().height()));
        let got: Vec<_> = frames.map(|f| f.unwrap()).collect();
        assert_eq!(got.len(), want.len());
        for ((img, ms), w) in got.iter().zip(&want) {
            assert!(img == w.buffer(), "frame differs");
            let (n, d) = w.delay().numer_denom_ms();
            assert_eq!(f64::from(*ms), f64::from(n) / f64::from(d));
        }
    }
}

#[test]
fn damaged_gif_frames_end_with_an_error() {
    let gif = offset_gif();
    let cut = &gif[..gif.len() - 20];
    let got: Vec<_> = gif_frames(cut).unwrap().collect();
    assert!(got.last().is_some_and(Result::is_err));
    assert!(got.iter().filter(|f| f.is_ok()).count() >= 2);
}

#[test]
fn limits_refuse_what_image_refused() {
    let img = DynamicImage::ImageRgba8(rgba(40, 30));
    let mut small = Limits::default();
    small.max_image_width = Some(39);
    for data in [image_png(&img, None), webp_bytes(40, 30, ExtendedColorType::Rgba8, img.as_bytes(), None).unwrap(), offset_gif()] {
        let mut reader = image::ImageReader::new(Cursor::new(&data)).with_guessed_format().unwrap();
        let mut l = Limits::default();
        l.max_image_width = Some(11);
        l.max_alloc = Some(100);
        reader.limits(l.clone());
        assert!(reader.decode().is_err());
        assert!(decode(&data, &l).is_err());
        assert!(decode(&data, &small).is_err() || format(&data) == Some(ImageFormat::Gif));
    }
}

#[test]
fn other_formats_go_to_image() {
    let img = DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(rgba(9, 5)).to_rgb8());
    let mut bmp = Vec::new();
    img.write_to(&mut Cursor::new(&mut bmp), ImageFormat::Bmp).unwrap();
    assert_eq!(dimensions(&bmp).unwrap(), (9, 5));
    let got = load(&bmp).unwrap();
    assert_eq!(got.color(), ColorType::Rgb8);
    same(&got, &img);
    assert!(load(b"not a picture").is_err());
    assert!(dimensions(b"").is_err());
    let png = rgba_png(&rgba(3, 2)).unwrap();
    same(&image::load_from_memory(&png).unwrap(), &DynamicImage::ImageRgba8(rgba(3, 2)));
}

/// `image`'s own JPEG of `img` (4:4:4 at quality 90), with `icc` when given.
fn image_jpeg(img: &DynamicImage, icc: Option<Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90);
    if let Some(icc) = icc {
        enc.set_icc_profile(icc).unwrap();
    }
    enc.write_image(img.as_bytes(), img.width(), img.height(), img.color().into()).unwrap();
    out
}

/// The largest difference between two pictures' samples (same size and type).
fn max_diff(a: &DynamicImage, b: &DynamicImage) -> u8 {
    assert_eq!((a.color(), a.width(), a.height()), (b.color(), b.width(), b.height()));
    a.as_bytes().iter().zip(b.as_bytes()).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0)
}

#[test]
fn jpeg_decodes_within_a_few_levels_of_image() {
    let rgb = DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(rgba(67, 45)).to_rgb8());
    for img in [rgb.clone(), DynamicImage::ImageLuma8(rgb.to_luma8())] {
        let jpg = image_jpeg(&img, None);
        let (got, want) = (load(&jpg).unwrap(), image::load_from_memory(&jpg).unwrap());
        assert!(max_diff(&got, &want) <= 3, "{:?}", img.color());
        assert_eq!(dimensions(&jpg).unwrap(), (67, 45));
    }
}

#[test]
fn jpeg_profiles_and_cut_files() {
    let icc: Vec<u8> = (0..70_000u32).map(|i| (i * 13 % 253) as u8).collect();
    let img = DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(rgba(40, 24)).to_rgb8());
    let jpg = image_jpeg(&img, Some(icc.clone()));
    assert_eq!(icc_profile(&jpg).as_deref(), Some(icc.as_slice()));
    assert_eq!(decode_with_icc(&jpg, &Limits::default()).unwrap().1.as_deref(), Some(icc.as_slice()));
    // Without its end-of-image marker it still opens, with the same pixels.
    let whole = load(&jpg).unwrap();
    same(&load(&jpg[..jpg.len() - 2]).unwrap(), &whole);
    // Cut mid-scan it opens at full size, as it did with image.
    let sos = jpg.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap();
    let cut = &jpg[..sos + (jpg.len() - sos) / 2];
    assert!(image::load_from_memory(cut).is_ok());
    let half = load(cut).unwrap();
    assert_eq!((half.width(), half.height()), (40, 24));
}

#[test]
fn damaged_jpeg_data_falls_back_to_image() {
    let img = DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(rgba(64, 64)).to_rgb8());
    let jpg = image_jpeg(&img, None);
    // Runs of all-ones codes (stuffed FF 00) in the entropy-coded data: Huffman codes no table has.
    let sos = jpg.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap();
    let mut fell_back = 0;
    for at in (sos + 20..jpg.len() - 12).step_by(11) {
        let mut bad = jpg.clone();
        bad[at..at + 8].copy_from_slice(&[0xFF, 0, 0xFF, 0, 0xFF, 0, 0xFF, 0]);
        // rusty_jpeg 0.4.9 and later recover a bad code; strict mode refuses it as 0.4.8 did.
        let mut strict = rusty_jpeg::decode::Decoder::new(bad.as_slice());
        strict.set_strict(true);
        let refused = matches!(strict.decode(), Err(rusty_jpeg::decode::Error::Format(m)) if m == "failed to decode huffman code");
        if refused && let Ok(theirs) = image::load_from_memory(&bad) {
            // What opens is image's own reading of the file.
            same(&load(&bad).unwrap(), &theirs);
            fell_back += 1;
        }
    }
    assert!(fell_back > 10, "only {fell_back} damaged files took the fallback");
}

/// `img` as a baseline JPEG from rusty_jpeg with a restart marker every `interval` MCUs.
fn jpeg_with_restarts(img: &DynamicImage, interval: u16) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = rusty_jpeg::encode::Encoder::new(&mut out, 90);
    enc.set_restart_interval(interval);
    enc.encode(img.as_bytes(), img.width() as u16, img.height() as u16, rusty_jpeg::encode::ColorType::Rgb).unwrap();
    out
}

/// rusty_jpeg 0.4.9 and later decode a JPEG whose restart markers are out of sequence (and list the
/// repair); rusty_jpeg 0.4.8 refused it, and so does Fig, as before.
#[test]
fn a_jpeg_with_restart_markers_out_of_sequence_is_refused_as_before() {
    let img = DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(rgba(64, 64)).to_rgb8());
    let jpg = jpeg_with_restarts(&img, 2);
    assert!(load(&jpg).is_ok());
    let rst: Vec<usize> = jpg.windows(2).enumerate().filter(|(_, w)| w[0] == 0xFF && (0xD0..=0xD7).contains(&w[1])).map(|(i, _)| i).collect();
    assert!(rst.len() >= 4, "{} restart markers", rst.len());
    let mut bad = jpg.clone();
    bad.swap(rst[1] + 1, rst[2] + 1);
    let mut dec = rusty_jpeg::decode::Decoder::new(bad.as_slice());
    assert!(dec.decode().is_ok(), "rusty_jpeg itself recovers it");
    assert!(dec.warnings().contains(&rusty_jpeg::decode::Warning::RestartMarkerMismatch), "{:?}", dec.warnings());
    assert!(load(&bad).is_err(), "Fig refuses it, as with rusty_jpeg 0.4.8");
}

/// Damage rusty_jpeg 0.4.8 read past still opens through rusty_jpeg: a segment cut short (here
/// the data of one restart interval removed) and stray bytes before a marker.
#[test]
fn a_jpeg_with_a_short_segment_or_stray_bytes_still_opens() {
    let img = DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(rgba(64, 64)).to_rgb8());
    let jpg = jpeg_with_restarts(&img, 2);
    let rst: Vec<usize> = jpg.windows(2).enumerate().filter(|(_, w)| w[0] == 0xFF && (0xD0..=0xD7).contains(&w[1])).map(|(i, _)| i).collect();
    // The entropy-coded data between the first two restart markers, gone: that segment ends early.
    let mut short = jpg.clone();
    short.drain(rst[0] + 2..rst[1]);
    let mut dec = rusty_jpeg::decode::Decoder::new(short.as_slice());
    assert!(dec.decode().is_ok());
    assert!(dec.warnings().contains(&rusty_jpeg::decode::Warning::SegmentEndedEarly), "{:?}", dec.warnings());
    let got = load(&short).unwrap();
    assert_eq!((got.width(), got.height()), (64, 64));
    // Garbage between the end of the scan and the end-of-image marker.
    let mut stray = jpg.clone();
    let end = stray.len() - 2;
    stray.splice(end..end, [1u8, 2, 3, 4, 5, 6, 7, 8]);
    same(&load(&stray).unwrap(), &load(&jpg).unwrap());
}

#[test]
fn jpeg_is_written_like_image_wrote_it() {
    let icc: Vec<u8> = (0..900u32).map(|i| (i % 251) as u8).collect();
    let img = DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(rgba(48, 32)).to_rgb8());
    let ours = jpeg_bytes(48, 32, ExtendedColorType::Rgb8, img.as_bytes(), 90, Some(&icc)).unwrap();
    let theirs = image_jpeg(&img, None);
    let (a, b) = (image::load_from_memory(&ours).unwrap(), image::load_from_memory(&theirs).unwrap());
    assert!(max_diff(&a, &b) <= 12, "a different encoder, but the same picture");
    let mut dec = image::codecs::jpeg::JpegDecoder::new(Cursor::new(&ours)).unwrap();
    assert_eq!(image::ImageDecoder::icc_profile(&mut dec).unwrap().as_deref(), Some(icc.as_slice()));
    let grey = DynamicImage::ImageLuma8(img.to_luma8());
    let g = jpeg_bytes(48, 32, ExtendedColorType::L8, grey.as_bytes(), 90, None).unwrap();
    assert_eq!(load(&g).unwrap().color(), ColorType::L8);
    assert!(jpeg_bytes(48, 32, ExtendedColorType::Rgba8, &[0; 48 * 32 * 4], 90, None).is_err());
}
