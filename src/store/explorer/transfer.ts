import type { StateCreator } from 'zustand'
import type { Actions, State } from './state'
import { toast } from 'sonner'
import { api } from '@/lib/api'
import { basename } from '@/lib/format'
import { reportError, refuseInArchive, describeItems } from './helpers'

export interface TransferState {
  clipboard: { cut: boolean; paths: string[] } | null
}

export interface TransferActions {
  transferToOtherPane(cut: boolean): Promise<void>
  startTransfer(paths: string[], dest: string, cut: boolean): Promise<void>

  copySelection(cut: boolean): void
  paste(): Promise<void>
  duplicateSelection(): Promise<void>
  compressSelection(): Promise<void>
  /** Extract a whole archive into `destDir`, as a folder named after it. */
  extractArchive(archive: string, destDir: string): Promise<void>
}

export const createTransferSlice: StateCreator<State & Actions, [], [], TransferState & TransferActions> = (set, get) => ({
  clipboard: null,

  async transferToOtherPane(cut) {
    const { splitTabId, activeTabId, focusedPane, tabs } = get()
    if (splitTabId === null) return
    const from = get().activeTab()
    const otherId = focusedPane === 'split' ? activeTabId : splitTabId
    const other = tabs.find((t) => t.id === otherId)
    if (!other || from.selected.length === 0) return
    if (refuseInArchive(other, cut ? 'Moving into it' : 'Copying into it')) return
    await get().startTransfer(from.selected, other.dir, cut)
  },

  async startTransfer(paths, dest, cut) {
    if (paths.length === 0) return
    if (cut && refuseInArchive(get().activeTab(), 'Moving')) return
    try {
      const id = await api.transferPaths(paths, dest, cut)
      const what = paths.length === 1 ? basename(paths[0]) : `${paths.length} items`
      set((s) => ({
        opsMeta: {
          ...s.opsMeta,
          [id]: { title: `${cut ? 'Move' : 'Copy'} ${what} to ${basename(dest) || dest}`, started: Date.now() },
        },
      }))
      get().claimOp(id)
    } catch (e) {
      reportError(cut ? 'Move failed' : 'Copy failed', e)
    }
  },

  copySelection(cut) {
    const t = get().activeTab()
    const paths = t.selected
    if (paths.length === 0) return
    if (cut && refuseInArchive(t, 'Cutting')) return
    set({ clipboard: { cut, paths } })
    toast(`${cut ? 'Cut' : 'Copied'} ${paths.length} item${paths.length === 1 ? '' : 's'}`)
  },

  async paste() {
    const clip = get().clipboard
    if (!clip) return
    if (refuseInArchive(get().activeTab(), 'Pasting')) return
    await get().startTransfer(clip.paths, get().activeTab().dir, clip.cut)
    if (clip.cut) set({ clipboard: null })
  },

  async duplicateSelection() {
    const paths = get().activeTab().selected
    if (!paths.length) return
    if (refuseInArchive(get().activeTab(), 'Duplicating')) return
    try {
      const id = await api.duplicatePaths(paths)
      set((s) => ({
        opsMeta: { ...s.opsMeta, [id]: { title: `Duplicate ${describeItems(paths)}`, started: Date.now() } },
      }))
      get().claimOp(id)
    } catch (e) {
      reportError('Duplicate failed', e)
    }
  },

  async compressSelection() {
    const t = get().activeTab()
    if (refuseInArchive(t, 'Compressing')) return
    const first = t.selected[0]
    if (first) await api.compressPath(first).catch((e) => reportError('Compress failed', e))
  },

  async extractArchive(archive, destDir) {
    try {
      const id = await api.extractArchive(archive, destDir)
      set((s) => ({
        opsMeta: {
          ...s.opsMeta,
          [id]: { title: `Extract ${basename(archive)} to ${basename(destDir) || destDir}`, started: Date.now() },
        },
      }))
      get().claimOp(id)
    } catch (e) {
      reportError('Extract failed', e)
    }
  },
})
