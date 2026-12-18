import { version as previewVersion } from "../../package.json";

export type ThemeChoice = "system" | "paper" | "night";
export type ReadingDirection = "rtl" | "ltr";
export type SpreadMode = "split" | "rotate" | "rotate_and_split" | "keep";
export type KepubExtension = "kepub_epub" | "fxl_kepub_epub";

export interface KoboProfileDto {
  id: string;
  display_name: string;
  width_px: number;
  height_px: number;
  ppi: number;
  color_mode: "monochrome" | "kaleido3_color";
}

export interface QueuedImportItem {
  id: string;
  series_id: string;
  volume_key: string;
  source_label: string;
  source_version?: string;
  authors: string[];
  author_draft?: string;
  title_edited?: boolean;
  title: string;
  series: string;
  series_index: number;
  scan_group?: string | null;
  reading_direction: ReadingDirection;
  user_locked: boolean;
  uncertain_note?: string | null;
  status: "imported" | "converting" | "converted" | "replaced" | "error";
  pages_label: string;
  output_path?: string | null;
  output_summary?: string;
  draft?: Partial<Pick<QueuedImportItem, "title" | "title_edited" | "author_draft" | "series" | "series_index" | "reading_direction" | "user_locked" | "uncertain_note">>;
  error_message?: string | null;
}

export interface MetadataCandidateDto {
  provider: string;
  external_id: string;
  display_title: string;
  authors: string[];
  synopsis?: string | null;
  total_volumes?: number | null;
  suggested_direction: ReadingDirection;
  confidence_score: number;
}

export type MatchProposalDto =
  | { kind: "high_confidence"; data: MetadataCandidateDto }
  | { kind: "needs_confirmation"; data: MetadataCandidateDto[] }
  | { kind: "no_match" };

export interface ConversionSettings {
  profile_id: string;
  spread_mode: SpreadMode;
  extension: KepubExtension;
  auto_crop: boolean;
  slice_long_strips: boolean;
  neutral_contrast?: boolean;
}

export const defaultSettings: ConversionSettings = {
  profile_id: "clara-bw", spread_mode: "split", extension: "kepub_epub",
  auto_crop: true, slice_long_strips: true, neutral_contrast: false,
};

const storageKey = "okuu.conversion.settings";
export function readConversionSettings(): ConversionSettings {
  try {
    const s = JSON.parse(localStorage.getItem(storageKey) ?? "null");
    if (s && typeof s.profile_id === "string" && s.profile_id.trim()
      && ["split","rotate","rotate_and_split","keep"].includes(s.spread_mode)
      && ["kepub_epub","fxl_kepub_epub"].includes(s.extension)
      && typeof s.auto_crop === "boolean" && typeof s.slice_long_strips === "boolean") {
      return {profile_id: s.profile_id, spread_mode: s.spread_mode, extension: s.extension,
        auto_crop: s.auto_crop, slice_long_strips: s.slice_long_strips, neutral_contrast: s.neutral_contrast === true};
    }
  } catch { /* A fresh profile can use the defaults. */ }
  return { ...defaultSettings };
}

export function storeConversionSettings(settings: ConversionSettings) {
  try { localStorage.setItem(storageKey, JSON.stringify(settings)); } catch { /* Use the current session. */ }
}

export function openLibraryOutput(itemId: string, settings: ConversionSettings) {
  return invokeDesktop<string>("open_library_output", { itemId, settings });
}

export interface ConvertItemRequest extends ConversionSettings, ItemEdits {
  other_edits?: ItemEdits[];
}

interface ItemEdits {
  item_id: string;
  title: string;
  authors?: string[];
  series: string;
  series_index: number;
  reading_direction: ReadingDirection;
  lock_assignment: boolean;
}

export interface ConversionReportDto {
  output_path: string;
  profile_id: string;
  profile_name: string;
  viewport_width: number;
  viewport_height: number;
  source_pages: number;
  output_pages: number;
  color_pages_preserved: number;
  spreads_processed: number;
  strips_sliced: number;
  chapters_count: number;
  output_bytes: number;
  elapsed_ms: number;
  member_ids?: string[];
  library_items?: QueuedImportItem[];
}

