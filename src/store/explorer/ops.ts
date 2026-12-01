import type { StateCreator } from 'zustand'
import type { Actions, State } from './state'
import { toast } from 'sonner'
import { api, type OpProgress, type RenameOutcome } from '@/lib/api'
import { basename } from '@/lib/format'
import { reportError, refuseInArchive, describeItems } from './helpers'
import type { Prompt } from './model'

export interface OpsState {
  ops: Record<number, OpProgress>
  /** What each operation is doing, in words, keyed by op id. */
  opsMeta: Record<number, { title: string; started: number }>
  opsPanelOpen: boolean
  prompt: Prompt | null
  confirmDelete: string[] | null
  /** The files a Discard Changes confirmation is open for. */
  confirmDiscard: string[] | null
  /** The items the bulk rename dialog is open for. */
  bulkRename: string[] | null
}

export interface OpsActions {
  clearFinishedOps(): void
  trashPaths(paths: string[]): Promise<void>
  deletePermanently(paths: string[]): Promise<void>
  submitPrompt(value: string): Promise<void>
  /** Rename `[item, newName]` pairs as one batch and record it as one undo entry. Resolves true when all were renamed. */
  renameBatch(renames: [string, string][]): Promise<boolean>
  /** Record an operation's outcomes as one undoable change. */
  recordOp(p: OpProgress): void
  /** Take ownership of an operation that started in this window. */
  claimOp(id: number): void
  onOpProgress(p: OpProgress): void
}

