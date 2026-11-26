//! Raster pictures read and written with the Remade With Rust codecs: PNG with `rusty_png`, JPEG
//! with `rusty_jpeg`, GIF with `rusty_gif` and WebP with `rusty_webp`. Every size read, decode and
//! PNG, JPEG or WebP write in FigCraft's own code comes through here (the text crate's colour-glyph
//! strikes and the renderer's PNG colour chunks read `rusty_png` directly).
//!
//! `image` stays the pixel container (`DynamicImage`, `RgbaImage`) and reads the formats no house
//! codec covers (BMP, TIFF). Decoding returns what `image` 0.25's own decoders returned (the same
//! `DynamicImage` variant: 16-bit PNGs stay 16-bit, a WebP without alpha is RGB, a GIF is its first
//! frame on the full canvas, a JPEG is grey or RGB), honours the same `image::Limits` and fails
//! where `image` failed, so everything downstream is unchanged. PNG is written with the settings
//! `image` used (fast deflate, adaptive filter), JPEG at 4:4:4 as `image`'s encoder wrote it.
//!
//! JPEG pixels differ from `image`'s (zune-jpeg) by a few levels: the two decoders round the IDCT
//! and the chroma upsampling differently. Damaged JPEGs open or fail as they did with rusty_jpeg
//! 0.4.8 (Freehold Fig to -2), although rusty_jpeg 0.4.9 and later recover every damaged stream:
//! data that ends early, a segment that ends early and stray bytes before a marker are read past
//! by rusty_jpeg, as 0.4.8 read past them; a bad Huffman code goes to `image` (zune-jpeg), which
//! conceals it, as before; any other damage (a restart marker out of sequence, a component with no
//! scan) is refused, as 0.4.8 refused it. See `jpeg_repairs_kept`.

use std::io::Cursor;

use image::error::{
    DecodingError, EncodingError, ImageFormatHint, LimitError, LimitErrorKind, ParameterError, ParameterErrorKind, UnsupportedError,
    UnsupportedErrorKind,
};
use image::{DynamicImage, ExtendedColorType, ImageBuffer, ImageError, ImageFormat, ImageResult, Limits, Luma, LumaA, Pixel, Rgb, Rgba, RgbaImage};

fn decoding(format: ImageFormat, e: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> ImageError {
    ImageError::Decoding(DecodingError::new(ImageFormatHint::Exact(format), e))
}

fn encoding(format: ImageFormat, e: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> ImageError {
    ImageError::Encoding(EncodingError::new(ImageFormatHint::Exact(format), e))
}

fn limit(kind: LimitErrorKind) -> ImageError {
    ImageError::Limits(LimitError::from_kind(kind))
}

fn unknown_format() -> ImageError {
    ImageError::Unsupported(UnsupportedError::from_format_and_kind(ImageFormatHint::Unknown, UnsupportedErrorKind::Format(ImageFormatHint::Unknown)))
}

fn bad_size() -> ImageError {
    ImageError::Parameter(ParameterError::from_kind(ParameterErrorKind::DimensionMismatch))
}

fn unsupported_color(format: ImageFormat, color: ExtendedColorType) -> ImageError {
    ImageError::Unsupported(UnsupportedError::from_format_and_kind(ImageFormatHint::Exact(format), UnsupportedErrorKind::Color(color)))
}

/// The format of encoded picture `data`, from its first bytes (`image::guess_format`).
pub fn format(data: &[u8]) -> Option<ImageFormat> {
    image::guess_format(data).ok()
}

/// A reader over `data` whose format is guessed from its first bytes, for the formats `image`
/// still reads.
fn image_reader(data: &[u8]) -> ImageResult<image::ImageReader<Cursor<&[u8]>>> {
    Ok(image::ImageReader::new(Cursor::new(data)).with_guessed_format()?)
}

/// Width and height from the picture's header, without decoding its pixels: the replacement for
/// `ImageReader::new(..).with_guessed_format()?.into_dimensions()`.
pub fn dimensions(data: &[u8]) -> ImageResult<(u32, u32)> {
    match format(data) {
        Some(ImageFormat::Png) => {
            let reader = png_reader(data, &Limits::default())?;
            Ok(reader.info().size())
        }
        Some(ImageFormat::Gif) => {
            let dec = rusty_gif::DecodeOptions::new().read_info(Cursor::new(data)).map_err(|e| decoding(ImageFormat::Gif, e))?;
            Ok((u32::from(dec.width()), u32::from(dec.height())))
        }
        Some(ImageFormat::WebP) => Ok(rusty_webp::WebPDecoder::new(Cursor::new(data)).map_err(|e| decoding(ImageFormat::WebP, e))?.dimensions()),
        // A header rusty_jpeg can't read goes to image, as decoding does.
        Some(ImageFormat::Jpeg) => match jpeg_info(data) {
            Ok(i) => Ok((u32::from(i.width), u32::from(i.height))),
            Err(_) => image_reader(data)?.into_dimensions(),
        },
        _ => image_reader(data)?.into_dimensions(),
    }
}

/// A PNG reader past the chunks before the pixel data (palette, transparency, ICC and the rest), as
/// `image` read it: samples below 8 bits expanded to 8, palette to RGB(A), transparency to alpha,
/// 16-bit samples kept, decoding allocations capped at the limits' `max_alloc`.
fn png_reader<'a>(data: &'a [u8], limits: &Limits) -> ImageResult<rusty_png::Reader<Cursor<&'a [u8]>>> {
    let max_bytes = usize::try_from(limits.max_alloc.unwrap_or(u64::MAX)).unwrap_or(usize::MAX);
    let mut dec = rusty_png::Decoder::new_with_limits(Cursor::new(data), rusty_png::Limits { bytes: max_bytes });
    dec.set_transformations(rusty_png::Transformations::EXPAND);
    dec.read_info().map_err(png_error)
}

