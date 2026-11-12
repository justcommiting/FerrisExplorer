import { Folder, Plus, Search, X } from 'lucide-react'

import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from '@/components/ui/context-menu'
import { basename } from '@/lib/format'
import { cn } from '@/lib/utils'
import { useExplorer } from '@/store/explorer'

export function TabBar() {
  const allTabs = useExplorer((s) => s.tabs)
  const tabs = allTabs.filter((t) => !t.split)
  const activeTabId = useExplorer((s) => s.activeTabId)
  const setActiveTab = useExplorer((s) => s.setActiveTab)
  const closeTab = useExplorer((s) => s.closeTab)
  const newTab = useExplorer((s) => s.newTab)
  const moveTabToWindow = useExplorer((s) => s.moveTabToWindow)

  return (
    <div role="tablist" aria-label="Tabs" className="flex h-10 shrink-0 items-end gap-0.5 border-b bg-chrome px-3 pt-2">
      {tabs.map((t, i) => {
        const active = t.id === activeTabId
        const searching = t.activeQuery !== null
        const label = searching ? t.activeQuery : basename(t.dir) || t.dir
        const Icon = searching ? Search : Folder
        return (
          <ContextMenu key={t.id}>
          <ContextMenuTrigger
            render={<div />}
            role="tab"
            aria-selected={active}
            title={searching ? `Search: ${t.activeQuery}` : t.dir}
            onMouseDown={(e) => {
              if (e.button === 1) {
                e.preventDefault()
                closeTab(t.id)
              } else if (e.button === 0) setActiveTab(t.id)
            }}
            className={cn(
              'group -mb-px flex h-8 max-w-56 min-w-28 cursor-default items-center gap-2 rounded-t-md px-3.5 transition-colors',
              active
                ? 'border border-b-card bg-card text-foreground shadow-[inset_0_2px_0_var(--primary)]'
                : 'text-muted-foreground hover:bg-accent',
            )}
          >
            <Icon className="size-3.5 shrink-0" strokeWidth={1.6} />
            <span className={cn('truncate', active && 'font-medium', searching && 'font-mono text-xs')}>{label}</span>
            {i < 9 && !active && (
              <span className="ml-auto hidden font-mono text-[10px] text-dim group-hover:inline">{i + 1}</span>
            )}
            {tabs.length > 1 && (
              <button
                aria-label="Close tab"
                onMouseDown={(e) => e.stopPropagation()}
                onClick={() => closeTab(t.id)}
                className={cn(
                  'ml-auto rounded p-0.5 text-muted-foreground hover:bg-accent hover:text-foreground',
                  active ? 'opacity-100' : 'hidden group-hover:block',
                )}
              >
                <X className="size-3" />
              </button>
            )}
          </ContextMenuTrigger>
          <ContextMenuContent className="w-52">
            <ContextMenuItem className="text-[12.5px]" onClick={() => newTab(t.dir)}>Duplicate Tab</ContextMenuItem>
            <ContextMenuItem className="text-[12.5px]" onClick={() => moveTabToWindow(t.id)}>Move to New Window</ContextMenuItem>
            <ContextMenuSeparator />
            <ContextMenuItem className="text-[12.5px]" disabled={tabs.length <= 1} onClick={() => closeTab(t.id)}>Close Tab</ContextMenuItem>
          </ContextMenuContent>
          </ContextMenu>
        )
      })}
      <button
        aria-label="New tab"
        onClick={() => newTab()}
        className="mb-0.5 ml-1 grid size-7.5 place-items-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
      >
        <Plus className="size-3.5" />
      </button>
    </div>
  )
}
