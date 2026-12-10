# SELECT query reference

Use read-only SELECT in the CLI, through the Rust library, or with the
authenticated HTTP service. A series stores points with unique signed 64-bit
Unix millisecond timestamps and IEEE-754 double values.

## Try it

With `shrunk` on your PATH, create two sample series in a temporary database.

```sh
set -eu
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
printf 'timestamp,value\n-1,10.5\n0,12.25\n1000,8\n' > "$work/input.csv"
shrunk ingest "$work/readings.db" --series 'room A' --file "$work/input.csv"
printf 'timestamp,value\n0,11\n500,99\n' > "$work/baseline.csv"
shrunk ingest "$work/readings.db" --series baseline --file "$work/baseline.csv"
```

```sh
shrunk select "$work/readings.db" \
  'SELECT value, timestamp FROM "room A" WHERE value >= 10 ORDER BY timestamp DESC LIMIT 2' --csv
```

```csv
value,timestamp
12.25,0
10.5,-1
```

For the average of the two readings at or after time zero, run this statement
with the same database.

```sql
SELECT AVG(value) FROM "room A" WHERE timestamp >= 0;
```

```csv
avg(value)
10.125
```

## Grammar

```text
[EXPLAIN] SELECT projection FROM series [WHERE expr]
  [ORDER BY timestamp [ASC | DESC]] [LIMIT limit] [;]
[EXPLAIN] SELECT aggregate FROM series [WHERE expr]
  [GROUP BY time_bucket(width)] [LIMIT limit] [;]
[EXPLAIN] SELECT * FROM series LEFT JOIN series USING (timestamp)
  [WHERE expr] [ORDER BY timestamp [ASC | DESC]] LIMIT limit [;]

projection = * | timestamp | value | timestamp,value | value,timestamp
aggregate  = COUNT(*) | SUM(value) | MIN(value) | MAX(value) | AVG(value)
expr       = term [OR term ...]
term       = atom [AND atom ...]
atom       = comparison | (expr)
comparison = timestamp op (signed_integer | 'UTC_timestamp' | ?)
           | value op (finite_number | ?)
op         = = | != | <> | < | <= | > | >=
width      = positive_i64 | ?
limit      = unsigned_decimal_digits | ?
```

- Keywords, columns, and function names are ASCII case-insensitive. Series
  names are case-sensitive. An unquoted name starts with an ASCII letter or
  underscore and continues with ASCII letters, digits, underscores, or dots.
  The dot in `cpu.load` belongs to the name. Double-quote other names and double
  embedded quotes, as in `"room ""A"""`.
- `AND` binds more tightly than `OR`. Use parentheses to change the grouping.
  Each comparison uses a column on the left. Value operands accept decimal and
  exponent notation and must be finite. Stored NaN satisfies only `!=` and
  `<>` against a finite operand. Signed zeros compare equal, and stored
  infinities compare above or below all finite values.
- Timestamp literals accept signed `i64` milliseconds or single-quoted
  `'YYYY-MM-DDTHH:MM:SS[.mmm]Z'` with uppercase `T` and `Z`. Use a valid
  Gregorian date in years 0001–9999 and either zero or exactly three fractional
  digits. Offsets, date-only strings, and leap seconds are rejected.
  `'1970-01-01T00:00:00.000Z'` is zero. Output timestamps are always
  millisecond integers.
- Bind one number per `?` from left to right. Timestamp operands, bucket
  widths, and limits require signed 64-bit integer bindings. A width must
  be positive and a limit must be nonnegative and fit the platform's `usize`.
  Literal limits use decimal digits and must also fit `usize`. Value operands
  accept integers converted to `f64` or finite real numbers. Placeholders
  bind numeric operands only. A `?` in a quoted series name is part of the name.
- A statement can contain up to 64 KiB of UTF-8 text, 64 comparisons,
  32 nested levels of WHERE parentheses, and 66 parameters. These limits include
  statements prefixed with `EXPLAIN`. Executed point and bucket queries can
  materialize up to 16,000,000 rows in Rust and the CLI. HTTP and alignment have
  smaller row limits.

## Point rows and continued pages

`*` from one series returns `timestamp,value`. Point rows default to ascending
timestamp order, even for `SELECT value`. `LIMIT` counts matching rows in scan
order. An existing series with no matches returns zero point rows. A missing
series is an error even with `LIMIT 0`.

For keyset pagination, project the timestamp and use a positive `LIMIT` on
each page. Keep the same filters and order. For the next page, combine the
original WHERE expression with `AND timestamp > ?` for ascending order or
`AND timestamp < ?` for descending order. Bind the last emitted timestamp.
Wrap an original OR expression in parentheses before adding the cursor
comparison. A short page ends the scan of the current data.

Every page reads the data visible when that statement runs. Appends can
appear on later ascending pages. A descending cursor excludes later appends
newer than that cursor. Deletes can remove points from either continuation.
Use the same unchanged `Db` handle for a fixed view across pages.

