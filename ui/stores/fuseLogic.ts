import type { DiffFile, FilePatchPick } from "../generated/protocol.ts";

/** Collect every `hunk_id` across a parsed diff's files. */
export function collectAllHunkIds(files: DiffFile[]): string[] {
  const out: string[] = [];
  for (const file of files) {
    for (const hunk of file.hunks) {
      out.push(hunk.hunk_id);
    }
  }
  return out;
}

/** Toggle one hunk ID inside the selected set for Hunk-level selective apply. */
export function toggleHunkSelection(
  current: string[],
  hunkId: string,
): string[] {
  if (current.includes(hunkId)) {
    return current.filter((id) => id !== hunkId);
  }
  return [...current, hunkId];
}

/** Toggle all hunks belonging to a single file. */
export function toggleFileHunks(
  current: string[],
  file: DiffFile,
): string[] {
  const fileHunkIds = file.hunks.map((h) => h.hunk_id);
  const allSelected = fileHunkIds.every((id) => current.includes(id));
  if (allSelected) {
    return current.filter((id) => !fileHunkIds.includes(id));
  }
  const merged = new Set([...current, ...fileHunkIds]);
  return [...merged];
}

/** Upsert a per-file candidate source pick for `FuseStrategy::MixByFile`. */
export function setFilePatchPick(
  current: FilePatchPick[],
  filePath: string,
  patchId: string,
): FilePatchPick[] {
  const without = current.filter((p) => p.file_path !== filePath);
  return [...without, { file_path: filePath, patch_id: patchId }];
}
