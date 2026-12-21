import type { MemoryItem, MemoryKind, MemoryScope } from "./generated/protocol.ts";

/**
 * Parse composer quick-remember syntax:
 * - `& <text>` at start of input (requires whitespace after a single `&` so `&&`, `&mut`, `&str`, and URL query params are never intercepted)
 * - `/记住 <text>` or `/remember <text>`
 */
export function parseQuickMemoryInput(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const ampMatch = /^&\s+([\s\S]+)$/.exec(trimmed);
  if (ampMatch) {
    const body = ampMatch[1].trim();
    return body.length > 0 ? body : null;
  }
  const slashMatch = /^\/(?:记住|remember)\s+([\s\S]+)$/i.exec(trimmed);
  if (slashMatch) {
    const body = slashMatch[1].trim();
    return body.length > 0 ? body : null;
  }
  return null;
}

/**
 * Infer default memory kind from natural phrasing (§5.1.1):
 * Imperative / prohibitive / prescriptive directives default to `rule`; factual notes default to `memory`.
 */
export function inferMemoryKind(body: string): MemoryKind {
  const s = body.trim();
  if (
    /^(?:不要|别|勿|禁止|切忌|始终|必须|务必|永远|一律|统一|请|优先|只用|使用|用\s*\S+\s*(?:不要|别|代替|而不用)|always\b|never\b|do not\b|don't\b|must\b|prefer\b|only use\b|avoid\b|keep\b|use\s+\S+\s+instead)/i.test(
      s,
    ) ||
    /(?:不要用|别用|不要修改|不要自动|必须使用|一律使用|never\s+use|do\s+not\s+use|instead\s+of)/i.test(
      s,
    )
  ) {
    return "rule";
  }
  return "memory";
}

const CONFLICT_FAMILIES: RegExp[][] = [
  [/\bpnpm\b/i, /\bnpm\b/i, /\byarn\b/i, /\bbun\b/i],
  [/\b中文\b|chinese/i, /\b英文\b|english/i],
  [/\btabs?\b|制表符/i, /\bspaces?\b|空格缩进/i],
  [/\bpytest\b/i, /\bunittest\b/i],
  [/\bvitest\b/i, /\bjest\b/i],
  [/\bnextest\b/i, /\bcargo test\b/i],
];

/**
 * Detect whether a newly proposed memory conflicts with an existing active rule/memory.
 */
export function findConflictingMemory(
  candidateText: string,
  activeItems: MemoryItem[],
  scope?: MemoryScope,
  workspaceId?: string | null,
): MemoryItem | null {
  const cand = candidateText.trim();
  if (!cand) return null;
  const eligible = activeItems.filter(
    (item) =>
      item.state === "active" &&
      (item.scope === "personal" ||
        !scope ||
        !workspaceId ||
        item.workspace_id === workspaceId),
  );

  for (const family of CONFLICT_FAMILIES) {
    const matchedIdx = family.findIndex((re) => re.test(cand));
    if (matchedIdx === -1) continue;
    for (const item of eligible) {
      const otherIdx = family.findIndex((re) => re.test(item.content_md));
      if (otherIdx !== -1 && otherIdx !== matchedIdx) {
        return item;
      }
    }
  }

  const negPattern =
    /(?:不要|别用|别|禁止|never\s+|don't\s+|do not\s+)([a-zA-Z0-9_./\-\u4e00-\u9fff]{2,24})/i;
  const candNeg = negPattern.exec(cand);
  if (candNeg) {
    const target = candNeg[1].toLowerCase();
    for (const item of eligible) {
      const low = item.content_md.toLowerCase();
      if (low.includes(target) && !negPattern.test(item.content_md)) {
        return item;
      }
    }
  }
  return null;
}

const CORRECTION_PREFIX =
  /(?:不要再用|不要用|不要再|请不要|不要|别再用|别用|别再|别|stop\s+using|never\s+use|don't\s+use|do\s+not\s+use|don't|do\s+not)\s*([a-zA-Z0-9_./\-\u4e00-\u9fff]{2,32})/i;

/**
 * §5.1.4 Correction sedimentation:
 * Detect when the user repeats a similar correction ("不要 X" / "别用 Y") for a 2nd time.
 */
export function detectRepeatedCorrection(
  previousUserPrompts: string[],
  latestPrompt: string,
): string | null {
  const cur = latestPrompt.trim();
  if (cur.length < 4 || cur.length > 200) return null;
  const match = CORRECTION_PREFIX.exec(cur);
  if (!match) return null;
  const subject = match[1].toLowerCase();
  if (subject.length < 2) return null;
  const repeated = previousUserPrompts.some((prev) => {
    const m = CORRECTION_PREFIX.exec(prev.trim());
    return !!m && m[1].toLowerCase() === subject;
  });
  return repeated ? cur : null;
}
