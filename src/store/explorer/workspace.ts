import type { StateCreator, StoreApi } from 'zustand'
import type { Actions, State } from './state'
import { toast } from 'sonner'
import { api, type Workspace, type WorkspaceTab } from '@/lib/api'
import { basename } from '@/lib/format'
import { reportError } from './helpers'
import { layoutFrom, loadLayout, reportMoved, type Layout } from './layout'
import type { WorkspaceDialog } from './model'
import { encodeSmart } from './smart'
import { makeTab } from './tabs'

declare global {
  interface Window {
    /** Set by the backend when it opens an extra window at a folder. */
    __FERRIS_START_DIR__?: string
  }
}
/** The hidden workspace behind "Restore tabs on launch". Must match persistence::LAST_SESSION. */
const LAST_SESSION = '__last__'
/** A layout change is autosaved this long after the last one. */
const SESSION_SAVE_MS = 2000

/**
 * The window's layout as a workspace: tabs in order, the active tab, and the
 * split pane. Smart folders are saved as their reference, and selections by name.
 */
export function captureWorkspace(name: string, s: State): Workspace {
  const tabs: WorkspaceTab[] = s.tabs.map((t) => ({
    path: t.smart ? encodeSmart(t.smart) : t.dir,
    view: t.view,
    sort_col: t.sort.col,
    sort_dir: t.sort.dir,
    col_path: t.view === 'columns' && !t.smart ? t.colPath : [],
    selected: t.selected.map(basename),
    split: !!t.split,
  }))
  return {
    name,
    tabs,
    active: Math.max(0, s.tabs.findIndex((t) => t.id === s.activeTabId)),
    focused_split: s.focusedPane === 'split' && s.splitTabId !== null,
  }
}

let sessionWatching = false
let sessionTimer: ReturnType<typeof setTimeout> | null = null
let sessionKey = ''

/**
 * In the main window, when "Restore tabs on launch" is on, autosave the layout
 * as the hidden last session `SESSION_SAVE_MS` after it last changed. Windows
 * opened at a folder don't save, or they would overwrite the main window's session.
 */
function watchSession(store: StoreApi<State & Actions>) {
  if (sessionWatching || window.__FERRIS_START_DIR__ !== undefined) return
  sessionWatching = true
  store.subscribe((s, prev) => {
    if (!s.restoreOnLaunch) return
    if (
      s.restoreOnLaunch === prev.restoreOnLaunch &&
      s.tabs === prev.tabs &&
      s.activeTabId === prev.activeTabId &&
      s.splitTabId === prev.splitTabId &&
      s.focusedPane === prev.focusedPane
    ) {
      return
    }
    const key = JSON.stringify(captureWorkspace(LAST_SESSION, s))
    if (key === sessionKey) return
    sessionKey = key
    if (sessionTimer !== null) clearTimeout(sessionTimer)
    sessionTimer = setTimeout(() => {
      sessionTimer = null
      void api.saveLastSession(captureWorkspace(LAST_SESSION, store.getState())).catch(() => {})
    }, SESSION_SAVE_MS)
  })
}

export interface WorkspaceState {
  /** Saved workspaces, without the hidden last session. */
  workspaces: Workspace[]
  /** Reopen the last session's tabs at startup, and autosave them as they change. */
  restoreOnLaunch: boolean
  /** The workspace last opened or saved in this window, for Update Workspace. */
  currentWorkspace: string | null
  workspaceDialog: WorkspaceDialog | null
}

export interface WorkspaceActions {
  init(): Promise<void>
  /** Save the window's layout under a name, replacing a workspace of that name. */
  saveWorkspace(name: string): Promise<void>
  /** Re-save the layout to the workspace last opened or saved in this window. */
  updateWorkspace(): Promise<void>
  /** Open a workspace now, or ask first when it would replace more than one tab. */
  requestOpenWorkspace(name: string): void
  /** Replace this window's tabs with a workspace's. */
  openWorkspace(name: string): Promise<void>
  deleteWorkspace(name: string): Promise<void>
  setRestoreOnLaunch(on: boolean): void
}

