use std::collections::VecDeque;
use std::io::Cursor;
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Condvar, Mutex};

use fast_image_resize::images::Image as FirImage;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{
    ColorType, DynamicImage, GenericImageView, GrayImage, ImageDecoder, ImageEncoder, ImageReader,
    RgbImage,
};
use okuu_core::{
    ColorMode, ConversionOptions, KoboModelProfile, PageImageFormat, ReadingDirection, SpreadMode,
};
use rayon::prelude::*;

use crate::archive::{self, RawSourcePage};
use crate::error::ConvertError;
use sha2::{Digest, Sha256};

pub const MAX_PAGE_WIDTH: u32 = 20_000;
pub const MAX_PAGE_HEIGHT: u32 = 120_000;
const SPREAD_ASPECT_THRESHOLD: f32 = 1.15;
const LONG_STRIP_ASPECT_THRESHOLD: f32 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageSpreadHint {
    /// Standalone single page (e.g. cover, rotated spread, or unsplit landscape page).
    Center,
    /// Right half of a split double-page spread.
    SpreadRight,
    /// Left half of a split double-page spread.
    SpreadLeft,
    /// Regular portrait page whose left/right pairing follows spine flow.
    Auto,
}

#[derive(Debug, Clone)]
pub struct EncodedOutputPage {
    pub bytes: Vec<u8>,
    pub media_type: &'static str,
    pub file_ext: &'static str,
    pub is_color: bool,
    pub width: u32,
    pub height: u32,
    pub spread_hint: PageSpreadHint,
}

#[derive(Debug)]
pub struct ProcessedPages {
    pub pages: Vec<EncodedOutputPage>,
    pub first_output_page_for_source: Vec<usize>,
    pub color_pages_preserved: usize,
    pub spreads_processed: usize,
    pub strips_sliced: usize,
}

pub(crate) struct PerSourceResult {
    pub outputs: Vec<EncodedOutputPage>,
    pub was_spread: bool,
    pub was_sliced_strip: bool,
}

struct PendingPage {
    name: String,
    bytes: usize,
    result: Receiver<Result<PerSourceResult, ConvertError>>,
}

/// Bounds concurrent decoded RGBA/RGB pixel allocations across Rayon worker threads.
struct ByteBudgetSemaphore {
    limit: usize,
    used: Mutex<usize>,
    cvar: Condvar,
}

struct BudgetPermit<'a> {
    sem: &'a ByteBudgetSemaphore,
    bytes: usize,
}

impl ByteBudgetSemaphore {
    fn new(limit: usize) -> Self {
        Self {
            limit: limit.max(16 * 1024 * 1024),
            used: Mutex::new(0),
            cvar: Condvar::new(),
        }
    }

    fn acquire(&self, requested: usize) -> BudgetPermit<'_> {
        let mut used = self.used.lock().unwrap();
        // Always let at least one task run (`*used == 0`) even if a single tall strip exceeds `limit`.
        while *used > 0 && used.saturating_add(requested) > self.limit {
            used = self.cvar.wait(used).unwrap();
        }
        *used = used.saturating_add(requested);
        BudgetPermit {
            sem: self,
            bytes: requested,
        }
    }
}

impl Drop for BudgetPermit<'_> {
    fn drop(&mut self) {
        let mut used = self.sem.used.lock().unwrap();
        *used = used.saturating_sub(self.bytes);
        self.sem.cvar.notify_all();
    }
}

