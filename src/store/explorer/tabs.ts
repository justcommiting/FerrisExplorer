import type { StateCreator } from 'zustand'
import type { Actions, State } from './state'
import { api } from '@/lib/api'
import type { SortColumn, SortDir, ViewMode, Tab, Pane } from './model'

// Every window has its own store, but search and cancel are keyed by tab id
// in the shared backend, so each window starts its ids somewhere random.
let nextTabId = Math.floor(Math.random() * 2 ** 40) * 1000 + 1

export function makeTab(dir: string): Tab {
  return {
    id: nextTabId++,
    dir,
    items: [],
    loading: true,
    listing: null,
    listingError: null,
    history: [dir],
    historyIndex: 0,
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
    sort: { col: 'name', dir: 'asc' },
    git: null,
    ignored: [],
    archive: null,
    smart: null,
    filter: null,
    view: 'list',
    colPath: [],
  }
}

export interface TabsState {
  tabs: Tab[]
  activeTabId: number

  favorites: string[]
  splitTabId: number | null
  focusedPane: Pane
}

export interface TabsActions {
  activeTab(): Tab
  focusedTabId(): number
  visibleTabs(): Tab[]
  toggleSplit(): void
  focusPane(pane: Pane): void
  updateTab(id: number, patch: Partial<Tab> | ((t: Tab) => Partial<Tab>)): void

  newTab(dir?: string): void
  closeTab(id: number): void
  setActiveTab(id: number): void
  switchToTabIndex(i: number): void

  setSelection(paths: string[], anchor?: string | null, cursor?: string | null): void
  setSort(col: SortColumn): void

  addFavorite(path: string): void
  removeFavorite(path: string): void
  /** Switch a tab between the list and the columns view. Defaults to the focused tab. */
  setView(view: ViewMode, tabId?: number): void
  /** Columns view: select a row in column `col`. Opening a folder opens the column after it; a file closes the columns after its own. */
  selectColumnRow(tabId: number, col: number, path: string, isDir: boolean): void
}

export const createTabsSlice: StateCreator<State & Actions, [], [], TabsState & TabsActions> = (set, get) => ({
  tabs: [],
  activeTabId: 0,
  favorites: [],
  splitTabId: null,
  focusedPane: 'primary',

  /** The tab in the focused pane: the active tab, or the split pane's. */
  activeTab() {
    const { tabs, activeTabId, splitTabId, focusedPane } = get()
    const id = focusedPane === 'split' && splitTabId !== null ? splitTabId : activeTabId
    return tabs.find((t) => t.id === id) ?? tabs[0]
  },

  focusedTabId() {
    return get().activeTab().id
  },

  visibleTabs() {
    return get().tabs.filter((t) => !t.split)
  },

  toggleSplit() {
    const { splitTabId, tabs, activeTabId } = get()
    if (splitTabId !== null) {
      void api.cancelSearch(splitTabId)
      set({ tabs: tabs.filter((t) => t.id !== splitTabId), splitTabId: null, focusedPane: 'primary' })
      get().syncWatches()
      return
    }
    const primary = tabs.find((t) => t.id === activeTabId) ?? tabs[0]
    const tab = { ...makeTab(primary.dir), split: true }
    set({ tabs: [...tabs, tab], splitTabId: tab.id, focusedPane: 'split' })
    void get().navigate(tab.dir, { tabId: tab.id, record: false })
  },

  focusPane(pane) {
    if (pane === 'split' && get().splitTabId === null) return
    if (get().focusedPane !== pane) set({ focusedPane: pane })
  },

  updateTab(id, patch) {
    set((s) => ({
      tabs: s.tabs.map((t) =>
        t.id === id ? { ...t, ...(typeof patch === 'function' ? patch(t) : patch) } : t,
      ),
    }))
  },

  newTab(dir) {
    const tab = makeTab(dir ?? get().activeTab()?.dir ?? get().home)
    set((s) => ({ tabs: [...s.tabs, tab], activeTabId: tab.id }))
    void get().navigate(tab.dir, { tabId: tab.id, record: false })
  },

  closeTab(id) {
    const { activeTabId, tabs } = get()
    const visible = get().visibleTabs()
    if (visible.length <= 1 || id === get().splitTabId) return
    void api.cancelSearch(id)
    const idx = visible.findIndex((t) => t.id === id)
    const rest = visible.filter((t) => t.id !== id)
    const nextActive =
      activeTabId === id ? rest[Math.min(idx, rest.length - 1)].id : activeTabId
    set({ tabs: tabs.filter((t) => t.id !== id), activeTabId: nextActive, focusedPane: 'primary' })
    get().syncWatches()
  },

  setActiveTab(id) {
    set({ activeTabId: id, focusedPane: 'primary' })
  },

  switchToTabIndex(i) {
    const tab = get().visibleTabs()[i]
    if (tab) set({ activeTabId: tab.id, focusedPane: 'primary' })
  },

  setSelection(paths, anchor, cursor) {
    const t = get().activeTab()
    get().updateTab(t.id, {
      selected: paths,
      anchor: anchor === undefined ? t.anchor : anchor,
      cursor: cursor === undefined ? (paths[paths.length - 1] ?? null) : cursor,
    })
  },

  setSort(col) {
    const t = get().activeTab()
    const dir: SortDir = t.sort.col === col && t.sort.dir === 'asc' ? 'desc' : 'asc'
    get().updateTab(t.id, { sort: { col, dir } })
    // Sorting by size needs every folder's size; the other sorts do not.
    if (col === 'size' && !t.archive && !t.smart) {
      const { dirSizes } = get()
      const wanted = t.items.filter((n) => n.is_dir && typeof dirSizes[n.path] !== 'number' && dirSizes[n.path] !== 'pending').map((n) => n.path)
      get().calculateDirSizes(wanted, false, true)
    }
  },

  addFavorite(path) {
    const favorites = get().favorites
    if (favorites.includes(path)) return
    const next = [...favorites, path]
    set({ favorites: next })
    void api.saveFavorites(next)
  },

  removeFavorite(path) {
    const next = get().favorites.filter((p) => p !== path)
    set({ favorites: next })
    void api.saveFavorites(next)
  },

  setView(view, tabId) {
    get().updateTab(tabId ?? get().focusedTabId(), { view })
    get().syncWatches()
  },

  selectColumnRow(tabId, col, path, isDir) {
    const t = get().tabs.find((x) => x.id === tabId)
    if (!t) return
    const colPath = isDir ? [...t.colPath.slice(0, col), path] : t.colPath.slice(0, col)
    get().updateTab(tabId, { colPath, selected: [path], anchor: path, cursor: path })
    get().syncWatches()
  },
})
