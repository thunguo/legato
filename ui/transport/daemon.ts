// Unified zero-polling DaemonTransport for Desktop (UDS via legato-native)
// and Web / Mobile / Remote (authenticated loopback or tunnel WebSocket).

import { Daemon } from "legato-native";
import type {
  PushEvent,
  RpcError,
  RpcMethod,
  RpcMethodMap,
  RpcRequest,
  WireFrame,
} from "../generated/protocol.ts";

export class DaemonRpcError extends Error {
  readonly rpcError: RpcError;

  constructor(rpcError: RpcError) {
    super(`${rpcError.code}: ${rpcError.detail}`);
    this.name = "DaemonRpcError";
    this.rpcError = rpcError;
  }
}

export type PushHandler = (seq: number, event: PushEvent) => void;

export interface DaemonTransport {
  readonly mode: "native" | "websocket";
  call<M extends RpcMethod>(
    method: M,
    params: RpcMethodMap[M]["params"],
  ): Promise<RpcMethodMap[M]["result"]>;
  subscribe(handler: PushHandler, onReconnect?: () => void): () => void;
  pickFolder(): Promise<string | null>;
}

interface NativeEnvelope<T = unknown> {
  ok: boolean;
  data?: T;
  error?: RpcError;
}

function parseNativeEnvelope<T>(raw: string): T {
  const parsed = JSON.parse(raw) as NativeEnvelope<T>;
  if (!parsed.ok) {
    throw new DaemonRpcError(
      parsed.error ?? {
        code: "INTERNAL_ERROR",
        jsonrpc_code: -32603,
        detail: "malformed native bridge response",
      },
    );
  }
  return parsed.data as T;
}

/**
 * Desktop transport powered by `ext/legato-native` (UDS JSON-RPC 2.0 + async push await).
 * Zero timers, zero polling loops.
 */
export class NativeDaemonTransport implements DaemonTransport {
  readonly mode = "native" as const;
  private subscriptionId: string | null = null;
  private previewEnabled = false;
  private boardWaiting = false;

  async call<M extends RpcMethod>(
    method: M,
    params: RpcMethodMap[M]["params"],
  ): Promise<RpcMethodMap[M]["result"]> {
    // Multiple desktop windows share one UDS connection. The native bridge
    // combines the interest of the windows using their existing push subscriptions.
    let payload: unknown = params;
    if (method === "run.board.watch") {
      if (!this.subscriptionId) {
        this.boardWaiting = true;
        return {board:null} as RpcMethodMap[M]["result"];
      }
      payload={...params,subscription_id:this.subscriptionId};
    }
    if (method === "thread.preview.watch") {
      this.previewEnabled = (params as RpcMethodMap["thread.preview.watch"]["params"]).enabled;
      if (!this.subscriptionId) return params as RpcMethodMap[M]["result"];
      payload = { ...params, subscription_id:this.subscriptionId };
    }
    const raw = await Daemon.call(method, JSON.stringify(payload ?? {}));
    return parseNativeEnvelope<RpcMethodMap[M]["result"]>(raw);
  }

  subscribe(handler: PushHandler, onReconnect?: () => void): () => void {
    let active = true;
    let subscriptionId: string | null = null;
    let connectedOnce = false;

    void (async () => {
      let backoffMs = 300;
      while (active) {
        try {
          const subRaw = await Daemon.subscribe();
          const { subscription_id } = parseNativeEnvelope<{ subscription_id: string }>(subRaw);
          this.subscriptionId = subscriptionId = subscription_id;
          if (!connectedOnce && this.previewEnabled) {
            await this.call("thread.preview.watch", { enabled:true });
          }
          backoffMs = 300;
          if (connectedOnce || this.boardWaiting) {
            this.boardWaiting=false;
            try {
              onReconnect?.();
            } catch {
              // Isolate reconnect handler errors.
            }
          }
          connectedOnce = true;

          while (active && subscriptionId) {
            const nextRaw = await Daemon.nextEvent(subscriptionId);
            if (!active) break;
            const payload = parseNativeEnvelope<{
              closed: boolean;
              resync?: boolean;
              seq?: number;
              push?: PushEvent;
            }>(nextRaw);
            if (payload.closed) break;
            if (payload.resync) { onReconnect?.(); continue; }
            if (typeof payload.seq === "number" && payload.push) {
              handler(payload.seq, payload.push);
            }
          }
        } catch {
          // Daemon restarting or hot-upgrading; retry with bounded backoff.
        } finally {
          if (subscriptionId) {
            const old = subscriptionId;
            this.subscriptionId = subscriptionId = null;
            void Daemon.unsubscribe(old).catch(() => {});
          }
        }
        if (!active) break;
        await new Promise((r) => setTimeout(r, backoffMs));
        backoffMs = Math.min(backoffMs * 2, 3000);
      }
    })();

    return () => {
      active = false;
      if (subscriptionId) {
        void Daemon.unsubscribe(subscriptionId);
        this.subscriptionId = subscriptionId = null;
      }
    };
  }