export const ONLINE_LOOKUP_NOTICE =
  "Looking up metadata online sends the cleaned candidate series title to AniList and MangaDex. Confirming a MangaDex match requests volume boundaries for that series ID and language.";

const FALLBACK_PROFILES: KoboProfileDto[] = [
  {
    id: "clara-bw",
    display_name: "Kobo Clara BW",
    width_px: 1072,
    height_px: 1448,
    ppi: 300,
    color_mode: "monochrome",
  },
  {
    id: "clara-colour",
    display_name: "Kobo Clara Colour",
    width_px: 1072,
    height_px: 1448,
    ppi: 300,
    color_mode: "kaleido3_color",
  },
  {
    id: "libra-2",
    display_name: "Kobo Libra 2",
    width_px: 1264,
    height_px: 1680,
    ppi: 300,
    color_mode: "monochrome",
  },
  {
    id: "libra-colour",
    display_name: "Kobo Libra Colour",
    width_px: 1264,
    height_px: 1680,
    ppi: 300,
    color_mode: "kaleido3_color",
  },
  {
    id: "sage",
    display_name: "Kobo Sage",
    width_px: 1440,
    height_px: 1920,
    ppi: 300,
    color_mode: "monochrome",
  },
];

export async function invokeDesktop<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  const runtime = await import("@tauri-apps/api/core");
  return runtime.invoke<T>(command, args);
}

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export async function getAppVersion(): Promise<string> {
  if (!isTauriRuntime()) return previewVersion;
  const { getVersion } = await import("@tauri-apps/api/app");
  return getVersion();
}

const PREVIEW_QUEUE: QueuedImportItem[] = [
  {
    id: "seed-1",
    series_id: "preview-moon",
    volume_key: "vol:1",
    source_label: "Moon_Rabbits_Bookshop_v01.cbz",
    authors: [],
    title: "The Moon Rabbit’s Bookshop - Vol. 01",
    series: "The Moon Rabbit’s Bookshop",
    series_index: 1,
    scan_group: null,
    reading_direction: "rtl",
    user_locked: false,
    uncertain_note: null,
    status: "imported",
    pages_label: "184",
  },
  {
    id: "seed-xss-check",
    series_id: "preview-lanterns",
    volume_key: "vol:1",
    source_label: "[ScanGroup] Raw_Title_<img onerror=alert(1)>_c12.5.cbz",
    authors: [],
    title: "Lanterns <img onerror=alert(1)> Vol. 01",
    series: "Lanterns of the North",
    series_index: 1,
    scan_group: "ScanGroup",
    reading_direction: "rtl",
    user_locked: false,
    uncertain_note: "Extra Ch. 12.5 — confirm volume assignment",
    status: "imported",
    pages_label: "196",
  },
];

export async function listLibraryItems(settings: ConversionSettings = defaultSettings): Promise<QueuedImportItem[]> {
  if (!isTauriRuntime()) return PREVIEW_QUEUE.map((item) => ({ ...item }));
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<QueuedImportItem[]>("list_library_items", {settings});
}

export async function confirmSeriesMatch(
  item: QueuedImportItem,
  candidate: MetadataCandidateDto,
  settings: ConversionSettings = defaultSettings,
): Promise<QueuedImportItem[] | null> {
  if (!isTauriRuntime()) return null;
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<QueuedImportItem[]>("confirm_series_match", {
    itemId: item.id,
    seriesId: item.series_id,
    candidate, settings,
  });
}

export function chapterEdits(item: QueuedImportItem): ItemEdits {
  const edits = {
    item_id: item.id,
    title: item.title_edited ? item.title : "",
    authors: item.author_draft?.split("\n"),
    series: item.series,
    series_index: item.series_index,
    reading_direction: item.reading_direction,
    lock_assignment: item.user_locked,
  };
  return edits;
}

export async function saveItemPreferences(
  item: QueuedImportItem,
  settings: ConversionSettings = defaultSettings,
): Promise<QueuedImportItem[] | null> {
  if (!isTauriRuntime()) return null;
  return invokeDesktop<QueuedImportItem[]>("save_item_preferences", { edits: chapterEdits(item), settings });
}

export type ReplacedArchiveChoice = "update_book" | "separate_book";

