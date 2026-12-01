import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { type CreatedItem, type SetAside } from './ops'

export type CompareBy = 'metadata' | 'contents'

export type CompareStatus =
  | 'only_left'
  | 'only_right'
  | 'identical'
  | 'newer_left'
  | 'newer_right'
  | 'same_time_size_differs'
  | 'content_differs'
  | 'type_conflict'

/** What a row action does: copy across, or remove on one side. */
export type ComparePick = 'copy_right' | 'copy_left' | 'delete_right' | 'delete_left'

export type CompareBulk = 'mirror_left_right' | 'mirror_right_left' | 'update_right' | 'update_left'

export interface CompareStat {
  kind: 'file' | 'dir'
  size: number
  modified_at: number
}

export interface CompareEntry {
  rel: string
  status: CompareStatus
  left: CompareStat | null
  right: CompareStat | null
}

export interface CompareSkip {
  rel: string
  side: 'left' | 'right'
  reason: string
}

export interface Comparison {
  id: number
  left: string
  right: string
  by: CompareBy
  entries: CompareEntry[]
  skipped: CompareSkip[]
}

export interface CompareProgress {
  id: number
  phase: 'scan' | 'hash'
  done: number
  total: number
}

export interface CompareDone {
  id: number
  comparison: Comparison | null
  error: string | null
}

export interface SyncSummary {
  id: number
  copies: number
  overwrites: number
  deletions: number
  bytes_written: number
  bytes_trashed: number
  skipped: [string, string][]
}

export interface SyncProgress {
  id: number
  done: number
  total: number
}

export interface SyncOutcome {
  id: number
  copied: number
  overwritten: number
  removed: number
  /** Items this run wrote, deepest first. */
  created: string[]
  /** The same items as they were left, for undo to check before trashing them. */
  written: CreatedItem[]
  /** Removed items now in the Trash. */
  trashed: string[]
  /** Old versions overwritten, each in the Trash under its aside name. */
  set_aside: SetAside[]
  failures: [string, string][]
  skipped: [string, string][]
  not_run: number
  cancelled: boolean
}

export interface SyncDone {
  id: number
  outcome: SyncOutcome | null
  error: string | null
}

export const compareApi = {
  startCompare: (left: string, right: string, by: CompareBy) => invoke<number>('start_compare', { left, right, by }),
  cancelCompare: () => invoke<void>('cancel_compare'),
  compareBulk: (id: number, bulk: CompareBulk) => invoke<[string, ComparePick][]>('compare_bulk', { id, bulk }),
  planSync: (id: number, picks: [string, ComparePick][]) => invoke<SyncSummary>('plan_sync', { id, picks }),
  runSync: (planId: number) => invoke<number>('run_sync', { planId }),
  cancelSync: () => invoke<void>('cancel_sync'),
}

export const compareEvents = {
  onCompareProgress: (cb: (e: CompareProgress) => void): Promise<UnlistenFn> =>
    listen<CompareProgress>('compare-progress', (e) => cb(e.payload)),
  onCompareDone: (cb: (e: CompareDone) => void): Promise<UnlistenFn> =>
    listen<CompareDone>('compare-done', (e) => cb(e.payload)),
  onSyncProgress: (cb: (e: SyncProgress) => void): Promise<UnlistenFn> =>
    listen<SyncProgress>('sync-progress', (e) => cb(e.payload)),
  onSyncDone: (cb: (e: SyncDone) => void): Promise<UnlistenFn> =>
    listen<SyncDone>('sync-done', (e) => cb(e.payload)),
}
