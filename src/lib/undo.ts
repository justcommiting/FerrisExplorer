// Undo and redo for the changes the user makes. Each change records the paths
// it touched, so the reverse can be asked of the backend, which refuses
// anything that would overwrite a file.
import { api, type TrashOutcome } from '@/lib/api'
import { basename, parentOf } from '@/lib/format'

export type Change =
  | { kind: 'rename'; from: string; to: string }
  | { kind: 'createFolder'; path: string }
  /** Moved items as [from, to]. */
  | { kind: 'move'; pairs: [string, string][] }
  /** Copies (or duplicates) made; undo trashes them. Not redoable. */
  | { kind: 'copy'; created: string[] }
  /** Items moved to the Trash; undo restores them. */
  | { kind: 'trash'; paths: string[] }

export interface UndoEntry {
  /** Past tense, without the verb's subject: "rename to “b.txt”". */
  label: string
  change: Change
}

/** Copies are not replayed: the copies may since have been trashed or changed. */
export function isRedoable(change: Change): boolean {
  return change.kind !== 'copy'
}

function failedAny(out: TrashOutcome) {
  if (out.failures.length) throw new Error(out.failures.map(([p, e]) => `${basename(p)}: ${e}`).join('\n'))
}

/** Put the change back the way it was. Throws with the reason when it cannot. */
export async function reverseChange(change: Change): Promise<void> {
  switch (change.kind) {
    case 'rename':
      await api.renamePath(change.to, basename(change.from))
      return
    case 'createFolder': {
      // A folder that has gained contents is no longer ours to remove.
      if ((await api.listDir(change.path)).length) throw new Error(`${basename(change.path)} is not empty`)
      failedAny(await api.trashPaths([change.path]))
      return
    }
    case 'move':
      await api.moveExact(change.pairs.map(([from, to]): [string, string] => [to, from]))
      return
    case 'copy':
      failedAny(await api.trashPaths(change.created))
      return
    case 'trash':
      await api.restoreFromTrash(change.paths)
      return
  }
}

/** Do the change again after it was undone. Only call when `isRedoable`. */
export async function replayChange(change: Change): Promise<void> {
  switch (change.kind) {
    case 'rename':
      await api.renamePath(change.from, basename(change.to))
      return
    case 'createFolder': {
      const parent = parentOf(change.path)
      if (!parent) throw new Error('no parent folder')
      await api.createFolder(parent, basename(change.path))
      return
    }
    case 'move':
      await api.moveExact(change.pairs)
      return
    case 'trash':
      failedAny(await api.trashPaths(change.paths))
      return
    case 'copy':
      return
  }
}
