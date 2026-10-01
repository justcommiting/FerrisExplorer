# FerrisExplorer

A fast, keyboard-first file explorer written in Rust ([egui](https://github.com/emilk/egui)),
with a SQLite-backed search index that stays current while the app runs.

## Features

- Tabs, split pane, file preview, and a command palette (`⌘K` / `Ctrl+K`)
- Search across the whole disk from an index, with filters (below)
- Live index: filesystem watchers keep it fresh, and it re-syncs changes made while the app was closed
- Space usage finder for finding what is eating a disk
- Copy / move / duplicate / compress with progress and cancel; git status marks

## Build and run

Requires a stable Rust toolchain.

```sh
cargo run --release
```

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

Deletion is permanent (no trash). Renames and moves refuse to overwrite an existing file, and
the app refuses to recursively delete a filesystem root or your home directory.

## Development

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cargo deny check        # dependency advisories; policy in deny.toml
```

## License

[MIT](LICENSE)
