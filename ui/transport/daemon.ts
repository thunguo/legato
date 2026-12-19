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

  async call<M extends RpcMethod>(
    method: M,
    params: RpcMethodMap[M]["params"],
  ): Promise<RpcMethodMap[M]["result"]> {
    const raw = await Daemon.call(method, JSON.stringify(params ?? {}));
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
          subscriptionId = subscription_id;
          backoffMs = 300;
          if (connectedOnce) {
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
              seq?: number;
              push?: PushEvent;
            }>(nextRaw);
            if (payload.closed) break;
            if (typeof payload.seq === "number" && payload.push) {
              handler(payload.seq, payload.push);
            }
          }
        } catch {
          // Daemon restarting or hot-upgrading; retry with bounded backoff.
        } finally {
          if (subscriptionId) {
            const old = subscriptionId;
            subscriptionId = null;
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
        subscriptionId = null;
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

  constructor(wsUrl: string, token: string) {
    const sep = wsUrl.includes("?") ? "&" : "?";
    this.endpointUrl = `${wsUrl}${sep}token=${encodeURIComponent(token)}`;
  }

  private ensureSocket(): Promise<WebSocket> {
    if (this.socket && this.socket.readyState === WebSocket.OPEN) {
      return Promise.resolve(this.socket);
    }
    return new Promise((resolve, reject) => {
      const ws = new WebSocket(this.endpointUrl);
      ws.onopen = () => {
        this.socket = ws;
        resolve(ws);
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
    });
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

  subscribe(handler: PushHandler, _onReconnect?: () => void): () => void {
    this.listeners.add(handler);
    void this.ensureSocket().catch(() => {});
    return () => {
      this.listeners.delete(handler);
    };
  }

  async pickFolder(): Promise<string | null> {
    return null;
  }
}

export function createDefaultTransport(): DaemonTransport {
  return new NativeDaemonTransport();
}
