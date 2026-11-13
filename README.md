# FerrisExplorer

A fast, keyboard-first file explorer: a Rust core in a [Tauri](https://tauri.app) shell with a React UI,
with a SQLite-backed search index that stays current while the app runs.

## Features

- Tabs, split pane, file preview, and a command palette (`⌘K` / `Ctrl+K`)
- Search across the whole disk from an index, with filters (below)
- Live index: filesystem watchers keep it fresh, and it re-syncs changes made while the app was closed
- Space usage finder for finding what is eating a disk
- Copy / move / duplicate / compress with progress and cancel; git status marks

## Build and run

Requires a stable Rust toolchain and Node.js 20+. On Windows, the WebView2 runtime
(preinstalled on Windows 11) and the MSVC build tools.

```sh
npm install
npm run tauri dev     # development, with hot reload
npm run tauri build   # release bundle in src-tauri/target/release/bundle
```

## Layout

| Path | What lives there |
| --- | --- |
| `src-tauri/src` | Rust core: index, search, watchers, file ops, git. `api.rs` is the command surface; `state.rs` forwards background results to the UI as events |
| `src` | React UI (Vite, Tailwind, shadcn/ui on Base UI). `store/explorer.ts` holds tab and app state; `commands.ts` is the command catalog shared by the palette, menus and shortcuts |

## Searching

Type in the search box. Free text matches names; `key:value` filters combine:

| Filter | Example |
| --- | --- |
| Extension / type | `ext:rs`, `type:pdf` |
| Size | `size:>1.5gb`, `size:<100kb` |
| Modified | `modified:<7d`, `modified:today` |
| Name | `name:"Cargo"` |
| Contents | `content:"TODO"` |
| Git state | `git:modified` |
| Duplicates | `duplicate:true` |
| Current folder only | `here:` |

Unknown or malformed filters are reported rather than silently ignored.

## Data and files

Everything lives in your home directory:

| File | Purpose |
| --- | --- |
| `.ferris_explorer_index.db` | search index (safe to delete; rebuild with *Rebuild Index*) |
| `.ferris_explorer_index.db.corrupt` | a damaged index, moved aside automatically |
| `.ferris_explorer_saved_searches.json`, favorites, etc. | settings |
| `.ferris_explorer_crash.log` | panic reports, including backtraces; attach to bug reports |

Delete moves items to the system Trash (Shift+Delete, or Shift+⌘⌫ on macOS, deletes permanently
with a confirmation). Undo (⌘Z / Ctrl+Z) reverses renames, new folders, moves, copies, duplicates
and trashing; Redo (⇧⌘Z / Ctrl+Y) reapplies them. Undo restores trashed items on Windows and
Linux; on macOS it cannot put them back, so restore those from the Trash in Finder. Permanent
deletes cannot be undone. Renames, moves and undo refuse to overwrite an existing file, and the
app refuses to delete a filesystem root or your home directory, whether to the Trash or for good.

## Development

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cargo deny check        # dependency advisories; policy in deny.toml
```

## License

[MIT](LICENSE)
