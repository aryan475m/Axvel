import { getVersion } from "@tauri-apps/api/app";
import { relaunch } from "@tauri-apps/plugin-process";
import { check, type Update } from "@tauri-apps/plugin-updater";
import pkg from "../../package.json";
import { isTauriRuntime } from "./ipc";

export type { Update };

export type UpdaterStatus =
  | "idle"
  | "checking"
  | "up_to_date"
  | "available"
  | "downloading"
  | "ready_to_restart"
  | "error";

export interface AvailableUpdateInfo {
  version: string;
  currentVersion: string;
  date: string | null;
  body: string | null;
}

export interface UpdateProgress {
  downloaded: number;
  total: number | null;
  pct: number | null;
}

export interface UpdaterCheckOptions {
  manual?: boolean;
}

export async function getCurrentAppVersion(): Promise<string> {
  if (!isTauriRuntime()) {
    return pkg.version;
  }
  try {
    return await getVersion();
  } catch {
    return pkg.version;
  }
}

export async function checkForUpdate(
  options?: UpdaterCheckOptions,
): Promise<Update | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  if (import.meta.env.DEV && !options?.manual) {
    return null;
  }
  return check();
}

export async function downloadAndInstallUpdate(
  update: Update,
  onProgress?: (progress: UpdateProgress) => void,
): Promise<void> {
  let total: number | null = null;
  let downloaded = 0;

  await update.downloadAndInstall((event) => {
    if (event.event === "Started") {
      total = event.data.contentLength ?? null;
      downloaded = 0;
      onProgress?.({
        downloaded: 0,
        total,
        pct: total && total > 0 ? 0 : null,
      });
    } else if (event.event === "Progress") {
      downloaded += event.data.chunkLength;
      const pct =
        total && total > 0
          ? Math.min(100, Math.max(0, Math.round((downloaded / total) * 100)))
          : null;
      onProgress?.({
        downloaded,
        total,
        pct,
      });
    } else if (event.event === "Finished") {
      onProgress?.({
        downloaded: total ?? downloaded,
        total,
        pct: 100,
      });
    }
  });
}

export async function restartApp(): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await relaunch();
}
