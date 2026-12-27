//! OpenAI marks the area to edit by transparency, Gemini by white pixels.
use super::{Result, error};
use crate::media::picture::Picture;
use std::io::Cursor;

pub(super) fn convert(mask: &Picture, limit: usize) -> Result<Picture> {
    let invalid = |_| error("mask", "expected a PNG with transparency");
    let limits = png::Limits { bytes: limit };
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(&mask.data), limits);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(invalid)?;
    let channels = match reader.output_color_type().0 {
        png::ColorType::Rgba => 4,
        png::ColorType::GrayscaleAlpha => 2,
        _ => return Err(error("mask", "the mask has no transparency")),
    };
    let size = reader.output_buffer_size().filter(|size| *size <= limit);
    let size = size.ok_or_else(|| error("mask", "the mask is too large"))?;
    let mut pixels = vec![0; size];
    let frame = reader.next_frame(&mut pixels).map_err(invalid)?;
    let area: Vec<u8> = pixels[..frame.buffer_size()]
        .chunks_exact(channels)
        .map(|pixel| if pixel[channels - 1] == 0 { 255 } else { 0 })
        .collect();

    let failed = |_| error("mask", "cannot encode the mask");
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, frame.width, frame.height);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(failed)?;
    writer.write_image_data(&area).map_err(failed)?;
    writer.finish().map_err(failed)?;
    Ok(Picture {
        mime: "image/png".into(),
        data: out.into(),
    })
}
