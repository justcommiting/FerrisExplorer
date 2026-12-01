import type { StateCreator } from 'zustand'
import type { Actions, State } from './state'
import { toast } from 'sonner'
import { errorText, type OpProgress } from '@/lib/api'
import { isRedoable, PartialChangeError, reverseChange, replayChange, type UndoEntry } from '@/lib/undo'

/** Changes kept for undo. */
const UNDO_LIMIT = 100
/** Serialises undo and redo: each one reads and rewrites the stacks. */
let undoBusy = false

export interface UndoState {
  undoStack: UndoEntry[]
  redoStack: UndoEntry[]
  /** Finished operations whose result arrived before the start call returned. */
  doneEarly: Record<number, OpProgress>
}

export interface UndoActions {
  pushUndo(entry: UndoEntry): void
  undo(): Promise<void>
  redo(): Promise<void>
}

export const createUndoSlice: StateCreator<State & Actions, [], [], UndoState & UndoActions> = (set, get) => ({
  undoStack: [],
  redoStack: [],
  doneEarly: {},

  pushUndo(entry) {
    set((s) => ({ undoStack: [...s.undoStack, entry].slice(-UNDO_LIMIT), redoStack: [] }))
  },

  async undo() {
    const { undoStack } = get()
    const entry = undoStack[undoStack.length - 1]
    if (!entry || undoBusy) return
    undoBusy = true
    set({ undoStack: undoStack.slice(0, -1) })
    try {
      await reverseChange(entry.change)
      if (isRedoable(entry.change)) set((s) => ({ redoStack: [...s.redoStack, entry] }))
      toast(`Undid ${entry.label}`)
    } catch (e) {
      if (e instanceof PartialChangeError) {
        // What did get undone can be redone; what is left stays to be undone.
        set((s) => ({
          undoStack: [...s.undoStack, { ...entry, change: e.rest }],
          redoStack: isRedoable(e.done) ? [...s.redoStack, { ...entry, change: e.done }] : s.redoStack,
        }))
        toast.error(`Only part of ${entry.label} was undone`, { description: e.message })
      } else {
        // Nothing was undone, so the entry goes back whole and can be retried.
        set((s) => ({ undoStack: [...s.undoStack, entry] }))
        toast.error(`Can't undo ${entry.label}`, { description: errorText(e) })
      }
    } finally {
      undoBusy = false
      for (const t of get().tabs) void get().refresh(t.id)
    }
  },

  async redo() {
    const { redoStack } = get()
    const entry = redoStack[redoStack.length - 1]
    if (!entry || undoBusy) return
    undoBusy = true
    set({ redoStack: redoStack.slice(0, -1) })
    try {
      await replayChange(entry.change)
      set((s) => ({ undoStack: [...s.undoStack, entry] }))
      toast(`Redid ${entry.label}`)
    } catch (e) {
      if (e instanceof PartialChangeError) {
        // What did get redone can be undone; what is left stays to be redone.
        set((s) => ({
          redoStack: [...s.redoStack, { ...entry, change: e.rest }],
          undoStack: [...s.undoStack, { ...entry, change: e.done }],
        }))
        toast.error(`Only part of ${entry.label} was redone`, { description: e.message })
      } else {
        set((s) => ({ redoStack: [...s.redoStack, entry] }))
        toast.error(`Can't redo ${entry.label}`, { description: errorText(e) })
      }
    } finally {
      undoBusy = false
      for (const t of get().tabs) void get().refresh(t.id)
    }
  },
})
