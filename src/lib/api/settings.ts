import { invoke } from '@tauri-apps/api/core'

export interface SavedSearch {
  name: string
  query: string
  /** Pinned searches are listed in the sidebar as smart folders. */
  pinned: boolean
}

export interface KeyPrefs {
  vim_mode: boolean
}

/** One tab in a saved workspace. Empty strings from older files mean the defaults. */
export interface WorkspaceTab {
  /** A folder or archive path, or a smart folder reference (`smart:` then JSON). */
  path: string
  view: string
  sort_col: string
  sort_dir: string
  col_path: string[]
  /** Names of the selected entries in this folder. */
  selected: string[]
  split: boolean
}

export interface Workspace {
  name: string
  tabs: WorkspaceTab[]
  active: number
  focused_split: boolean
}

export interface WorkspaceList {
  restore_on_launch: boolean
  workspaces: Workspace[]
}

export interface Settings {
  favorites: string[]
  saved_searches: SavedSearch[]
  history: string[]
}

export const settingsApi = {
  loadSettings: () => invoke<Settings>('load_settings'),
  saveFavorites: (favorites: string[]) => invoke<void>('save_favorites', { favorites }),
  saveSearches: (searches: SavedSearch[]) => invoke<void>('save_searches', { searches }),
  loadKeyPrefs: () => invoke<KeyPrefs>('load_key_prefs'),
  saveKeyPrefs: (prefs: KeyPrefs) => invoke<void>('save_key_prefs', { prefs }),

  loadWorkspaces: () => invoke<WorkspaceList>('load_workspaces'),
  loadLastSession: () => invoke<Workspace | null>('load_last_session'),
  /** Resolves true when a workspace of the same name was replaced. */
  saveWorkspace: (workspace: Workspace) => invoke<boolean>('save_workspace', { workspace }),
  saveLastSession: (workspace: Workspace) => invoke<void>('save_last_session', { workspace }),
  deleteWorkspace: (name: string) => invoke<boolean>('delete_workspace', { name }),
  setRestoreOnLaunch: (on: boolean) => invoke<void>('set_restore_on_launch', { on }),
  resolveRestoreDirs: (paths: string[]) => invoke<string[]>('resolve_restore_dirs', { paths }),
}
