import { invoke } from "@tauri-apps/api/core";
import { isTauri, toHubError } from "./transport";

/** Native desktop commands from docs/desktop-native.md. Each returns null when the user cancels. */

export type PickedFile = { fileId: string; path: string; name: string; text: string };
export type FilePreview = { id: string; path: string; diff: string };
export type FileApplied = { path: string; undoId: string };
export type Watcher = { id: string; path: string; domainId: string; maxBytes: number; lastError: string | null };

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
  start: (domainId: string, maxBytes?: number) => call<Watcher | null>("start_file_watch", maxBytes ? { domainId, maxBytes } : { domainId }),
  stop: (id: string) => call<null>("stop_file_watch", { id }),
};

export const autostart = {
  status: () => call<boolean>("autostart_status"),
  set: (enabled: boolean) => call<boolean>("set_autostart", { enabled }),
};

export { isTauri };

/** Opens a URL in the system browser. Uses the opener plugin when the shell has it. */
export async function openExternal(url: string) {
  if (isTauri()) {
    try {
      await invoke("plugin:opener|open_url", { url });
      return true;
    } catch {
      /* plugin not available; fall through */
    }
  }
  return !!window.open(url, "_blank", "noopener");
}
