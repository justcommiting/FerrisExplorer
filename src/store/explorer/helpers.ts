import { toast } from 'sonner'
import { errorText } from '@/lib/api'
import { basename } from '@/lib/format'
import type { Tab } from './model'

export function reportError(title: string, e: unknown) {
  toast.error(title, { description: errorText(e) })
}

/** Archives are read-only: say so and stop the change before it is asked of the backend. */
export function refuseInArchive(t: Tab, what: string): boolean {
  if (!t.archive) return false
  toast.error(`${what} isn't available inside an archive`, {
    description: 'Archives are read-only. Copy the items out to change them.',
  })
  return true
}

/** "“a.txt”" for one path, "3 items" for several. */
export function describeItems(paths: string[]): string {
  return paths.length === 1 ? `“${basename(paths[0])}”` : `${paths.length} items`
}
