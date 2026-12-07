import {ArtworkSettings} from "./ArtworkSettings";
import { useEffect, useState } from "react";
import {
  getAppVersion,
  listKoboProfiles,
  type ConversionSettings,
  type KepubExtension,
  type KoboProfileDto,
  type ThemeChoice,
} from "../../lib/ipc";

const defaultProfile: KoboProfileDto = {
  id: "clara-bw",
  display_name: "Kobo Clara BW",
  width_px: 1072,
  height_px: 1448,
  ppi: 300,
  color_mode: "monochrome",
};

export function SettingsPanel({
  settings,
  onChange,
}: {
  settings: ConversionSettings;
  onChange: (settings: ConversionSettings) => void;
}) {
  const [profiles, setProfiles] = useState<KoboProfileDto[]>([defaultProfile]);
  const [profileError, setProfileError] = useState("");
  const [version, setVersion] = useState("…");
  const [theme, setTheme] = useState<ThemeChoice>("system");
  const activeProfile = profiles.find((p) => p.id === settings.profile_id) ?? defaultProfile;

  useEffect(() => {
    let active = true;
    void getAppVersion()
      .then((installed) => { if (active) setVersion(installed); })
      .catch(() => { if (active) setVersion("unavailable"); });
    void listKoboProfiles()
      .then((loaded) => {
        if (active && loaded.length) setProfiles(loaded);
      })
      .catch((error) => {
        if (active) setProfileError(String(error));
      });
    return () => {
      active = false;
    };
  }, []);

  useEffect(() => {
    if (theme === "system") {
      document.documentElement.removeAttribute("data-theme");
    } else {
      document.documentElement.dataset.theme = theme;
    }
  }, [theme]);

  return (
    <>
      <h1 className="workspace-heading">Settings</h1>
      <div className="settings-layout">
        <div className="settings-sidebar">
          <section className="panel panel-padded" aria-labelledby="heading-appearance">
            <h2 id="heading-appearance" className="section-heading">Appearance</h2>
            <fieldset className="theme-group">
              <legend>Theme</legend>
              {(
                [
                  ["system", "System"],
                  ["paper", "Light"],
                  ["night", "Dark"],
                ] as const
              ).map(([choice, label]) => (
                <button
                  key={choice}
                  type="button"
                  className="button"
                  aria-pressed={theme === choice}
                  onClick={() => setTheme(choice)}
                >
                  {label}
                </button>
              ))}
            </fieldset>
          </section>
          <section className="panel panel-padded" aria-labelledby="heading-about">
            <h2 id="heading-about" className="section-heading">About OkuuManga</h2>
            <p className="section-note">Version {version}</p>
            <a
              className="report-link"
              href="https://github.com/prplkane/OkuuManga/issues/new/choose"
              target="_blank"
              rel="noreferrer"
            >
              Report a problem
            </a>
          </section>
        </div>
        <section
          className="panel panel-padded panel-emphasis"
          aria-labelledby="heading-conversion"
        >
          <h2 id="heading-conversion" className="section-heading">
            Kobo conversion profile
          </h2>
          <p className="section-note">
            Originals stay read-only. Converted KEPUBs are cached per Kobo
            model and settings so switching devices never overwrites prior
            builds.
          </p>

          {profileError && <p role="alert">{profileError}</p>}
          <div className="form-grid">
            <label className="field">
              <span id="profile-label">Target Kobo model</span>
              <select
                aria-labelledby="profile-label"
                value={settings.profile_id}
                onChange={(e) => onChange({ ...settings, profile_id: e.target.value })}
              >
                {profiles.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.display_name} ({p.width_px}×{p.height_px})
                  </option>
                ))}
              </select>
            </label>

            <label className="field field-full">
              <span id="suffix-label">KEPUB filename suffix</span>
              <select
                aria-labelledby="suffix-label"
                value={settings.extension}
                onChange={(e) =>
                  onChange({ ...settings, extension: e.target.value as KepubExtension })
                }
              >
                <option value="kepub_epub">
                  .kepub.epub (Default — KCC / Nickel standard)
                </option>
                <option value="fxl_kepub_epub">
                  .fxl.kepub.epub (Optional FXL override)
                </option>
              </select>
            </label>
          </div>

          <ArtworkSettings settings={settings} onChange={onChange} />

          <div className="device-card-meta">
            <div className="meta-row">
              <span className="meta-label">Viewport &amp; density</span>
              <span className="readout">
                {activeProfile.width_px} × {activeProfile.height_px} px ·{" "}
                {activeProfile.ppi} PPI
              </span>
            </div>
            <div className="meta-row">
              <span className="meta-label">E-Ink pipeline</span>
              <span className="readout">
                {activeProfile.color_mode === "kaleido3_color"
                  ? "Kaleido 3 (Chroma-checked RGB8 / L8)"
                  : "Carta Monochrome (L8 Grayscale)"}
              </span>
            </div>
          </div>
        </section>
      </div>
    </>
  );
}