fn png_error(e: rusty_png::DecodingError) -> ImageError {
    match e {
        rusty_png::DecodingError::IoError(e) => ImageError::IoError(e),
        rusty_png::DecodingError::LimitsExceeded => limit(LimitErrorKind::InsufficientMemory),
        e => decoding(ImageFormat::Png, e),
    }
}

/// Decodes a picture of any format `image` reads, guessed from its first bytes, within `limits`
/// (width, height and allocation caps, as `image::ImageReader::limits` applied them).
pub fn decode(data: &[u8], limits: &Limits) -> ImageResult<DynamicImage> {
    decode_with_icc(data, limits).map(|(img, _)| img)
}

/// [`decode`] with `image`'s default limits: the replacement for `image::load_from_memory`.
pub fn load(data: &[u8]) -> ImageResult<DynamicImage> {
    decode(data, &Limits::default())
}

/// [`decode`], with the picture's embedded ICC profile (PNG `iCCP`, WebP `ICCP`, and whatever
/// `image`'s decoder reports for the formats it still reads); `None` without one. GIF profiles
/// aren't read.
pub fn decode_with_icc(data: &[u8], limits: &Limits) -> ImageResult<(DynamicImage, Option<Vec<u8>>)> {
    match format(data) {
        Some(ImageFormat::Png) => decode_png(data, limits),
        Some(ImageFormat::Gif) => decode_gif(data, limits).map(|img| (img, None)),
        Some(ImageFormat::WebP) => decode_webp(data, limits),
        Some(ImageFormat::Jpeg) => decode_jpeg(data, limits),
        Some(f) => decode_with_image(data, f, limits),
        None => Err(unknown_format()),
    }
}

/// `data` decoded as `format` by `image` within `limits`, with the profile its decoder reports.
fn decode_with_image(data: &[u8], format: ImageFormat, limits: &Limits) -> ImageResult<(DynamicImage, Option<Vec<u8>>)> {
    use image::ImageDecoder;
    let mut reader = image::ImageReader::with_format(Cursor::new(data), format);
    reader.limits(limits.clone());
    let mut dec = reader.into_decoder()?;
    let icc = dec.icc_profile().ok().flatten();
    Ok((DynamicImage::from_decoder(dec)?, icc))
}

