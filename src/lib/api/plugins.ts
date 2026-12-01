import { invoke } from '@tauri-apps/api/core'

/** A user plugin's `when` rule, as the manifest states it. */
export interface PluginWhen {
  /** Lowercase, without the dot. Empty means any name. */
  extensions: string[]
  kind: 'any' | 'files' | 'dirs'
  min: number
  max: number | null
}

export interface PluginAction {
  id: string
  label: string
  command: string
  when: PluginWhen
  confirm: boolean
  shortcut: string | null
}

export interface PluginPreviewer {
  extensions: string[]
  command: string
  timeout_ms: number
  max_output: number
}

/** One plugin file that loaded. `enabled` holds only while its hash matches the enabled one. */
export interface PluginView {
  file: string
  hash: string
  enabled: boolean
  name: string
  version: string
  description: string
  actions: PluginAction[]
  previewers: PluginPreviewer[]
}

export interface PluginError {
  file: string
  error: string
}

export interface PluginReport {
  dir: string
  plugins: PluginView[]
  errors: PluginError[]
}

/** Which plugin action a run came from. The backend re-checks it against `hash`. */
export interface PluginRunRef {
  file: string
  hash: string
  actionId: string
}

/** The command lines an action would run, from shell.rs planning. */
export interface PluginPlan {
  template: string
  lines: string[]
  confirm: boolean
}

/** Plain text from a plugin previewer. Shown as text, never as HTML. */
export interface PluginPreviewResult {
  plugin: string
  text: string
  truncated: boolean
  error: string | null
  cancelled: boolean
}

export const pluginsApi = {
  loadPlugins: () => invoke<PluginReport>('load_plugins'),
  setPluginEnabled: (file: string, hash: string, enabled: boolean) =>
    invoke<PluginReport>('set_plugin_enabled', { file, hash, enabled }),
  planPluginAction: (file: string, action: string, paths: string[], dir: string) =>
    invoke<PluginPlan>('plan_plugin_action', { file, action, paths, dir }),
  /** Runs a confirmed plugin action under `runId`. `plugin.hash` is the one the user saw. Not added to shell history. */
  runPluginAction: (runId: number, plugin: PluginRunRef, paths: string[], dir: string) =>
    invoke<string[]>('run_plugin_action', { runId, plugin, paths, dir }),
  /** Null when no enabled previewer matches the file. */
  pluginPreview: (path: string, request: number) =>
    invoke<PluginPreviewResult | null>('plugin_preview', { path, request }),
  cancelPluginPreview: (request: number) => invoke<void>('cancel_plugin_preview', { request }),
}
