import type { StateCreator } from 'zustand'
import type { Actions, State } from './state'
import type { FocusTarget } from './model'

export interface AppState {
  ready: boolean
  home: string
  drives: string[]
  paletteOpen: boolean
  quickOpenOpen: boolean
  jumpOpen: boolean
  shortcutsOpen: boolean
  focusRequest: { target: FocusTarget; n: number }
  /** The pane and folder row an external drag is over, for the drop highlight. */
  dropHover: { tabId: number; dir: string | null } | null
}

export interface AppActions {
  requestFocus(target: FocusTarget): void
  set(patch: Partial<State>): void
  /** Open the quick filter on the focused folder and move focus into its box. */
  openQuickFilter(): void
}

export const createAppSlice: StateCreator<State & Actions, [], [], AppState & AppActions> = (set, get) => ({
  ready: false,
  home: '',
  drives: [],
  paletteOpen: false,
  quickOpenOpen: false,
  jumpOpen: false,
  shortcutsOpen: false,
  focusRequest: { target: 'list', n: 0 },
  dropHover: null,

  requestFocus(target) {
    set((s) => ({ focusRequest: { target, n: s.focusRequest.n + 1 } }))
  },

  set(patch) {
    set(patch)
  },

  openQuickFilter() {
    const t = get().activeTab()
    get().updateTab(t.id, { filter: t.filter ?? '' })
    get().requestFocus('filter')
  },
})
