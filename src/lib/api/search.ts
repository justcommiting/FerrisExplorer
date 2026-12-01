import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { type VNode } from './fs'

export interface SmartCount {
  count: number
  /** True when the index hit its row limit, so `count` is a lower bound. */
  capped: boolean
}

/** A folder in the jump list, best first. */
export interface JumpHit {
  path: string
  score: number
}

export interface IndexState {
  message: string
  indexing: boolean
  syncing: boolean
  exists: boolean
}

/** One line that matched a `content:` search, split around the match. */
export interface ContentSnippet {
  line: number
  before: string
  matched: string
  after: string
}

export interface ContentMatches {
  /** Lines that match, across the whole file. */
  matching_lines: number
  /** The first 20 matching lines, in file order. */
  snippets: ContentSnippet[]
  /** Start of the extracted text. Only set for documents. */
  excerpt: string | null
}

export interface SearchStarted {
  interpreted_as: string | null
  errors: string[]
}

export interface SearchEvent {
  tab: number
  query: string
  results: VNode[]
  error: string | null
  complete: boolean
}

export const searchApi = {
  startSearch: (tab: number, query: string, currentDir: string) =>
    invoke<SearchStarted>('start_search', { tab, query, currentDir }),
  cancelSearch: (tab: number) => invoke<void>('cancel_search', { tab }),
  quickSearch: (query: string) => invoke<VNode[]>('quick_search', { query }),

  indexStatus: () => invoke<IndexState>('index_status'),
  rebuildIndex: () => invoke<void>('rebuild_index'),
  spaceHoggers: () => invoke<[string, number][]>('space_hoggers'),
  contentMatches: (path: string, needle: string) => invoke<ContentMatches>('content_matches', { path, needle }),
  countSmartFolder: (query: string) => invoke<SmartCount | null>('count_smart_folder', { query }),
  pushHistory: (query: string) => invoke<string[]>('push_history', { query }),
  jumpFolders: (query: string) => invoke<JumpHit[]>('jump_folders', { query }),
}

export const searchEvents = {
  onSearch: (cb: (e: SearchEvent) => void): Promise<UnlistenFn> =>
    listen<SearchEvent>('search-update', (e) => cb(e.payload)),
  /** The index was written to. Throttled on the Rust side. */
  onIndexChanged: (cb: () => void): Promise<UnlistenFn> => listen('index-changed', () => cb()),
  onIndexStatus: (cb: (s: IndexState) => void): Promise<UnlistenFn> =>
    listen<IndexState>('index-status', (e) => cb(e.payload)),
}
