import type { VNode } from '@/lib/api'
import type { ViewMode, Tab, DirSize } from './model'

/** The layout a tab really shows. Smart folders and searches have no columns, so they show the list. */
export function effectiveView(tab: Tab): ViewMode {
  return tab.view === 'columns' && !tab.smart && tab.activeQuery === null ? 'columns' : 'list'
}

/** Rows a tab should show: search results in rank order, or the sorted listing. */
export function displayItems(
  tab: Tab,
  showHidden: boolean,
  dirSizes: Record<string, DirSize>,
  hideIgnored = false,
): VNode[] {
  const ignored = new Set(tab.ignored)
  const isIgnored = (n: VNode) => ignored.has(n.path) || tab.git?.marks[n.path] === 'I'
  const hideGit = (n: VNode) => !(hideIgnored && isIgnored(n))
  if (tab.activeQuery !== null) return tab.results.filter(hideGit)
  const visible = (showHidden ? tab.items : tab.items.filter((n) => !n.hidden)).filter(hideGit)
  // A folder still streaming in keeps the order it arrived in; it is sorted once complete.
  if (tab.listing !== null) return visible
  const sizeOf = (n: VNode) => {
    const d = n.is_dir ? dirSizes[n.path] : undefined
    return typeof d === 'number' ? d : n.is_dir ? -1 : n.size
  }
  const { col, dir } = tab.sort
  const sign = dir === 'asc' ? 1 : -1
  const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' })
  const kindKey = (n: VNode) => (n.is_dir ? '' : n.name.split('.').pop()?.toLowerCase() ?? '')
  return [...visible].sort((a, b) => {
    // Folders stay above files whichever way the column is sorted.
    if (a.is_dir !== b.is_dir) return a.is_dir ? -1 : 1
    let c = 0
    if (col === 'name') c = collator.compare(a.name, b.name)
    else if (col === 'size') c = sizeOf(a) - sizeOf(b)
    else if (col === 'modified') c = a.modified_at - b.modified_at
    else c = collator.compare(kindKey(a), kindKey(b)) || collator.compare(a.name, b.name)
    return c * sign
  })
}