export const createWorkspaceSlice: StateCreator<State & Actions, [], [], WorkspaceState & WorkspaceActions> = (set, get, store) => ({
  workspaces: [],
  restoreOnLaunch: false,
  currentWorkspace: null,
  workspaceDialog: null,

  async init() {
    const [places, settings, index, keys, workspaces] = await Promise.all([
      api.places(),
      api.loadSettings(),
      api.indexStatus(),
      api.loadKeyPrefs(),
      api.loadWorkspaces(),
    ])
    const start = window.__FERRIS_START_DIR__ ?? places.home
    const base = {
      ready: true,
      home: places.home,
      drives: places.drives,
      favorites: settings.favorites,
      savedSearches: settings.saved_searches,
      history: settings.history,
      vimMode: keys.vim_mode,
      index,
      workspaces: workspaces.workspaces,
      restoreOnLaunch: workspaces.restore_on_launch,
    }
    // A window opened at a folder shows that folder; the main window restores the last session.
    let restored: Layout | null = null
    if (workspaces.restore_on_launch && window.__FERRIS_START_DIR__ === undefined) {
      try {
        const last = await api.loadLastSession()
        restored = last ? await layoutFrom(last) : null
      } catch {
        restored = null
      }
    }
    if (restored) {
      set({
        ...base,
        tabs: restored.tabs,
        activeTabId: restored.activeId,
        splitTabId: restored.splitId,
        focusedPane: restored.focusedPane,
      })
      await loadLayout(get, restored.tabs, restored.restores)
      reportMoved('your last session', restored.moved)
    } else {
      const tab = makeTab(start)
      set({ ...base, tabs: [tab], activeTabId: tab.id })
      await get().navigate(start, { tabId: tab.id, record: false })
    }
    watchSession(store)
  },

  async saveWorkspace(name) {
    try {
      const clean = name.trim()
      await api.saveWorkspace(captureWorkspace(clean, get()))
      const { workspaces } = await api.loadWorkspaces()
      set({ workspaces, currentWorkspace: clean, workspaceDialog: null })
      toast(`Saved workspace “${clean}”`)
    } catch (e) {
      reportError('Could not save the workspace', e)
    }
  },

  async updateWorkspace() {
    const name = get().currentWorkspace
    if (!name) {
      toast('Open or save a workspace first')
      return
    }
    await get().saveWorkspace(name)
  },

  requestOpenWorkspace(name) {
    if (get().visibleTabs().length > 1) set({ workspaceDialog: { mode: 'confirmOpen', name } })
    else void get().openWorkspace(name)
  },

  async openWorkspace(name) {
    const ws = get().workspaces.find((w) => w.name === name)
    if (!ws) {
      toast.error(`No workspace named “${name}”`)
      return
    }
    try {
      const layout = await layoutFrom(ws)
      if (!layout) {
        toast.error(`“${name}” has no folders to open`)
        return
      }
      for (const t of get().tabs) void api.cancelSearch(t.id)
      set({
        tabs: layout.tabs,
        activeTabId: layout.activeId,
        splitTabId: layout.splitId,
        focusedPane: layout.focusedPane,
        currentWorkspace: name,
        workspaceDialog: null,
      })
      get().syncWatches()
      await loadLayout(get, layout.tabs, layout.restores)
      reportMoved(name, layout.moved)
    } catch (e) {
      reportError('Could not open the workspace', e)
    }
  },

  async deleteWorkspace(name) {
    try {
      await api.deleteWorkspace(name)
      const { workspaces } = await api.loadWorkspaces()
      set({
        workspaces,
        workspaceDialog: null,
        currentWorkspace: get().currentWorkspace === name ? null : get().currentWorkspace,
      })
      toast(`Deleted workspace “${name}”`)
    } catch (e) {
      reportError('Could not delete the workspace', e)
    }
  },

  setRestoreOnLaunch(on) {
    set({ restoreOnLaunch: on })
    void api.setRestoreOnLaunch(on).catch((e) => reportError('Could not save the setting', e))
  },
})
