import { useEffect, useRef, useState } from 'react'
import { Loader2 } from 'lucide-react'

import { FileIcon } from '@/components/FileIcon'
import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Button } from '@/components/ui/button'
import {
  Command,
  CommandDialog,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
  CommandShortcut,
} from '@/components/ui/command'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { commands, runCommand } from '@/commands'
import { api, type DeleteSummary, type VNode } from '@/lib/api'
import { basename, formatSize, parentOf } from '@/lib/format'
import { useExplorer } from '@/store/explorer'

// ── Command palette (Ctrl+K) ──────────────────────────────────────────────

export function CommandPalette() {
  const open = useExplorer((s) => s.paletteOpen)
  const set = useExplorer((s) => s.set)
  const groups = [...new Set(commands.map((c) => c.group))]

  return (
    <CommandDialog open={open} onOpenChange={(o) => set({ paletteOpen: o })} className="sm:max-w-lg">
      <Command>
      <CommandInput placeholder="Type a command…" />
      <CommandList className="max-h-96">
        <CommandEmpty>No matching command.</CommandEmpty>
        {open &&
          groups.map((g) => (
            <CommandGroup key={g} heading={g}>
              {commands
                .filter((c) => c.group === g && (!c.enabled || c.enabled()))
                .map((c) => (
                  <CommandItem
                    key={c.id}
                    value={`${c.label} ${c.keywords ?? ''}`}
                    onSelect={() => {
                      set({ paletteOpen: false })
                      // Let the dialog close (and release focus) before running.
                      setTimeout(() => runCommand(c.id), 0)
                    }}
                    className="text-[13px]"
                  >
                    {c.label}
                    {c.shortcut && (
                      <CommandShortcut className="rounded border border-input px-1.5 font-mono text-[11px] tracking-normal">
                        {c.shortcut}
                      </CommandShortcut>
                    )}
                  </CommandItem>
                ))}
            </CommandGroup>
          ))}
      </CommandList>
      <div className="flex items-center gap-4 border-t px-3 py-2 text-[11px] text-muted-foreground">
        <span><kbd className="font-mono">↑ ↓</kbd> move</span>
        <span><kbd className="font-mono">Enter</kbd> run</span>
        <span className="ml-auto"><kbd className="font-mono">Ctrl P</kbd> go to file</span>
      </div>
      </Command>
    </CommandDialog>
  )
}

// ── Go to file (Ctrl+P): index-wide lookup ─────────────────────────────────

export function QuickOpen() {
  const open = useExplorer((s) => s.quickOpenOpen)
  const indexExists = useExplorer((s) => s.index.exists)
  const set = useExplorer((s) => s.set)
  const [query, setQuery] = useState('')
  const [results, setResults] = useState<VNode[]>([])
  const [loading, setLoading] = useState(false)
  const gen = useRef(0)

  useEffect(() => {
    if (!open) {
      setQuery('')
      setResults([])
    }
  }, [open])

  useEffect(() => {
    const g = ++gen.current
    if (!query.trim()) {
      setResults([])
      setLoading(false)
      return
    }
    setLoading(true)
    const t = setTimeout(() => {
      api
        .quickSearch(query)
        .then((r) => g === gen.current && setResults(r))
        .catch(() => g === gen.current && setResults([]))
        .finally(() => g === gen.current && setLoading(false))
    }, 120)
    return () => clearTimeout(t)
  }, [query])

  const choose = async (node: VNode) => {
    set({ quickOpenOpen: false })
    const st = useExplorer.getState()
    if (node.is_dir) {
      await st.navigate(node.path)
    } else {
      const parent = parentOf(node.path)
      if (parent) {
        await st.navigate(parent)
        st.setSelection([node.path], node.path, node.path)
      }
    }
  }

  return (
    <CommandDialog
      open={open}
      onOpenChange={(o) => set({ quickOpenOpen: o })}
      title="Go to file"
      description="Search the whole index"
      className="sm:max-w-xl"
    >
      {/* Results are already ranked by Rust, so cmdk must not re-filter. */}
      <Command shouldFilter={false}>
      <CommandInput placeholder={indexExists ? 'Go to file or folder anywhere…' : 'Build the index first (sidebar ↙)'} value={query} onValueChange={setQuery} />
      <CommandList className="max-h-[26rem]">
        {query && !loading && <CommandEmpty>No indexed matches.</CommandEmpty>}
        {loading && results.length === 0 && (
          <div className="flex justify-center py-6">
            <Loader2 className="size-4 animate-spin text-muted-foreground" />
          </div>
        )}
        {results.map((n) => (
          <CommandItem key={n.path} value={n.path} onSelect={() => void choose(n)} className="text-xs">
            <FileIcon node={n} />
            <span className="shrink-0">{n.name}</span>
            <span className="truncate text-[11px] text-muted-foreground">{parentOf(n.path)}</span>
          </CommandItem>
        ))}
      </CommandList>
      </Command>
    </CommandDialog>
  )
}

// ── Text prompts (rename, new folder, move to, save search) ───────────────