/// The picture's embedded ICC profile, from its headers only (see [`decode_with_icc`]); `None`
/// without one or when the headers don't read.
pub fn icc_profile(data: &[u8]) -> Option<Vec<u8>> {
    match format(data)? {
        ImageFormat::Png => png_reader(data, &Limits::default()).ok()?.info().icc_profile.as_ref().map(|c| c.to_vec()),
        ImageFormat::Gif => None,
        ImageFormat::WebP => rusty_webp::WebPDecoder::new(Cursor::new(data)).ok()?.icc_profile().ok().flatten(),
        ImageFormat::Jpeg => {
            let mut dec = rusty_jpeg::decode::Decoder::new(data);
            match dec.read_info().and_then(|()| jpeg_layout(&dec)) {
                Ok(()) => dec.icc_profile(),
                // A header rusty_jpeg can't read goes to image, as decoding does.
                Err(_) => {
                    use image::ImageDecoder;
                    image_reader(data).ok()?.into_decoder().ok()?.icc_profile().ok().flatten()
                }
            }
        }
        _ => {
            use image::ImageDecoder;
            image_reader(data).ok()?.into_decoder().ok()?.icc_profile().ok().flatten()
        }
    }
}

fn check_limits(limits: &Limits, width: u32, height: u32, bytes: u64) -> ImageResult<()> {
    limits.check_dimensions(width, height)?;
    if limits.max_alloc.is_some_and(|m| bytes > m) {
        return Err(limit(LimitErrorKind::InsufficientMemory));
    }
    Ok(())
}

fn buffer<P: Pixel>(width: u32, height: u32, data: Vec<P::Subpixel>) -> ImageResult<ImageBuffer<P, Vec<P::Subpixel>>> {
    ImageBuffer::from_raw(width, height, data).ok_or_else(bad_size)
}

/// A PNG (its first frame) within `limits`, as `image` decoded it, with its ICC profile.
fn decode_png(data: &[u8], limits: &Limits) -> ImageResult<(DynamicImage, Option<Vec<u8>>)> {
    use rusty_png::{BitDepth, ColorType};
    let mut reader = png_reader(data, limits)?;
    let (color, depth) = reader.output_color_type();
    let (width, height) = reader.info().size();
    check_limits(limits, width, height, reader.output_buffer_size() as u64)?;
    let icc = reader.info().icc_profile.as_ref().map(|c| c.to_vec());
    let mut buf = vec![0; reader.output_buffer_size()];
    let out = reader.next_frame(&mut buf).map_err(png_error)?;
    buf.truncate(out.buffer_size());
    let img = match (color, depth) {
        (ColorType::Grayscale, BitDepth::Eight) => DynamicImage::ImageLuma8(buffer::<Luma<u8>>(width, height, buf)?),
        (ColorType::GrayscaleAlpha, BitDepth::Eight) => DynamicImage::ImageLumaA8(buffer::<LumaA<u8>>(width, height, buf)?),
        (ColorType::Rgb, BitDepth::Eight) => DynamicImage::ImageRgb8(buffer::<Rgb<u8>>(width, height, buf)?),
        (ColorType::Rgba, BitDepth::Eight) => DynamicImage::ImageRgba8(buffer::<Rgba<u8>>(width, height, buf)?),
        (color, BitDepth::Sixteen) => {
            // PNG samples are big-endian; image keeps them as native u16.
            let samples: Vec<u16> = buf.as_chunks::<2>().0.iter().map(|&c| u16::from_be_bytes(c)).collect();
            match color {
                ColorType::Grayscale => DynamicImage::ImageLuma16(buffer::<Luma<u16>>(width, height, samples)?),
                ColorType::GrayscaleAlpha => DynamicImage::ImageLumaA16(buffer::<LumaA<u16>>(width, height, samples)?),
                ColorType::Rgb => DynamicImage::ImageRgb16(buffer::<Rgb<u16>>(width, height, samples)?),
                ColorType::Rgba => DynamicImage::ImageRgba16(buffer::<Rgba<u16>>(width, height, samples)?),
                other => return Err(decoding(ImageFormat::Png, format!("unsupported colour type {other:?}"))),
            }
        }
        (other, depth) => return Err(decoding(ImageFormat::Png, format!("unsupported colour type {other:?} at {depth:?}"))),
    };
    Ok((img, icc))
}

