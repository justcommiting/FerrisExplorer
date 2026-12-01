import type { StateCreator } from 'zustand'
import type { Actions, State } from './state'
import { api, errorText, type ListingChunk } from '@/lib/api'
import { parentOf } from '@/lib/format'
import { activeListings, nextListingRequest, sizeRequests, type ActiveListing } from '@/lib/listing'
import type { Tab, DirSize } from './model'
import { runSmart } from './search'

/** Folder sizes kept before old entries are dropped. */
const DIR_SIZE_CAP = 5000

/**
 * Completes a streamed listing: the archive check, the selection, git's
 * ignored marks and folder sizes. Runs once the last batch has arrived.
 */
async function finishListing(get: () => State & Actions, tabId: number, active: ActiveListing) {
  const { dir } = active
  const archive = await active.archive
  // Superseded while the archive check ran: the newer listing takes over.
  if (activeListings.get(tabId) !== active) return
  activeListings.delete(tabId)
  const store = get()
  store.updateTab(tabId, (t) => {
    if (t.dir !== dir) return {}
    const alive = new Set(t.items.map((n) => n.path))
    return {
      loading: false,
      listing: null,
      listingError: null,
      archive,
      selected: t.activeQuery ? t.selected : t.selected.filter((p) => alive.has(p)),
    }
  })
  active.finish(true)
  if (archive) return
  const tab = get().tabs.find((t) => t.id === tabId)
  if (!tab || tab.dir !== dir) return
  void store.refreshIgnored(tabId, tab.items)
  // Fill in folder sizes without being asked. This folder's own total is only
  // shown when the index can answer it: walking all of it (say, the home
  // folder) on every visit would be far too slow. Subfolder sizes are needed
  // only to sort by size, and then they queue behind visible rows.
  const req = sizeRequests(dir, tab.items, tab.sort.col === 'size', store.dirSizes, store.index.exists)
  if (req.visible.length) store.calculateDirSizes(req.visible)
  if (req.background.length) store.calculateDirSizes(req.background, false, true)
}

/** Keep sizes for folders some open tab is showing; drop the rest. */
function pruneSizes(sizes: Record<string, DirSize>, tabs: Tab[]): Record<string, DirSize> {
  const live = new Set<string>()
  for (const t of tabs) {
    live.add(t.dir)
    for (const n of t.items) if (n.is_dir) live.add(n.path)
    for (const n of t.results) if (n.is_dir) live.add(n.path)
  }
  const out: Record<string, DirSize> = {}
  for (const [p, v] of Object.entries(sizes)) if (live.has(p)) out[p] = v
  return out
}

export interface ListingState {
  dirSizes: Record<string, DirSize>
}

export interface ListingActions {
  refresh(tabId?: number): Promise<boolean>

  calculateDirSizes(paths: string[], fresh?: boolean, background?: boolean): void
  /** A streamed batch for `tab`. Batches for a superseded request are ignored. */
  onListingChunk(tab: number, chunk: ListingChunk): void
  /** Stops waiting for the folder and goes back to where the tab was. */
  abandonListing(tab: number): void
  onDirSize(path: string, size: number | null): void
  onDirChanged(dir: string): void
  syncWatches(): void
}

