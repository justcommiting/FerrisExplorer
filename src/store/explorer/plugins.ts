import type { StateCreator } from 'zustand'
import type { Actions, State } from './state'
import type { PluginReport } from '@/lib/api'
import type { PluginRequest } from './model'

export interface PluginsState {
  pluginsOpen: boolean
  /** The last load of the plugin folder. Null until the first load. */
  pluginReport: PluginReport | null
  /** A confirmed plugin action, waiting for the user to read its command lines. */
  pluginRequest: PluginRequest | null
}

export const createPluginsSlice: StateCreator<State & Actions, [], [], PluginsState> = () => ({
  pluginsOpen: false,
  pluginReport: null,
  pluginRequest: null,
})
