import { Channel, invoke } from "@tauri-apps/api/core";
import type { Operation } from "./types";
import { toHubError } from "./transport";

export type ChatHost = "local" | "hub";
export type ChatSpeed = "standard" | "fast";
export type ChatExecution = { host: ChatHost; model?: string; speed: ChatSpeed; effort?: string }
  & ({ standalone?: undefined; cachedContext?: undefined } | { standalone: true; cachedContext?: true });
export type ChatCatalog = {
  default_model: string;
  models: { id: string; label: string; supports_fast: boolean; reasoning_efforts?: string[] }[];
};

export async function getChatModels(host: ChatHost): Promise<ChatCatalog> {
  try {
    return await invoke<ChatCatalog>("get_chat_models", { host });
  } catch (error) {
    throw toHubError(error);
  }
}

/** Wire format from docs/streaming.md. */
export type ChatRequest = {
  message: string;
  node_ids?: string[];
  domains?: string[];
  file?: { name: string; content: string };
  file_selection?: string;
  previous_turns?: PreviousTurn[];
};

type PreviousTurn = { id: string; pending_graph?: boolean; pending_file?: boolean };

export type ChatConnector = {
  id: string;
  indexed_sources: number;
  worker_status?: "offline" | "connected" | "sign_in_needed" | "last_sync_failed" | "ready";
  can_sync: boolean;
  sync_device?: string;
};

export type ChatEvent =
  | { type: "cached_context" }
  | { type: "connector_context"; connectors: ChatConnector[] }
  | { type: "progress"; text: string }
  | { type: "summary_delta"; text: string }
  | { type: "text_delta"; text: string }
  | { type: "proposal"; operations: Operation[] }
  | { type: "file_proposal"; name: string; content: string; preview?: { id: string; path: string; diff: string } }
  | { type: "context"; id: string }
  | { type: "done" }
  | { type: "error"; message: string };

/** What the UI asks for. Each streamer maps it to its own wire shape. */
export type ChatInput = Omit<ChatRequest, "file" | "file_selection"> & {
  execution?: ChatExecution;
  cached_previous_turns?: PreviousTurn[];
  /** A file the user approved sending. Native sends only its fileId; the shell fills name and text. */
  file?: { fileId: string; name: string; content: string };
};

export interface ChatStreamer {
  /** Resolves when the stream ends. Rejects with code "cancelled" after cancel, or on stream errors. */
  start(streamId: string, input: ChatInput, onEvent: (e: ChatEvent) => void): Promise<void>;
  cancel(streamId: string): Promise<void>;
}

/** docs/desktop-native.md: stream_chat { id, request, onEvent: Channel } and cancel_chat { id }. */
export class NativeChatStreamer implements ChatStreamer {
  async start(id: string, input: ChatInput, onEvent: (e: ChatEvent) => void) {
    const channel = new Channel<ChatEvent>();
    channel.onmessage = onEvent;
    const request = {
      message: input.message,
      ...(input.node_ids?.length ? { nodeIds: input.node_ids } : {}),
      ...(input.domains ? { domains: input.domains } : {}),
      ...(input.file ? { fileId: input.file.fileId } : {}),
      previousTurns: input.previous_turns ?? [],
      ...(input.cached_previous_turns ? { cachedPreviousTurns: input.cached_previous_turns } : {}),
      ...input.execution,
    };
    try {
      await invoke("stream_chat", { id, request, onEvent: channel });
    } catch (e) {
      throw toHubError(e);
    }
  }
  async cancel(id: string) {
    try {
      await invoke("cancel_chat", { id });
    } catch {
      /* already finished */
    }
  }
}
