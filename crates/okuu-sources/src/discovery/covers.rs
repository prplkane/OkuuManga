use super::*;
use std::io::Write;
const LIMIT: u64 = 3 * 1024 * 1024;
fn valid_jpeg(bytes: &[u8]) -> bool {
    let dimensions =
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Jpeg)
            .into_dimensions();
    bytes.starts_with(&[0xff, 0xd8, 0xff])
        && dimensions.is_ok_and(|(w, h)| w > 0 && h > 0 && w <= 1024 && h <= 4096)
}
impl Queue {
    pub fn series_cover(&self, id: Uuid, input: &str) -> Result<Vec<u8>> {
        let url = http_url(input)?;
        let prefix = format!("/covers/{id}/");
        let filename = url
            .path()
            .strip_prefix(&prefix)
            .and_then(|p| p.strip_suffix(".256.jpg"));
        if url.scheme() != "https"
            || url.host_str() != Some("uploads.mangadex.org")
            || url.port().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !filename.is_some_and(|p| {
                !p.is_empty()
                    && p.len() <= 150
                    && !p.contains("..")
                    && p.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            })
        {
            return Err(invalid("Invalid MangaDex cover reference."));
        }
        let folder = managed_dir(&self.root.join("series-covers"))?;
        let path = folder.join(format!("{:x}.jpg", Sha256::digest(url.as_str().as_bytes())));
        if regular(&path)? && fs::metadata(&path)?.len() <= LIMIT {
            let bytes = fs::read(&path)?;
            if valid_jpeg(&bytes) {
                return Ok(bytes);
            }
        }
        let response = self.http.send(
            self.http.client.get(url).header("Accept", "image/jpeg"),
            "https://uploads.mangadex.org",
            false,
        )?;
        crate::providers::status_ok(&response)?;
        let mut bytes = Vec::new();
        response.take(LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > LIMIT || !valid_jpeg(&bytes) {
            return Err(invalid(
                "The provider returned an unreadable cover thumbnail.",
            ));
        }
        let mut stage = tempfile::NamedTempFile::new_in(&folder)?;
        stage.write_all(&bytes)?;
        stage.persist(&path).map_err(|e| e.error)?;
        Ok(bytes)
    }
}