## Aggregates and buckets

An ungrouped aggregate returns one row, including on empty input. `LIMIT 0`
suppresses that row. The four numeric aggregates ignore stored NaNs.
Infinities participate in floating-point arithmetic, so a sum or average
can produce infinity or arithmetic NaN.

| Aggregate | No matching points | All matching values are NaN |
| --- | --- | --- |
| `COUNT(*)` | 0 | Number of matching points |
| `SUM(value)` | NULL | 0 |
| `MIN(value)`, `MAX(value)`, `AVG(value)` | NULL | NULL |

Group a single aggregate with `GROUP BY time_bucket(width)`. The positive
width is in milliseconds. Bucket starts are integer multiples of the width
from timestamp zero, rounded toward negative infinity for pre-epoch points.
If a start falls below `i64::MIN`, the returned start is `i64::MIN`.
Each row contains the bucket start and its aggregate. Only matching points
contribute. Empty buckets are omitted, and `LIMIT` counts completed buckets
in ascending order.

```sql
SELECT AVG(value) FROM "room A"
WHERE (timestamp < '1970-01-01T00:00:00.000Z' OR value >= 10) AND timestamp >= -1
GROUP BY time_bucket(1000) LIMIT 4;
```

```csv
timestamp,avg(value)
-1000,10.5
0,12.25
```

## Exact timestamp alignment

Use `SELECT * FROM left LEFT JOIN right USING (timestamp)` with an explicit
`LIMIT` from 0 through 4,096 and optional timestamp-only WHERE comparisons.
Both series must exist, including for an empty page. The left series
determines the rows and timestamp order. Each row includes the right value
at that exact timestamp or NULL when the timestamp is missing on the right.

```sql
SELECT * FROM "room A" LEFT JOIN baseline USING (timestamp)
WHERE timestamp >= -1 ORDER BY timestamp DESC LIMIT 3;
```

```csv
timestamp,left_value,right_value
1000,8,null
0,12.25,11
-1,10.5,null
```

The left scan stops when the page is full. The right scan uses the same
timestamp filters within the emitted left page's inclusive timestamp span.
It has a separate cap of 4,096 eligible right points, including points with
no corresponding left timestamp. A 4,097th eligible right point fails the
statement. Narrow the time range or lower the left limit to reduce that span.
For subsequent pages, use the last emitted left timestamp as the cursor.

ASOF alignment is deferred. It requires separate syntax for match direction,
maximum age, and how far the right scan can reach beyond the emitted left page.

## Plans and execution statistics

`EXPLAIN SELECT` validates the SQL and bindings and describes the projection,
scan order, row limit, inclusive timestamp hull, timestamp exclusions, pushed
value filters, and residual Boolean predicates. It also describes the right
scan for alignment or the conditions under which an aggregate can use block
metadata. The planner can describe a missing series because it never opens
or scans a database. It identifies an empty timestamp hull or `LIMIT 0` as a
query that needs no scan.

Time and value metadata can skip blocks. Aggregate metadata can satisfy
whole blocks whose points are all in range and whose residual filter is
proven true. Pushed value filters disable that fast path. A grouped fast
path also needs the whole block in one bucket. `SUM` and `AVG` need a stored
sum, and `MIN` and `MAX` need a block without NaNs.

Executed SELECT returns actual `QueryStats` in Rust and `stats` in HTTP,
including total, visited, decoded, and fast metadata-only blocks, blocks
skipped by time, value, or limit, decoded points and bytes, and the number of
pending points. Alignment sums work across the two scans. The CLI exposes its block
and decoded-point counters with `--explain`.

## CLI

```text
shrunk select <db> '<SELECT statement>' [--params N[,N...]] [--csv] [--explain]
shrunk select <db> 'EXPLAIN SELECT ...' [--params N[,N...]]
```

Pass SQL as one shell argument. `--params` takes one comma-separated list
without spaces. Integers must fit `i64`. A decimal point or exponent marks a
finite real. Omit the flag when there are no placeholders. Output goes to
stdout as space-separated cells, or as CSV with a header in projection order.
Bucket headers start with `timestamp`. Alignment uses
`timestamp,left_value,right_value`. Aggregate headers use lowercase function
notation. NULL prints as `null`. Nonfinite numbers print as `NaN`, `inf`, or
`-inf`. `--explain` writes executed counters to stderr.

For `EXPLAIN SELECT`, supply the usual database path argument. The command
prints a plan to stdout without opening that path. Both `--csv` and
`--explain` are rejected for a plan. CLI errors report a message on stderr and
exit with status 1.

## Rust

