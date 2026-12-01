import type { StateCreator } from 'zustand'
import type { Actions, State } from './state'
import { toast } from 'sonner'
import { api, errorText, type IndexState, type SavedSearch, type SearchEvent } from '@/lib/api'
import { encodeSmart } from './smart'

/** Smart folders re-run this long after the last index change, so a burst of changes costs one search. */
const SMART_REFRESH_MS = 500
let smartTimer: ReturnType<typeof setTimeout> | null = null

/**
 * Run a tab's smart folder query. `reset` clears the list first; a live
 * refresh keeps the old results on screen until new ones arrive.
 */
export async function runSmart(get: () => State & Actions, id: number, reset: boolean) {
  const st = get()
  const t = st.tabs.find((x) => x.id === id)
  if (!t?.smart) return
  const q = t.smart.query
  st.updateTab(
    id,
    reset
      ? {
          query: q,
          activeQuery: q,
          results: [],
          searching: true,
          searchError: null,
          loading: false,
          listingError: null,
          selected: [],
          anchor: null,
          cursor: null,
        }
      : { searching: true },
  )
  try {
    const started = await api.startSearch(id, q, t.dir)
    get().updateTab(id, { interpretedAs: started.interpreted_as, queryErrors: started.errors })
  } catch (e) {
    get().updateTab(id, { searching: false, searchError: errorText(e) })
  }
}

export interface SearchState {
  savedSearches: SavedSearch[]
  /** Bumped after each live refresh of the open smart folders. */
  smartTick: number
  history: string[]
  index: IndexState
}

export interface SearchActions {
  setQuery(q: string): void
  runSearch(query?: string): Promise<void>
  clearSearch(): void
  onSearchEvent(e: SearchEvent): void
  saveSearch(name: string, query: string): void
  removeSavedSearch(name: string): void
  saveSmartFolder(name: string, query: string): void
  /** Pin a saved search with this name, or save it pinned if there is none. */
  pinSmartFolder(name: string, query: string): void
  setSmartPinned(name: string, pinned: boolean): void
  renameSmartFolder(name: string, to: string): void
  editSmartQuery(name: string, query: string): void
  openSmartFolder(search: SavedSearch): Promise<void>
  onIndexChanged(): void
  setIndex(s: IndexState): void
}

export const createSearchSlice: StateCreator<State & Actions, [], [], SearchState & SearchActions> = (set, get) => ({
  savedSearches: [],
  smartTick: 0,
  history: [],
  index: { message: '', indexing: false, syncing: false, exists: false },

  setQuery(q) {
    const t = get().activeTab()
    get().updateTab(t.id, { query: q })
    if (!q.trim() && t.activeQuery) get().clearSearch()
  },

  async runSearch(query) {
    const t = get().activeTab()
    if (t.archive) {
      toast.error("Search isn't available inside an archive")
      return
    }
    const q = (query ?? t.query).trim()
    if (!q) {
      get().clearSearch()
      return
    }
    get().updateTab(t.id, {
      query: q,
      activeQuery: q,
      searching: true,
      results: [],
      searchError: null,
      selected: [],
      anchor: null,
      cursor: null,
      // A typed search replaces the smart folder, so live refreshes stop.
      smart: null,
    })
    try {
      const started = await api.startSearch(t.id, q, t.dir)
      get().updateTab(t.id, {
        interpretedAs: started.interpreted_as,
        queryErrors: started.errors,
      })
      api.pushHistory(q).then((history) => set({ history }))
    } catch (e) {
      get().updateTab(t.id, { searching: false, searchError: errorText(e) })
    }
  },

  clearSearch() {
    const t = get().activeTab()
    void api.cancelSearch(t.id)
    get().updateTab(t.id, {
      query: '',
      activeQuery: null,
      smart: null,
      results: [],
      searching: false,
      searchError: null,
      interpretedAs: null,
      queryErrors: [],
      selected: [],
    })
  },

  onSearchEvent(e) {
    get().updateTab(e.tab, (t) => {
      if (t.activeQuery !== e.query) return {}
      return {
        results: e.results,
        searching: !e.complete,
        searchError: e.error,
      }
    })
  },

  saveSearch(name, query) {
    if (!query) return
    const list = get().savedSearches
    const next = list.some((s) => s.name === name)
      ? list.map((s) => (s.name === name ? { ...s, query } : s))
      : [...list, { name, query, pinned: false }]
    set({ savedSearches: next })
    void api.saveSearches(next)
    toast(`Saved search “${name}”`)
  },

  saveSmartFolder(name, query) {
    if (!query) return
    const list = get().savedSearches
    const entry = { name, query, pinned: true }
    const next = list.some((s) => s.name === name)
      ? list.map((s) => (s.name === name ? entry : s))
      : [...list, entry]
    set({ savedSearches: next })
    void api.saveSearches(next)
    toast(`Smart folder “${name}” pinned to the sidebar`)
  },

  pinSmartFolder(name, query) {
    if (get().savedSearches.some((s) => s.name === name)) get().setSmartPinned(name, true)
    else get().saveSmartFolder(name, query)
  },

  setSmartPinned(name, pinned) {
    const next = get().savedSearches.map((s) => (s.name === name ? { ...s, pinned } : s))
    set({ savedSearches: next })
    void api.saveSearches(next)
  },

  renameSmartFolder(name, to) {
    if (!to || to === name) return
    if (get().savedSearches.some((s) => s.name === to)) {
      toast.error('A saved search already has that name')
      return
    }
    const next = get().savedSearches.map((s) => (s.name === name ? { ...s, name: to } : s))
    set({
      savedSearches: next,
      tabs: get().tabs.map((t) => (t.smart?.name === name ? { ...t, smart: { ...t.smart, name: to } } : t)),
    })
    void api.saveSearches(next)
  },

  editSmartQuery(name, query) {
    if (!query) return
    const next = get().savedSearches.map((s) => (s.name === name ? { ...s, query } : s))
    set({
      savedSearches: next,
      tabs: get().tabs.map((t) => (t.smart?.name === name ? { ...t, smart: { ...t.smart, query } } : t)),
    })
    void api.saveSearches(next)
    for (const t of get().tabs) if (t.smart?.name === name) void runSmart(get, t.id, true)
  },

  async openSmartFolder(search) {
    const t = get().activeTab()
    if (t.archive) {
      toast.error("Smart folders aren't available inside an archive")
      return
    }
    await get().navigate(encodeSmart({ name: search.name, query: search.query, dir: t.dir }))
  },

  onIndexChanged() {
    if (!get().tabs.some((t) => t.smart)) return
    if (smartTimer !== null) clearTimeout(smartTimer)
    smartTimer = setTimeout(() => {
      smartTimer = null
      for (const t of get().tabs) if (t.smart) void runSmart(get, t.id, false)
      set((s) => ({ smartTick: s.smartTick + 1 }))
    }, SMART_REFRESH_MS)
  },

  removeSavedSearch(name) {
    const next = get().savedSearches.filter((s) => s.name !== name)
    set({ savedSearches: next })
    void api.saveSearches(next)
  },

  setIndex(index) {
    const before = get().index
    set({ index })
    // Sizes read while the index was building are wrong: drop them, and ask
    // again for what the open tabs show.
    if (before.indexing && !index.indexing) {
      set({ dirSizes: {} })
      for (const t of get().tabs) void get().refresh(t.id)
    }
  },
})
