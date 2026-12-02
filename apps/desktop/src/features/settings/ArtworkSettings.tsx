import type {ConversionSettings,SpreadMode} from "../../lib/ipc";

export function ArtworkSettings({settings,onChange}:{settings:ConversionSettings;onChange:(s:ConversionSettings)=>void}) {
  return <div className="artwork-settings">
    <div className="form-grid">
      <label className="field"><span>Double-page spreads</span>
        <select value={settings.spread_mode} onChange={e=>onChange({...settings,spread_mode:e.target.value as SpreadMode})}>
          <option value="split">Split into 2 pages</option><option value="rotate">Rotate 90° full-screen</option>
          <option value="rotate_and_split">Rotate + Split</option><option value="keep">Keep single page</option>
        </select>
      </label>
      <label className="field"><span>Page contrast</span><select value={settings.neutral_contrast ? "neutral":"standard"}
        onChange={e=>onChange({...settings,neutral_contrast:e.target.value==="neutral"})}>
        <option value="standard">Standard e-ink</option><option value="neutral">Neutral</option>
      </select></label>
    </div>
    <div className="toggle-list">
      <label><input type="checkbox" checked={settings.auto_crop} onChange={e=>onChange({...settings,auto_crop:e.target.checked})}/>
        <span>Guarded margin auto-crop (max 8% per edge)</span></label>
      <label><input type="checkbox" checked={settings.slice_long_strips} onChange={e=>onChange({...settings,slice_long_strips:e.target.checked})}/>
        <span>Auto-slice vertical webtoon strips at gutters</span></label>
    </div>
  </div>;
}
