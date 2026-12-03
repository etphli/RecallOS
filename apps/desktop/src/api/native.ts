import { invoke } from "@tauri-apps/api/core";
import { isTauri, toHubError } from "./transport";

/** Native desktop commands from docs/desktop-native.md. Each returns null when the user cancels. */

export type PickedFile = { fileId: string; path: string; name: string; text: string };
export type FilePreview = { id: string; path: string; diff: string };
export type FileApplied = { path: string; undoId: string };
export type Watcher = { aiSorted?: boolean; id: string; path: string; domainId: string; maxBytes: number; lastError: string | null; persistent: boolean };

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args);
  } catch (e) {
    throw toHubError(e);
  }
}

export const files = {
  pick: () => call<PickedFile | null>("pick_edit_file"),
  preview: (fileId: string, text: string) => call<FilePreview>("preview_file_edit", { fileId, text }),
  apply: (id: string) => call<FileApplied | null>("apply_file_edit", { id }),
  undo: (id: string) => call<{ path: string } | null>("undo_file_edit", { id }),
};

export const watches = {
  list: () => call<Watcher[]>("list_file_watches"),
  /** persistent: sync existing files and continue after relaunch; otherwise watch new and changed files until quit. */
  start: (domainId: string, opts: { maxBytes?: number; persistent?: boolean; sortOptions?: { model?: string; speed: "standard" | "fast" } } = {}) =>
    call<Watcher | null>("start_file_watch", { domainId, ...(opts.maxBytes ? { maxBytes: opts.maxBytes } : {}), ...(opts.persistent ? { persistent: true } : {}), ...(opts.sortOptions ? { sortOptions: opts.sortOptions } : {}) }),
  syncStandard: (sortOptions: { model?: string; speed: "standard" | "fast" }) =>
    call<Watcher[] | null>("sync_standard_folders", { sortOptions }),
  stop: (id: string) => call<null>("stop_file_watch", { id }),
};

export const autostart = {
  status: () => call<boolean>("autostart_status"),
  set: (enabled: boolean) => call<boolean>("set_autostart", { enabled }),
};

export { isTauri };

/** Open the SSH tunnel on its selected loopback port. */
export const openPiViewer = (port: number) => call<null>("open_pi_viewer", { port });

export const openSourceUrl = (url: string) => call<null>("open_source_url", { url });
