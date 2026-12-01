import { invoke } from '@tauri-apps/api/core'

export interface SpaceNode {
  name: string
  path: string
  size: number
  direct: number
  children: SpaceNode[]
  other_count: number
  other_size: number
}

export interface DeleteSummary {
  files: number
  dirs: number
  bytes: number
  truncated: boolean
}

// ── Size history ("what grew") ───────────────────────────────────────────

export type SpacePeriod = 'day' | 'week' | 'month'

/** One folder's size then and now. `delta` is `new_size - old_size`. */
export interface SpaceChange {
  path: string
  old_size: number
  new_size: number
  delta: number
}

export interface SpaceChanges {
  period: SpacePeriod
  /** Unix seconds of the snapshot compared against, or null when none is old enough yet. */
  baseline_at: number | null
  /** Unix seconds of the oldest snapshot on record, or null when there are none. */
  first_snapshot_at: number | null
  now: number
  diff: {
    grown: SpaceChange[]
    shrunk: SpaceChange[]
    new: SpaceChange[]
    deleted: SpaceChange[]
  }
}

export const spaceHistory = {
  changes: (period: SpacePeriod) => invoke<SpaceChanges>('space_changes', { period }),
}

export const spaceApi = {
  spaceTree: (root: string | null, refresh: boolean) =>
    invoke<{ tree: SpaceNode; from_index: boolean }>('space_tree', { root, refresh }),
  deleteSummary: (paths: string[]) => invoke<DeleteSummary>('delete_summary', { paths }),
  cancelSpaceScan: () => invoke<void>('cancel_space_scan'),
}