/// Copies GIF frame `f` (RGBA) onto `canvas` (`cw` × `ch`, RGBA) at its offset, clipped.
fn place_frame(canvas: &mut [u8], cw: usize, ch: usize, f: &rusty_gif::Frame<'_>) {
    let (fl, ft, fw) = (usize::from(f.left), usize::from(f.top), usize::from(f.width));
    if fw == 0 {
        return;
    }
    for (y, row) in f.buffer.chunks_exact(fw * 4).enumerate() {
        let cy = ft + y;
        if cy >= ch {
            break;
        }
        let n = fw.min(cw.saturating_sub(fl));
        let at = (cy * cw + fl) * 4;
        if let (Some(dst), Some(src)) = (canvas.get_mut(at..at + n * 4), row.get(..n * 4)) {
            dst.copy_from_slice(src);
        }
    }
}

/// The first frame of a GIF on its full canvas as RGBA (what `image`'s GIF decoder returned): the
/// frame at its offset, transparent black around it, transparent pixels keeping their palette
/// colour with alpha 0.
fn decode_gif(data: &[u8], limits: &Limits) -> ImageResult<DynamicImage> {
    let gif = |e: rusty_gif::DecodingError| decoding(ImageFormat::Gif, e);
    let mut opts = rusty_gif::DecodeOptions::new();
    opts.set_color_output(rusty_gif::ColorOutput::RGBA);
    let mut dec = opts.read_info(Cursor::new(data)).map_err(gif)?;
    let (width, height) = (u32::from(dec.width()), u32::from(dec.height()));
    check_limits(limits, width, height, u64::from(width) * u64::from(height) * 4)?;
    let (cw, ch) = (usize::from(dec.width()), usize::from(dec.height()));
    let mut canvas = vec![0u8; cw * ch * 4];
    let frame = dec.read_next_frame().map_err(gif)?.ok_or_else(|| decoding(ImageFormat::Gif, "GIF without a frame"))?;
    place_frame(&mut canvas, cw, ch, frame);
    Ok(DynamicImage::ImageRgba8(buffer::<Rgba<u8>>(width, height, canvas)?))
}

/// A WebP (a still, or an animation's first frame) with its ICC profile: RGBA with alpha, RGB
/// without.
fn decode_webp(data: &[u8], limits: &Limits) -> ImageResult<(DynamicImage, Option<Vec<u8>>)> {
    let webp = |e: rusty_webp::DecodingError| decoding(ImageFormat::WebP, e);
    let mut dec = rusty_webp::WebPDecoder::new(Cursor::new(data)).map_err(webp)?;
    let (width, height) = dec.dimensions();
    let alpha = dec.has_alpha();
    let len = dec.output_buffer_size().ok_or_else(|| limit(LimitErrorKind::InsufficientMemory))?;
    check_limits(limits, width, height, len as u64)?;
    let icc = dec.icc_profile().ok().flatten();
    let mut buf = vec![0u8; len];
    dec.read_image(&mut buf).map_err(webp)?;
    let img = if alpha {
        DynamicImage::ImageRgba8(buffer::<Rgba<u8>>(width, height, buf)?)
    } else {
        DynamicImage::ImageRgb8(buffer::<Rgb<u8>>(width, height, buf)?)
    };
    Ok((img, icc))
}

/// An animated GIF's frames, each composited onto the full canvas as `image` 0.25's
/// `GifDecoder::into_frames` composited them: transparent pixels show the canvas beneath, the
/// frame's disposal applies after it is shown, the background is transparent black (the GIF's
/// background colour is ignored, as browsers do). Each item is the frame and its delay in
/// milliseconds; a damaged frame is an error, and the frames end there.
pub struct GifFrames<'a> {
    dec: rusty_gif::Decoder<Cursor<&'a [u8]>>,
    width: u32,
    height: u32,
    /// The canvas the next frame is drawn over (what the frames so far left after disposal).
    canvas: Vec<u8>,
    done: bool,
}

/// The frames of GIF `data` (see [`GifFrames`]); an error when it isn't a GIF whose header reads.
pub fn gif_frames(data: &[u8]) -> ImageResult<GifFrames<'_>> {
    let mut opts = rusty_gif::DecodeOptions::new();
    opts.set_color_output(rusty_gif::ColorOutput::RGBA);
    let dec = opts.read_info(Cursor::new(data)).map_err(|e| decoding(ImageFormat::Gif, e))?;
    let (width, height) = (u32::from(dec.width()), u32::from(dec.height()));
    Ok(GifFrames { dec, width, height, canvas: Vec::new(), done: false })
}

impl GifFrames<'_> {
    /// The canvas's width and height.
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

