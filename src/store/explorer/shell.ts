import type { StateCreator } from 'zustand'
import type { Actions, State } from './state'
import { api, newRequestId, type PluginRunRef, type ShellDoneEvent, type ShellExitEvent, type ShellLinesEvent } from '@/lib/api'
import type { ShellTarget, ShellInvocation, ShellRunView } from './model'

/** Run ids are picked here, so output that arrives before start_shell returns still matches. */
let shellOpenSeq = 0

function setInvocation(list: ShellInvocation[], inv: number, patch: Partial<ShellInvocation>): ShellInvocation[] {
  const next = [...list]
  while (next.length <= inv) next.push({ command: '', status: 'pending', code: null })
  next[inv] = { ...next[inv], ...patch }
  return next
}

export interface ShellState {
  /** Run Command on Selection: the target while its input is open, saved commands, and the output panel. */
  shellTarget: ShellTarget | null
  shellHistory: string[]
  shellPanelOpen: boolean
  shellRun: ShellRunView | null
}

export interface ShellActions {
  openShell(target: Omit<ShellTarget, 'opened'>): void
  closeShell(): void
  /** Starts the run. Throws, leaving the input open, if the command can't run. A plugin run is not added to history. */
  runShell(template: string, stopOnError: boolean, plugin?: PluginRunRef): Promise<void>
  cancelShell(): void
  closeShellPanel(): void
  onShellLines(e: ShellLinesEvent): void
  onShellExit(e: ShellExitEvent): void
  onShellDone(e: ShellDoneEvent): void
}

export const createShellSlice: StateCreator<State & Actions, [], [], ShellState & ShellActions> = (set, get) => ({
  shellTarget: null,
  shellHistory: [],
  shellPanelOpen: false,
  shellRun: null,

  openShell(target) {
    shellOpenSeq += 1
    set({ shellTarget: { ...target, opened: shellOpenSeq } })
    api
      .loadShellHistory()
      .then((shellHistory) => set({ shellHistory }))
      .catch(() => undefined)
  },

  closeShell() {
    set({ shellTarget: null })
  },

  async runShell(template, stopOnError, plugin) {
    const target = get().shellTarget
    if (!target) return
    const prev = get().shellRun
    if (prev?.status === 'running') throw new Error('A command is already running. Cancel it first.')
    // Unique across windows: one ShellRunner serves them all, and its events reach every window.
    const id = newRequestId()
    set({
      shellRun: { id, tabId: target.tabId, stopOnError, status: 'running', invocations: [], lines: [], firstSeq: 0 },
      shellPanelOpen: true,
    })
    try {
      // A plugin action is re-checked and planned by the backend, and never recorded in history.
      const commands = plugin
        ? await api.runPluginAction(id, plugin, target.paths, target.dir)
        : await api.startShell(id, template, target.paths, target.dir, stopOnError)
      set((st) => {
        if (st.shellRun?.id !== id) return {}
        let invocations = st.shellRun.invocations
        commands.forEach((command, i) => {
          invocations = setInvocation(invocations, i, { command })
        })
        return { shellRun: { ...st.shellRun, invocations } }
      })
    } catch (e) {
      // Nothing started, so the panel goes back to whatever it showed before.
      set({ shellRun: prev, shellPanelOpen: prev !== null })
      throw e
    }
    set({ shellTarget: null })
    if (plugin) return
    api
      .pushShellHistory(template)
      .then((shellHistory) => set({ shellHistory }))
      .catch(() => undefined)
  },

  cancelShell() {
    void api.cancelShell()
  },

  closeShellPanel() {
    set({ shellPanelOpen: false })
  },

  onShellLines(e) {
    const run = get().shellRun
    if (!run || run.id !== e.run) return
    // Lines below first_seq were dropped on the Rust side; drop them here too.
    const base = e.first_seq > run.firstSeq ? run.lines.filter((l) => l.seq >= e.first_seq) : run.lines
    let invocations = run.invocations
    if (invocations[e.inv]?.status !== 'running' && e.lines.length > 0) {
      invocations = setInvocation(invocations, e.inv, { status: 'running' })
    }
    set({
      shellRun: {
        ...run,
        invocations,
        firstSeq: Math.max(run.firstSeq, e.first_seq),
        lines: [...base, ...e.lines.filter((l) => l.seq >= e.first_seq).map((l) => ({ ...l, inv: e.inv }))],
      },
    })
  },

  onShellExit(e) {
    const run = get().shellRun
    if (!run || run.id !== e.run) return
    const status = e.cancelled ? 'cancelled' : e.code === 0 ? 'ok' : 'failed'
    set({ shellRun: { ...run, invocations: setInvocation(run.invocations, e.inv, { status, code: e.code }) } })
  },

  onShellDone(e) {
    const run = get().shellRun
    if (!run || run.id !== e.run) return
    const status = e.cancelled ? 'cancelled' : e.stopped ? 'stopped' : 'done'
    // Commands that never started are marked, so the list doesn't show them as still waiting.
    const invocations = run.invocations.map((i): ShellInvocation =>
      i.status === 'pending' ? { ...i, status: 'skipped' } : i,
    )
    set({ shellRun: { ...run, status, invocations } })
    // A command may have changed files, so show the folder as it is now.
    void get().refresh(run.tabId)
  },
})
