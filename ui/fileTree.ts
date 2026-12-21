export interface FileTreeRow {
  path: string;
  name: string;
  parent: string;
  folder: boolean;
  depth: number;
  childCount: number;
}

interface TreeDir {
  path: string;
  name: string;
  dirs: Map<string, TreeDir>;
  files: { path: string; name: string; parent: string }[];
}

function makeDir(path: string, name: string): TreeDir {
  return { path, name, dirs: new Map(), files: [] };
}

function countTreeFiles(dir: TreeDir): number {
  let total = dir.files.length;
  for (const child of dir.dirs.values()) {
    total += countTreeFiles(child);
  }
  return total;
}

function fuzzyScorePath(path: string, needleLower: string): number {
  const lower = path.toLowerCase();
  const base = lower.slice(lower.lastIndexOf("/") + 1);
  if (base === needleLower) return 1000;
  if (base.startsWith(needleLower)) return 800 - base.length;
  if (base.includes(needleLower)) return 600 - base.indexOf(needleLower);
  if (lower.includes(needleLower)) return 400 - lower.indexOf(needleLower);

  // Subsequence fuzzy match across full relative path.
  let qi = 0;
  let consecutive = 0;
  let score = 0;
  for (let i = 0; i < lower.length && qi < needleLower.length; i++) {
    if (lower[i] === needleLower[qi]) {
      qi++;
      consecutive++;
      const boundary = i === 0 || lower[i - 1] === "/" || lower[i - 1] === "_" || lower[i - 1] === "-";
      score += 10 + consecutive * 3 + (boundary ? 8 : 0);
    } else {
      consecutive = 0;
    }
  }
  return qi === needleLower.length ? score : -1;
}

/**
 * Build a deterministic, directory-first collapsible tree (when `filterQuery` is empty)
 * or a relevance-ranked fuzzy match list (when `filterQuery` is non-empty) from flat
 * workspace relative file paths.
 */
export function buildFileTreeRows(
  paths: readonly string[],
  expanded: ReadonlySet<string>,
  filterQuery = "",
  maxFiltered = 160,
): FileTreeRow[] {
  const cleanPaths = [...new Set(paths.map((p) => p.replace(/^\/+|\/+$/g, "")).filter(Boolean))];
  const needle = filterQuery.trim().toLowerCase();
  if (needle) {
    const scored: { path: string; score: number }[] = [];
    for (const p of cleanPaths) {
      const score = fuzzyScorePath(p, needle);
      if (score >= 0) scored.push({ path: p, score });
    }
    scored.sort((a, b) => b.score - a.score || a.path.localeCompare(b.path));
    return scored.slice(0, maxFiltered).map(({ path }) => {
      const slash = path.lastIndexOf("/");
      return {
        path,
        name: slash === -1 ? path : path.slice(slash + 1),
        parent: slash === -1 ? "" : path.slice(0, slash),
        folder: false,
        depth: 0,
        childCount: 0,
      };
    });
  }

  const root = makeDir("", "");
  for (const fullPath of cleanPaths) {
    const parts = fullPath.split("/").filter(Boolean);
    if (!parts.length) continue;
    let cur = root;
    let prefix = "";
    for (let i = 0; i < parts.length - 1; i++) {
      const seg = parts[i]!;
      prefix = prefix ? `${prefix}/${seg}` : seg;
      let next = cur.dirs.get(seg);
      if (!next) {
        next = makeDir(prefix, seg);
        cur.dirs.set(seg, next);
      }
      cur = next;
    }
    const name = parts[parts.length - 1]!;
    cur.files.push({
      path: fullPath,
      name,
      parent: prefix,
    });
  }

  const rows: FileTreeRow[] = [];
  function walk(dir: TreeDir, depth: number) {
    const subDirs = [...dir.dirs.values()].sort((a, b) => a.name.localeCompare(b.name));
    for (const sub of subDirs) {
      rows.push({
        path: sub.path,
        name: sub.name,
        parent: dir.path,
        folder: true,
        depth,
        childCount: countTreeFiles(sub),
      });
      if (expanded.has(sub.path)) {
        walk(sub, depth + 1);
      }
    }
    const files = [...dir.files].sort((a, b) => a.name.localeCompare(b.name));
    for (const f of files) {
      rows.push({
        path: f.path,
        name: f.name,
        parent: f.parent,
        folder: false,
        depth,
        childCount: 0,
      });
    }
  }
  walk(root, 0);
  return rows;
}

/** Collect every directory path contained in a flat list of relative workspace file paths. */
export function collectAllTreeDirs(paths: readonly string[]): string[] {
  const dirs = new Set<string>();
  for (const raw of paths) {
    const parts = raw.replace(/^\/+|\/+$/g, "").split("/").filter(Boolean);
    let prefix = "";
    for (let i = 0; i < parts.length - 1; i++) {
      prefix = prefix ? `${prefix}/${parts[i]}` : parts[i]!;
      dirs.add(prefix);
    }
  }
  return [...dirs].sort((a, b) => a.localeCompare(b));
}