/** After an archive is replaced by different pages, update its book or import it as another book. */
export async function resolveReplacedArchive(itemId: string, choice: ReplacedArchiveChoice): Promise<void> {
  if (!isTauriRuntime()) return;
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke("resolve_replaced_source", { itemId, choice });
}

export async function listKoboProfiles(): Promise<KoboProfileDto[]> {
  if (!isTauriRuntime()) {
    return FALLBACK_PROFILES;
  }
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<KoboProfileDto[]>("list_kobo_profiles");
}

export async function pickAndRegisterArchive(settings: ConversionSettings = defaultSettings): Promise<QueuedImportItem | null> {
  if (!isTauriRuntime()) {
    const stamp = Math.floor(Math.random() * 900 + 100);
    return {
      id: `preview-${stamp}`,
      series_id: "preview-moon",
      volume_key: "vol:2",
      source_label: `[ScanGroup] Moon_Rabbits_v02_c012.5_${stamp}.cbz`,
      authors: [],
      title: "The Moon Rabbit’s Bookshop - Vol. 02",
      series: "The Moon Rabbit’s Bookshop",
      series_index: 2,
      scan_group: "ScanGroup",
      reading_direction: "rtl",
      user_locked: false,
      uncertain_note: "Extra Ch. 12.5 attached to Vol. 02",
      status: "imported",
      pages_label: "—",
    };
  }
  const { open } = await import("@tauri-apps/plugin-dialog");
  const selected = await open({
    multiple: false,
    filters: [
      {
        name: "Manga Archives",
        extensions: ["cbz", "zip", "7z", "cb7"],
      },
    ],
  });
  if (!selected || Array.isArray(selected)) {
    return null;
  }
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<QueuedImportItem>("register_local_source", { path: selected, settings });
}

export async function lookupSeriesMetadataOnline(
  queryTitle: string,
): Promise<MatchProposalDto> {
  if (!isTauriRuntime()) {
    return {
      kind: "needs_confirmation",
      data: [
        {
          provider: "anilist",
          external_id: "101",
          display_title: `${queryTitle} (Canonical Edition)`,
          authors: ["Yamada Kanehito", "Abe Tsukasa"],
          synopsis:
            "Proposed canonical metadata match requiring reader confirmation.",
          total_volumes: 13,
          suggested_direction: "rtl",
          confidence_score: 0.84,
        },
      ],
    };
  }
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<MatchProposalDto>("lookup_series_metadata_online", {
    queryTitle,
  });
}

export async function convertQueuedItem(
  request: ConvertItemRequest,
): Promise<ConversionReportDto> {
  if (!isTauriRuntime()) {
    const profile =
      FALLBACK_PROFILES.find((p) => p.id === request.profile_id) ??
      FALLBACK_PROFILES[0];
    const ext =
      request.extension === "fxl_kepub_epub"
        ? ".fxl.kepub.epub"
        : ".kepub.epub";
    return {
      output_path: `out/converted/${request.item_id}-${profile.id}${ext}`,
      profile_id: profile.id,
      profile_name: profile.display_name,
      viewport_width: profile.width_px,
      viewport_height: profile.height_px,
      source_pages: 184,
      output_pages: 188,
      color_pages_preserved: profile.color_mode === "kaleido3_color" ? 2 : 0,
      spreads_processed: 4,
      strips_sliced: 0,
      chapters_count: 6,
      output_bytes: 18_432_000,
      elapsed_ms: 840,
    };
  }
  const { invoke } = await import("@tauri-apps/api/core");
  const response = await invoke<ConversionReportDto | {replaced_source_id: string; message: string}>("convert_registered_item", { request });
  if ("replaced_source_id" in response) throw response;
  return response;
}

export interface PageComparison {
  source_name:string; source_pages:number; source_width:number; source_height:number; source_image:string;
  profile_name:string; output_width:number; output_height:number; output_parts:number; output_image:string;
}
export const previewApi = {
  available:isTauriRuntime,
  page:(itemId:string,index:number,part:number,settings:ConversionSettings,direction:ReadingDirection)=>
    invokeDesktop<PageComparison>("preview_library_page",{itemId,index,part,settings,direction}),
  cover:(itemId:string)=>invokeDesktop<string>("library_cover",{itemId}),
};
