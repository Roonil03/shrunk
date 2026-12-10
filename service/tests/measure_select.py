#!/usr/bin/env python3
"""Measure authenticated SELECT round trips on a temporary local server."""

import argparse
from contextlib import closing
import http.client
import json
from pathlib import Path
import statistics
import time

if __package__:
    from . import smoke
else:
    import smoke


def measure(connection, name, sql, params, expected, decoded):
    headers = {"Content-Type": "application/json", "Authorization": "Bearer " + smoke.TOKEN}
    body = json.dumps({"sql": sql, "params": params})
    timings = []
    for run in range(330):
        start = time.perf_counter_ns()
        connection.request("POST", "/v1/select", body, headers)
        response = connection.getresponse()
        payload = response.read()
        elapsed = (time.perf_counter_ns() - start) / 1_000
        assert response.status == 200, payload
        result = json.loads(payload)
        assert result["rows"] == expected, result
        stats = result["stats"]
        assert stats["blocks_skipped_time"] == 16 and stats["blocks_skipped_value"] == 32, stats
        assert stats["blocks_decoded"] == decoded, stats
        if run >= 30:
            timings.append(elapsed)
    p95 = sorted(timings)[len(timings) * 95 // 100 - 1]
    print(name, f"p50={statistics.median(timings):.1f} us p95={p95:.1f} us",
          f"rows={len(expected)} bytes={len(payload)}", stats)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    args = parser.parse_args()
    with closing(smoke.Server(str(args.binary.resolve()), None)) as server:
        server.start()
        for first in range(0, 65536, 4096):
            points = [{"ts": ts, "value": (ts // 16384) * 10 + (ts % 32) / 8}
                      for ts in range(first, first + 4096)]
            written = server.request("/v1/write", {"series": "metrics", "points": points})
            assert written == {"written": len(points)}, written

        # Only the last quarter matches. Its first bucket starts before the first match.
        matches = [[ts, 30 + (ts % 32) / 8] for ts in range(49152, 49252)]
        first_bucket = 49152 // 257 * 257
        buckets = [[ts, ts + 257 - max(ts, 49152)]
                   for ts in range(first_bucket, first_bucket + 10 * 257, 257)]
        source = " FROM metrics WHERE timestamp >= ? AND value >= ?"
        params = [16384, 25.0]
        with closing(http.client.HTTPConnection("127.0.0.1", server.port, timeout=30)) as conn:
            measure(conn, "100 points", "SELECT *" + source + " LIMIT ?", params + [100], matches, 1)
            measure(conn, "scalar count", "SELECT count(*)" + source, params, [[16384]], 16)
            measure(conn, "10 bucket counts", "SELECT count(*)" + source + " GROUP BY time_bucket(?) LIMIT ?",
                    params + [257, 10], buckets, 3)


if __name__ == "__main__":
    main()
