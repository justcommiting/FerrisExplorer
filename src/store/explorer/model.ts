import type { ArchiveLocation, GitStatus, PluginPlan, PluginRunRef, ShellLine, VNode } from '@/lib/api'

export type SortColumn = 'name' | 'size' | 'modified' | 'kind'
export type SortDir = 'asc' | 'desc'
/** How a folder's items are laid out: one list, or Finder-style columns. */
export type ViewMode = 'list' | 'columns'

/** A saved search opened as a folder. It stays live while it is open. */
export interface SmartFolder {
  name: string
  query: string
  /** The folder it was opened from: the scope for free-text queries, and Up. */
  dir: string
}

export interface Tab {
  id: number
  /** The right-hand pane of a split; not shown in the tab bar. */
  split?: boolean
  dir: string
  items: VNode[]
  loading: boolean
  /** Entries received so far while the folder is still streaming in; null once it is complete. */
  listing: number | null
  listingError: string | null
  history: string[]
  historyIndex: number

  /** Text in the search box. */
  query: string
  /** The query the current results answer; null when not searching. */
  activeQuery: string | null
  results: VNode[]
  searching: boolean
  searchError: string | null
  interpretedAs: string | null
  queryErrors: string[]

  selected: string[]
  anchor: string | null
  cursor: string | null
  sort: { col: SortColumn; dir: SortDir }
  git: GitStatus | null
  /** Paths in the current listing that git ignores. Refreshed with the listing. */
  ignored: string[]
  /** Set while `dir` is inside an archive (or is its root). Archives are read-only. */
  archive: ArchiveLocation | null
  /** Set while the tab shows a smart folder rather than a search or a listing. */
  smart: SmartFolder | null
  /** The quick filter's text while its box is open, else null. Narrows the listing by name. */
  filter: string | null
  /** The folder layout. Smart folders and searches always show the list. */
  view: ViewMode
  /**
   * Columns view: the folders opened after `dir`. Column k lists `dir` for k=0,
   * else `colPath[k-1]`; the row for `colPath[k]` is selected in column k.
   */
  colPath: string[]
}

/** The workspace dialog's step: a picker, a name to save under, or a confirmation. */
export type WorkspaceDialog =
  | { mode: 'save' }
  | { mode: 'open' }
  | { mode: 'delete' }
  | { mode: 'confirmOpen'; name: string }

export type Prompt =
  | { kind: 'rename'; path: string; initial: string }
  | { kind: 'newFolder'; initial: string }
  | { kind: 'moveTo'; initial: string }
  | { kind: 'saveSearch'; initial: string }
  | { kind: 'extractTo'; archive: string; initial: string }
  | { kind: 'saveSmart'; initial: string; query: string }
  | { kind: 'renameSmart'; name: string; initial: string }
  | { kind: 'editSmartQuery'; name: string; initial: string }

export type DirSize = number | 'pending' | 'failed'
export type Pane = 'primary' | 'split'
export type FocusTarget = 'location' | 'search' | 'list' | 'filter'

/** Run Command on Selection: what the input was opened for. */
/** A plugin action that asks first. The dialog shows `plan.lines`, then runs them through the shell. */
export interface PluginRequest extends PluginRunRef {
  title: string
  plan: PluginPlan
  tabId: number
  dir: string
  paths: string[]
}

export interface ShellTarget {
  tabId: number
  dir: string
  paths: string[]
  /** Counts openings, so the dialog starts fresh each time it opens. */
  opened: number
}

export interface ShellInvocation {
  command: string
  /** 'pending' runs have not started yet; 'skipped' ones never ran. */
  status: 'pending' | 'running' | 'ok' | 'failed' | 'cancelled' | 'skipped'
  code: number | null
}

export interface ShellRunView {
  id: number
  tabId: number
  stopOnError: boolean
  status: 'running' | 'done' | 'cancelled' | 'stopped'
  invocations: ShellInvocation[]
  /** Output in arrival order. `inv` is the invocation index the line came from. */
  lines: (ShellLine & { inv: number })[]
  /** Lines below this sequence number were dropped to keep the output small. */
  firstSeq: number
}
