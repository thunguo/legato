import type { PushEvent } from "../generated/protocol.ts";

/**
 * 32ms micro-batcher for high-frequency streaming PushEvents (`run_delta` &
 * `terminal_output`).
 *
 * Coalesces adjacent text deltas for the same `node_id` / `block_id` into one
 * frame while flushing structural state transitions (`run_updated`, `approval_changed`,
 * `patch_updated`, etc.) immediately in order — keeping UI rendering well inside
 * the <16ms frame budget even at thousands of chunks/sec.
 */
export class PushEventBatcher {
  private queue: PushEvent[] = [];
  private timer: ReturnType<typeof setTimeout> | null = null;
  private readonly windowMs: number;
  private readonly onFlush: (batch: PushEvent[]) => void;

  constructor(onFlush: (batch: PushEvent[]) => void, windowMs = 32) {
    this.onFlush = onFlush;
    this.windowMs = windowMs;
  }

  enqueue(event: PushEvent): void {
    const isDelta =
      (event.event === "run_delta" && !event.data.done) ||
      (event.event === "terminal_output" && !event.data.done);

    if (isDelta) {
      this.coalesceIntoQueue(event);
      if (this.timer === null) {
        this.timer = setTimeout(() => {
          this.flush();
        }, this.windowMs);
      }
      return;
    }

    // Structural state updates flush any pending deltas immediately in exact order.
    this.queue.push(event);
    this.flush();
  }

  flush(): void {
    if (this.timer !== null) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    if (this.queue.length === 0) return;
    const batch = this.queue;
    this.queue = [];
    this.onFlush(batch);
  }

  dispose(): void {
    if (this.timer !== null) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    this.queue = [];
  }

  private coalesceIntoQueue(event: PushEvent): void {
    const last = this.queue[this.queue.length - 1];
    if (
      last &&
      event.event === "run_delta" &&
      last.event === "run_delta" &&
      last.data.node_id === event.data.node_id &&
      !last.data.done
    ) {
      this.queue[this.queue.length - 1] = {
        event: "run_delta",
        data: {
          ...last.data,
          chunk: last.data.chunk + event.data.chunk,
        },
      };
      return;
    }
    if (
      last &&
      event.event === "terminal_output" &&
      last.event === "terminal_output" &&
      last.data.block_id === event.data.block_id &&
      !last.data.done
    ) {
      this.queue[this.queue.length - 1] = {
        event: "terminal_output",
        data: {
          ...last.data,
          chunk: last.data.chunk + event.data.chunk,
        },
      };
      return;
    }
    this.queue.push(event);
  }
}
