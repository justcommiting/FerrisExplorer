import { useEffect, useMemo, useState } from 'react'
import { FolderOpen, GitBranch, Loader2 } from 'lucide-react'

import { FileIcon } from '@/components/FileIcon'
import { api, type ContentMatches, type Preview, type VNode } from '@/lib/api'
import { basename, formatFullDate, formatSize, kindLabel } from '@/lib/format'
import { filterValue } from '@/lib/query'
import { cn } from '@/lib/utils'
import { useExplorer } from '@/store/explorer'

const GIT_LABEL: Record<string, [string, string]> = {
  M: ['M · modified', 'text-git-modified'],
  '+': ['A · added', 'text-git-added'],
  U: ['U · untracked', 'text-git-untracked'],
  D: ['D · deleted', 'text-git-deleted'],
  I: ['ignored', 'text-dim'],
}

function Meta({ rows }: { rows: [string, React.ReactNode, string?][] }) {
  return (
    <dl className="m-0 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3.5 gap-y-1.5 text-xs">
      {rows.map(([k, v, cls]) => (
        <div key={k} className="contents">
          <dt className="text-muted-foreground">{k}</dt>
          <dd className={cn('selectable m-0 min-w-0 break-words', cls)}>{v}</dd>
        </div>
      ))}
    </dl>
  )
}

function ContentMatchesView({ path, needle }: { path: string; needle: string }) {
  const id = `${path}|${needle}`
  const [state, setState] = useState<{ id: string; data: ContentMatches | 'error' | null }>({ id: '', data: null })

  useEffect(() => {
    let live = true
    api
      .contentMatches(path, needle)
      .then((data) => live && setState({ id, data }))
      .catch(() => live && setState({ id, data: 'error' }))
    return () => {
      live = false
    }
  }, [id, path, needle])

  const cur = state.id === id ? state.data : null
  if (cur === null) {
    return <div className="text-xs text-dim">Searching inside the file…</div>
  }
  if (cur === 'error') {
    return <div className="text-xs text-dim">This file could not be searched.</div>
  }

  const shown = cur.snippets.length
  const summary =
    cur.matching_lines === 0
      ? 'No matches in this file'
      : `${cur.matching_lines} ${cur.matching_lines === 1 ? 'line' : 'lines'}${shown < cur.matching_lines ? `, first ${shown} shown` : ''}`

  return (
    <section aria-label="Matches" className="flex flex-col gap-2">
      <div className="text-[13px] font-semibold">
        Matches <span className="text-xs font-normal text-muted-foreground">· {summary}</span>
      </div>
      {shown > 0 && (
        <ul className="selectable m-0 flex max-h-72 list-none flex-col gap-1.5 overflow-auto rounded-md border bg-field p-2 font-mono text-[11.5px] leading-relaxed">
          {cur.snippets.map((snip) => (
            <li key={snip.line} className="flex gap-2">
              <span className="w-10 shrink-0 text-right text-dim">{snip.line}</span>
              <span className="min-w-0 break-words text-[#D8D5CE]">
                {snip.before}
                <mark className="rounded-sm bg-primary/30 px-0.5 text-foreground">{snip.matched}</mark>
                {snip.after}
              </span>
            </li>
          ))}
        </ul>
      )}
      {cur.excerpt !== null && (
        <>
          <div className="text-xs font-semibold text-muted-foreground">Extracted text</div>
          <pre className="selectable m-0 max-h-40 overflow-auto rounded-md border bg-field p-2 font-mono text-xs leading-[1.6] whitespace-pre-wrap text-[#D8D5CE]">
            {cur.excerpt || 'No text could be extracted.'}
          </pre>
        </>
      )}
    </section>
  )
}

function ActionButton({ primary, onClick, children }: { primary?: boolean; onClick: () => void; children: React.ReactNode }) {
  return (
    <button
      onClick={onClick}
      className={cn(
        'h-8 rounded-md px-3.5 text-[13px]',
        primary ? 'bg-primary font-semibold text-primary-foreground hover:bg-primary/90' : 'border border-input bg-accent hover:bg-[#2c2c29]',
      )}
    >
      {children}
    </button>
  )
}

function PreviewView({ path }: { path: string }) {
  const [state, setState] = useState<{ path: string; preview: Preview | null }>({ path, preview: null })

  useEffect(() => {
    let live = true
    api
      .preview(path)
      .then((p) => live && setState({ path, preview: p }))
      .catch(() => live && setState({ path, preview: { kind: 'none' } }))
    return () => {
      live = false
    }
  }, [path])

  const p = state.path === path ? state.preview : null
  const box = 'min-h-40 flex-1 overflow-auto rounded-md border bg-field'
  if (!p) {
    return (
      <div className={cn(box, 'grid place-items-center')}>
        <Loader2 className="size-4 animate-spin text-muted-foreground" />
      </div>
    )
  }
  if (p.kind === 'image') {
    return (
      <div className={cn(box, 'grid place-items-center p-3')}>
        <img src={p.data_url} alt="" className="max-h-72 max-w-full object-contain" />
      </div>
    )
  }
  if (p.kind === 'text') {
    return (
      <pre className={cn(box, 'selectable m-0 p-3 font-mono text-xs leading-[1.6] whitespace-pre-wrap text-[#D8D5CE]')}>
        {p.lines.join('\n')}
        {p.truncated && <span className="block text-dim">…</span>}
      </pre>
    )
  }
  return (
    <div className={cn(box, 'grid place-items-center text-xs text-dim')}>No preview for this file type</div>
  )
}

