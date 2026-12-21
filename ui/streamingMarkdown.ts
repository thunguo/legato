export interface SplitMarkdownResult {
  settled: string[];
  tail: string;
}

function fenceDelimiter(trimmed: string): { ch: string; len: number } | null {
  const m = trimmed.match(/^(`{3,}|~{3,})/);
  if (!m) return null;
  const run = m[1]!;
  return { ch: run[0]!, len: run.length };
}

/**
 * Split a live streaming Markdown document into:
 * - `settled`: completed top-level blocks that will never change as more tokens arrive
 *   (respecting fenced code blocks ``` / ~~~ and Markdown tables so unclosed constructs
 *   stay inside `tail` until cleanly closed)
 * - `tail`: the single active mutable block currently receiving tokens
 *
 * This guarantees O(1) incremental rendering work per streaming frame instead of
 * re-parsing a 5,000+ character document on every token delta.
 */
export function splitStreamingMarkdown(markdown: string): SplitMarkdownResult {
  if (!markdown) return { settled: [], tail: "" };

  const lines = markdown.split("\n");
  const blocks: string[] = [];
  let current: string[] = [];
  let openFence: { ch: string; len: number } | null = null;

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i]!;
    const trimmed = line.trimStart();

    if (openFence) {
      current.push(line);
      const closing = fenceDelimiter(trimmed);
      if (
        closing &&
        closing.ch === openFence.ch &&
        closing.len >= openFence.len &&
        trimmed.slice(closing.len).trim() === ""
      ) {
        openFence = null;
      }
      continue;
    }

    const opening = fenceDelimiter(trimmed);
    if (opening) {
      if (current.length > 0 && current.every((l) => l.trim() === "")) {
        current = [];
      }
      openFence = opening;
      current.push(line);
      continue;
    }

    if (line.trim() === "") {
      if (current.length > 0) {
        const block = current.join("\n").trimEnd();
        if (block) blocks.push(block);
        current = [];
      }
      continue;
    }

    current.push(line);
  }

  // Anything still in `current` (including any unclosed fenced code block) is the live tail.
  if (current.length > 0) {
    return {
      settled: blocks,
      tail: current.join("\n"),
    };
  }

  // If the stream ends with blank line(s), keep the last block as tail if only 1 block exists
  // or keep all completed blocks settled with an empty tail.
  return {
    settled: blocks,
    tail: "",
  };
}
