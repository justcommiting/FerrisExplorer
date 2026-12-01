import type { StateCreator } from 'zustand'
import type { Actions, State } from './state'
import { toast } from 'sonner'
import { api, type VNode } from '@/lib/api'
import { basename } from '@/lib/format'
import { reportError, refuseInArchive } from './helpers'

/** Runs a git path action on the active tab's repository, then refreshes its marks and listing. */
async function runGitAction(
  get: () => State & Actions,
  paths: string[],
  call: (paths: string[]) => Promise<void>,
  failure: string,
) {
  if (paths.length === 0) return
  const t = get().activeTab()
  if (refuseInArchive(t, 'Changing git state')) return
  try {
    await call(paths)
  } catch (e) {
    reportError(failure, e)
  }
  await get().refreshGit(t.id)
  await get().refresh(t.id)
}

export interface GitState {
  /** Commit dialog: open while true. It commits the active repository's index. */
  commitOpen: boolean
}

export interface GitActions {
  refreshGit(tabId?: number): Promise<void>
  refreshIgnored(tabId: number, items: VNode[]): Promise<void>
  gitStage(paths: string[]): Promise<void>
  gitUnstage(paths: string[]): Promise<void>
  gitDiscard(paths: string[]): Promise<void>
  gitCommit(message: string): Promise<boolean>
}

export const createGitSlice: StateCreator<State & Actions, [], [], GitState & GitActions> = (_set, get) => ({
  commitOpen: false,

  async refreshGit(tabId) {
    const id = tabId ?? get().focusedTabId()
    const tab = get().tabs.find((t) => t.id === id)
    if (!tab) return
    const dir = tab.dir
    const git = await api.gitStatus(dir).catch(() => null)
    get().updateTab(id, (t) => (t.dir === dir ? { git } : {}))
  },

  async refreshIgnored(tabId, items) {
    const tab = get().tabs.find((t) => t.id === tabId)
    if (!tab || tab.archive) return
    const dir = tab.dir
    const ignored = await api.gitIgnored(dir, items.map((n) => n.path)).catch(() => [])
    // Keep the answer only if the listing it was computed for is still shown.
    get().updateTab(tabId, (t) => (t.dir === dir && t.items === items ? { ignored } : {}))
  },

  async gitStage(paths) {
    await runGitAction(get, paths, api.gitStage, 'Could not stage')
  },

  async gitUnstage(paths) {
    await runGitAction(get, paths, api.gitUnstage, 'Could not unstage')
  },

  async gitDiscard(paths) {
    const t = get().activeTab()
    if (refuseInArchive(t, 'Discarding changes')) return
    try {
      const out = await api.gitDiscard(paths)
      if (out.failures.length) {
        toast.error(`Could not discard ${out.failures.length} file${out.failures.length === 1 ? '' : 's'}`, {
          description: out.failures.map(([p, err]) => `${basename(p)}: ${err}`).join('\n'),
        })
      }
      if (out.done.length) {
        toast(`Discarded changes to ${out.done.length === 1 ? basename(out.done[0]) : `${out.done.length} files`}. A copy is in the Trash.`)
      }
    } catch (e) {
      reportError('Could not discard changes', e)
    }
    await get().refreshGit(t.id)
    await get().refresh(t.id)
  },

  async gitCommit(message) {
    const t = get().activeTab()
    const root = t.git?.root
    if (!root) return false
    try {
      const summary = await api.gitCommit(root, message)
      toast(summary || 'Committed')
      await get().refreshGit(t.id)
      await get().refresh(t.id)
      return true
    } catch (e) {
      reportError('Commit failed', e)
      return false
    }
  },
})
