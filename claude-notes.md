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

## Iteration 2 — File list hid files, and re-ranked everything every frame

**The bug.** The file list pushed the plain directory listing through
`filter_and_rank` using the *empty* search query. Filtering and ranking were
therefore no-ops that `sort_items` immediately overwrote — except for the
`truncate(200)`, which **silently hid entries in any directory with more than
200 of them**, keeping an arbitrary 200 chosen by a search heuristic.

Extracted `Tab::display_items` so the listing/search-results choice is one
testable place, and only search results are capped.

**Ranking.** `rank_result` ran *inside* a `sort_by` comparator, so every
comparison re-ran `SystemTime::now()` and allocated a lowercased name, a
lowercased query, and up to three `format!` needles for the word-boundary test
— O(n log n) allocations for an O(n) job. Now:

- `RankContext` hoists the query-wide state (lowered text, reference `now`).
- `sort_by_cached_key` scores each node exactly once.
- The word-boundary test inspects the character preceding each match rather
  than building `" x"` / `"_x"` / `"-x"` needles.
- A test asserts the new sort orders *identically* to the old comparator.

**Crawler.** `walk_dir_search` cloned and re-ranked the whole result set every
20 matches (quadratic); progressive updates are now throttled to 150 ms. It
also called `path.is_dir()` — an extra `stat` that **follows symlinks**, so a
link pointing at an ancestor made the search recurse forever. It now descends
using the directory entry's own file type, as the indexer already did, and
both walkers share one skip-list.

---

## Iteration 3 — Single-pass directory listing

`LocalFileProvider::read_dir` awaited a separate `tokio::fs::symlink_metadata`
per entry — each a round trip through the blocking pool — when the directory
entry it had just read already carried that metadata. All of it ran on the UI
thread under `futures::executor::block_on`.

Measured before/after (warm local SSD, mean of 5, macOS):

| entries | before | after | speedup |
| ---: | ---: | ---: | ---: |
| 100 | 1.86 ms | 0.37 ms | 5.0× |
| 1,000 | 9.46 ms | 1.20 ms | 7.9× |
| 10,000 | 99.36 ms | 12.67 ms | 7.8× |

`Tab::refresh` now calls the synchronous `core::list_dir` and no longer spins
up an executor to await a future that never yields. `node_from_metadata`
becomes the single place a `VNode` is built from filesystem metadata —
`walk_dir_search` had its own copy that reported every file as
`application/octet-stream`.

---

## Iteration 4 — Background results went to the wrong tab

Search batches and folder-scan results were written to
`tabs[active_tab_idx]` — whichever tab was active *when the result arrived*,
not the one that requested it. Switching tabs during a search or scan wrote
one tab's results into another, or dropped them and left the originating tab
spinning on "Scanning…" forever, because `analyzing` was cleared on the wrong
tab.

- `TabId`, assigned at construction and preserved across cloning, so a
  detached tab keeps its identity.
- Search updates and analyzer workers carry the requesting id; lookup spans
  docked *and* detached tabs.
- Freshness rules moved onto `Tab` (`apply_search_results`,
  `apply_scan_result`) so they sit next to the state they guard and are
  testable without standing up the app: a search batch is dropped unless it
  answers the query currently shown; a scan result is dropped unless the tab
  still points at the scanned directory.
- `analyzer_worker: Option<_>` → `Vec<_>`: starting a scan in a second tab
  used to overwrite and abandon the first tab's worker.

---

## Iteration 5 — Displayed dates were wrong

`format_timestamp` derived the calendar date by dividing days-since-epoch by
*average* year and month lengths (365.25, 30.4375). Sampling seven dates, four
were wrong:

| actual | was shown |
| --- | --- |
| 2000-01-01 | **12/30/1999** (a full year out) |
| 1999-03-05 | 03/02/1999 |
| 2025-12-31 | 12/30/2025 |
| 2026-07-28 | 07/26/2026 |

