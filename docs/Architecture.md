# Architecture

This page names the block layout. Query skipping is checked by the tests named
below, not by this page. For the exact byte layout, see
[Info.md](Info.md#on-disk-format).

## Blocks and codec selection

Each series is an ordered list of immutable blocks, `DEFAULT_BLOCK_POINTS` by default.
When a block fills, shrunk tries eligible codec candidates and keeps the
smallest result, falling back to raw storage when no candidate is smaller:

| codec | id | timestamps | values | good for |
|---|---|---|---|---|
| `gorilla` | 1 | delta-of-delta, variable width | XOR of f64 bit patterns with leading/trailing zero windows | gauges, noisy floats |
| `delta-varint` | 2 | zigzag varint delta | zigzag varint delta, integral values only | counters, IDs, integer metrics |
| `rle` | 3 | start, fixed step, run length | one f64 per run | constants, flat sensors |
| `gorilla-rle` | 4 | delta-of-delta runs | Gorilla XOR | fixed-rate or regular series |
| `dolphin` | 5 | delta-of-delta runs | Gorilla XOR with a skip path for oscillating prefixes | sign-alternating waveforms |
| `predictor` | 6 | delta-of-delta runs | FCM/DFCM bit-pattern prediction plus Gorilla residual | counters, ramps, regular oscillations |
| `raw` | 0 | 16 bytes per point | 8-byte timestamp plus 8-byte f64 | incompressible fallback |

`Block::build` tries `Codec::CANDIDATES` and keeps the smallest result.
Dolphin is skipped unless `DOLPHIN_MIN_SKIP_RATE` is met. The predictor is
skipped unless `predictor_is_promising` accepts a `PREDICTOR_SAMPLE_POINTS`
prefix. Codec discriminants are the on-disk IDs. `tests/spec_contract.rs`
fails if an existing ID changes. The Gorilla-RLE window optimizer is described
in [COMPRESSION.md](COMPRESSION.md#canonical-gorilla-window-path-optimization-2026-11-15).

Every block header also stores:

- `t_min`, `t_max`: time bounds
- `v_min`, `v_max`: value bounds
- `count`: points in the block
- `sum`: total when every value and the accumulated sum are finite
- `has_nan`: disables value and min/max shortcuts when NaN is present

Each block costs `BLOCK_RECORD_OVERHEAD` (58) bytes before its payload. That
is negligible for a `DEFAULT_BLOCK_POINTS` block and noticeable for a
three-point series. `tests/spec_contract.rs` pins the overhead.

Opening a snapshot checks the decoded points against the metadata before
queries and lifecycle operations can use it. V3 validation decodes one block at
a time and keeps the block index in memory. Queries continue to read the
compressed payloads from disk as needed.

## Query path

Checked by `scan_respects_time_and_value_filters` and
`aggregates_match_a_naive_fold` in `tests/integration.rs`. Those tests are the
spec for time skips, value skips, early `--limit`, and metadata aggregates.

## Lifecycle operations

`src/lifecycle.rs` adds explicit range deletion, series deletion, and event-time
retention. Whole deleted blocks are dropped, unchanged blocks retain their
payloads, and partially overlapping blocks are decoded and rebuilt with normal
codec selection. Pending points participate too. Deletion recalculates the last
surviving timestamp so writes remain strictly ordered after a tail is removed.

Fixed-width downsampling streams points and full-block aggregates into one
epoch-aligned bucket at a time. Metadata answers a block only when it lies
entirely inside both the requested time range and one bucket. Materialized
rollups store the resulting points in a new ordinary series; there is no
automatic refresh or special aggregate-state format.

Durable lifecycle changes reuse atomic snapshots. The required order is
checked by `durable_deletion_never_resurrects_wal_points_and_allows_new_appends`
in `tests/lifecycle.rs`. The v3 snapshot and v1 WAL formats remain unchanged.

The HTTP service exposes these operations through its existing authenticated,
serialized writer. Limited downsampling stops after completed buckets, keeping
response allocation bounded; rollup budgets reject excess output before target
creation. Optional service retention uses a wall-clock cutoff on a timer, while
manual retention retains its caller-supplied event-time semantics. Both use
metadata to skip series without expired points, avoiding payload copies and
snapshot rewrites on ordinary no-op ticks.

## See also

- [Info.md](Info.md): CLI, Rust API, v3 file layout, and WAL.
- [Testing.md](Testing.md): tests and reproducible benchmarks.
- [COMPRESSION.md](COMPRESSION.md): measured codec results and research notes.
