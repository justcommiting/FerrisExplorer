import { useEffect } from 'react'

import { isMac, runCommand } from '@/commands'
import { useExplorer } from '@/store/explorer'

function typingInField(target: EventTarget | null): boolean {
  const el = target as HTMLElement | null
  if (!el) return false
  return el.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(el.tagName)
}

/** Window-level shortcuts. Row navigation lives in FileList. */
export function useShortcuts() {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const st = useExplorer.getState()
      const conflict = Object.values(st.ops).some((o) => o.conflict && !o.done)
      const modal = st.paletteOpen || st.quickOpenOpen || st.prompt || st.confirmDelete || st.spaceFinderOpen || st.opsPanelOpen || conflict
      const cmd = isMac ? e.metaKey : e.ctrlKey
      const key = e.key.toLowerCase()
      const typing = typingInField(e.target)

      // These work everywhere, including from inside the search box.
      if (cmd && !e.shiftKey && !e.altKey) {
        const global: Record<string, string> = {
          k: '', p: 'quick-open', l: 'location', f: 'search', t: 'new-tab', w: 'close-tab', n: 'new-window',
        }
        if (key in global) {
          e.preventDefault()
          if (key === 'k') st.set({ paletteOpen: !st.paletteOpen, quickOpenOpen: false })
          else if (!modal) runCommand(global[key])
          return
        }
        if (/^[1-9]$/.test(key) && !modal) {
          e.preventDefault()
          st.switchToTabIndex(Number(key) - 1)
          return
        }
      }
      if (modal || typing) return

      const combo = `${cmd ? 'mod+' : ''}${e.shiftKey ? 'shift+' : ''}${e.altKey ? 'alt+' : ''}${key}`
      const map: Record<string, string> = {
        'mod+[': 'back',
        'mod+]': 'forward',
        'alt+arrowleft': 'back',
        'alt+arrowright': 'forward',
        'alt+arrowup': 'parent',
        backspace: 'parent',
        'mod+r': 'refresh',
        f5: st.splitTabId !== null ? 'copy-to-pane' : 'refresh',
        f6: 'move-to-pane',
        f3: 'split',
        'mod+d': 'split',
        enter: 'open',
        f2: 'rename',
        delete: 'delete',
        'mod+backspace': 'delete',
        'mod+delete': 'delete',
        'shift+delete': 'delete-permanently',
        'mod+shift+backspace': 'delete-permanently',
        'mod+a': 'select-all',
        'mod+c': 'copy',
        'mod+x': 'cut',
        'mod+v': 'paste',
        'mod+shift+c': 'copy-path',
        'mod+shift+n': 'new-folder',
        'mod+shift+d': 'duplicate',
        'mod+z': 'undo',
        'mod+shift+z': 'redo',
        'mod+y': 'redo',
        'mod+shift+t': 'terminal',
        'mod+shift+.': 'toggle-hidden',
        'mod+shift+>': 'toggle-hidden',
        'mod+i': 'toggle-details',
        'mod+j': 'jump',
        'mod+shift+f': 'quick-filter',
        '/': 'search',
        ' ': 'toggle-details',
        '?': 'shortcuts',
        'shift+?': 'shortcuts',
      }
      // Vim-style keys take `/` for the quick filter, and Ctrl+d for half a page
      // down in the list (Windows and Linux would otherwise run Split).
      if (st.vimMode && combo === '/') {
        e.preventDefault()
        runCommand('quick-filter')
        return
      }
      if (st.vimMode && !isMac && combo === 'mod+d') return
      // F2 renames one item, or opens bulk rename when several are selected.
      const id = combo === 'f2' && st.activeTab().selected.length > 1 ? 'bulk-rename' : map[combo]
      if (id) {
        e.preventDefault()
        runCommand(id)
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [])
}
