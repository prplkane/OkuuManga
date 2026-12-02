use crate::{
    ConvertError,
    archive::RawSourcePage,
    pipeline::{self, EncodedOutputPage},
};
use image::{ImageFormat, codecs::jpeg::JpegEncoder};
use okuu_core::{ConversionOptions, KoboModelProfile};

pub struct Thumbnail {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub media_type: &'static str,
}
pub struct PagePreview {
    pub source: Thumbnail,
    pub source_width: u32,
    pub source_height: u32,
    pub outputs: Vec<EncodedOutputPage>,
}

/// Covers and exceptionally large originals share one bounded display-size encoder.
pub fn thumbnail(raw: &RawSourcePage, max_side: u32) -> Result<Thumbnail, ConvertError> {
    pipeline::page_dimensions(raw)?;
    let image = pipeline::decode_page(raw)?;
    let small = if image.width() > max_side || image.height() > max_side {
        image.thumbnail(max_side, max_side)
    } else {
        image
    };
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, 89)
        .encode_image(&small.to_rgb8())
        .map_err(|e| ConvertError::ImageProcessing {
            entry_name: raw.entry_name.clone(),
            reason: e.to_string(),
        })?;
    Ok(Thumbnail {
        width: small.width(),
        height: small.height(),
        bytes,
        media_type: "image/jpeg",
    })
}
pub fn render_page(
    raw: RawSourcePage,
    options: &ConversionOptions,
) -> Result<PagePreview, ConvertError> {
    let profile = KoboModelProfile::by_id(&options.profile_id)
        .ok_or_else(|| ConvertError::UnknownProfile(options.profile_id.clone()))?;
    let (source_width, source_height) = pipeline::page_dimensions(&raw)?;
    let processed = pipeline::process_pages(std::slice::from_ref(&raw), profile, options)?;
    let kind = match image::guess_format(&raw.bytes).ok() {
        Some(ImageFormat::Png) => Some("image/png"),
        Some(ImageFormat::Jpeg) => Some("image/jpeg"),
        _ => None,
    };
    let source = if let Some(media_type) = kind.filter(|_| raw.bytes.len() <= 8 * 1024 * 1024) {
        Thumbnail {
            bytes: raw.bytes,
            width: source_width,
            height: source_height,
            media_type,
        }
    } else {
        thumbnail(&raw, 1600)?
    };
    Ok(PagePreview {
        source,
        source_width,
        source_height,
        outputs: processed.pages,
    })
}