/// Keep a bounded window of independent jobs. The writer waits only for the
/// next page in reading order, without waiting for the slowest page of a batch.
pub(crate) fn process_source(
    path: &Path,
    profile: &KoboModelProfile,
    options: &ConversionOptions,
    mut cover: bool,
    mut write: impl FnMut(String, PerSourceResult) -> Result<(), ConvertError>,
) -> Result<String, ConvertError> {
    let semaphore = &ByteBudgetSemaphore::new(options.memory_budget_bytes);
    let gamma = &build_gamma_lut(options.gamma);
    let mut hash = Sha256::new();
    let limit = (options.memory_budget_bytes / 4).clamp(1, 48 * 1024 * 1024);
    // If called from Rayon itself, don't block its workers waiting for other workers.
    let parallel = rayon::current_thread_index().is_none() && rayon::current_num_threads() > 1;
    let mut finish = |page: PendingPage| -> Result<usize, ConvertError> {
        let result = page
            .result
            .recv()
            .map_err(|_| ConvertError::ImageProcessing {
                entry_name: page.name.clone(),
                reason: "Page processing stopped.".into(),
            })??;
        write(page.name, result)?;
        Ok(page.bytes)
    };
    rayon::in_place_scope_fifo(|scope| -> Result<(), ConvertError> {
        let mut pending = VecDeque::new();
        let mut bytes = 0;
        archive::visit_pages(path, |raw| {
            let size = raw.bytes.len();
            while !pending.is_empty() && (pending.len() >= 40 || bytes + size > limit) {
                bytes -= finish(pending.pop_front().unwrap())?;
            }
            archive::hash_page(&mut hash, &raw);
            let first = std::mem::take(&mut cover);
            let (tx, result) = mpsc::sync_channel(1);
            pending.push_back(PendingPage {
                name: raw.entry_name.clone(),
                bytes: size,
                result,
            });
            bytes += size;
            let work = move || {
                let page = process_single_source(&raw, profile, options, semaphore, gamma, first);
                let _ = tx.send(page);
            };
            if parallel {
                scope.spawn_fifo(move |_| work());
            } else {
                work();
                bytes -= finish(pending.pop_front().unwrap())?;
            }
            Ok(())
        })?;
        for page in pending {
            finish(page)?;
        }
        Ok(())
    })?;
    Ok(format!("{:x}", hash.finalize()))
}

pub fn process_pages(
    raw_pages: &[RawSourcePage],
    profile: &KoboModelProfile,
    options: &ConversionOptions,
) -> Result<ProcessedPages, ConvertError> {
    let semaphore = ByteBudgetSemaphore::new(options.memory_budget_bytes);
    let gamma_lut = build_gamma_lut(options.gamma);

    let per_source: Result<Vec<PerSourceResult>, ConvertError> = raw_pages
        .par_iter()
        .enumerate()
        .map(|(i, raw)| {
            process_single_source(raw, profile, options, &semaphore, &gamma_lut, i == 0)
        })
        .collect();

    let per_source = per_source?;

    let mut pages = Vec::new();
    let mut first_output_page_for_source = Vec::with_capacity(per_source.len());
    let mut color_pages_preserved = 0usize;
    let mut spreads_processed = 0usize;
    let mut strips_sliced = 0usize;

    for item in per_source {
        first_output_page_for_source.push(pages.len());
        if item.was_spread {
            spreads_processed += 1;
        }
        if item.was_sliced_strip {
            strips_sliced += 1;
        }
        for page in item.outputs {
            if page.is_color {
                color_pages_preserved += 1;
            }
            pages.push(page);
        }
    }

    Ok(ProcessedPages {
        pages,
        first_output_page_for_source,
        color_pages_preserved,
        spreads_processed,
        strips_sliced,
    })
}

fn page_error(raw: &RawSourcePage, e: impl std::fmt::Display) -> ConvertError {
    ConvertError::CorruptOrUnsupportedPage {
        entry_name: raw.entry_name.clone(),
        reason: e.to_string(),
    }
}

fn page_decoder(raw: &RawSourcePage) -> Result<impl ImageDecoder + '_, ConvertError> {
    let decoder = ImageReader::new(Cursor::new(&raw.bytes))
        .with_guessed_format()
        .map_err(|e| page_error(raw, e))?
        .into_decoder()
        .map_err(|e| page_error(raw, e))?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 || w > MAX_PAGE_WIDTH || h > MAX_PAGE_HEIGHT {
        return Err(ConvertError::ArchiveSafetyLimit(format!(
            "page '{}' dimensions {}x{} exceed safety limits ({}x{})",
            raw.entry_name, w, h, MAX_PAGE_WIDTH, MAX_PAGE_HEIGHT
        )));
    }

    Ok(decoder)
}

pub fn page_dimensions(raw: &RawSourcePage) -> Result<(u32, u32), ConvertError> {
    Ok(page_decoder(raw)?.dimensions())
}

fn decode(
    raw: &RawSourcePage,
    mut decoder: impl ImageDecoder,
) -> Result<DynamicImage, ConvertError> {
    // Keep the image reader's allocation limits when reusing its parsed header.
    let mut limits = image::Limits::default();
    limits
        .reserve(decoder.total_bytes())
        .map_err(|e| page_error(raw, e))?;
    decoder.set_limits(limits).map_err(|e| page_error(raw, e))?;
    DynamicImage::from_decoder(decoder).map_err(|e| page_error(raw, e))
}