```rust
use shrunk::{Db, SelectParam, SelectRows};

fn main() -> shrunk::Result<()> {
    let mut db = Db::new();
    db.write("cpu.load", 1000, 0.5)?;
    let result = db.select("SELECT timestamp FROM cpu.load LIMIT 1")?;
    assert!(matches!(result.rows, SelectRows::Timestamp(ts) if ts == [1000]));

    let result = db.select_with_params(
        "SELECT value, timestamp FROM cpu.load WHERE value >= ? LIMIT ?",
        &[SelectParam::Real(0.5), SelectParam::Integer(1)],
    )?;
    assert!(matches!(result.rows, SelectRows::ValueTimestamp(rows) if rows == [(0.5, 1000)]));
    Ok(())
}
```

`SelectStatement::parse(sql, params)` binds a SELECT for reuse with
`statement.execute(&db)`. For SQL that may begin with `EXPLAIN`, use
`SelectCommand::parse` and handle its `Select` or `Explain` variant.
`statement.plan()` returns a displayable `SelectPlan` without a database.

`SelectResult` contains `rows: SelectRows` and `stats: QueryStats`. Point variants
preserve column order and type. `SelectRows::Aligned` contains `AlignedRow`
values with fields `ts: i64`, `left: f64`, and `right: Option<f64>`. A stored
right NaN is `Some(NaN)`. Scalar and bucket variants include the aggregate
function and use `SelectValue::Count(u64)`, `Number(f64)`, or `Null`.
A scalar has `value: None` with `LIMIT 0` and `Some(SelectValue::Null)` for
a returned NULL cell. Bucket rows are `(i64, SelectValue)` pairs.

Rust reports syntax and binding errors as `Error::InvalidInput`, missing
series as `Error::UnknownSeries`, and exceeded parser or execution budgets
as `Error::Limit`. Storage failures can return `Error::Io` or `Error::Format`.

## HTTP

Send `POST /v1/select` with `Authorization: Bearer <token>` and
`Content-Type: application/json`. The body is an object with required
`sql` text and an optional numeric `params` array, which defaults to empty.
Duplicate and unknown fields are rejected. JSON integer tokens must fit
`i64`. Decimal or exponent notation encodes a real, so `1.0` cannot bind a
timestamp, width, or limit. The body is limited to 1 MiB, and referenced
series names are limited to 1,024 UTF-8 bytes each.

After writing the `room A` sample points to the service with [`POST /v1/write`](Container.md#write-and-query),
run the same projection with bindings.

```sh
curl --fail-with-body http://127.0.0.1:8080/v1/select \
  -H "Authorization: Bearer $SHRUNK_TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"sql":"SELECT value, timestamp FROM \"room A\" WHERE value >= ? ORDER BY timestamp DESC LIMIT ?","params":[10,2]}'
```

The response has `columns` as `["value","timestamp"]`, `rows` as
`[[12.25,0],[10.5,-1]]`, and a `stats` object. Timestamps and counts are JSON
integers. Finite values are JSON numbers. NULL becomes JSON `null` and
nonfinite numbers become the strings `"NaN"`, `"inf"`, or `"-inf"`.

Executed point and bucket statements require an explicit `LIMIT` from 0
through 100,000. Alignment uses its stricter limits. Scalar aggregates can
omit `LIMIT`. An `EXPLAIN SELECT` request returns `{"plan":"…"}` without
entering the database queue. It validates the grammar, parameters, and
series reference lengths. The 100,000-row execution requirement does not
apply to EXPLAIN.

| Status | Error code | Cause |
| --- | --- | --- |
| 400 | `invalid_request` | Malformed JSON, invalid SQL or bindings, invalid series reference length, or missing or excessive HTTP point or bucket limit. Arrays over 66 parameters are rejected during JSON parsing. |
| 401 | `unauthorized` | Missing or invalid bearer token. |
| 404 | `unknown_series` | An executed query references a missing series. |
| 408 | `body_timeout` | The request body did not arrive within 10 seconds. |
| 413 | `body_limit` | The request body exceeds 1 MiB. |
| 413 | `limit_exceeded` | A SQL parser bound or alignment budget was exceeded. |
| 415 | `content_type` | Request content type is missing or unsupported. |
| 500 | `internal_error` | A storage or service operation failed. |
| 503 | `busy` | Service admission or queue limits prevented execution. |

Errors use an `error` object with `code` and `message`. Structured
[`/v1/query` and `/v1/aggregate`](Container.md#write-and-query) are also available.

## SQLite compatibility

shrunk uses its own database format and read-only SQL subset. It cannot open
SQLite files. SQL writes, DDL, comments, aliases, expressions in projections,
multiple statements, subqueries, `OFFSET`, `ORDER BY value`, and joins beyond
exact timestamp left alignment are outside the grammar. Use the existing CLI,
Rust, or HTTP write APIs for ingestion. See the
[CLI and library reference](Info.md) and the
[GitHub Wiki query guide](https://github.com/shrunk-db/shrunk/wiki/Query-language).

To verify the CLI and SQL examples from this file, run
`python3 scripts/check-select-examples.py target/debug/shrunk` after `cargo build`.
