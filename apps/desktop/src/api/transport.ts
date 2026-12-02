import { invoke } from "@tauri-apps/api/core";

export type HttpMethod = "GET" | "POST" | "PUT" | "PATCH" | "DELETE";

export type TransportResult<T> = { data: T; offline: boolean };

/** A transport answers hub requests. The native one goes through Tauri; the demo one is in-memory. */
export interface Transport {
  readonly kind: "native" | "demo";
  request<T>(method: HttpMethod, path: string, body?: unknown): Promise<TransportResult<T>>;
}

export class HubError extends Error {
  constructor(
    public code: string,
    message: string,
    public status?: number,
  ) {
    super(message);
    this.name = "HubError";
  }
}

const STATUS_BY_CODE: Record<string, number> = {
  invalid_request: 400,
  unauthorized: 401,
  forbidden: 403,
  not_found: 404,
  conflict: 409,
  body_too_large: 413,
  internal: 500,
};

/** Normalises whatever the native layer rejects with into a HubError. */
export function toHubError(raw: unknown): HubError {
  if (raw instanceof HubError) return raw;
  let value: unknown = raw;
  if (typeof value === "string") {
    try {
      value = JSON.parse(value);
    } catch {
      return new HubError("transport", value as string);
    }
  }
  if (value && typeof value === "object") {
    const v = value as Record<string, unknown>;
    const inner = (v.error && typeof v.error === "object" ? v.error : v) as Record<string, unknown>;
    const code = typeof inner.code === "string" ? inner.code : "transport";
    const message =
      typeof inner.message === "string" ? inner.message : typeof v.message === "string" ? v.message : String(raw);
    const status = typeof v.status === "number" ? v.status : STATUS_BY_CODE[code];
    return new HubError(code, message, status);
  }
  if (raw instanceof Error) return new HubError("transport", raw.message);
  return new HubError("transport", String(raw));
}

export function isTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export type ConnectionInfo = { url: string | null; status: string };

export const native = {
  async connect(url: string, token: string): Promise<ConnectionInfo> {
    try {
      const info = await invoke<ConnectionInfo | null>("connect_hub", { url, token });
      return info ?? (await native.info());
    } catch (e) {
      throw toHubError(e);
    }
  },
  async disconnect(): Promise<void> {
    try {
      await invoke("disconnect_hub");
    } catch (e) {
      throw toHubError(e);
    }
  },
  async info(): Promise<ConnectionInfo> {
    try {
      const info = await invoke<ConnectionInfo>("connection_info");
      return { url: info?.url ?? null, status: info?.status ?? "disconnected" };
    } catch (e) {
      throw toHubError(e);
    }
  },
};

/** Talks to the hub through the desktop shell: invoke('hub_request') returns {data, offline}. */
export class NativeTransport implements Transport {
  readonly kind = "native" as const;

  constructor(private onError?: (error: HubError) => void) {}

  async request<T>(method: HttpMethod, path: string, body?: unknown): Promise<TransportResult<T>> {
    try {
      const res = await invoke<{ data: T; offline?: boolean }>("hub_request", {
        method,
        path,
        body: body === undefined ? null : body,
      });
      return { data: res?.data as T, offline: !!res?.offline };
    } catch (e) {
      const error = toHubError(e);
      this.onError?.(error);
      throw error;
    }
  }
}