pub(super) fn decode_page(raw: &RawSourcePage) -> Result<DynamicImage, ConvertError> {
    decode(raw, page_decoder(raw)?)
}

fn process_single_source(
    raw: &RawSourcePage,
    profile: &KoboModelProfile,
    options: &ConversionOptions,
    semaphore: &ByteBudgetSemaphore,
    gamma_lut: &[u8; 256],
    cover: bool,
) -> Result<PerSourceResult, ConvertError> {
    let decoder = page_decoder(raw)?;
    let (w, h) = decoder.dimensions();
    let pixels = (w as usize).saturating_mul(h as usize);
    let decoded_size = usize::try_from(decoder.total_bytes()).unwrap_or(usize::MAX);
    let viewport = profile.width_px as usize * profile.height_px as usize;
    // Monochrome processing releases the decoded color buffer before cropping or slicing.
    // Color spreads can retain a rotation and both halves alongside the original.
    let working_set = if profile.color_mode == ColorMode::Kaleido3Color {
        decoded_size.saturating_mul(3).saturating_add(viewport * 6)
    } else {
        let decode = decoded_size.saturating_add(pixels);
        let render = pixels.saturating_mul(2).saturating_add(viewport * 3);
        decode.max(render)
    };
    let _permit = semaphore.acquire(working_set.saturating_add(raw.bytes.len()));
    let decoded = decode(raw, decoder)?;

    let keep_color = profile.color_mode == ColorMode::Kaleido3Color
        && is_meaningfully_color(&decoded, options.chroma_threshold);

    // Convert only once. Margin detection and rendering can use the same grayscale pixels.
    let decoded = if keep_color {
        decoded
    } else {
        DynamicImage::ImageLuma8(decoded.into_luma8())
    };

    // Slice extreme vertical strips (`height / width > 3.0`) along horizontal gutters first.
    let mut logical_frames: Vec<(DynamicImage, PageSpreadHint)> = Vec::new();
    let mut was_sliced_strip = false;
    let mut was_spread = false;

    let aspect_hw = h as f32 / w as f32;
    let aspect_wh = w as f32 / h as f32;

    if options.slice_long_strips && aspect_hw > LONG_STRIP_ASPECT_THRESHOLD {
        was_sliced_strip = true;
        logical_frames = slice_vertical_strip(&decoded, profile.width_px, profile.height_px)
            .into_iter()
            .map(|img| (img, PageSpreadHint::Center))
            .collect();
    } else if aspect_wh > SPREAD_ASPECT_THRESHOLD {
        was_spread = true;
        logical_frames = expand_spread(decoded, options.spread_mode, options.reading_direction);
    } else {
        logical_frames.push((decoded, PageSpreadHint::Auto));
    }

    let mut outputs = Vec::with_capacity(logical_frames.len());
    for (frame, spread_hint) in logical_frames {
        let cropped = if options.auto_crop && options.max_crop_ratio > 0.0 {
            cropped_frame(&frame, options.max_crop_ratio).unwrap_or(frame)
        } else {
            frame
        };

        let mut encoded = render_and_encode_viewport(
            cropped,
            profile.width_px,
            profile.height_px,
            keep_color,
            gamma_lut,
            options.image_format,
            &raw.entry_name,
        )?;
        // A standalone cover must be centered to keep Kobo facing-page pairs aligned.
        encoded.spread_hint = if cover && outputs.is_empty() && spread_hint == PageSpreadHint::Auto
        {
            PageSpreadHint::Center
        } else {
            spread_hint
        };
        outputs.push(encoded);
    }

    Ok(PerSourceResult {
        outputs,
        was_spread,
        was_sliced_strip,
    })
}