export const createListingSlice: StateCreator<State & Actions, [], [], ListingState & ListingActions> = (set, get) => ({
  dirSizes: {},

  /** Resolves true when the tab's listing finished, false when it was superseded or abandoned. */
  refresh(tabId) {
    const id = tabId ?? get().focusedTabId()
    const tab = get().tabs.find((t) => t.id === id)
    if (!tab) return Promise.resolve(false)
    if (tab.smart) return runSmart(get, id, true).then(() => true)
    const dir = tab.dir
    const request = nextListingRequest()
    // A new listing supersedes the tab's previous one: that one is cancelled
    // on the Rust side and its waiters are released now, not left hanging.
    const previous = activeListings.get(id)
    if (previous) {
      void api.cancelListing(id, previous.request).catch(() => {})
      previous.finish(false)
    }
    const done = new Promise<boolean>((finish) => {
      activeListings.set(id, { request, dir, batches: 0, finish, archive: api.archiveContext(dir).catch(() => null) })
    })
    get().updateTab(id, { loading: true, listing: null })
    api
      .listDirStream(id, request, dir, (chunk) => get().onListingChunk(id, chunk))
      .catch((e) => get().onListingChunk(id, { tab: id, request, entries: [], done: true, error: errorText(e) }))
    return done
  },

  onListingChunk(tabId, chunk) {
    const active = activeListings.get(tabId)
    if (!active || active.request !== chunk.request) return
    const { dir } = active
    const first = active.batches === 0
    active.batches += 1
    if (chunk.error !== null) {
      activeListings.delete(tabId)
      const error = chunk.error
      void active.archive.then((archive) =>
        get().updateTab(tabId, (t) =>
          t.dir === dir ? { items: [], loading: false, listing: null, listingError: error, archive } : {},
        ),
      )
      active.finish(true)
      return
    }
    // Rows keep arriving in folder order while streaming; sorting waits for the end.
    // The first batch replaces the rows the tab was showing.
    get().updateTab(tabId, (t) => {
      if (t.dir !== dir) return {}
      const items = first ? chunk.entries : t.items.concat(chunk.entries)
      return chunk.done ? { items } : { items, listing: items.length }
    })
    if (chunk.done) void finishListing(get, tabId, active)
  },

  abandonListing(tabId) {
    const active = activeListings.get(tabId)
    if (active) {
      activeListings.delete(tabId)
      void api.cancelListing(tabId, active.request).catch(() => {})
      active.finish(false)
    }
    const t = get().tabs.find((x) => x.id === tabId)
    if (!t) return
    if (t.historyIndex > 0) {
      const historyIndex = t.historyIndex - 1
      get().updateTab(tabId, { historyIndex })
      void get().navigate(t.history[historyIndex], { tabId, record: false })
      return
    }
    const parent = parentOf(t.dir)
    if (parent) {
      void get().navigate(parent, { tabId })
      return
    }
    get().updateTab(tabId, { loading: false, listing: null, listingError: 'Stopped waiting for this folder.' })
  },

  calculateDirSizes(paths, fresh = false, background = false) {
    if (!paths.length) return
    set((s) => {
      let dirSizes = { ...s.dirSizes }
      for (const p of paths) dirSizes[p] = 'pending'
      if (Object.keys(dirSizes).length > DIR_SIZE_CAP) dirSizes = pruneSizes(dirSizes, s.tabs)
      return { dirSizes }
    })
    api
      .folderSizes(paths, fresh, background)
      .then((known) => {
        if (!known.length) return
        set((s) => {
          const dirSizes = { ...s.dirSizes }
          for (const [p, size] of known) dirSizes[p] = size
          return { dirSizes }
        })
      })
      .catch(() => {
        set((s) => {
          const dirSizes = { ...s.dirSizes }
          for (const p of paths) if (dirSizes[p] === 'pending') dirSizes[p] = 'failed'
          return { dirSizes }
        })
      })
  },

  onDirSize(path, size) {
    set((s) => ({ dirSizes: { ...s.dirSizes, [path]: size ?? 'failed' } }))
  },

  onDirChanged(dir) {
    const norm = (p: string) => p.replace(/[\\/]+$/, '').toLowerCase()
    set((s) => {
      if (!(dir in s.dirSizes)) return {}
      const dirSizes = { ...s.dirSizes }
      delete dirSizes[dir]
      return { dirSizes }
    })
    for (const t of get().tabs) {
      // A smart folder re-runs on index changes instead, see onIndexChanged.
      if (!t.smart && norm(t.dir) === norm(dir)) {
        void get().refresh(t.id)
        void get().refreshGit(t.id)
      }
    }
  },

  syncWatches() {
    void api.watchDirs(get().tabs.flatMap((t) => [t.dir, ...(t.view === 'columns' ? t.colPath : [])]))
  },
})
