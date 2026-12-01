import type { StateCreator } from 'zustand'
import type { Actions, State } from './state'
import { toast } from 'sonner'
import { api, errorText, type CompareBulk, type CompareBy, type CompareDone, type CompareProgress, type ComparePick, type Comparison, type SyncDone, type SyncOutcome, type SyncProgress, type SyncSummary } from '@/lib/api'
import { basename } from '@/lib/format'

export interface CompareState {
  /** Folder compare: the two folders, how to compare them, and the result. */
  compareOpen: boolean
  compareLeft: string
  compareRight: string
  compareBy: CompareBy
  compareStatus: 'idle' | 'running' | 'done'
  compareId: number | null
  compareProgress: CompareProgress | null
  comparison: Comparison | null
  compareError: string | null
  compareHideIdentical: boolean
  /** The action chosen for each row, by relative path. A row without one is left alone. */
  comparePicks: Record<string, ComparePick>
  /** A reviewed sync, waiting for the user to confirm it. */
  comparePlan: SyncSummary | null
  /** The two folders' names, for the undo entry of the running sync. */
  syncLabel: string
  syncStatus: 'idle' | 'running' | 'done'
  syncId: number | null
  syncProgress: SyncProgress | null
  syncOutcome: SyncOutcome | null
  syncError: string | null
}

export interface CompareActions {
  /** Open the compare dialog on the primary folder and the split pane's folder (if any). */
  openCompare(): void
  closeCompare(): void
  startCompare(): Promise<void>
  cancelCompare(): void
  onCompareProgress(p: CompareProgress): void
  onCompareDone(d: CompareDone): void
  setComparePick(rel: string, pick: ComparePick | null): void
  applyCompareBulk(bulk: CompareBulk): Promise<void>
  /** Plan the sync from the picks. Nothing changes on disk until it is run. */
  reviewCompareSync(): Promise<void>
  runCompareSync(): Promise<void>
  cancelCompareSync(): void
  onSyncProgress(p: SyncProgress): void
  onSyncDone(d: SyncDone): void
}