/// Checks whether at least 0.5% of sampled pixels exceed `chroma_threshold` (`max(R,G,B) - min(R,G,B)`).
/// This prevents yellowed/sepia black-and-white scans from being misclassified as color on Kaleido 3
/// devices while still preserving pages with even small spot-color elements.
pub fn is_meaningfully_color(img: &DynamicImage, chroma_threshold: u8) -> bool {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return false;
    }

    // A grayscale source needs no sampling.
    if matches!(
        img,
        DynamicImage::ImageLuma8(_)
            | DynamicImage::ImageLumaA8(_)
            | DynamicImage::ImageLuma16(_)
            | DynamicImage::ImageLumaA16(_)
    ) {
        return false;
    }

    let converted;
    let rgb = if let Some(rgb) = img.as_rgb8() {
        rgb
    } else {
        converted = img.to_rgb8();
        &converted
    };
    let step_x = (w / 64).max(1);
    let step_y = (h / 64).max(1);

    let mut sampled = 0usize;
    let mut colorful = 0usize;

    let mut y = 0;
    while y < h {
        let mut x = 0;
        while x < w {
            let p = rgb.get_pixel(x, y).0;
            let max_c = p[0].max(p[1]).max(p[2]);
            let min_c = p[0].min(p[1]).min(p[2]);
            let chroma = max_c - min_c;
            sampled += 1;
            if chroma > chroma_threshold {
                colorful += 1;
            }
            x += step_x;
        }
        y += step_y;
    }

    // Require >= 0.5% of sampled points (minimum 3 samples) to have real color saturation.
    let min_hits = (sampled / 200).max(3);
    colorful >= min_hits
}

/// Splits or rotates landscape double-page spreads according to `SpreadMode` and `ReadingDirection`,
/// tagging each resulting page with its exact `PageSpreadHint` so landscape two-page views align.
fn expand_spread(
    spread: DynamicImage,
    mode: SpreadMode,
    direction: ReadingDirection,
) -> Vec<(DynamicImage, PageSpreadHint)> {
    let (w, h) = spread.dimensions();
    let mid = w / 2;

    match mode {
        SpreadMode::Keep => vec![(spread, PageSpreadHint::Center)],
        SpreadMode::Rotate => vec![(spread.rotate90(), PageSpreadHint::Center)],
        SpreadMode::Split => {
            let left = (
                spread.crop_imm(0, 0, mid.max(1), h),
                PageSpreadHint::SpreadLeft,
            );
            let right = (
                spread.crop_imm(mid, 0, (w - mid).max(1), h),
                PageSpreadHint::SpreadRight,
            );
            match direction {
                ReadingDirection::Rtl => vec![right, left],
                ReadingDirection::Ltr => vec![left, right],
            }
        }
        SpreadMode::RotateAndSplit => {
            let rotated = (spread.rotate90(), PageSpreadHint::Center);
            let left = (
                spread.crop_imm(0, 0, mid.max(1), h),
                PageSpreadHint::SpreadLeft,
            );
            let right = (
                spread.crop_imm(mid, 0, (w - mid).max(1), h),
                PageSpreadHint::SpreadRight,
            );
            match direction {
                ReadingDirection::Rtl => vec![rotated, right, left],
                ReadingDirection::Ltr => vec![rotated, left, right],
            }
        }
    }
}

/// Slices a tall vertical webtoon strip (`height / width > 3.0`) into device-proportioned pages,
/// snapping cut lines to low-variance horizontal gutters (whitespace or solid panel dividers)
/// so speech bubbles and artwork aren't cut mid-line when avoidable.
fn slice_vertical_strip(
    strip: &DynamicImage,
    viewport_w: u32,
    viewport_h: u32,
) -> Vec<DynamicImage> {
    let (w, h) = strip.dimensions();
    let target_aspect = viewport_h as f32 / viewport_w.max(1) as f32;
    let target_slice_h = ((w as f32) * target_aspect).round().max(256.0) as u32;

    if h <= target_slice_h {
        return vec![strip.clone()];
    }

    let row_energy = match strip.as_luma8() {
        Some(gray) => compute_row_energy(gray),
        None => compute_row_energy(&strip.to_luma8()),
    };

    let mut slices = Vec::new();
    let mut y = 0u32;

    while y < h {
        let remaining = h - y;
        if remaining <= (target_slice_h as f32 * 1.20) as u32 {
            slices.push(strip.crop_imm(0, y, w, remaining));
            break;
        }

        let ideal = y + target_slice_h;
        let min_cut = y + ((target_slice_h as f32 * 0.60) as u32).max(64);
        let max_cut = (y + (target_slice_h as f32 * 1.12) as u32).min(h - 32);

        let cut_y = if min_cut < max_cut {
            find_cleanest_gutter(
                &row_energy,
                min_cut as usize,
                max_cut as usize,
                ideal as usize,
            ) as u32
        } else {
            ideal.min(h)
        };

        let slice_h = cut_y.saturating_sub(y).max(1);
        slices.push(strip.crop_imm(0, y, w, slice_h));
        y = cut_y;
    }

    slices
}