const PROMPT_TEXT = {
  rename: { title: 'Rename', action: 'Rename', hint: 'Renaming never overwrites an existing file.' },
  newFolder: { title: 'New folder', action: 'Create', hint: 'Created in the current folder.' },
  moveTo: { title: 'Move to', action: 'Move', hint: 'Destination folder path. ~ expands to your home folder.' },
  saveSearch: { title: 'Save search', action: 'Save', hint: 'Name shown in the sidebar.' },
  extractTo: { title: 'Extract to', action: 'Extract', hint: 'Folder to extract into. The contents go in a new folder named after the archive.' },
} as const

export function PromptDialog() {
  const prompt = useExplorer((s) => s.prompt)
  const set = useExplorer((s) => s.set)
  const submitPrompt = useExplorer((s) => s.submitPrompt)
  const [value, setValue] = useState('')
  const inputRef = useRef<HTMLInputElement>(null)

  useEffect(() => {
    if (!prompt) return
    setValue(prompt.initial)
    // Select the stem only, so typing replaces the name but keeps the extension.
    setTimeout(() => {
      const el = inputRef.current
      if (!el) return
      el.focus()
      const dot = prompt.kind === 'rename' ? prompt.initial.lastIndexOf('.') : -1
      el.setSelectionRange(0, dot > 0 ? dot : prompt.initial.length)
    }, 30)
  }, [prompt])

  const text = prompt ? PROMPT_TEXT[prompt.kind] : PROMPT_TEXT.rename
  return (
    <Dialog open={!!prompt} onOpenChange={(o) => !o && set({ prompt: null })}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{text.title}</DialogTitle>
          <DialogDescription>
            {prompt?.kind === 'rename' ? basename(prompt.path) : text.hint}
          </DialogDescription>
        </DialogHeader>
        <form
          onSubmit={(e) => {
            e.preventDefault()
            void submitPrompt(value)
          }}
          className="grid gap-4"
        >
          <Input ref={inputRef} value={value} spellCheck={false} onChange={(e) => setValue(e.target.value)} />
          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => set({ prompt: null })}>
              Cancel
            </Button>
            <Button type="submit">{text.action}</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}

// ── Delete confirmation ───────────────────────────────────────────────────

/** Deletes at least this big must be confirmed by typing a name. */
const LARGE_FILES = 1000
const LARGE_BYTES = 1024 ** 3

export function DeleteDialog() {
  const paths = useExplorer((s) => s.confirmDelete)
  const set = useExplorer((s) => s.set)
  const deletePermanently = useExplorer((s) => s.deletePermanently)
  const [busy, setBusy] = useState(false)
  const [summary, setSummary] = useState<DeleteSummary | null>(null)
  const [typed, setTyped] = useState('')

  useEffect(() => {
    setSummary(null)
    setTyped('')
    if (!paths) return
    let live = true
    api
      .deleteSummary(paths)
      .then((s) => live && setSummary(s))
      .catch(() => live && setSummary({ files: 0, dirs: 0, bytes: 0, truncated: true }))
    return () => {
      live = false
    }
  }, [paths])

  const single = paths?.length === 1 ? basename(paths[0]) : null
  const large = !!summary && (summary.truncated || summary.files >= LARGE_FILES || summary.bytes >= LARGE_BYTES)
  const phrase = single ?? `delete ${paths?.length ?? 0} items`
  const confirmed = !large || typed.trim() === phrase
  const fileCount = summary ? `${summary.files.toLocaleString()}${summary.truncated ? '+' : ''}` : null

  const confirm = async () => {
    if (!paths || !summary || !confirmed) return
    setBusy(true)
    await deletePermanently(paths)
    setBusy(false)
    set({ confirmDelete: null })
  }

  return (
    <AlertDialog open={!!paths} onOpenChange={(o) => !o && !busy && set({ confirmDelete: null })}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>Delete permanently?</AlertDialogTitle>
          <AlertDialogDescription>
            <span className="font-mono text-foreground">{single ?? `${paths?.length} items`}</span>
            {summary ? (
              <>
                {' · '}
                {formatSize(summary.bytes)}
                {summary.truncated && '+'} · {fileCount} file{summary.files === 1 ? '' : 's'}
              </>
            ) : (
              ' · counting…'
            )}
            . There is no Recycle Bin step, so this cannot be undone.
          </AlertDialogDescription>
        </AlertDialogHeader>
        {paths && paths.length > 1 && (
          <ul className="m-0 max-h-28 list-none overflow-y-auto rounded-md border bg-field p-2 font-mono text-[11px] text-muted-foreground">
            {paths.map((p) => (
              <li key={p} className="truncate">{p}</li>
            ))}
          </ul>
        )}
        {large && (
          <div className="flex flex-col gap-1.5">
            <label htmlFor="confirm-delete" className="text-xs text-muted-foreground">
              Type <code className="rounded bg-field px-1 font-mono text-foreground">{phrase}</code> to confirm
            </label>
            <Input
              id="confirm-delete"
              autoFocus
              value={typed}
              spellCheck={false}
              autoComplete="off"
              onChange={(e) => setTyped(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter') void confirm()
              }}
              className="font-mono"
            />
          </div>
        )}
        <AlertDialogFooter>
          <AlertDialogCancel disabled={busy}>Cancel</AlertDialogCancel>
          <Button
            variant="destructive"
            disabled={busy || !summary || !confirmed}
            onClick={() => void confirm()}
            autoFocus={!large}
          >
            {(busy || !summary) && <Loader2 className="animate-spin" />}
            {summary && summary.files > 1 ? `Delete ${fileCount} files` : 'Delete'}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}
