import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { type VNode } from './fs'

/** One batch of a streamed folder listing. */
export interface ListingChunk {
  tab: number
  request: number
  entries: VNode[]
  done: boolean
  error: string | null
}

export type ChunkHandler = (chunk: ListingChunk) => void

/**
 * Request ids are shared by every window (the backend emits to all of them and
 * runs one registry), so each window starts from a random 31-bit base instead
 * of 1. The base is shifted left 20 bits so the counter stays a safe integer.
 */
const requestBase = Math.floor(Math.random() * 0x7fffffff) * 0x100000

let requestCounter = 0

/** A request id that is unique across windows, for listings, shell runs and previews. */
export function newRequestId(): number {
  requestCounter = (requestCounter + 1) % 0x100000
  return requestBase + requestCounter
}

/** Handlers for in-flight listings, keyed by request id; each remembers its tab. */
export const chunkHandlers = new Map<number, { tab: number; handler: ChunkHandler }>()

let chunkListener: Promise<UnlistenFn> | null = null

/**
 * One window-wide listener for `listing-chunk`, attached before the first
 * listing starts so no batch can be missed. Each batch goes to its request's
 * handler when both the request and the tab match; the last batch of a
 * request removes the handler.
 */
export function listenForChunks(): Promise<UnlistenFn> {
  chunkListener ??= listen<ListingChunk>('listing-chunk', (e) => {
    const entry = chunkHandlers.get(e.payload.request)
    if (!entry || entry.tab !== e.payload.tab) return
    if (e.payload.done) chunkHandlers.delete(e.payload.request)
    entry.handler(e.payload)
  })
  return chunkListener
}
