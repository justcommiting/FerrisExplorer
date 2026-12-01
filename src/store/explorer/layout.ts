import { toast } from 'sonner'
import type { Actions, State } from './state'
import { api, type Workspace, type WorkspaceTab } from '@/lib/api'
import type { SortColumn, SmartFolder, Tab, Pane } from './model'
import { SMART_PREFIX, encodeSmart, decodeSmart } from './smart'
import { makeTab } from './tabs'

/** Sort columns a saved workspace may name. */
const SORT_COLS: SortColumn[] = ['name', 'size', 'modified', 'kind']

/** Where a restored tab's state goes once its listing has loaded. */
interface Restore {
  colPath: string[]
  names: string[]
}

export interface Layout {
  tabs: Tab[]
  restores: Map<number, Restore>
  activeId: number
  splitId: number | null
  focusedPane: Pane
  /** Tabs whose folder was gone, so opened somewhere else. */
  moved: number
}

/**
 * Rebuild a workspace's tabs. A path that no longer exists opens in its nearest
 * existing ancestor, and is counted in `moved`. Returns null when nothing is left to open.
 */
export async function layoutFrom(ws: Workspace): Promise<Layout | null> {
  const plan: { wt: WorkspaceTab; smart: SmartFolder | null; dir: string; colPath: string[] }[] = []
  for (const wt of ws.tabs) {
    const isRef = wt.path.startsWith(SMART_PREFIX)
    const smart = isRef ? decodeSmart(wt.path) : null
    if (isRef && !smart) continue
    const dir = smart ? smart.dir : wt.path
    if (!dir) continue
    const colPath = !smart && wt.view === 'columns' ? wt.col_path.filter(Boolean) : []
    plan.push({ wt, smart, dir, colPath })
  }
  if (plan.length === 0) return null

  const resolved = await api.resolveRestoreDirs(plan.flatMap((p) => [p.dir, ...p.colPath]))
  let at = 0
  let moved = 0
  let splitSeen = false
  const tabs: Tab[] = []
  const restores = new Map<number, Restore>()
  for (const p of plan) {
    const dir = resolved[at++] ?? p.dir
    // Column folders are kept only up to the first one that is gone.
    const colPath: string[] = []
    let intact = dir === p.dir
    for (const want of p.colPath) {
      const got = resolved[at++]
      if (intact && got === want) colPath.push(want)
      else intact = false
    }
    if (dir !== p.dir || colPath.length !== p.colPath.length) moved++
    const smart = p.smart ? { ...p.smart, dir } : null
    const split: boolean = !splitSeen && p.wt.split
    splitSeen ||= split
    const tab: Tab = {
      ...makeTab(dir),
      history: [smart ? encodeSmart(smart) : dir],
      smart,
      sort: {
        col: SORT_COLS.find((c) => c === p.wt.sort_col) ?? 'name',
        dir: p.wt.sort_dir === 'desc' ? 'desc' : 'asc',
      },
      view: !smart && p.wt.view === 'columns' ? 'columns' : 'list',
      split,
    }
    tabs.push(tab)
    restores.set(tab.id, { colPath, names: p.wt.selected ?? [] })
  }
  // The split pane is never the only tab, and the active one is never the split pane.
  if (tabs.every((t) => t.split)) tabs[0].split = false
  const active = tabs[ws.active] && !tabs[ws.active].split ? tabs[ws.active] : tabs.find((t) => !t.split)!
  const split = tabs.find((t) => t.split) ?? null
  return {
    tabs,
    restores,
    activeId: active.id,
    splitId: split?.id ?? null,
    focusedPane: ws.focused_split && split ? 'split' : 'primary',
    moved,
  }
}

/** Load each restored tab's listing, then put back its column path and selection. */
export async function loadLayout(get: () => State & Actions, tabs: Tab[], restores: Map<number, Restore>) {
  await Promise.all(
    tabs.map(async (t) => {
      await get().navigate(t.smart ? encodeSmart(t.smart) : t.dir, { tabId: t.id, record: false })
      const r = restores.get(t.id)
      if (!r) return
      get().updateTab(t.id, (cur) => {
        const picked = cur.smart ? [] : cur.items.filter((n) => r.names.includes(n.name))
        return {
          colPath: r.colPath,
          selected: picked.map((n) => n.path),
          anchor: picked[0]?.path ?? null,
          cursor: picked[0]?.path ?? null,
        }
      })
    }),
  )
}

export function reportMoved(name: string, moved: number) {
  if (moved === 0) return
  toast(`Some folders in “${name}” no longer exist`, {
    description: 'Opened the nearest folder that still exists.',
  })
}
