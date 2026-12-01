import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { chunkHandlers, listenForChunks, type ChunkHandler } from './requests'

export interface VNode {
  name: string
  path: string
  size: number
  is_dir: boolean
  is_symlink: boolean
  modified_at: number
  created_at: number
  readonly: boolean
  hidden: boolean
  mime_type: string
}

/** A path inside an archive: the archive file and the path inside it ("" for its root). */
export interface ArchiveLocation {
  archive: string
  inner: string
}

export interface Places {
  home: string
  drives: string[]
  separator: string
}

export interface DriveUsage {
  path: string
  total: number
  free: number
}

export type Preview =
  | { kind: 'none' }
  | { kind: 'text'; lines: string[]; truncated: boolean }
  | { kind: 'code'; language: string; lines: string[]; truncated: boolean }
  | { kind: 'markdown'; text: string; truncated: boolean }
  | { kind: 'image'; data_url: string }
  | { kind: 'video'; data_url: string }
  | { kind: 'audio'; data_url: string }
  /** The first 4 KiB of a binary file. `size` is the whole file's size. */
  | { kind: 'hex'; bytes: number[]; size: number }

export interface DirSizeEvent {
  path: string
  size: number | null
}

export const fsApi = {
  places: () => invoke<Places>('places'),
  driveUsage: () => invoke<DriveUsage[]>('drive_usage'),
  listDir: (path: string) => invoke<VNode[]>('list_dir', { path }),
  /** Starts a streamed listing. Batches arrive through `onListingChunk` until one has `done` set. */
  listDirStream: async (tab: number, request: number, path: string, onChunk: ChunkHandler) => {
    await listenForChunks()
    chunkHandlers.set(request, { tab, handler: onChunk })
    try {
      await invoke<void>('list_dir_stream', { tab, request, path })
    } catch (e) {
      chunkHandlers.delete(request)
      throw e
    }
  },
  /** Stops a streamed listing; a request that is no longer current does nothing. */
  cancelListing: (tab: number, request: number) => {
    if (chunkHandlers.get(request)?.tab === tab) chunkHandlers.delete(request)
    return invoke<void>('cancel_listing', { tab, request })
  },
  archiveContext: (path: string) => invoke<ArchiveLocation | null>('archive_context', { path }),
  extractArchive: (archive: string, destDir: string) => invoke<number>('extract_archive', { archive, destDir }),
  resolveLocation: (raw: string) => invoke<string>('resolve_location', { raw }),
  isNavigable: (path: string) => invoke<boolean>('is_navigable', { path }),
  watchDirs: (dirs: string[]) => invoke<void>('watch_dirs', { dirs }),
  requestDirSizes: (paths: string[]) => invoke<void>('request_dir_sizes', { paths }),

  preview: (path: string) => invoke<Preview>('preview', { path }),

  openPath: (path: string) => invoke<void>('open_path', { path }),
  revealPath: (path: string) => invoke<void>('reveal_path', { path }),
  openTerminal: (dir: string) => invoke<void>('open_terminal', { dir }),
  openInEditor: (path: string) => invoke<void>('open_in_editor', { path }),
  /** `background` queues the folders behind visible rows (used when sorting by size). */
  folderSizes: (paths: string[], fresh: boolean, background = false) =>
    invoke<[string, number][]>('folder_sizes', { paths, fresh, background }),
  openWindow: (dir: string) => invoke<void>('open_window', { dir }),
  dropTab: (dir: string, x: number, y: number, allowNew: boolean) =>
    invoke<'merged' | 'opened' | 'none'>('drop_tab', { dir, x, y, allowNew }),
  recordVisit: (path: string) => invoke<void>('record_visit', { path }),
}

export const fsEvents = {
  onDirSize: (cb: (e: DirSizeEvent) => void): Promise<UnlistenFn> =>
    listen<DirSizeEvent>('dir-size', (e) => cb(e.payload)),
  onDirChanged: (cb: (dir: string) => void): Promise<UnlistenFn> =>
    listen<string>('dir-changed', (e) => cb(e.payload)),
}