export const createOpsSlice: StateCreator<State & Actions, [], [], OpsState & OpsActions> = (set, get) => ({
  ops: {},
  opsMeta: {},
  opsPanelOpen: false,
  prompt: null,
  confirmDelete: null,
  confirmDiscard: null,
  bulkRename: null,

  clearFinishedOps() {
    set((s) => {
      const ops: typeof s.ops = {}
      for (const [id, op] of Object.entries(s.ops)) if (!op.done) ops[Number(id)] = op
      return { ops }
    })
  },

  async trashPaths(paths) {
    if (paths.length === 0) return
    const t = get().activeTab()
    if (refuseInArchive(t, 'Deleting')) return
    try {
      const out = await api.trashPaths(paths)
      if (out.failures.length) {
        toast.error(`Could not move ${out.failures.length} item${out.failures.length === 1 ? '' : 's'} to the Trash`, {
          description: out.failures.map(([p, err]) => `${basename(p)}: ${err}`).join('\n'),
        })
      }
      if (out.done.length) {
        const what = describeItems(out.done)
        get().pushUndo({ label: `move ${what} to the Trash`, change: { kind: 'trash', paths: out.done } })
        toast(`Moved ${what} to the Trash`, { action: { label: 'Undo', onClick: () => void get().undo() } })
      }
    } catch (e) {
      reportError('Move to Trash failed', e)
    }
    get().updateTab(t.id, { selected: [], anchor: null })
    await get().refresh(t.id)
    if (t.activeQuery) void get().runSearch(t.activeQuery)
  },

  recordOp(p) {
    if (p.outcomes.length === 0) return
    const sources = p.outcomes.map(([src]) => src)
    if (p.kind === 'move') {
      get().pushUndo({ label: `move ${describeItems(sources)}`, change: { kind: 'move', pairs: p.outcomes } })
    } else {
      const verb = p.kind === 'duplicate' ? 'duplicate' : p.kind === 'extract' ? 'extract' : 'copy'
      get().pushUndo({
        label: `${verb} ${describeItems(sources)}`,
        change: { kind: 'copy', created: p.outcomes.map(([, dest]) => dest) },
      })
    }
  },

  claimOp(id) {
    const early = get().doneEarly[id]
    if (!early) return
    set((s) => {
      const doneEarly = { ...s.doneEarly }
      delete doneEarly[id]
      return { doneEarly }
    })
    get().recordOp(early)
  },

  async deletePermanently(paths) {
    if (refuseInArchive(get().activeTab(), 'Deleting')) return
    try {
      const failures = await api.deletePermanently(paths)
      if (failures.length) {
        toast.error(`Could not delete ${failures.length} item${failures.length === 1 ? '' : 's'}`, {
          description: failures.map(([p, err]) => `${basename(p)}: ${err}`).join('\n'),
        })
      }
    } catch (e) {
      reportError('Delete failed', e)
    }
    const t = get().activeTab()
    get().updateTab(t.id, { selected: [], anchor: null })
    await get().refresh(t.id)
    if (t.activeQuery) void get().runSearch(t.activeQuery)
  },

  async renameBatch(renames) {
    const t = get().activeTab()
    if (refuseInArchive(t, 'Renaming')) return false
    let out: RenameOutcome
    try {
      out = await api.renameBatch(renames)
    } catch (e) {
      reportError('Rename failed', e)
      return false
    }
    const done = out.done
    if (done.length) {
      const label = done.length === 1 ? `rename to “${basename(done[0][1])}”` : `rename ${done.length} items`
      get().pushUndo({ label, change: { kind: 'batchRename', pairs: done } })
    }
    await get().refresh(t.id)
    if (done.length) get().setSelection(done.map(([, to]) => to), done[0][1], done[0][1])
    if (out.failure) {
      const [at, why] = out.failure
      const stuck = out.stranded.map(([now, was]) => `${basename(was)} is now at ${basename(now)}`)
      toast.error(stuck.length ? 'Rename stopped and could not be fully rolled back' : 'Rename stopped. Nothing was renamed', {
        description: [`${basename(at)}: ${why}`, ...stuck].join('\n'),
      })
      return false
    }
    return true
  },

  async submitPrompt(value) {
    const prompt = get().prompt
    set({ prompt: null })
    if (!prompt) return
    const t = get().activeTab()
    try {
      switch (prompt.kind) {
        case 'rename': {
          if (refuseInArchive(t, 'Renaming')) return
          if (!value.trim() || value === basename(prompt.path)) return
          const dest = await api.renamePath(prompt.path, value)
          get().pushUndo({ label: `rename to “${basename(dest)}”`, change: { kind: 'rename', from: prompt.path, to: dest } })
          await get().refresh(t.id)
          get().setSelection([dest], dest, dest)
          break
        }
        case 'newFolder': {
          if (refuseInArchive(t, 'Creating a folder')) return
          if (!value.trim()) return
          const dest = await api.createFolder(t.dir, value)
          get().pushUndo({ label: `create “${basename(dest)}”`, change: { kind: 'createFolder', path: dest } })
          await get().refresh(t.id)
          get().setSelection([dest], dest, dest)
          break
        }
        case 'moveTo': {
          const dest = await api.resolveLocation(value)
          await get().startTransfer(t.selected, dest, true)
          break
        }
        case 'extractTo': {
          const dest = await api.resolveLocation(value)
          await get().extractArchive(prompt.archive, dest)
          break
        }
        case 'saveSearch': {
          const query = t.activeQuery ?? t.query
          get().saveSearch(value.trim() || query, query)
          break
        }
        case 'saveSmart': {
          get().saveSmartFolder(value.trim() || prompt.query, prompt.query)
          break
        }
        case 'renameSmart': {
          get().renameSmartFolder(prompt.name, value.trim())
          break
        }
        case 'editSmartQuery': {
          get().editSmartQuery(prompt.name, value.trim())
          break
        }
      }
    } catch (e) {
      reportError(
        {
          rename: 'Rename failed',
          newFolder: 'New folder failed',
          moveTo: 'Move failed',
          extractTo: 'Extract failed',
          saveSearch: 'Save failed',
          saveSmart: 'Save failed',
          renameSmart: 'Rename failed',
          editSmartQuery: 'Edit failed',
        }[prompt.kind],
        e,
      )
    }
  },

  onOpProgress(p) {
    set((s) => ({ ops: { ...s.ops, [p.id]: p } }))
    if (!p.done) return
    // Every window hears every operation; only the one that started it reports.
    const mine = p.id in get().opsMeta
    for (const t of get().tabs) void get().refresh(t.id)
    if (!mine) {
      // This window may be hearing a finish that its own start call has not
      // returned for yet. Keep it briefly so `claimOp` can still find it.
      if (p.outcomes.length) {
        set((s) => ({ doneEarly: { ...s.doneEarly, [p.id]: p } }))
        setTimeout(() => {
          set((s) => {
            const doneEarly = { ...s.doneEarly }
            delete doneEarly[p.id]
            return { doneEarly }
          })
        }, 10_000)
      }
      return
    }
    get().recordOp(p)
    const title = get().opsMeta[p.id]?.title
    if (p.error === 'cancelled') {
      toast(title ? `Cancelled: ${title}` : 'Cancelled')
    } else if (p.error) {
      toast.error(p.message, { description: p.error })
    } else {
      toast.success(p.message, title ? { description: title } : undefined)
    }
  },
})
