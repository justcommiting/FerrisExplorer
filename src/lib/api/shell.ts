import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'

/** One line of a command's output. `seq` orders lines across the whole run. */
export interface ShellLine {
  seq: number
  err: boolean
  text: string
}

export interface ShellLinesEvent {
  run: number
  inv: number
  /** Lines below this sequence number were dropped on the Rust side and should be dropped here too. */
  first_seq: number
  lines: ShellLine[]
}

export interface ShellExitEvent {
  run: number
  inv: number
  code: number | null
  cancelled: boolean
}

export interface ShellDoneEvent {
  run: number
  cancelled: boolean
  stopped: boolean
}

export const shellApi = {
  planShell: (template: string, paths: string[], dir: string) =>
    invoke<string[]>('plan_shell', { template, paths, dir }),
  /** Starts a run under the id the client picked. Resolves to the command lines that will run. */
  startShell: (runId: number, template: string, paths: string[], dir: string, stopOnError: boolean) =>
    invoke<string[]>('start_shell', { runId, template, paths, dir, stopOnError }),
  cancelShell: () => invoke<void>('cancel_shell'),
  loadShellHistory: () => invoke<string[]>('load_shell_history'),
  pushShellHistory: (command: string) => invoke<string[]>('push_shell_history', { command }),
}

export const shellEvents = {
  onShellLines: (cb: (e: ShellLinesEvent) => void): Promise<UnlistenFn> =>
    listen<ShellLinesEvent>('shell-lines', (e) => cb(e.payload)),
  onShellExit: (cb: (e: ShellExitEvent) => void): Promise<UnlistenFn> =>
    listen<ShellExitEvent>('shell-exit', (e) => cb(e.payload)),
  onShellDone: (cb: (e: ShellDoneEvent) => void): Promise<UnlistenFn> =>
    listen<ShellDoneEvent>('shell-done', (e) => cb(e.payload)),
}