impl Iterator for GifFrames<'_> {
    type Item = ImageResult<(RgbaImage, u32)>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let (cw, ch) = (self.width as usize, self.height as usize);
        if self.canvas.is_empty() {
            self.canvas = vec![0u8; cw * ch * 4];
        }
        let f = match self.dec.read_next_frame() {
            Ok(Some(f)) => f,
            Ok(None) => {
                self.done = true;
                return None;
            }
            Err(e) => {
                self.done = true;
                return Some(Err(decoding(ImageFormat::Gif, e)));
            }
        };
        let (fl, ft, fw, fh) = (usize::from(f.left), usize::from(f.top), usize::from(f.width), usize::from(f.height));
        if f.buffer.len() < fw * fh * 4 {
            self.done = true;
            return Some(Err(decoding(ImageFormat::Gif, "GIF frame shorter than its size")));
        }
        let mut img = self.canvas.clone();
        for y in 0..fh.min(ch.saturating_sub(ft)) {
            for x in 0..fw.min(cw.saturating_sub(fl)) {
                let s = (y * fw + x) * 4;
                let d = ((ft + y) * cw + fl + x) * 4;
                let (Some(src), Some(prev)) = (f.buffer.get(s..s + 4), self.canvas.get(d..d + 4)) else { continue };
                let mut px = [0u8; 4];
                px.copy_from_slice(if src.get(3) == Some(&0) { prev } else { src });
                if let Some(dst) = img.get_mut(d..d + 4) {
                    dst.copy_from_slice(&px);
                }
                let kept = match f.dispose {
                    rusty_gif::DisposalMethod::Any | rusty_gif::DisposalMethod::Keep => Some(px),
                    rusty_gif::DisposalMethod::Background => Some([0; 4]),
                    rusty_gif::DisposalMethod::Previous => None,
                };
                if let (Some(k), Some(c)) = (kept, self.canvas.get_mut(d..d + 4)) {
                    c.copy_from_slice(&k);
                }
            }
        }
        let delay = u32::from(f.delay) * 10;
        Some(buffer::<Rgba<u8>>(self.width, self.height, img).map(|img| (img, delay)))
    }
}

/// The error a bad Huffman code was in rusty_jpeg 0.4.8 (and is in 0.4.14's strict mode).
const BAD_HUFFMAN_CODE: &str = "failed to decode huffman code";

/// Whether rusty_jpeg gave up on damaged data that zune-jpeg (`image`) conceals: a bad Huffman code
/// in the entropy-coded data, or data that ends before the picture does.
fn damaged_jpeg(e: &rusty_jpeg::decode::Error) -> bool {
    match e {
        rusty_jpeg::decode::Error::UnexpectedEof => true,
        rusty_jpeg::decode::Error::Format(m) => m == BAD_HUFFMAN_CODE,
        _ => false,
    }
}

/// What a decode repaired, sorted as rusty_jpeg 0.4.8 (Freehold Fig to -2) met it. 0.4.9 and later
/// recover every damaged stream and list the repairs; 0.4.8 read past some of them and refused the
/// rest. Read past then, and accepted now: data that ends early (0.4.8 needed the end-of-image
/// marker added, see `jpeg_pixels`), a segment that ends early (0.4.8 decoded the rest from zero
/// bits, 0.4.14 fills it grey) and stray bytes before a marker. Refused then with the error
/// `damaged_jpeg` sends to zune-jpeg, and so sent there now: a bad Huffman code. Refused then, and
/// still: a restart marker out of sequence, a component with no scan data, bad arithmetic code
/// (0.4.8 read no arithmetic coding), and any repair a later rusty_jpeg adds.
fn jpeg_repairs_kept(warnings: &[rusty_jpeg::decode::Warning]) -> Result<(), rusty_jpeg::decode::Error> {
    use rusty_jpeg::decode::{Error, Warning};
    if warnings.contains(&Warning::BadHuffmanCode) {
        return Err(Error::Format(BAD_HUFFMAN_CODE.into()));
    }
    match warnings.iter().find(|w| !matches!(w, Warning::Truncated | Warning::SegmentEndedEarly | Warning::ExtraneousBytes)) {
        Some(w) => Err(Error::Format(format!("damaged JPEG: {w}"))),
        None => Ok(()),
    }
}