  async pickFolder(): Promise<string | null> {
    const raw = await Daemon.pickFolder();
    const { path } = parseNativeEnvelope<{ path: string | null }>(raw);
    return path;
  }
}

/**
 * Cross-platform WebSocket transport for remote/mobile/browser clients connecting
 * to `legatod --ws-port <port>` with Bearer token auth.
 */
export class WebSocketDaemonTransport implements DaemonTransport {
  readonly mode = "websocket" as const;
  private socket: WebSocket | null = null;
  private nextId = 1;
  private pending = new Map<
    string,
    { resolve: (value: unknown) => void; reject: (err: unknown) => void }
  >();
  private listeners = new Set<PushHandler>();
  private readonly endpointUrl: string;
  private connecting: Promise<WebSocket> | null = null;
  private reconnects = new Set<() => void>();
  private opened = false;
  private backoff = 300;

  constructor(wsUrl: string, token: string) {
    const sep = wsUrl.includes("?") ? "&" : "?";
    this.endpointUrl = `${wsUrl}${sep}token=${encodeURIComponent(token)}`;
  }

  private ensureSocket(): Promise<WebSocket> {
    if (this.socket && this.socket.readyState === WebSocket.OPEN) {
      return Promise.resolve(this.socket);
    }
    if (this.connecting) return this.connecting;
    this.connecting = new Promise<WebSocket>((resolve, reject) => {
      const ws = new WebSocket(this.endpointUrl);
      ws.onopen = () => {
        this.socket = ws;
        this.backoff = 300;
        resolve(ws);
        if (this.opened) for (const onReconnect of this.reconnects) onReconnect();
        this.opened = true;
      };
      ws.onerror = () => {
        reject(
          new DaemonRpcError({
            code: "DAEMON_UNAVAILABLE",
            jsonrpc_code: -32005,
            detail: "WebSocket connection failed",
            retryable: true,
          }),
        );
      };
      ws.onmessage = (event) => {
        try {
          const frame = JSON.parse(String(event.data)) as WireFrame;
          if (frame.frame === "response") {
            const waiter = this.pending.get(frame.response.id);
            if (!waiter) return;
            this.pending.delete(frame.response.id);
            if (frame.response.error) {
              waiter.reject(new DaemonRpcError(frame.response.error));
            } else {
              waiter.resolve(frame.response.result);
            }
          } else if (frame.frame === "push") {
            for (const listener of this.listeners) {
              listener(frame.seq, frame.push);
            }
          }
        } catch {
          // Ignore malformed frames.
        }
      };
      ws.onclose = () => {
        this.socket = null;
        reject(new Error("WebSocket closed"));
        if (this.listeners.size) {
          setTimeout(() => {
            if (this.listeners.size) void this.ensureSocket().catch(() => {});
          },this.backoff);
          this.backoff = Math.min(this.backoff * 2,3000);
        }
        for (const [id, waiter] of this.pending.entries()) {
          this.pending.delete(id);
          waiter.reject(
            new DaemonRpcError({
              code: "DAEMON_UNAVAILABLE",
              jsonrpc_code: -32005,
              detail: "WebSocket closed",
              retryable: true,
            }),
          );
        }
      };
    }).finally(() => { this.connecting = null; });
    return this.connecting;
  }

  async call<M extends RpcMethod>(
    method: M,
    params: RpcMethodMap[M]["params"],
  ): Promise<RpcMethodMap[M]["result"]> {
    const ws = await this.ensureSocket();
    const id = `ws_${this.nextId++}`;
    const req: RpcRequest = {
      jsonrpc: "2.0",
      id,
      method,
      params,
    };
    return new Promise((resolve, reject) => {
      this.pending.set(id, {
        resolve: resolve as (v: unknown) => void,
        reject,
      });
      ws.send(JSON.stringify(req));
    });
  }

  subscribe(handler: PushHandler, onReconnect?: () => void): () => void {
    this.listeners.add(handler);
    if (onReconnect) this.reconnects.add(onReconnect);
    void this.ensureSocket().catch(() => {});
    return () => {
      this.listeners.delete(handler);
      if (onReconnect) this.reconnects.delete(onReconnect);
    };
  }

  async pickFolder(): Promise<string | null> {
    return null;
  }
}

export function createDefaultTransport(): DaemonTransport {
  return new NativeDaemonTransport();
}
