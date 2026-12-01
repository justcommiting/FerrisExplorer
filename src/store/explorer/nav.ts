import type { StateCreator } from 'zustand'
import type { Actions, State } from './state'
import { toast } from 'sonner'
import { api, type VNode } from '@/lib/api'
import { isArchiveName } from '@/lib/archive'
import { parentOf } from '@/lib/format'
import { reportError } from './helpers'
import { decodeSmart } from './smart'

export interface NavActions {
  navigate(path: string, opts?: { tabId?: number; record?: boolean }): Promise<boolean>
  goBack(): void
  goForward(): void
  goUp(): void
  openNode(node: VNode): Promise<void>
  openSelection(): Promise<void>
}

export const createNavSlice: StateCreator<State & Actions, [], [], NavActions> = (_set, get) => ({
  /** Resolves false when a newer navigation or refresh superseded this one before its listing finished. */
  async navigate(path, opts = {}) {
    const tabId = opts.tabId ?? get().focusedTabId()
    const record = opts.record ?? true
    const smart = decodeSmart(path)
    void api.cancelSearch(tabId)
    get().updateTab(tabId, (t) => {
      let history = t.history
      let historyIndex = t.historyIndex
      if (record && t.history[t.historyIndex] !== path) {
        history = [...t.history.slice(0, t.historyIndex + 1), path]
        historyIndex = history.length - 1
      }
      return {
        dir: smart ? smart.dir : path,
        smart,
        history,
        historyIndex,
        loading: true,
        listing: null,
        listingError: null,
        query: '',
        activeQuery: null,
        results: [],
        searching: false,
        searchError: null,
        interpretedAs: null,
        queryErrors: [],
        selected: [],
        anchor: null,
        cursor: null,
        filter: null,
        colPath: [],
        ignored: [],
      }
    })
    get().syncWatches()
    void get().refreshGit(tabId)
    const completed = await get().refresh(tabId)
    if (!completed) return false
    const visited = get().tabs.find((x) => x.id === tabId)
    if (visited && !visited.smart && !visited.archive && !visited.listingError) {
      void api.recordVisit(visited.dir).catch(() => {})
    }
    return true
  },

  goBack() {
    const t = get().activeTab()
    if (t.historyIndex <= 0) return
    const historyIndex = t.historyIndex - 1
    get().updateTab(t.id, { historyIndex })
    void get().navigate(t.history[historyIndex], { record: false })
  },

  goForward() {
    const t = get().activeTab()
    if (t.historyIndex >= t.history.length - 1) return
    const historyIndex = t.historyIndex + 1
    get().updateTab(t.id, { historyIndex })
    void get().navigate(t.history[historyIndex], { record: false })
  },

  goUp() {
    const t = get().activeTab()
    if (t.smart) {
      void get().navigate(t.smart.dir)
      return
    }
    const parent = parentOf(t.dir)
    if (parent) {
      const from = t.dir
      void get()
        .navigate(parent)
        .then((completed) => {
          // A newer navigation took over: its selection must not be replaced by this one.
          if (completed) get().setSelection([from], from, from)
        })
    }
  },

  async openNode(node) {
    if (get().activeTab().archive) {
      // Entries inside an archive are not files on disk; folders still open.
      if (node.is_dir) {
        await get().navigate(node.path)
        return
      }
      toast('Copy it out of the archive to open it')
      return
    }
    const navigable = node.is_dir || (node.is_symlink && (await api.isNavigable(node.path)))
    if (navigable) {
      await get().navigate(node.path)
    } else if (!node.is_symlink && isArchiveName(node.name)) {
      // An archive opens as a folder; its contents are read in place.
      await get().navigate(node.path)
    } else {
      api.openPath(node.path).catch((e) => reportError('Could not open file', e))
    }
  },

  async openSelection() {
    const t = get().activeTab()
    const pool = t.activeQuery ? t.results : t.items
    const nodes = pool.filter((n) => t.selected.includes(n.path))
    if (nodes.length === 1) return get().openNode(nodes[0])
    if (t.archive) {
      toast('Copy items out of the archive to open them')
      return
    }
    for (const n of nodes) {
      if (!n.is_dir) api.openPath(n.path).catch((e) => reportError('Could not open file', e))
    }
  },
})