export function DetailsPanel() {
  const tab = useExplorer((s) => s.activeTab())
  const dirSizes = useExplorer((s) => s.dirSizes)
  const calculateDirSizes = useExplorer((s) => s.calculateDirSizes)

  const nodes = useMemo(() => {
    const pool = tab.activeQuery !== null ? tab.results : tab.items
    const sel = new Set(tab.selected)
    return pool.filter((n) => sel.has(n.path))
  }, [tab.activeQuery, tab.results, tab.items, tab.selected])

  const sizeOf = (n: VNode) => (n.is_dir ? dirSizes[n.path] : n.size)
  // The `content:` term of the active search, if any. Its matches are shown in the preview.
  const contentNeedle = useMemo(() => {
    const raw = tab.activeQuery ? filterValue(tab.activeQuery, 'content') : null
    return raw ? raw.replace(/^"(.*)"$/, '$1') : ''
  }, [tab.activeQuery])
  const st = useExplorer.getState

  return (
    <aside aria-label="Preview" className="flex w-80 shrink-0 flex-col gap-3.5 overflow-y-auto border-l bg-card p-4">
      {nodes.length === 0 && (
        <>
          <div className="flex items-start gap-3">
            <div className="grid size-10 shrink-0 place-items-center rounded-lg bg-accent">
              <FolderOpen className="size-5 text-folder" strokeWidth={1.5} />
            </div>
            <div className="min-w-0">
              <div className="text-[15px] font-semibold break-words">{basename(tab.dir) || tab.dir}</div>
              <div className="text-xs text-muted-foreground">
                Folder · {tab.items.length} items
                {typeof dirSizes[tab.dir] === 'number' && ` · ${formatSize(dirSizes[tab.dir] as number)}`}
                {dirSizes[tab.dir] === 'pending' && ' · measuring…'}
              </div>
            </div>
          </div>
          <Meta
            rows={[
              ['Path', <span className="font-mono text-[11.5px]">{tab.dir}</span>],
              ...(tab.git
                ? ([
                    ['Branch', <span className="inline-flex items-center gap-1 font-mono"><GitBranch className="size-3" />{tab.git.branch}</span>, 'text-git-modified'],
                    ['Changes', String(Object.values(tab.git.marks).filter((m) => m !== 'I').length)],
                  ] as [string, React.ReactNode, string?][])
                : []),
            ]}
          />
          <p className="text-xs leading-relaxed text-dim">
            Select a file to preview it. <kbd className="rounded border border-input px-1 font-mono text-[11px]">Space</kbd> hides this panel.
          </p>
        </>
      )}

      {nodes.length === 1 && (() => {
        const n = nodes[0]
        const size = sizeOf(n)
        const mark = tab.git?.marks[n.path]
        const sizeText = n.is_dir
          ? typeof size === 'number' ? formatSize(size) : size === 'pending' ? 'calculating…' : null
          : formatSize(n.size)
        return (
          <>
            <div className="flex items-start gap-3">
              <div className="grid size-10 shrink-0 place-items-center rounded-lg bg-accent">
                <FileIcon node={n} className="size-5" />
              </div>
              <div className="min-w-0">
                <div className="selectable text-[15px] font-semibold [overflow-wrap:anywhere]">{n.name}</div>
                <div className="text-xs text-muted-foreground">
                  {kindLabel(n)}
                  {sizeText && ` · ${sizeText}`}
                </div>
              </div>
            </div>
            <Meta
              rows={[
                ['Modified', formatFullDate(n.modified_at)],
                ['Created', formatFullDate(n.created_at)],
                ...(mark ? ([['Git', GIT_LABEL[mark]?.[0] ?? mark, GIT_LABEL[mark]?.[1]]] as [string, React.ReactNode, string?][]) : []),
                ['Access', <span className="font-mono">{n.readonly ? 'read-only' : 'read/write'}</span>],
                ...(n.is_dir && typeof size !== 'number' && size !== 'pending'
                  ? ([['Size', <button className="text-primary hover:underline" onClick={() => calculateDirSizes([n.path])}>Calculate</button>]] as [string, React.ReactNode, string?][])
                  : []),
                ['Path', <span className="font-mono text-[11.5px]">{n.path}</span>],
              ]}
            />
            {!n.is_dir && <PreviewView key={n.path} path={n.path} />}
            {!n.is_dir && contentNeedle && <ContentMatchesView path={n.path} needle={contentNeedle} />}
            <div className="flex flex-wrap gap-2">
              <ActionButton primary onClick={() => void st().openNode(n)}>Open</ActionButton>
              <ActionButton onClick={() => void st().duplicateSelection()}>Duplicate</ActionButton>
              <ActionButton onClick={() => void st().compressSelection()}>Compress</ActionButton>
            </div>
          </>
        )
      })()}

      {nodes.length > 1 && (
        <>
          <div className="text-[15px] font-semibold">{nodes.length} items selected</div>
          <Meta
            rows={[
              ['Files', String(nodes.filter((n) => !n.is_dir).length)],
              ['Folders', String(nodes.filter((n) => n.is_dir).length)],
              [
                'Size',
                formatSize(nodes.reduce((acc, n) => acc + (typeof sizeOf(n) === 'number' ? (sizeOf(n) as number) : 0), 0)) +
                  (nodes.some((n) => n.is_dir && typeof sizeOf(n) !== 'number') ? ' + folders' : ''),
              ],
            ]}
          />
          <div className="flex flex-wrap gap-2">
            <ActionButton onClick={() => void st().duplicateSelection()}>Duplicate</ActionButton>
            <ActionButton onClick={() => st().set({ prompt: { kind: 'moveTo', initial: tab.dir } })}>Move to…</ActionButton>
          </div>
        </>
      )}
    </aside>
  )
}
