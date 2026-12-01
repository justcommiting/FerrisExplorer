import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { type TrashOutcome } from './ops'

export interface DupMember {
  path: string
  size: number
  modified_at: number
}

/** Files with identical contents. `wasted` is what keeping one copy would free. */
export interface DupGroup {
  size: number
  wasted: number
  members: DupMember[]
}

export interface DupScan {
  id: number
  groups: DupGroup[]
  reclaimable: number
  files_checked: number
  cancelled: boolean
}

export interface DupProgress {
  id: number
  phase: 'partial' | 'full'
  done: number
  total: number
}

export interface DupDone {
  id: number
  scan: DupScan
  error: string | null
}

export interface DupTrashOutcome {
  removed: TrashOutcome
  skipped: [string, string][]
  scan: DupScan
}

export const duplicatesApi = {
  startDuplicateScan: (scope: 'folder' | 'index', root: string) =>
    invoke<number>('start_duplicate_scan', { scope, root }),
  cancelDuplicateScan: () => invoke<void>('cancel_duplicate_scan'),
  trashDuplicates: (id: number, paths: string[]) => invoke<DupTrashOutcome>('trash_duplicates', { id, paths }),
}

export const duplicatesEvents = {
  onDuplicatesProgress: (cb: (e: DupProgress) => void): Promise<UnlistenFn> =>
    listen<DupProgress>('duplicates-progress', (e) => cb(e.payload)),
  onDuplicatesDone: (cb: (e: DupDone) => void): Promise<UnlistenFn> =>
    listen<DupDone>('duplicates-done', (e) => cb(e.payload)),
}
