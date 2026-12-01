import type { StateCreator } from 'zustand'
import type { Actions, State } from './state'
import { api } from '@/lib/api'
import { reportError } from './helpers'

/** The Hide Git-Ignored Files switch. Storage can be blocked, so every access is guarded. */
const HIDE_IGNORED_KEY = 'ferris.hideIgnored'
function loadHideIgnored(): boolean {
  try {
    return localStorage.getItem(HIDE_IGNORED_KEY) === '1'
  } catch {
    return false
  }
}
function saveHideIgnored(on: boolean) {
  try {
    localStorage.setItem(HIDE_IGNORED_KEY, on ? '1' : '0')
  } catch {
    // Not remembered next time; the toggle still works for this session.
  }
}

export interface SettingsState {
  showHidden: boolean
  showDetails: boolean
  /** Vim-style list keys. Off by default; saved in the key preferences. */
  vimMode: boolean
  /** View toggle: hide git-ignored files. Saved in this browser. */
  hideIgnored: boolean
}

export interface SettingsActions {
  setHideIgnored(on: boolean): void
  /** Turn Vim-style keys on or off and save the choice. */
  setVimMode(on: boolean): void
}

export const createSettingsSlice: StateCreator<State & Actions, [], [], SettingsState & SettingsActions> = (set) => ({
  showHidden: false,
  showDetails: true,
  vimMode: false,
  hideIgnored: loadHideIgnored(),

  setVimMode(on) {
    set({ vimMode: on })
    void api.saveKeyPrefs({ vim_mode: on }).catch((e) => reportError('Could not save key settings', e))
  },

  setHideIgnored(on) {
    set({ hideIgnored: on })
    saveHideIgnored(on)
  },
})
