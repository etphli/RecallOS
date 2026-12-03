import { invoke } from "@tauri-apps/api/core";
import type { ChatExecution } from "./chat";
import { isTauri, toHubError } from "./transport";

/** Native desktop commands from docs/desktop-native.md. Each returns null when the user cancels. */

export type PickedFile = { fileId: string; path: string; name: string; text: string };
export type FilePreview = { id: string; path: string; diff: string };
export type FileApplied = { path: string; undoId: string };
export type SortOptions = Pick<ChatExecution, "model" | "speed" | "effort">;
export type SyncSchedule = { cadence: "live" | "quarter_hour" | "hourly" | "daily"; pluggedInOnly: boolean };
export type Watcher = { aiSorted?: boolean; sortOptions?: SortOptions | null; schedule?: SyncSchedule; id: string; path: string; domainId: string; maxBytes: number; lastError: string | null; persistent: boolean };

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
  autoApply: (enable?: boolean) => call<boolean>("chat_auto_apply", enable === undefined ? undefined : { enable }),
};

export const watches = {
  list: () => call<Watcher[]>("list_file_watches"),
  update: (id: string, schedule: SyncSchedule, sortOptions?: SortOptions) =>
    call<Watcher>("update_file_watch", { id, schedule, sortOptions }),
  /** persistent: sync existing files and continue after relaunch; otherwise watch new and changed files until quit. */
  start: (domainId: string, opts: { maxBytes?: number; persistent?: boolean; sortOptions?: SortOptions } = {}) =>
    call<Watcher | null>("start_file_watch", { domainId, ...(opts.maxBytes ? { maxBytes: opts.maxBytes } : {}), ...(opts.persistent ? { persistent: true } : {}), ...(opts.sortOptions ? { sortOptions: opts.sortOptions } : {}) }),
  syncStandard: (sortOptions: SortOptions) =>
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
export const startPiBrowser = (host: string, user: string | undefined, port: number) =>
  call<null>("start_pi_browser", { host, user, port });
export type SchoolService = "outlook" | "onenote";
export type PiBrowserSignIns = Partial<Record<SchoolService, number>>;
export type PiBrowserStatus = { pairingId: string; signIns: PiBrowserSignIns };
export const piBrowserSignIns = (change?: { pairingId: string; service: SchoolService; confirmed: boolean }) =>
  call<PiBrowserStatus>("pi_browser_sign_ins", change ? { change } : undefined);
export const connectGoogle = (connector: string, domainId: string, reconnect: boolean) =>
  call<boolean | null>("connect_google", { connector, domainId, reconnect });
export const googleClientSetup = (configure = false) =>
  call<boolean | null>("google_client_setup", { configure });
export const connectNotion = (domainId: string, reconnect: boolean, clientId: string, clientSecret: string) =>
  call<boolean | null>("connect_notion", { domainId, reconnect, clientId, clientSecret });
export const revealWatchedFile = (nodeId: string) => call<null>("reveal_watched_file", { nodeId });

export const openSourceUrl = (url: string) => call<null>("open_source_url", { url });
