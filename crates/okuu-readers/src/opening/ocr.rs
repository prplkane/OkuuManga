use image::DynamicImage;

pub(crate) struct Recognizer {
    #[cfg(windows)]
    engine: Option<windows::Media::Ocr::OcrEngine>,
}

impl Recognizer {
    pub fn new() -> Self {
        Self {
            #[cfg(windows)]
            engine: windows::Media::Ocr::OcrEngine::TryCreateFromUserProfileLanguages().ok(),
        }
    }
    pub fn available(&self) -> bool {
        #[cfg(windows)]
        {
            self.engine.is_some()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
    #[cfg(not(windows))]
    pub fn lines(&self, _image: DynamicImage) -> Vec<(String, bool)> {
        Vec::new()
    }
    #[cfg(windows)]
    pub fn lines(&self, image: DynamicImage) -> Vec<(String, bool)> {
        self.recognize(image).unwrap_or_default()
    }

    #[cfg(windows)]
    fn recognize(&self, image: DynamicImage) -> windows::core::Result<Vec<(String, bool)>> {
        use windows::{
            Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
            Storage::Streams::DataWriter,
        };
        let Some(engine) = &self.engine else {
            return Ok(Vec::new());
        };
        let image = if image.width() > 1600 || image.height() > 1800 {
            image.thumbnail(1600, 1800)
        } else {
            image
        };
        let image = image.into_luma8();
        let (w, h) = image.dimensions();
        let writer = DataWriter::new()?;
        writer.WriteBytes(&image)?;
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
            &writer.DetachBuffer()?,
            BitmapPixelFormat::Gray8,
            w as i32,
            h as i32,
        )?;
        let result = engine.RecognizeAsync(&bitmap)?.join()?;
        let mut out = Vec::new();
        for line in result.Lines()?.into_iter().take(80) {
            let text = line.Text()?.to_string();
            if text.chars().count() > 100 {
                continue;
            }
            let large_title = line
                .Words()?
                .into_iter()
                .filter_map(|word| word.BoundingRect().ok())
                .any(|rect| rect.Y < h as f32 * 0.65 && rect.Height >= h as f32 * 0.045);
            out.push((text, large_title));
        }
        Ok(out)
    }
}