Replaced with Hinnant's `civil_from_days`, exact for the proleptic Gregorian
calendar. Tested against known dates, leap days, year/month boundaries, the
2100 non-leap case, and a round trip over every day from 1970–2040 against the
inverse algorithm. The relative-vs-absolute decision moved into
`format_timestamp_at(secs, now)` so the "Today"/"Yesterday"/"N days ago"
labels are testable without the wall clock — including a clock-skewed future
mtime, which must not underflow.

Dates remain UTC; local time would need a timezone database.

---

## Iteration 6 — Bounded pool for directory sizes

`DirSizeWorker::spawn` started a dedicated `std::thread` **per request**, and
the file list requested a size for every directory row it painted. Opening a
folder with a thousand subdirectories spawned a thousand OS threads at once,
each starting its own recursive walk — thrashing the disk and finishing none
of them sooner. Requests are now queued to four long-lived workers via the
standard `Arc<Mutex<Receiver>>` pattern.

The walk also returned `Ok` unconditionally, so `DirectorySizeState::Failed`
was **unreachable** and an unreadable directory showed a confident "0 B".
`directory_size` now probes the root and reports an error for it, while still
skipping unreadable *subdirectories* so the total remains a best-effort lower
bound. The running total saturates instead of overflowing.

Added `src/testutil.rs` with a self-cleaning `TempDir` that restores
permissions on drop — otherwise the permission-denied test would leave behind
a directory the harness could not remove.

---

## Iteration 7 — Virtualized the file list

`TableBody::row` invokes every row's content closure unconditionally, so the
list built all rows every frame — 10,000 row closures per frame in a
10,000-entry directory, each formatting a size, timestamp and kind label for
something almost always off screen. `TableBody::rows` builds only the visible
rows and pads the scroll area for the rest.

That change alone would have **broken the size column**: requests were issued
from inside the paint loop, so an off-screen directory would never be sized
and sorting by size would never settle. Queueing moved out of the paint loop
into `queue_dir_sizes`, which walks the whole listing; it stays cheap because
the `Calculating` marker means each directory is queued once, and iteration
6's pool bounds how many run at a time.

Verified by source inspection of egui_extras 0.29.1 (`rows` iterates only
`min_row..max_row`) plus a smoke test against a 5,003-entry directory. Not
benchmarked: eframe only repaints on demand, so an idle CPU comparison would
not have measured anything meaningful.

---

## Final state

| Gate | Before | After |
| --- | --- | --- |
| `cargo build` | 5 warnings | clean |
| `cargo test` | 0 tests | **65 passing** |
| `cargo clippy -- -D warnings` | 20 errors | clean |
| `cargo fmt --check` | unformatted | clean |

---

## Remaining findings (not fixed)

Nothing here is a regression from this work; all of it predates it.

1. **Navigation still blocks the UI thread.** Iteration 3 made it ~8× cheaper
   (~13 ms for a 10,000-entry local directory), but a slow or network mount
   will still stall the window. The fix is to load in the background behind a
   loading state. That needs a loader handle on `Tab` — `Tab` must stay
   `Clone` for detached viewports, so an mpsc `Sender` rather than a
   `Receiver` — plus routing by `TabId`, which iteration 4 already put in
   place.

2. **`show_file_list` clones the display vector every frame.** Much less
   pressing now that rendering is virtualized, but the clone is still O(n) in
   the directory size. Wants a cached sorted view invalidated on
   listing/sort/`dir_sizes` change.

3. **Sizing every directory in a listing is eager.** `queue_dir_sizes` covers
   the whole listing so sort-by-size settles, which means browsing into a
   large folder still queues a recursive walk per subdirectory. Bounded by the
   pool, so it no longer harms responsiveness, but it is real I/O. Could be
   made lazy (visible rows only) *except* when sorting by size.

4. **`Tab::refresh` swallows the listing error** (`unwrap_or_default()`), so a
   directory that cannot be read is indistinguishable from an empty one — the
   UI says "This folder is empty." `list_dir` returns a proper error; the call
   site just drops it.

5. **`dir_sizes` grows without bound** as you browse; entries are only removed
   on delete. A long session accumulates one entry per directory ever seen.

6. Minor: `update_node_size` takes `&PathBuf` rather than `&Path`;
   `search_service.rs` is entirely `#[allow(dead_code)]` and unused — either
   wire it up or delete it.
