# FerrisExplorer — improvement log

Iterative pass over the codebase. Each iteration: pick the single
highest-impact improvement, implement it, then gate on
`cargo build` → `cargo test` → `cargo clippy -- -D warnings` → `cargo fmt`.

## Baseline (before iteration 1)

| Gate | State |
| --- | --- |
| `cargo build` | passes, 5 warnings (`f32`/`f64` trait-bound fallback) |
| `cargo test` | **0 tests** |
| `cargo clippy -- -D warnings` | **20 errors** |
| `cargo fmt` | never run — whole tree unformatted |

---

## Iteration 1 — Search query parsing correctness + first test suite

**Why this first.** Search is the app's headline feature and its query parser
was silently wrong. With zero tests, no later refactor could be verified, so
the safety net had to come first.

### Bugs fixed

1. **Operator-precedence bug in `parse_size`** (the big one).

   ```rust
   val.parse::<f64>().unwrap_or(0.0) as u64 * 1_000_000
   ```

   The cast to `u64` binds tighter than `*`, so the fractional part was
   discarded *before* scaling: `size:>1.5mb` meant **1 MB**, `size:>0.5kb`
   meant **0 bytes** (i.e. matched everything).

2. **Malformed filters silently matched everything.** `parse_size` returned
   `unwrap_or(0)`, so `size:>garbage` became `size:>0`. `parse_size` now
   returns `Option<u64>` and an unparseable filter is *dropped* rather than
   applied as a wrong constraint. Also rejects negatives, `nan`, `inf`.

3. **Filter keywords were matched case-sensitively** — found by a test that
   was written expecting the fix. `TYPE:PDF` was not recognised as a filter
   and leaked into the fuzzy-match text, so the query matched nothing. Tokens
   are now lowercased before prefix matching; free text keeps its casing.

4. **Size units disagreed with the UI.** Parsing used decimal (1 MB =
   1_000_000) while `format_size` renders binary (1 MB = 1_048_576), so a file
   shown as "1.2 MB" did not match `size:>1mb`. Parsing is now binary
   throughout, and `kib`/`mib`/`gib`/`tib` are accepted as explicit spellings.

5. **Overflow.** `99999999999tb` wrapped; it now saturates to `u64::MAX`.

### Also added

- Fractional sizes (`1.5gb`) and fractional durations (`1.5d`).
- Duration units `w`/`d`/`h`/`m`/`s` (was `d`/`h`/bare only).
- **25 unit tests** covering size parsing, duration parsing, query parsing,
  filter matching, and ranking order. Tests use a fixed `NOW` constant so age
  assertions don't depend on the wall clock.

### Clippy — 20 → 0

All pre-existing. Notables beyond mechanical fixes:

- `walk_root` took `&PathBuf` and `&Arc<AtomicBool>` → now `&Path` / `&AtomicBool`.
- `IndexWorker::start` took `&PathBuf` → `&Path`.
- Extracted `SpaceHoggerResult` type alias (was a `type_complexity` error).
- Two `collapsible_if` fixes in `handle_keyboard_shortcuts` changed behaviour
  *for the better*: Escape and Ctrl+W are now only **consumed** when they can
  actually act, so they fall through to other widgets otherwise.

### Formatting

`cargo fmt` had never been run, so this commit also normalises the whole tree.
That inflates the diff — subsequent commits will be formatting-clean.

---

## Backlog (candidates for later iterations)

- `Tab::refresh` calls `futures::executor::block_on(read_dir)` **on the UI
  thread**, and `read_dir` awaits `symlink_metadata` serially per entry. Every
  navigation freezes the window for the duration of the directory scan.
- `rank_result` calls `SystemTime::now()` and allocates 3–4 `String`s *per
  comparison*, and it is called from inside a `sort_by` comparator — so it runs
  O(n log n) times instead of O(n). Wants decorate-sort-undecorate.
- `walk_dir_search` clones the entire result vector and re-sorts it every 20
  matches → quadratic behaviour on large result sets.
- Background search results are applied to `tabs[active_tab_idx]` regardless of
  which tab started the search; switching tabs mid-search cross-contaminates.
- `format_timestamp` computes dates with `365.25`/`30.4375` approximations, so
  displayed dates drift from the real calendar date.
- `show_file_list` clones the full item vector plus the whole `dir_sizes` map
  every frame.
