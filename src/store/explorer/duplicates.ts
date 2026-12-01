import type { StateCreator } from 'zustand'
import type { Actions, State } from './state'
import { toast } from 'sonner'
import { api, errorText, type DupDone, type DupProgress, type DupScan } from '@/lib/api'
import { allowedSelection, fullySelectedSets } from '@/lib/duplicates'
import { basename } from '@/lib/format'
import { reportError, describeItems } from './helpers'

export interface DuplicatesState {
  duplicateFinderOpen: boolean
  /** What the duplicate finder searched, and the folder it started from. */
  dupScope: 'folder' | 'index'
  dupRoot: string
  dupStatus: 'idle' | 'scanning' | 'done'
  /** Id of the running scan, once the backend has returned it. */
  dupScanId: number | null
  dupProgress: DupProgress | null
  dupScan: DupScan | null
  dupError: string | null
  /** Copies picked for the Trash. Never every copy of a set. */
  dupSelected: Set<string>
}

export interface DuplicatesActions {
  openDuplicateFinder(): void
  closeDuplicateFinder(): void
  startDuplicateScan(scope: 'folder' | 'index'): Promise<void>
  cancelDuplicateScan(): void
  onDuplicatesProgress(p: DupProgress): void
  onDuplicatesDone(d: DupDone): void
  /** Replace the Trash selection. Refused, and not applied, if it would leave a set with no copy. */
  setDupSelection(next: Set<string>): boolean
  trashDuplicates(): Promise<void>
}

export const createDuplicatesSlice: StateCreator<State & Actions, [], [], DuplicatesState & DuplicatesActions> = (set, get) => ({
  duplicateFinderOpen: false,
  dupScope: 'folder',
  dupRoot: '',
  dupStatus: 'idle',
  dupScanId: null,
  dupProgress: null,
  dupScan: null,
  dupError: null,
  dupSelected: new Set(),

  openDuplicateFinder() {
    set({ duplicateFinderOpen: true })
  },

  closeDuplicateFinder() {
    void api.cancelDuplicateScan()
    set({
      duplicateFinderOpen: false,
      dupStatus: 'idle',
      dupScanId: null,
      dupProgress: null,
      dupScan: null,
      dupError: null,
      dupSelected: new Set(),
    })
  },

  async startDuplicateScan(scope) {
    const root = get().activeTab().dir
    set({
      dupScope: scope,
      dupRoot: root,
      dupStatus: 'scanning',
      dupScanId: null,
      dupProgress: null,
      dupScan: null,
      dupError: null,
      dupSelected: new Set(),
    })
    try {
      const id = await api.startDuplicateScan(scope, root)
      // The result may already have arrived; only record the id if this scan is still the one running.
      if (get().dupStatus === 'scanning') set({ dupScanId: id })
    } catch (e) {
      set({ dupStatus: 'idle', dupError: errorText(e) })
    }
  },

  cancelDuplicateScan() {
    void api.cancelDuplicateScan()
    set({ dupStatus: 'idle', dupProgress: null })
  },

  onDuplicatesProgress(p) {
    const { dupStatus, dupScanId } = get()
    if (dupStatus !== 'scanning' || (dupScanId !== null && p.id !== dupScanId)) return
    set({ dupProgress: p })
  },

  onDuplicatesDone(d) {
    const { dupStatus, dupScanId } = get()
    if (dupStatus !== 'scanning' || (dupScanId !== null && d.id !== dupScanId)) return
    if (d.error) {
      set({ dupStatus: 'idle', dupError: d.error, dupProgress: null })
    } else if (d.scan.cancelled) {
      set({ dupStatus: 'idle', dupProgress: null })
    } else {
      set({ dupStatus: 'done', dupScan: d.scan, dupScanId: d.id, dupProgress: null, dupSelected: new Set() })
    }
  },

  setDupSelection(next) {
    const scan = get().dupScan
    if (!scan) return false
    if (!allowedSelection(scan, next)) {
      const sets = fullySelectedSets(scan, next)
      const name = sets[0]?.members[0]?.path.split(/[\\/]/).pop() ?? 'a set'
      toast.error(`Keep one copy in every set`, {
        description: `That would remove every copy of ${name}${sets.length > 1 ? ` and ${sets.length - 1} more` : ''}.`,
      })
      return false
    }
    set({ dupSelected: next })
    return true
  },

  async trashDuplicates() {
    const { dupScan, dupSelected } = get()
    if (!dupScan || dupSelected.size === 0) return
    const t = get().activeTab()
    try {
      const out = await api.trashDuplicates(dupScan.id, [...dupSelected])
      if (out.skipped.length) {
        toast.warning(`Left ${out.skipped.length} alone`, {
          description: out.skipped.map(([p, why]) => `${basename(p)}: ${why}`).join('\n'),
        })
      }
      if (out.removed.failures.length) {
        toast.error(`Could not move ${out.removed.failures.length} item${out.removed.failures.length === 1 ? '' : 's'} to the Trash`, {
          description: out.removed.failures.map(([p, err]) => `${basename(p)}: ${err}`).join('\n'),
        })
      }
      if (out.removed.done.length) {
        const what = describeItems(out.removed.done)
        get().pushUndo({ label: `move ${what} to the Trash`, change: { kind: 'trash', paths: out.removed.done } })
        toast(`Moved ${what} to the Trash`, { action: { label: 'Undo', onClick: () => void get().undo() } })
      }
      const remaining = new Set(out.scan.groups.flatMap((g) => g.members.map((m) => m.path)))
      set({
        dupScan: out.scan,
        dupSelected: new Set([...dupSelected].filter((p) => remaining.has(p))),
      })
    } catch (e) {
      reportError('Move to Trash failed', e)
    }
    await get().refresh(t.id)
  },
})
