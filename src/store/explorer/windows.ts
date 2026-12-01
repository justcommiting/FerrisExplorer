import type { StateCreator } from 'zustand'
import type { Actions, State } from './state'
import { api } from '@/lib/api'
import { reportError } from './helpers'

export interface WindowsActions {
  openWindow(dir?: string): void
  moveTabToWindow(id?: number): void
  /** Move a tab to insertion point `to` (0..n) among the visible tabs. */
  moveTab(id: number, to: number): void
}

export const createWindowsSlice: StateCreator<State & Actions, [], [], WindowsActions> = (set, get) => ({
  openWindow(dir) {
    api.openWindow(dir ?? get().activeTab().dir).catch((e) => reportError('Could not open a window', e))
  },

  moveTab(id, to) {
    const visible = get().visibleTabs()
    const from = visible.findIndex((t) => t.id === id)
    if (from < 0) return
    const next = [...visible]
    const [tab] = next.splice(from, 1)
    next.splice(to > from ? to - 1 : to, 0, tab)
    set({ tabs: [...next, ...get().tabs.filter((t) => t.split)] })
  },

  moveTabToWindow(id) {
    const tab = get().tabs.find((t) => t.id === (id ?? get().activeTabId))
    if (!tab || tab.split) return
    get().openWindow(tab.dir)
    if (get().visibleTabs().length > 1) get().closeTab(tab.id)
  },
})
