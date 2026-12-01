import type { SmartFolder } from './model'

// A smart folder's history entry is its JSON behind this prefix, so it never
// reads as a real path.
export const SMART_PREFIX = 'smart:'

export function encodeSmart(sf: SmartFolder): string {
  return SMART_PREFIX + JSON.stringify(sf)
}

/** The smart folder a history entry or path names, or null for a real folder. */
export function decodeSmart(path: string): SmartFolder | null {
  if (!path.startsWith(SMART_PREFIX)) return null
  try {
    const v = JSON.parse(path.slice(SMART_PREFIX.length)) as SmartFolder
    return typeof v.name === 'string' && typeof v.query === 'string' && typeof v.dir === 'string' ? v : null
  } catch {
    return null
  }
}
