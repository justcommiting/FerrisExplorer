import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'

export interface OpProgress {
  id: number
  kind: 'copy' | 'move' | 'delete' | 'duplicate' | 'compress' | 'extract'
  message: string
  bytes_done: number
  bytes_total: number
  files_done: number
  files_total: number
  error: string | null
  done: boolean
  bytes_per_sec: number
  skipped: number
  conflict: Conflict | null
  /** [source, result] for each item that finished; set on the final message. */
  outcomes: [string, string][]
}

export interface Conflict {
  src: string
  dest: string
  src_is_dir: boolean
  src_size: number
  src_modified: number
  dest_size: number
  dest_modified: number
  remaining: number
}

export type Resolution = 'keep_both' | 'skip' | 'cancel'

export interface TrashOutcome {
  done: string[]
  failures: [string, string][]
}

/** An item a sync wrote, as it was left. Undo trashes it only while it still matches. */
export interface CreatedItem {
  path: string
  dir: boolean
  size: number
  /** Full precision, as a string: a JSON number cannot hold it exactly. */
  mtime_ns: string
}

/** An old version a sync moved aside to overwrite `path`. Undo puts it back from `aside`. */
export interface SetAside {
  path: string
  aside: string
}

/** What undoing a sync's written items came to. */
export interface WrittenUndo {
  /** Written items trashed. */
  done: string[]
  /** Old versions put back at their real paths. */
  restored: string[]
  failures: [string, string][]
  /** Items left in place, with why. They changed since the sync wrote them. */
  skipped: [string, string][]
}

/** A batch that stopped at its first failure: what went through, and the item that stopped it. */
export interface MoveOutcome {
  done: [string, string][]
  failure: [string, string] | null
}

/** A rename batch: what was renamed, what stopped it, and what a rollback could not put back. */
export interface RenameOutcome {
  done: [string, string][]
  failure: [string, string] | null
  /** Where each stranded item is now, and where it started. */
  stranded: [string, string][]
}

export interface RestoreOutcome {
  done: string[]
  failure: [string, string] | null
}

/** Where a drop from another app lands and which of its items get copied. */
export interface DropPlan {
  dest: string
  sources: string[]
}

export const opsApi = {
  renamePath: (path: string, newName: string) => invoke<string>('rename_path', { path, newName }),
  renameBatch: (renames: [string, string][]) => invoke<RenameOutcome>('rename_batch', { renames }),
  createFolder: (dir: string, name: string) => invoke<string>('create_folder', { dir, name }),
  dirIsEmpty: (path: string) => invoke<boolean>('dir_is_empty', { path }),
  trashPaths: (paths: string[]) => invoke<TrashOutcome>('trash_paths', { paths }),
  restoreFromTrash: (paths: string[]) => invoke<RestoreOutcome>('restore_from_trash', { paths }),
  trashUnchangedCreated: (items: CreatedItem[], setAside: SetAside[]) =>
    invoke<WrittenUndo>('trash_unchanged_created', { items, setAside }),
  deletePermanently: (paths: string[]) => invoke<[string, string][]>('delete_permanently', { paths }),
  moveExact: (pairs: [string, string][]) => invoke<MoveOutcome>('move_exact', { pairs }),
  transferPaths: (sources: string[], destDir: string, cut: boolean) =>
    invoke<number>('transfer_paths', { sources, destDir, cut }),
  resolveDrop: (sources: string[], hovered: string | null, paneDir: string) =>
    invoke<DropPlan>('resolve_drop', { sources, hovered, paneDir }),
  startDrag: (paths: string[]) => invoke<void>('start_drag', { paths }),
  cancelOp: (id: number) => invoke<void>('cancel_op', { id }),
  resolveConflict: (id: number, resolution: Resolution, applyToAll: boolean) =>
    invoke<void>('resolve_conflict', { id, resolution, applyToAll }),
  duplicatePaths: (sources: string[]) => invoke<number>('duplicate_paths', { sources }),
  compressPath: (path: string) => invoke<number>('compress_path', { path }),
}

export const opsEvents = {
  onOpProgress: (cb: (e: OpProgress) => void): Promise<UnlistenFn> =>
    listen<OpProgress>('op-progress', (e) => cb(e.payload)),
}
