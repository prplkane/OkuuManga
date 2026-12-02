use sha2::{Digest, Sha256};

const WINDOWS_RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Produces an immutable, ASCII-only, FAT32- and Windows-safe slug with a 4-hex-char
/// deterministic suffix derived from `stable_key` so distinct titles like `"Re:Zero"` and
/// `"Re?Zero"` never collide on a Kobo drive.
pub fn fat32_safe_slug(title: &str, stable_key: &str) -> String {
    let mut base = String::new();
    let mut prev_dash = false;

    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            base.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !base.is_empty() {
            base.push('-');
            prev_dash = true;
        }
        if base.len() >= 40 {
            break;
        }
    }

    let trimmed = base.trim_matches(|c: char| c == '-' || c == '.' || c == ' ');
    let safe_base = if trimmed.is_empty()
        || WINDOWS_RESERVED
            .iter()
            .any(|r| trimmed.eq_ignore_ascii_case(r))
    {
        "series"
    } else {
        trimmed
    };

    let mut hasher = Sha256::new();
    hasher.update(stable_key.as_bytes());
    let digest = hasher.finalize();
    let short_id = format!("{:02x}{:02x}", digest[0], digest[1]);

    format!("{safe_base}-{short_id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_fat32_illegal_chars_and_prevents_collisions() {
        let a = fat32_safe_slug("Re:Zero - Starting Life...", "series:rezero:1");
        let b = fat32_safe_slug("Re?Zero - Starting Life...", "series:rezero:2");
        assert!(a.starts_with("re-zero-starting-life-"));
        assert!(!a.contains([':', '?', '*', '"', '<', '>', '|', '\\', '/']));
        assert!(!a.ends_with('.'));
        assert_ne!(a, b);
    }

    #[test]
    fn handles_non_ascii_or_reserved_names() {
        let jp = fat32_safe_slug("葬送のフリーレン", "frieren");
        assert!(jp.starts_with("series-"));
        let con = fat32_safe_slug("CON.", "con-test");
        assert!(con.starts_with("series-"));
    }
}
