import { invokeDesktop as invoke, type KepubExtension, type SpreadMode } from "../../lib/ipc";

export interface Reader {
  id: string;
  model: string;
  firmware: string;
  profile_id: string | null;
}
interface Database {
  version: number | null;
  writable: boolean;
  newer: boolean;
  message: string;
}
interface Change {
  volume_id: string;
  title: string;
  bytes: number;
  path: string;
}
export interface DeviceStatus {
  device: Reader;
  database: Database;
  available_bytes: number;
  library: { id: string; title: string; series: string; number: number; cover: { id: string; version: string } | null }[];
  books: {
    volume_id: string;
    title: string;
    path: string;
    state: string;
    percent: number | null;
  }[];
  recoverable: Change[];
  pending_verification?: string[];
}
export interface Selection {
  volumes: string[];
  remove_finished: boolean;
  allow_newer_schema: boolean;
  fallback_profile: string;
  extension: KepubExtension;
  spread_mode: SpreadMode;
  auto_crop: boolean;
  slice_long_strips: boolean;
  neutral_contrast?: boolean;
}
export interface Preview {
  token: string;
  incoming: Change[];
  removals: Change[];
  discarded_partials: Change[];
  available_bytes: number;
  staging_bytes: number;
  reclaim_bytes: number;
  net_free_bytes: number;
  shortfall_bytes: number;
  remaining_shortfall_bytes: number;
}
const statusReads = new Map<string, Promise<DeviceStatus>>();

function readStatus(
  deviceId: string,
  allowNewer: boolean,
  verify = false,
): Promise<DeviceStatus> {
  const key = deviceId + "/" + allowNewer + "/" + verify;
  const pending = statusReads.get(key);
  if (pending) return pending;
  const read = invoke<DeviceStatus>("kobo_status", {
    deviceId,
    allowNewer,
    verify,
  }).finally(() => statusReads.delete(key));
  statusReads.set(key, read);
  return read;
}

export const kobo = {
  status: readStatus,
  verifyBook: (deviceId: string, volumeId: string) =>
    invoke<void>("kobo_verify_book", { deviceId, volumeId }),
  preview: (deviceId: string, selection: Selection) =>
    invoke<Preview>("kobo_preview", { deviceId, selection }),
  apply: (
    deviceId: string,
    selection: Selection,
    token: string,
    freeFirst: boolean,
  ) => invoke<Preview>("kobo_apply", { deviceId, selection, token, freeFirst }),
  repair: (deviceId: string, allowNewer: boolean) =>
    invoke<{ updated: number; backup: string | null }>("kobo_repair", {
      deviceId,
      allowNewer,
    }),
  restore: (deviceId: string) => invoke<number>("kobo_restore", { deviceId }),
};
