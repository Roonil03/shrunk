# Lossless XOR history experiment

This opt-in example tests two ideas from Chimp and Chimp128 on shrunk blocks.
`bucket-xor` stores the first binary64 word verbatim, then XORs each value with
its predecessor. The residual can reuse a saved leading-zero bucket, supply a
new bucket, or supply both a bucket and the width of the residual with trailing
zeros removed. The encoder compares the immediate bit costs. Zero residuals
preserve the saved bucket. Buckets round leading zeros down to one of
`0, 8, 12, 16, 18, 20, 22, 24` so the remaining bits still carry the complete
residual.

`history-xor-128` can also reference one of the preceding 128 values. Its
encoder indexes the current value by its low 14 bits and inspects the newest
matching entry when it is older than the immediate predecessor. It emits the
seven-bit distance and a presence bit, followed by a trimmed residual when
needed. The encoder uses the reference only if the whole token is cheaper than
encoding against the immediate predecessor. A newer entry with the same key
can hide a better earlier match. A selected nonzero residual replaces the
saved leading-zero bucket, so this local comparison cannot guarantee the
smallest stream. The wire grammar and cost decisions are specific to this
experiment. [Liakos, Papakonstantinopoulou, and Kotidis, PVLDB 15 (2022)](https://www.vldb.org/pvldb/vol15/p3058-liakos.pdf)

The history encoder resets a 1 KiB ring of binary64 words and a 16 KiB table of
one-byte slot indices for each block. Its decoder looks up references in the
values already decoded for that block. The adjacent-only variant keeps a
previous word and leading-zero bucket. Predictor clears 64 KiB of value tables
per block. Optimized Gorilla-RLE uses variable scratch for reachable windows,
backtracking steps, and the resulting choices. These values describe the
algorithm state, excluding shared timestamp and payload/output buffers.

Both frame formats are private to the example.

## Reproduce

```sh
gzip -dc tests/fixtures/beijing-pm25-2010.csv.gz > /tmp/shrunk-beijing-pm25.csv
cargo run --release --features research --example history_codec -- \
  --points 100000 --block-size 1024 --repeats 5 --csv /tmp/shrunk-beijing-pm25.csv
cargo test --features research --example history_codec
```

## Results

Linux x86-64, Intel Core i5-8265U, rustc 1.99.1, release LTO. Each synthetic
workload has 100,000 points and uses the shared deterministic generator. The
Beijing row uses all 8,091 records from the checked-in PM2.5 trace. All runs
use 1,024-point blocks and report encoded timestamp and value bytes, including
padding, per input point. The prototype, Gorilla-RLE, and Predictor all use
the same timestamp frame. The `Selected` column measures `Block::build` with
its current gates. Block record headers, CRCs, filesystem I/O, and queries
are outside the benchmark. Every block passed a bitwise round trip before the
timed repetitions.

| Workload | Gorilla-RLE bits/pt | Predictor bits/pt | Selected bits/pt | bucket-xor bits/pt | history-xor-128 bits/pt |
| --- | ---: | ---: | ---: | ---: | ---: |
| Decimal | 27.86 | 12.93 | 19.65 | 27.69 | 15.52 |
| Counter | 8.24 | 2.17 | 2.17 | 14.51 | 14.51 |
| Irregular | 50.29 | 35.35 | 39.57 | 50.11 | 37.95 |
| Oscillating | 66.11 | 41.05 | 41.05 | 66.10 | 66.06 |
| Noise | 58.14 | 59.40 | 58.14 | 58.46 | 58.46 |
| Beijing PM2.5 | 10.78 | 12.20 | 10.78 | 16.46 | 16.50 |

Encode and decode medians from the second release run, in nanoseconds per
point. Both release runs produced the same byte counts. Timing varies with
system load.

| Workload | Gorilla-RLE enc/dec | Predictor enc/dec | Selected enc/dec | bucket-xor enc/dec | history-xor-128 enc/dec |
| --- | ---: | ---: | ---: | ---: | ---: |
| Decimal | 31.7 / 9.9 | 16.5 / 13.1 | 72.5 / 13.7 | 14.6 / 10.7 | 33.4 / 18.1 |
| Counter | 44.9 / 15.1 | 15.5 / 13.7 | 90.4 / 12.2 | 22.1 / 15.6 | 23.9 / 17.2 |
| Irregular | 39.8 / 18.9 | 24.4 / 22.4 | 112.0 / 24.4 | 28.2 / 22.8 | 36.7 / 28.7 |
| Oscillating | 44.3 / 76.1 | 25.6 / 16.8 | 125.1 / 19.4 | 18.6 / 73.2 | 22.3 / 70.0 |
| Noise | 54.3 / 13.4 | 24.9 / 23.8 | 95.6 / 16.3 | 32.2 / 20.6 | 27.6 / 18.2 |
| Beijing PM2.5 | 57.9 / 16.2 | 23.5 / 18.1 | 113.5 / 17.7 | 27.9 / 21.3 | 31.2 / 21.3 |

The 128-value variant reduces payload relative to the current selector by
21.0% on decimal and 4.1% on irregular. Full-block Predictor produces smaller
payloads and finishes both encode and decode faster on those workloads. The
advantage over the selector therefore points to missed opportunities to run
Predictor. Gorilla-RLE delivers the smallest payload on the Beijing fixture
and noise. Predictor delivers the smallest on counter and oscillating. These
results favor retaining history XOR as a research example.

The example tests cover exact float bit patterns including NaN payloads,
signed zeros, infinities, and subnormals. They exercise ring wraparound, live
and evicted references, partial frames, missing leading buckets, invalid
widths, and nonzero padding.