/// Refuses, once `read_info` has read the frame header, the layouts rusty_jpeg 0.4.8 refused there
/// and 0.4.14 reads, so they still open or fail as before: DCT samples other than 8 bits (12-bit)
/// and two components (lossless, as DNG tiles are coded). Arithmetic coding at 8 bits, which 0.4.8
/// also refused, is let through: zune-jpeg refuses it too, so such a file only opens now.
fn jpeg_layout(dec: &rusty_jpeg::decode::Decoder<&[u8]>) -> Result<(), rusty_jpeg::decode::Error> {
    use rusty_jpeg::decode::{CodingProcess, Error, UnsupportedFeature};
    let Some(frame) = dec.frame_header() else { return Ok(()) };
    if frame.precision != 8 && frame.coding_process != CodingProcess::Lossless {
        return Err(Error::Unsupported(UnsupportedFeature::SamplePrecision(frame.precision)));
    }
    if frame.components == 2 {
        return Err(Error::Unsupported(UnsupportedFeature::ComponentCount(2)));
    }
    Ok(())
}

fn jpeg_error(e: rusty_jpeg::decode::Error) -> ImageError {
    match e {
        rusty_jpeg::decode::Error::Io(e) => ImageError::IoError(e),
        e => decoding(ImageFormat::Jpeg, e),
    }
}

/// A JPEG's frame header (size and pixel format), without decoding the pixels.
fn jpeg_info(data: &[u8]) -> ImageResult<rusty_jpeg::decode::ImageInfo> {
    let mut dec = rusty_jpeg::decode::Decoder::new(data);
    dec.read_info().and_then(|()| jpeg_layout(&dec)).map_err(jpeg_error)?;
    dec.info().ok_or_else(|| decoding(ImageFormat::Jpeg, "JPEG without a frame"))
}

/// The message rusty_jpeg's run below gives a JPEG over the limits (checked from its header).
const OVER_LIMITS: &str = "JPEG over the decoding limits";

/// Pixels, frame header and ICC profile of a JPEG decoded by rusty_jpeg.
type JpegDecode = (Vec<u8>, rusty_jpeg::decode::ImageInfo, Option<Vec<u8>>);

/// `data` decoded by rusty_jpeg within `limits`, with its ICC profile, its repairs sorted by
/// [`jpeg_repairs_kept`]; retried with an end-of-image marker added when it ends before any scan
/// data (rusty_jpeg then reads the scan header it ends in as an empty scan), as zune-jpeg read such
/// files and as rusty_jpeg 0.4.8 was retried.
fn jpeg_pixels(data: &[u8], limits: &Limits) -> Result<JpegDecode, rusty_jpeg::decode::Error> {
    use rusty_jpeg::decode::{Decoder, Error, PixelFormat};
    let run = |bytes: &[u8]| -> Result<JpegDecode, Error> {
        let mut dec = Decoder::new(bytes);
        dec.read_info()?;
        jpeg_layout(&dec)?;
        if let Some(info) = dec.info() {
            let per = match info.pixel_format {
                PixelFormat::L8 => 1,
                PixelFormat::L16 => 2,
                // CMYK comes back as RGB, which is what image (zune-jpeg) counted.
                PixelFormat::RGB24 | PixelFormat::CMYK32 => 3,
            };
            let bytes = u64::from(info.width) * u64::from(info.height) * per;
            if limits.check_dimensions(u32::from(info.width), u32::from(info.height)).is_err() || limits.max_alloc.is_some_and(|m| bytes > m) {
                return Err(Error::Format(OVER_LIMITS.into()));
            }
        }
        if let Some(max) = limits.max_alloc {
            dec.set_max_decoding_buffer_size(usize::try_from(max).unwrap_or(usize::MAX));
        }
        let pixels = dec.decode()?;
        jpeg_repairs_kept(dec.warnings())?;
        let info = dec.info().ok_or_else(|| Error::Format("JPEG without a frame".into()))?;
        Ok((pixels, info, dec.icc_profile()))
    };
    match run(data) {
        Err(Error::UnexpectedEof) => {
            let mut padded = Vec::with_capacity(data.len() + 2);
            padded.extend_from_slice(data);
            padded.extend_from_slice(&[0xFF, 0xD9]);
            run(&padded)
        }
        other => other,
    }
}

