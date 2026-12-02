use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorMode {
    /// 16-level grayscale E Ink (Carta / Carta 1200 / Carta 1300).
    Monochrome,
    /// Color E Ink (Kaleido 3 — preserves color covers and color spreads).
    Kaleido3Color,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KoboModelProfile {
    pub id: &'static str,
    pub display_name: &'static str,
    pub serial_prefixes: &'static [&'static str],
    pub device_uuids: &'static [&'static str],
    pub width_px: u32,
    pub height_px: u32,
    pub ppi: u16,
    pub color_mode: ColorMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DetectedKoboVersion {
    pub serial_prefix: String,
    pub firmware_version: String,
    pub device_uuid: String,
    pub matched_profile_id: Option<&'static str>,
}

const PROFILES: &[KoboModelProfile] = &[
    KoboModelProfile {
        id: "clara-bw",
        display_name: "Kobo Clara BW",
        serial_prefixes: &["N365", "P365"],
        device_uuids: &["00000000-0000-0000-0000-000000000391"],
        width_px: 1072,
        height_px: 1448,
        ppi: 300,
        color_mode: ColorMode::Monochrome,
    },
    KoboModelProfile {
        id: "clara-colour",
        display_name: "Kobo Clara Colour",
        serial_prefixes: &["N367"],
        device_uuids: &["00000000-0000-0000-0000-000000000393"],
        width_px: 1072,
        height_px: 1448,
        ppi: 300,
        color_mode: ColorMode::Kaleido3Color,
    },
    KoboModelProfile {
        id: "clara-2e",
        display_name: "Kobo Clara 2E",
        serial_prefixes: &["N506"],
        device_uuids: &["00000000-0000-0000-0000-000000000386"],
        width_px: 1072,
        height_px: 1448,
        ppi: 300,
        color_mode: ColorMode::Monochrome,
    },
    KoboModelProfile {
        id: "clara-hd",
        display_name: "Kobo Clara HD",
        serial_prefixes: &["N249"],
        device_uuids: &["00000000-0000-0000-0000-000000000376"],
        width_px: 1072,
        height_px: 1448,
        ppi: 300,
        color_mode: ColorMode::Monochrome,
    },
    KoboModelProfile {
        id: "libra-colour",
        display_name: "Kobo Libra Colour",
        serial_prefixes: &["N428"],
        device_uuids: &["00000000-0000-0000-0000-000000000390"],
        width_px: 1264,
        height_px: 1680,
        ppi: 300,
        color_mode: ColorMode::Kaleido3Color,
    },
    KoboModelProfile {
        id: "libra-2",
        display_name: "Kobo Libra 2",
        serial_prefixes: &["N418"],
        device_uuids: &["00000000-0000-0000-0000-000000000388"],
        width_px: 1264,
        height_px: 1680,
        ppi: 300,
        color_mode: ColorMode::Monochrome,
    },
    KoboModelProfile {
        id: "libra-h2o",
        display_name: "Kobo Libra H2O",
        serial_prefixes: &["N873"],
        device_uuids: &["00000000-0000-0000-0000-000000000384"],
        width_px: 1264,
        height_px: 1680,
        ppi: 300,
        color_mode: ColorMode::Monochrome,
    },
    KoboModelProfile {
        id: "sage",
        display_name: "Kobo Sage",
        serial_prefixes: &["N778"],
        device_uuids: &["00000000-0000-0000-0000-000000000383"],
        width_px: 1440,
        height_px: 1920,
        ppi: 300,
        color_mode: ColorMode::Monochrome,
    },
    KoboModelProfile {
        id: "forma",
        display_name: "Kobo Forma",
        serial_prefixes: &["N782"],
        device_uuids: &["00000000-0000-0000-0000-000000000380"],
        width_px: 1440,
        height_px: 1920,
        ppi: 300,
        color_mode: ColorMode::Monochrome,
    },
    KoboModelProfile {
        id: "elipsa-2e",
        display_name: "Kobo Elipsa 2E",
        serial_prefixes: &["N605"],
        device_uuids: &["00000000-0000-0000-0000-000000000389"],
        width_px: 1404,
        height_px: 1872,
        ppi: 227,
        color_mode: ColorMode::Monochrome,
    },
    KoboModelProfile {
        id: "nia",
        display_name: "Kobo Nia",
        serial_prefixes: &["N306"],
        device_uuids: &["00000000-0000-0000-0000-000000000382"],
        width_px: 758,
        height_px: 1024,
        ppi: 212,
        color_mode: ColorMode::Monochrome,
    },
];

impl KoboModelProfile {
    pub const DEFAULT_ID: &'static str = "clara-bw";

    pub fn all() -> &'static [KoboModelProfile] {
        PROFILES
    }

    pub fn default_profile() -> &'static KoboModelProfile {
        &PROFILES[0]
    }

    pub fn by_id(id: &str) -> Option<&'static KoboModelProfile> {
        PROFILES.iter().find(|p| p.id.eq_ignore_ascii_case(id))
    }

    /// Parses a `.kobo/version` line without retaining the full device serial number.
    /// Format: `<serial>,<kernel>,<firmware>,<col4>,<col5>,<device_uuid>`
    pub fn detect_from_version_line(line: &str) -> Option<DetectedKoboVersion> {
        let fields: Vec<&str> = line.trim().split(',').collect();
        if fields.len() < 6 {
            return None;
        }
        let raw_serial = fields[0].trim();
        let serial_prefix: String = raw_serial.chars().take(4).collect();
        let firmware_version = fields[2].trim().to_string();
        let device_uuid = fields[5].trim().to_string();

        // Match serial prefix first because firmware revisions occasionally share or shift UUIDs,
        // falling back to hardware UUID when the serial prefix is unfamiliar.
        let matched = PROFILES
            .iter()
            .find(|p| {
                p.serial_prefixes
                    .iter()
                    .any(|prefix| serial_prefix.eq_ignore_ascii_case(prefix))
            })
            .or_else(|| {
                PROFILES.iter().find(|p| {
                    p.device_uuids
                        .iter()
                        .any(|uuid| device_uuid.eq_ignore_ascii_case(uuid))
                })
            });

        Some(DetectedKoboVersion {
            serial_prefix,
            firmware_version,
            device_uuid,
            matched_profile_id: matched.map(|p| p.id),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_profile_is_clara_bw() {
        let profile = KoboModelProfile::default_profile();
        assert_eq!(profile.id, "clara-bw");
        assert_eq!((profile.width_px, profile.height_px), (1072, 1448));
        assert_eq!(profile.color_mode, ColorMode::Monochrome);
    }

    #[test]
    fn detects_clara_bw_without_storing_full_serial() {
        let sample = "N365000000000,4.9.77,4.40.23081,4.40.23081,4.40.23081,00000000-0000-0000-0000-000000000391";
        let detected = KoboModelProfile::detect_from_version_line(sample).unwrap();
        assert_eq!(detected.serial_prefix, "N365");
        assert_eq!(detected.firmware_version, "4.40.23081");
        assert_eq!(detected.matched_profile_id, Some("clara-bw"));
    }
}