/// Measures per-row visual activity (horizontal pixel differences + vertical transitions).
/// A uniform white or black gutter row yields `0`.
fn compute_row_energy(gray: &GrayImage) -> Vec<u64> {
    let (w, h) = gray.dimensions();
    let step_x = (w / 128).max(1);
    let mut energies = vec![0u64; h as usize];

    for y in 0..h {
        let mut e = 0u64;
        let prev_y = y.saturating_sub(1);
        let first = gray.get_pixel(0, y).0[0] as i32;
        let mut x = step_x;
        while x < w {
            let cur = gray.get_pixel(x, y).0[0] as i32;
            let up = gray.get_pixel(x, prev_y).0[0] as i32;
            e += (cur - first).unsigned_abs() as u64;
            e += (cur - up).unsigned_abs() as u64;
            x += step_x;
        }
        energies[y as usize] = e;
    }

    energies
}

fn find_cleanest_gutter(row_energy: &[u64], min_y: usize, max_y: usize, ideal_y: usize) -> usize {
    let mut best_y = ideal_y.clamp(min_y, max_y);
    let mut best_score = u64::MAX;

    for y in min_y..=max_y.min(row_energy.len().saturating_sub(1)) {
        // Average a 5-row band around `y` so we land in the middle of a real gutter.
        let band_start = y.saturating_sub(2);
        let band_end = (y + 2).min(row_energy.len() - 1);
        let band_sum: u64 = row_energy[band_start..=band_end].iter().sum();
        // Small distance tie-breaker gently prefers cuts closer to `ideal_y` when multiple clean gutters exist.
        let dist_penalty = (y.abs_diff(ideal_y) as u64) / 8;
        let score = band_sum.saturating_add(dist_penalty);
        if score < best_score {
            best_score = score;
            best_y = y;
        }
    }

    best_y
}

/// Trims uniform white or black borders up to `max_crop_ratio` per edge (e.g. 8%), leaving a 4px
/// safety pad around detected content so speech bubbles, bleed art, or sparse pages stay intact.
pub fn auto_crop_guarded(img: &DynamicImage, max_crop_ratio: f32) -> DynamicImage {
    cropped_frame(img, max_crop_ratio).unwrap_or_else(|| img.clone())
}

fn cropped_frame(img: &DynamicImage, max_crop_ratio: f32) -> Option<DynamicImage> {
    let (w, h) = img.dimensions();
    if w < 64 || h < 64 {
        return None;
    }

    let capped_ratio = max_crop_ratio.clamp(0.0, 0.25);
    let max_dx = ((w as f32) * capped_ratio).floor() as u32;
    let max_dy = ((h as f32) * capped_ratio).floor() as u32;
    if max_dx == 0 && max_dy == 0 {
        return None;
    }

    let converted;
    let gray = if let Some(gray) = img.as_luma8() {
        gray
    } else {
        converted = img.to_luma8();
        &converted
    };
    let bg_is_dark = detect_border_is_dark(gray);

    let is_bg = |luma: u8| -> bool { if bg_is_dark { luma <= 16 } else { luma >= 240 } };

    let row_is_margin = |y: u32| -> bool {
        let mut non_bg = 0u32;
        let allow_noise = (w / 125).max(1); // 0.8% dust speck tolerance
        for x in 0..w {
            if !is_bg(gray.get_pixel(x, y).0[0]) {
                non_bg += 1;
                if non_bg > allow_noise {
                    return false;
                }
            }
        }
        true
    };

    let col_is_margin = |x: u32| -> bool {
        let mut non_bg = 0u32;
        let allow_noise = (h / 125).max(1);
        for y in 0..h {
            if !is_bg(gray.get_pixel(x, y).0[0]) {
                non_bg += 1;
                if non_bg > allow_noise {
                    return false;
                }
            }
        }
        true
    };

    let mut top = 0u32;
    while top < max_dy && row_is_margin(top) {
        top += 1;
    }

    let mut bottom = 0u32;
    while bottom < max_dy && row_is_margin(h - 1 - bottom) {
        bottom += 1;
    }

    let mut left = 0u32;
    while left < max_dx && col_is_margin(left) {
        left += 1;
    }

    let mut right = 0u32;
    while right < max_dx && col_is_margin(w - 1 - right) {
        right += 1;
    }

    // Leave a 4px breathing pad when trimming non-zero margins.
    top = top.saturating_sub(4);
    bottom = bottom.saturating_sub(4);
    left = left.saturating_sub(4);
    right = right.saturating_sub(4);

    if top == 0 && bottom == 0 && left == 0 && right == 0 {
        return None;
    }

    let new_w = w.saturating_sub(left + right).max(1);
    let new_h = h.saturating_sub(top + bottom).max(1);
    Some(img.crop_imm(left, top, new_w, new_h))
}