/// A JPEG as `image` 0.25 returned it, with its ICC profile: grey stays grey, colour (YCbCr, RGB,
/// CMYK, YCCK) is RGB. Like `image`, a file cut short still opens. A file with a bad Huffman code
/// (or that ends before any scan data, even with an end-of-image marker added) goes to `image`
/// (zune-jpeg), which conceals the damage, as it did before; any other error is the picture's.
fn decode_jpeg(data: &[u8], limits: &Limits) -> ImageResult<(DynamicImage, Option<Vec<u8>>)> {
    use rusty_jpeg::decode::PixelFormat;
    let (pixels, info, icc) = match jpeg_pixels(data, limits) {
        Ok(d) => d,
        Err(e) if damaged_jpeg(&e) => return decode_with_image(data, ImageFormat::Jpeg, limits),
        Err(rusty_jpeg::decode::Error::Format(m)) if m == OVER_LIMITS => return Err(limit(LimitErrorKind::InsufficientMemory)),
        Err(e) => return Err(jpeg_error(e)),
    };
    let (width, height) = (u32::from(info.width), u32::from(info.height));
    let img = match info.pixel_format {
        PixelFormat::L8 => DynamicImage::ImageLuma8(buffer::<Luma<u8>>(width, height, pixels)?),
        PixelFormat::L16 => {
            let samples: Vec<u16> = pixels.as_chunks::<2>().0.iter().map(|&c| u16::from_ne_bytes(c)).collect();
            DynamicImage::ImageLuma16(buffer::<Luma<u16>>(width, height, samples)?)
        }
        PixelFormat::RGB24 => DynamicImage::ImageRgb8(buffer::<Rgb<u8>>(width, height, pixels)?),
        PixelFormat::CMYK32 => {
            // Ink amounts (0 = no ink), converted to RGB without a profile as zune-jpeg did.
            let rgb = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|&[c, m, y, k]| {
                    let k = 255 - u32::from(k);
                    let f = |ink: u8| ((255 - u32::from(ink)) * k / 255) as u8;
                    [f(c), f(m), f(y)]
                })
                .collect();
            DynamicImage::ImageRgb8(buffer::<Rgb<u8>>(width, height, rgb)?)
        }
    };
    Ok((img, icc))
}

/// 8-bit grey or RGB `pixels` as a baseline JPEG at `quality` (1-100), as `image` 0.25's
/// `JpegEncoder::new_with_quality` wrote them: every component at full resolution (4:4:4), a 1:1
/// JFIF density, `icc` in APP2 chunks.
pub fn jpeg_bytes(width: u32, height: u32, color: ExtendedColorType, pixels: &[u8], quality: u8, icc: Option<&[u8]>) -> ImageResult<Vec<u8>> {
    let ct = match color {
        ExtendedColorType::L8 => rusty_jpeg::encode::ColorType::Luma,
        ExtendedColorType::Rgb8 => rusty_jpeg::encode::ColorType::Rgb,
        other => return Err(unsupported_color(ImageFormat::Jpeg, other)),
    };
    let (Ok(w), Ok(h)) = (u16::try_from(width), u16::try_from(height)) else {
        return Err(limit(LimitErrorKind::DimensionError));
    };
    if pixels.len() as u64 != expected_len(width, height, color) {
        return Err(bad_size());
    }
    let jpeg = |e: rusty_jpeg::encode::EncodingError| encoding(ImageFormat::Jpeg, e);
    let mut out = Vec::new();
    let mut enc = rusty_jpeg::encode::Encoder::new(&mut out, quality.clamp(1, 100));
    enc.set_sampling_factor(rusty_jpeg::encode::SamplingFactor::R_4_4_4);
    if let Some(icc) = icc {
        enc.add_icc_profile(icc).map_err(jpeg)?;
    }
    enc.encode(pixels, w, h, ct).map_err(jpeg)?;
    Ok(out)
}

fn expected_len(width: u32, height: u32, color: ExtendedColorType) -> u64 {
    u64::from(width) * u64::from(height) * u64::from(color.bits_per_pixel()) / 8
}