export const createCompareSlice: StateCreator<State & Actions, [], [], CompareState & CompareActions> = (set, get) => ({
  compareOpen: false,
  compareLeft: '',
  compareRight: '',
  compareBy: 'metadata',
  compareStatus: 'idle',
  compareId: null,
  compareProgress: null,
  comparison: null,
  compareError: null,
  compareHideIdentical: true,
  comparePicks: {},
  comparePlan: null,
  syncLabel: '',
  syncStatus: 'idle',
  syncId: null,
  syncProgress: null,
  syncOutcome: null,
  syncError: null,

  openCompare() {
    // A sync still running keeps its dialog state; only its result is shown on reopen.
    if (get().syncStatus === 'running') {
      set({ compareOpen: true })
      return
    }
    const { tabs, activeTabId, splitTabId } = get()
    const primary = tabs.find((t) => t.id === activeTabId) ?? tabs[0]
    const other = splitTabId !== null ? tabs.find((t) => t.id === splitTabId) : undefined
    set({
      compareOpen: true,
      compareLeft: primary.dir,
      compareRight: other?.dir ?? '',
      compareStatus: 'idle',
      compareId: null,
      compareProgress: null,
      comparison: null,
      compareError: null,
      comparePicks: {},
      comparePlan: null,
      syncStatus: 'idle',
      syncId: null,
      syncProgress: null,
      syncOutcome: null,
      syncError: null,
    })
  },

  closeCompare() {
    void api.cancelCompare()
    // Closing stops a running sync between files. Its result still reaches undo.
    if (get().syncStatus === 'running') void api.cancelSync()
    set({
      compareOpen: false,
      compareStatus: 'idle',
      compareId: null,
      compareProgress: null,
      comparison: null,
      compareError: null,
      comparePicks: {},
      comparePlan: null,
      syncStatus: 'idle',
      syncId: null,
      syncProgress: null,
      syncOutcome: null,
      syncError: null,
    })
  },

  async startCompare() {
    const { compareLeft, compareRight, compareBy } = get()
    set({
      compareStatus: 'running',
      compareId: null,
      compareProgress: null,
      comparison: null,
      compareError: null,
      comparePicks: {},
      comparePlan: null,
    })
    try {
      const id = await api.startCompare(compareLeft, compareRight, compareBy)
      // The result may already have arrived; only record the id if this comparison is still the one running.
      if (get().compareStatus === 'running') set({ compareId: id })
    } catch (e) {
      set({ compareStatus: 'idle', compareError: errorText(e) })
    }
  },

  cancelCompare() {
    void api.cancelCompare()
    set({ compareStatus: 'idle', compareProgress: null })
  },

  onCompareProgress(p) {
    const { compareStatus, compareId } = get()
    if (compareStatus !== 'running' || (compareId !== null && p.id !== compareId)) return
    set({ compareProgress: p })
  },

  onCompareDone(d) {
    const { compareStatus, compareId } = get()
    if (compareStatus !== 'running' || (compareId !== null && d.id !== compareId)) return
    if (d.error) {
      set({ compareStatus: 'idle', compareError: d.error, compareProgress: null })
    } else if (!d.comparison) {
      // Cancelled.
      set({ compareStatus: 'idle', compareProgress: null })
    } else {
      set({
        compareStatus: 'done',
        comparison: d.comparison,
        compareId: d.id,
        compareProgress: null,
        comparePicks: {},
        comparePlan: null,
      })
    }
  },

  setComparePick(rel, pick) {
    const picks = { ...get().comparePicks }
    if (pick) picks[rel] = pick
    else delete picks[rel]
    set({ comparePicks: picks, comparePlan: null })
  },

  async applyCompareBulk(bulk) {
    const c = get().comparison
    if (!c) return
    try {
      const list = await api.compareBulk(c.id, bulk)
      set({ comparePicks: Object.fromEntries(list), comparePlan: null })
    } catch (e) {
      toast.error('Could not apply that', { description: errorText(e) })
    }
  },

  async reviewCompareSync() {
    const c = get().comparison
    const picks = Object.entries(get().comparePicks)
    if (!c || picks.length === 0) return
    try {
      set({ comparePlan: await api.planSync(c.id, picks) })
    } catch (e) {
      toast.error('Could not plan the sync', { description: errorText(e) })
    }
  },

  async runCompareSync() {
    const { comparePlan, comparison } = get()
    if (!comparePlan || !comparison) return
    const label = `${basename(comparison.left)} and ${basename(comparison.right)}`
    set({
      syncStatus: 'running',
      syncLabel: label,
      syncId: null,
      syncProgress: null,
      syncOutcome: null,
      syncError: null,
      comparePlan: null,
      comparePicks: {},
    })
    try {
      const id = await api.runSync(comparePlan.id)
      if (get().syncStatus === 'running') set({ syncId: id })
    } catch (e) {
      set({ syncStatus: 'idle', syncError: errorText(e) })
    }
  },

  cancelCompareSync() {
    void api.cancelSync()
  },

  onSyncProgress(p) {
    const { syncStatus, syncId } = get()
    if (syncStatus !== 'running' || (syncId !== null && p.id !== syncId)) return
    set({ syncProgress: p })
  },

  onSyncDone(d) {
    // Checked first: a late or foreign done event must not record undo or toast twice.
    // A null syncId means runSync has not returned yet; that run is the only one that can be running here.
    const { syncStatus, syncId } = get()
    if (syncStatus !== 'running' || (syncId !== null && d.id !== syncId)) return
    const o = d.outcome
    if (o) {
      // Recorded whether or not the dialog is still open: the files did change.
      if (o.created.length || o.trashed.length) {
        get().pushUndo({
          label: `sync ${get().syncLabel}`,
          change: { kind: 'sync', created: o.created, written: o.written, trashed: o.trashed, setAside: o.set_aside },
        })
      }
      const parts = `${o.copied} copied, ${o.overwritten} overwritten, ${o.removed} removed`
      if (o.failures.length) {
        toast.error(`Sync finished with ${o.failures.length} failed`, {
          description: o.failures.map(([p, why]) => `${basename(p)}: ${why}`).join('\n'),
        })
      } else if (o.created.length || o.trashed.length) {
        toast(`Sync ${o.cancelled ? 'stopped' : 'finished'}: ${parts}`, {
          action: { label: 'Undo', onClick: () => void get().undo() },
        })
      }
      for (const t of get().tabs) void get().refresh(t.id)
    } else if (d.error) {
      toast.error('Sync failed', { description: d.error })
    }
    set({ syncStatus: 'done', syncId: d.id, syncProgress: null, syncOutcome: o, syncError: d.error })
  },
})