fn detect_border_is_dark(gray: &GrayImage) -> bool {
    let (w, h) = gray.dimensions();
    let mut sum = 0u64;
    let mut count = 0u64;
    for x in (0..w).step_by((w as usize / 32).max(1)) {
        sum += gray.get_pixel(x, 0).0[0] as u64;
        sum += gray.get_pixel(x, h - 1).0[0] as u64;
        count += 2;
    }
    count > 0 && (sum / count) < 48
}

fn build_gamma_lut(gamma: f32) -> [u8; 256] {
    let mut lut = [0u8; 256];
    let g = if gamma <= 0.05 { 1.0 } else { gamma };
    for (i, slot) in lut.iter_mut().enumerate() {
        if (g - 1.0).abs() < 1e-3 {
            *slot = i as u8;
        } else {
            let norm = (i as f32) / 255.0;
            *slot = (norm.powf(g) * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    lut
}

fn render_and_encode_viewport(
    frame: DynamicImage,
    viewport_w: u32,
    viewport_h: u32,
    keep_color: bool,
    gamma_lut: &[u8; 256],
    image_format: PageImageFormat,
    entry_name: &str,
) -> Result<EncodedOutputPage, ConvertError> {
    let (src_w, src_h) = frame.dimensions();
    let scale =
        (viewport_w as f32 / src_w.max(1) as f32).min(viewport_h as f32 / src_h.max(1) as f32);
    let dst_w = ((src_w as f32) * scale)
        .round()
        .clamp(1.0, viewport_w as f32) as u32;
    let dst_h = ((src_h as f32) * scale)
        .round()
        .clamp(1.0, viewport_h as f32) as u32;

    let offset_x = (viewport_w - dst_w) / 2;
    let offset_y = (viewport_h - dst_h) / 2;

    let mut resizer = Resizer::new();
    let resize_opts = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Lanczos3));

    if keep_color {
        let rgb = frame.into_rgb8();
        let bg_fill = if detect_rgb_border_is_dark(&rgb) {
            0u8
        } else {
            255u8
        };

        let src_fir = FirImage::from_vec_u8(src_w, src_h, rgb.into_raw(), PixelType::U8x3)
            .map_err(|e| ConvertError::ImageProcessing {
                entry_name: entry_name.to_string(),
                reason: e.to_string(),
            })?;
        let mut dst_fir = FirImage::new(dst_w, dst_h, PixelType::U8x3);
        resizer
            .resize(&src_fir, &mut dst_fir, Some(&resize_opts))
            .map_err(|e| ConvertError::ImageProcessing {
                entry_name: entry_name.to_string(),
                reason: e.to_string(),
            })?;

        let mut scaled_buf = dst_fir.into_vec();
        // Gentle gamma adjustment on color pages (half-strength toward 1.0 so colors don't clip).
        for px in &mut scaled_buf {
            let orig = *px as u16;
            let curved = gamma_lut[*px as usize] as u16;
            *px = ((orig + curved) / 2) as u8;
        }

        let mut canvas = RgbImage::from_pixel(
            viewport_w,
            viewport_h,
            image::Rgb([bg_fill, bg_fill, bg_fill]),
        );
        let scaled_img = RgbImage::from_raw(dst_w, dst_h, scaled_buf).unwrap();
        image::imageops::replace(&mut canvas, &scaled_img, offset_x as i64, offset_y as i64);

        encode_rgb(&canvas, image_format, entry_name)
    } else {
        let gray = frame.into_luma8();
        let bg_fill = if detect_border_is_dark(&gray) {
            0u8
        } else {
            255u8
        };

        let src_fir =
            FirImage::from_vec_u8(src_w, src_h, gray.into_raw(), PixelType::U8).map_err(|e| {
                ConvertError::ImageProcessing {
                    entry_name: entry_name.to_string(),
                    reason: e.to_string(),
                }
            })?;
        let mut dst_fir = FirImage::new(dst_w, dst_h, PixelType::U8);
        resizer
            .resize(&src_fir, &mut dst_fir, Some(&resize_opts))
            .map_err(|e| ConvertError::ImageProcessing {
                entry_name: entry_name.to_string(),
                reason: e.to_string(),
            })?;

        let mut scaled_buf = dst_fir.into_vec();
        for px in &mut scaled_buf {
            *px = gamma_lut[*px as usize];
        }

        let mut canvas = GrayImage::from_pixel(viewport_w, viewport_h, image::Luma([bg_fill]));
        let scaled_img = GrayImage::from_raw(dst_w, dst_h, scaled_buf).unwrap();
        image::imageops::replace(&mut canvas, &scaled_img, offset_x as i64, offset_y as i64);

        encode_gray(&canvas, image_format, entry_name)
    }
}

fn detect_rgb_border_is_dark(rgb: &RgbImage) -> bool {
    let (w, h) = rgb.dimensions();
    let mut sum = 0u64;
    let mut count = 0u64;
    for x in (0..w).step_by((w as usize / 32).max(1)) {
        let top = rgb.get_pixel(x, 0).0;
        let bot = rgb.get_pixel(x, h - 1).0;
        sum += ((top[0] as u64 + top[1] as u64 + top[2] as u64) / 3)
            + ((bot[0] as u64 + bot[1] as u64 + bot[2] as u64) / 3);
        count += 2;
    }
    count > 0 && (sum / count) < 48
}

fn encode_gray(
    canvas: &GrayImage,
    format: PageImageFormat,
    entry_name: &str,
) -> Result<EncodedOutputPage, ConvertError> {
    let (w, h) = canvas.dimensions();
    let mut bytes = Vec::new();
    match format {
        PageImageFormat::Jpeg { quality } => {
            let encoder = JpegEncoder::new_with_quality(&mut bytes, quality.clamp(1, 100));
            encoder
                .write_image(canvas.as_raw(), w, h, ColorType::L8.into())
                .map_err(|e| ConvertError::ImageProcessing {
                    entry_name: entry_name.to_string(),
                    reason: e.to_string(),
                })?;
            Ok(EncodedOutputPage {
                bytes,
                media_type: "image/jpeg",
                file_ext: "jpg",
                is_color: false,
                width: w,
                height: h,
                spread_hint: PageSpreadHint::Auto,
            })
        }
        PageImageFormat::Png => {
            let encoder = PngEncoder::new(&mut bytes);
            encoder
                .write_image(canvas.as_raw(), w, h, ColorType::L8.into())
                .map_err(|e| ConvertError::ImageProcessing {
                    entry_name: entry_name.to_string(),
                    reason: e.to_string(),
                })?;
            Ok(EncodedOutputPage {
                bytes,
                media_type: "image/png",
                file_ext: "png",
                is_color: false,
                width: w,
                height: h,
                spread_hint: PageSpreadHint::Auto,
            })
        }
    }
}

fn encode_rgb(
    canvas: &RgbImage,
    format: PageImageFormat,
    entry_name: &str,
) -> Result<EncodedOutputPage, ConvertError> {
    let (w, h) = canvas.dimensions();
    let mut bytes = Vec::new();
    match format {
        PageImageFormat::Jpeg { quality } => {
            let encoder = JpegEncoder::new_with_quality(&mut bytes, quality.clamp(1, 100));
            encoder
                .write_image(canvas.as_raw(), w, h, ColorType::Rgb8.into())
                .map_err(|e| ConvertError::ImageProcessing {
                    entry_name: entry_name.to_string(),
                    reason: e.to_string(),
                })?;
            Ok(EncodedOutputPage {
                bytes,
                media_type: "image/jpeg",
                file_ext: "jpg",
                is_color: true,
                width: w,
                height: h,
                spread_hint: PageSpreadHint::Auto,
            })
        }
        PageImageFormat::Png => {
            let encoder = PngEncoder::new(&mut bytes);
            encoder
                .write_image(canvas.as_raw(), w, h, ColorType::Rgb8.into())
                .map_err(|e| ConvertError::ImageProcessing {
                    entry_name: entry_name.to_string(),
                    reason: e.to_string(),
                })?;
            Ok(EncodedOutputPage {
                bytes,
                media_type: "image/png",
                file_ext: "png",
                is_color: true,
                width: w,
                height: h,
                spread_hint: PageSpreadHint::Auto,
            })
        }
    }
}