/// `pixels` (laid out as `image` lays out `color`: 16-bit samples native-endian) as PNG bytes with
/// the settings `image` 0.25's `PngEncoder` used by default (fast deflate, adaptive filter): 8- and
/// 16-bit grey, grey+alpha, RGB and RGBA, the colour types it accepted. `icc` is embedded as an
/// `iCCP` chunk.
pub fn png_bytes(width: u32, height: u32, color: ExtendedColorType, pixels: &[u8], icc: Option<&[u8]>) -> ImageResult<Vec<u8>> {
    use rusty_png::{BitDepth, ColorType};
    let (ct, depth) = match color {
        ExtendedColorType::L8 => (ColorType::Grayscale, BitDepth::Eight),
        ExtendedColorType::La8 => (ColorType::GrayscaleAlpha, BitDepth::Eight),
        ExtendedColorType::Rgb8 => (ColorType::Rgb, BitDepth::Eight),
        ExtendedColorType::Rgba8 => (ColorType::Rgba, BitDepth::Eight),
        ExtendedColorType::L16 => (ColorType::Grayscale, BitDepth::Sixteen),
        ExtendedColorType::La16 => (ColorType::GrayscaleAlpha, BitDepth::Sixteen),
        ExtendedColorType::Rgb16 => (ColorType::Rgb, BitDepth::Sixteen),
        ExtendedColorType::Rgba16 => (ColorType::Rgba, BitDepth::Sixteen),
        other => return Err(unsupported_color(ImageFormat::Png, other)),
    };
    if pixels.len() as u64 != expected_len(width, height, color) {
        return Err(bad_size());
    }
    let png = |e: rusty_png::EncodingError| match e {
        rusty_png::EncodingError::IoError(e) => ImageError::IoError(e),
        e => encoding(ImageFormat::Png, e),
    };
    let mut out = Vec::new();
    {
        let mut info = rusty_png::Info::with_size(width, height);
        info.icc_profile = icc.map(|b| b.to_vec().into());
        let mut enc = rusty_png::Encoder::with_info(&mut out, info).map_err(png)?;
        enc.set_color(ct);
        enc.set_depth(depth);
        enc.set_compression(rusty_png::Compression::Fast);
        enc.set_adaptive_filter(rusty_png::AdaptiveFilterType::Adaptive);
        let mut writer = enc.write_header().map_err(png)?;
        if depth == BitDepth::Sixteen {
            // PNG samples are big-endian.
            let be: Vec<u8> = pixels.as_chunks::<2>().0.iter().flat_map(|&c| u16::from_ne_bytes(c).to_be_bytes()).collect();
            writer.write_image_data(&be).map_err(png)?;
        } else {
            writer.write_image_data(pixels).map_err(png)?;
        }
        writer.finish().map_err(png)?;
    }
    Ok(out)
}

/// `img` as PNG bytes (untagged): the replacement for `RgbaImage::write_to(.., ImageFormat::Png)`.
pub fn rgba_png(img: &RgbaImage) -> ImageResult<Vec<u8>> {
    png_bytes(img.width(), img.height(), ExtendedColorType::Rgba8, img.as_raw(), None)
}

/// 8-bit grey, grey+alpha, RGB or RGBA as a lossless WebP, with `icc` embedded as an `ICCP` chunk
/// (what `image`'s `WebPEncoder::new_lossless` wrote; rusty_webp's encoder finds more redundancy,
/// so the bytes differ and the pixels don't).
pub fn webp_bytes(width: u32, height: u32, color: ExtendedColorType, pixels: &[u8], icc: Option<&[u8]>) -> ImageResult<Vec<u8>> {
    let ct = match color {
        ExtendedColorType::L8 => rusty_webp::ColorType::L8,
        ExtendedColorType::La8 => rusty_webp::ColorType::La8,
        ExtendedColorType::Rgb8 => rusty_webp::ColorType::Rgb8,
        ExtendedColorType::Rgba8 => rusty_webp::ColorType::Rgba8,
        other => return Err(unsupported_color(ImageFormat::WebP, other)),
    };
    if pixels.len() as u64 != expected_len(width, height, color) {
        return Err(bad_size());
    }
    let mut out = Vec::new();
    let mut enc = rusty_webp::WebPEncoder::new(&mut out);
    if let Some(icc) = icc {
        enc.set_icc_profile(icc.to_vec());
    }
    enc.encode(pixels, width, height, ct).map_err(|e| match e {
        rusty_webp::EncodingError::IoError(e) => ImageError::IoError(e),
        e => encoding(ImageFormat::WebP, e),
    })?;
    Ok(out)
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
