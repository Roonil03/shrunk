#!/usr/bin/env python3
"""Exercise the actual HTTP process, either locally or inside its Docker image."""

import argparse
import concurrent.futures
import errno
import http.client
import json
import math
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
import uuid


TOKEN = "smoke-test-secret-" + "a" * 48


def command(*args):
    return subprocess.check_output(args, text=True).strip()


class Server:
    def __init__(self, binary, image):
        self.binary = binary
        self.image = image
        self.temp = tempfile.TemporaryDirectory(prefix="shrunk-service-")
        self.process = None
        self.name = "shrunk-smoke-" + uuid.uuid4().hex[:12]
        self.volume = self.name + "-data"
        self.port = 0
        self.environment = {}
        if image:
            command("docker", "volume", "create", self.volume)

    def start(self):
        if self.image:
            settings = [item for key, value in self.environment.items() for item in ("-e", key + "=" + value)]
            command(
                "docker", "run", "--detach", "--name", self.name,
                "--read-only", "--cap-drop=ALL", "--security-opt=no-new-privileges",
                "--memory=512m", "--cpus=2", "--pids-limit=64",
                "-p", "127.0.0.1::8080", "-v", self.volume + ":/data",
                "-e", "SHRUNK_TOKEN=" + TOKEN, *settings, self.image,
            )
            self.port = int(command("docker", "port", self.name, "8080/tcp").rsplit(":", 1)[1])
        else:
            # Ask the kernel for a free port; only the local test uses this small
            # close/rebind window. Docker allocates its own host port above.
            with socket.socket() as sock:
                sock.bind(("127.0.0.1", 0))
                self.port = sock.getsockname()[1]
            env = dict(os.environ, SHRUNK_TOKEN=TOKEN,
                       SHRUNK_LISTEN=f"127.0.0.1:{self.port}", SHRUNK_DATA_DIR=self.temp.name)
            env.pop("SHRUNK_TOKEN_FILE", None)
            env.pop("SHRUNK_RETENTION_MS", None)
            env.pop("SHRUNK_RETENTION_INTERVAL_MS", None)
            env.pop("SHRUNK_MAX_INFLIGHT_OPERATIONS", None)
            env.pop("SHRUNK_QUEUE_TIMEOUT_MS", None)
            env.pop("SHRUNK_MAX_CONNECTIONS", None)
            env.update(self.environment)
            self.log = open(Path(self.temp.name) / "server.log", "ab")
            self.process = subprocess.Popen([self.binary], env=env, stdout=self.log, stderr=self.log)
        for _ in range(200):
            try:
                self.request("/healthz", auth=False)
                return
            except (OSError, AssertionError):
                time.sleep(0.05)
        raise AssertionError("server did not become healthy")

    def stop(self, crash=False):
        if self.image:
            if crash:
                command("docker", "kill", self.name)
            else:
                command("docker", "stop", "--timeout=60", self.name)
                assert command("docker", "inspect", "--format={{.State.ExitCode}}", self.name) == "0"
            command("docker", "rm", self.name)
        elif self.process:
            self.process.kill() if crash else self.process.terminate()
            self.process.wait(timeout=60)
            if not crash:
                assert self.process.returncode == 0, "graceful shutdown failed"
            self.process = None
            self.log.close()

    def close(self):
        if self.image:
            subprocess.run(["docker", "rm", "-f", self.name], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            command("docker", "volume", "rm", self.volume)
        elif self.process:
            self.stop()
        self.temp.cleanup()

    def request(self, path, body=None, status=200, auth=True, raw=None, content_type="application/json", method=None,
                retry_busy_until=None):
        data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
        request = urllib.request.Request(f"http://127.0.0.1:{self.port}{path}", data=data, method=method)
        if auth:
            request.add_header("Authorization", "Bearer " + TOKEN)
        if data is not None:
            request.add_header("Content-Type", content_type)
        while True:
            timeout = 30
            if retry_busy_until is not None:
                timeout = retry_busy_until - time.monotonic()
                assert timeout > 0, "timed out waiting for retention to release the database"
            try:
                with urllib.request.urlopen(request, timeout=timeout) as response:
                    actual = response.status
                    payload = response.read()
            except urllib.error.HTTPError as error:
                actual = error.code
                payload = error.read()
                if (retry_busy_until is not None and actual == 503
                        and json.loads(payload)["error"]["code"] == "busy"):
                    time.sleep(0.02)
                    continue
            break
        assert actual == status, (path, actual, status, payload)
        return json.loads(payload)


def exercise(server):
    server.start()
    server.request("/v1/series", auth=False, status=401)
    server.request("/v1/checkpoint", {}, auth=False, status=401)
    server.request("/v1/query", raw=b"{", status=400)
    server.request("/v1/query", {}, content_type="text/plain", status=415)
    server.request("/v1/write", raw=b" " * (1024 * 1024 + 1), status=413)
    server.request("/v1/checkpoint", raw=b" " * (1024 * 1024 + 1), status=413)
    server.request("/v1/checkpoint", raw=b"{", status=400)
    server.request("/v1/checkpoint", {"unexpected": True}, status=400)
    server.request("/v1/checkpoint", [], status=400)
    server.request("/v1/checkpoint", {}, content_type="text/plain", status=415)
    assert server.request("/v1/checkpoint", method="POST") == {"checkpointed": True}
    server.request("/v1/query", {"series": "absent"}, status=404)
    points = [{"ts": i, "value": i * 0.5} for i in range(1, 7)]
    assert server.request("/v1/write", {"series": "cpu", "points": points}) == {"written": 6}
    result = server.request("/v1/query", {"series": "cpu", "limit": 2})
    assert result["points"] == points[:2] and result["truncated"]
    assert server.request("/v1/query", {"series": "cpu", "from": 3})["points"] == points[2:]
    assert server.request("/v1/query", {"series": "cpu", "filter": {"op": "gt", "value": 2}})["points"] == points[4:]
    assert server.request("/v1/aggregate", {"series": "cpu", "agg": "sum"})["value"] == 10.5
    # The second point conflicts; the first must not leak from a rejected batch.
    server.request("/v1/write", {"series": "cpu", "points": [{"ts": 7, "value": 7}, {"ts": 7, "value": 8}]}, status=409)
    server.request("/v1/write", {"series": "cpu", "points": [{"ts": 6, "value": 6}]}, status=409)
    server.request("/v1/query", {"series": "cpu", "from": 3, "to": 2}, status=400)
    server.request("/v1/query", {"series": "cpu", "limit": 100001}, status=400)
    server.request("/v1/write", {"series": "", "points": points}, status=400)
    server.request("/v1/query", {"series": "cpu", "typo": True}, status=400)
    assert server.request("/v1/query", {"series": "cpu"})["points"] == points
    # Crash before any checkpoint: all acknowledged writes must replay from WAL.
    server.stop(crash=True)
    server.start()
    assert server.request("/v1/query", {"series": "cpu"})["points"] == points
    assert server.request("/v1/checkpoint", {}) == {"checkpointed": True}
    tail = {"ts": 7, "value": 3.5}
    server.request("/v1/write", {"series": "cpu", "points": [tail]})
    server.stop(crash=True)
    server.start()
    assert server.request("/v1/query", {"series": "cpu"})["points"] == points + [tail]
    # Independent clients share one writer and cannot lose each other's writes.
    def write_series(i):
        request = urllib.request.Request(
            f"http://127.0.0.1:{server.port}/v1/write",
            data=json.dumps({"series": f"worker-{i}", "points": points}).encode(),
            headers={"Authorization": "Bearer " + TOKEN, "Content-Type": "application/json"},
        )
        for attempt in range(5):
            try:
                with urllib.request.urlopen(request, timeout=30) as response:
                    assert response.status == 200, (response.status, response.read())
                    return json.loads(response.read())
            except urllib.error.HTTPError as error:
                with error:
                    payload = error.read()
                # Only this documented pre-execution rejection is safe to
                # retry. Transport failures may have committed the batch.
                if (error.code != 503 or error.headers.get("Retry-After") != "1"
                        or json.loads(payload) != {"error": {"code": "busy", "message": "database busy; retry later"}}
                        or attempt == 4):
                    raise
                time.sleep(1)
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        assert all(result == {"written": 6} for result in pool.map(write_series, range(8)))
    assert server.request("/v1/series")["points"] == 55
    if server.image:
        assert command("docker", "inspect", "--format={{.Config.User}}", server.name) == "10001:10001"
        command("docker", "exec", server.name, "/usr/local/bin/shrunk-server", "healthcheck")
    server.stop()
    server.start()
    assert server.request("/v1/series")["points"] == 55
    server.stop()


def exercise_lifecycle(server):
    server.start()
    routes = ["delete", "delete-series", "retain", "downsample", "rollup"]
    for route in routes:
        server.request("/v1/" + route, {}, auth=False, status=401)
        server.request("/v1/" + route, {"unexpected": True}, status=400)
        server.request("/v1/" + route, {}, content_type="text/plain", status=415)
    # More than two storage blocks; bucket boundaries cut through the blocks.
    points = [{"ts": ts, "value": float(ts)} for ts in range(2500)]
    server.request("/v1/write", {"series": "raw", "points": points})
    server.request("/v1/delete", {"series": "raw"}, status=400)
    assert server.request("/v1/aggregate", {"series": "raw", "agg": "count"})["value"] == 2500
    expected = []
    for start in range(0, 2500, 700):
        values = [p["value"] for p in points if max(137, start) <= p["ts"] <= min(2400, start + 699)]
        expected.append({"ts": start, "value": sum(values) / len(values)})
    request = {"series": "raw", "from": 137, "to": 2400, "interval_ms": 700, "agg": "avg"}
    result = server.request("/v1/downsample", request)
    assert result["points"] == expected and not result["truncated"]
    assert result["stats"]["blocks_decoded"] > 0
    first = server.request("/v1/downsample", dict(request, limit=2))
    assert first["points"] == expected[:2] and first["truncated"] and first["next_from"] == 1400
    second = server.request("/v1/downsample", dict(request, limit=2, **{"from": first["next_from"]}))
    assert second["points"] == expected[2:] and not second["truncated"] and second["next_from"] is None
    for extra in ({"interval_ms": 0}, {"limit": 0}, {"limit": 100001}, {"agg": "bad"}, {"filter": {"op": "gt", "value": 1}}):
        server.request("/v1/downsample", dict(request, **extra), status=400)
    server.request("/v1/downsample", dict(request, series="absent"), status=404)
    rollup = dict(request, target="raw.avg")
    server.request("/v1/rollup", dict(rollup, max_buckets=3), status=413)
    server.request("/v1/query", {"series": "raw.avg"}, status=404)
    assert server.request("/v1/rollup", dict(rollup, max_buckets=4)) == {"series": "raw.avg", "written": 4}
    assert server.request("/v1/query", {"series": "raw.avg"})["points"] == expected
    server.request("/v1/rollup", rollup, status=409)
    server.request("/v1/rollup", dict(rollup, target="raw"), status=409)
    summary = {item["name"]: item for item in server.request("/v1/series")["series"]}
    assert summary["raw"]["blocks"] == 3 and summary["raw.avg"]["blocks"] == 1
    assert summary["raw"]["stored_bytes"] < summary["raw"]["raw_bytes"]
    deleted = server.request("/v1/delete", {"series": "raw", "from": 400, "to": 2200})
    assert deleted == {"points_deleted": 1801, "blocks_dropped": 1, "blocks_rewritten": 2}
    assert server.request("/v1/query", {"series": "raw"})["points"] == points[:400] + points[2201:]
    assert server.request("/v1/delete", {"series": "raw", "from": 2201})["points_deleted"] == 299
    tail = {"ts": 400, "value": -999.0}
    server.request("/v1/write", {"series": "raw", "points": [tail]})
    server.stop(crash=True)
    server.start()
    assert server.request("/v1/query", {"series": "raw"})["points"] == points[:400] + [tail]
    assert server.request("/v1/query", {"series": "raw.avg"})["points"] == expected
    assert server.request("/v1/delete-series", {"series": "raw"}) == {"series_deleted": True, "points_deleted": 401}
    server.request("/v1/query", {"series": "raw"}, status=404)
    server.request("/v1/delete-series", {"series": "raw"}, status=404)
    server.request("/v1/delete", {"series": "raw.avg", "from": 2, "to": 1}, status=400)
    server.request("/v1/write", {"series": "raw", "points": [{"ts": -1, "value": 5}]})
    retained = [{"ts": ts, "value": float(ts)} for ts in [-10, -1, 0, 5, 6, 10]]
    server.request("/v1/write", {"series": "retained", "points": retained})
    response = server.request("/v1/retain", {"now": 10, "window_ms": 5})
    assert response["cutoff"] == 5 and response["points_deleted"] == 5
    assert server.request("/v1/query", {"series": "retained"})["points"] == retained[3:]
    assert server.request("/v1/retain", {"cutoff": 5})["points_deleted"] == 0
    for invalid in ({}, {"now": 10}, {"window_ms": 5}, {"now": 10, "window_ms": 0}, {"cutoff": 0, "now": 10, "window_ms": 5}):
        server.request("/v1/retain", invalid, status=400)
    # Negative epochs, sparse empty buckets, and i64 boundaries are valid JSON.
    extremes = [{"ts": ts, "value": 1} for ts in [-(2**63), -11, -1, 0, 2**63 - 1]]
    server.request("/v1/write", {"series": "extreme", "points": extremes})
    extreme_request = {"series": "extreme", "interval_ms": 2**63 - 1, "agg": "count", "limit": 1}
    page = server.request("/v1/downsample", extreme_request)
    assert page["points"] == [{"ts": -(2**63), "value": 1}] and page["next_from"] == -(2**63) + 1
    server.stop()
    server.start()
    assert server.request("/v1/query", {"series": "retained"})["points"] == retained[3:]
    assert server.request("/v1/query", {"series": "raw"})["points"] == []
    server.stop()


def exercise_select(server):
    server.start()
    path = "/v1/select"
    server.request(path, {}, auth=False, status=401)
    server.request(path, {}, content_type="text/plain", status=415)
    server.request(path, raw=b" " * (1024 * 1024 + 1), status=413)
    server.request(path, {"sql": "SELECT * FROM raw LIMIT 1" + " " * 65536}, status=413)

    points = [{"ts": ts, "value": ts // 1024 + 2.5} for ts in range(-1024, 2048)]
    server.request("/v1/write", {"series": "raw", "points": points})
    result = server.request(path, {
        "sql": "SELECT value, timestamp FROM raw WHERE timestamp >= ? AND value > ? LIMIT ?",
        "params": [0, 3.0, 2],
    })
    assert result["columns"] == ["value", "timestamp"]
    assert result["rows"] == [[3.5, 1024], [3.5, 1025]]
    assert result["stats"]["blocks_skipped_time"] == 1
    assert result["stats"]["blocks_skipped_value"] == 1
    assert result["stats"]["blocks_decoded"] == 1
    assert server.request(path, {"sql": "SELECT timestamp FROM raw ORDER BY timestamp DESC LIMIT 2"})["rows"] == [[2047], [2046]]
    assert server.request(path, {"sql": "SELECT * FROM raw LIMIT 0"})["rows"] == []

    for predicate, expected in (
        ("timestamp = -1 OR timestamp >= 2046 AND value > 3", [[-1], [2046], [2047]]),
        ("(timestamp = -1 OR timestamp >= 2046) AND value > 3", [[2046], [2047]]),
    ):
        sql = f"SELECT timestamp FROM raw WHERE {predicate} LIMIT 4"
        assert server.request(path, {"sql": sql})["rows"] == expected

    server.request("/v1/write", {"series": "second", "points": [
        {"ts": -1, "value": 8}, {"ts": 0, "value": 9}, {"ts": 10, "value": 10},
    ]})
    join = "SELECT * FROM raw LEFT JOIN second USING (timestamp)"
    result = server.request(path, {"sql": join + " WHERE timestamp >= ? ORDER BY timestamp ASC LIMIT ?",
                                   "params": [-1, 3]})
    assert result["columns"] == ["timestamp", "left_value", "right_value"]
    assert result["rows"] == [[-1, 1.5, 8.0], [0, 2.5, 9.0], [1, 2.5, None]]
    assert result["stats"]["blocks_total"] == 3
    server.request(path, {"sql": join + " LIMIT 1"}, auth=False, status=401)
    server.request(path, {"sql": join + " LIMIT 4097"}, status=413)
    server.request(path, {"sql": "SELECT * FROM raw LEFT JOIN absent USING (timestamp) LIMIT 0"}, status=404)
    too_long = "b" * 1025
    server.request(path, {"sql": f"SELECT * FROM raw LEFT JOIN {too_long} USING (timestamp) LIMIT 0"}, status=400)
    server.request(path, {"sql": f"EXPLAIN SELECT * FROM raw LEFT JOIN {too_long} USING (timestamp) LIMIT 0"}, status=400)
    plan = server.request(path, {"sql": "EXPLAIN " + join + " LIMIT 3"})
    assert set(plan) == {"plan"}
    assert 'left join: "second" USING (timestamp)' in plan["plan"]
    assert "right input limit: 4096 points" in plan["plan"]

    buckets = server.request(path, {
        "sql": "SELECT COUNT(*) FROM raw WHERE timestamp >= ? GROUP BY time_bucket(?) LIMIT ?",
        "params": [-10, 600, 3],
    })
    assert buckets["columns"] == ["timestamp", "count(*)"]
    assert buckets["rows"] == [[-600, 10], [0, 600], [600, 600]]
    scalar = server.request(path, {"sql": "SELECT count(*) FROM raw"})
    assert scalar["columns"] == ["count(*)"] and scalar["rows"] == [[len(points)]]
    assert server.request(path, {"sql": "SELECT sum(value) FROM raw WHERE timestamp < -1024"})["rows"] == [[None]]
    assert server.request(path, {"sql": "SELECT avg(value) FROM raw LIMIT 0"})["rows"] == []
    server.request(path, {"sql": "SELECT * FROM absent LIMIT 1"}, status=404)

    before = server.request("/v1/status")["completed_operations"]
    explain = {"sql": "EXPLAIN SELECT * FROM absent WHERE timestamp > ? ORDER BY timestamp DESC",
               "params": [9007199254740993]}
    server.request(path, explain, auth=False, status=401)
    plan = server.request(path, explain)
    assert set(plan) == {"plan"}
    assert 'series: "absent"' in plan["plan"]
    assert "scan order: timestamp DESC" in plan["plan"]
    assert "timestamp hull (inclusive ms): [9007199254740994, 9223372036854775807]" in plan["plan"]
    grouped = server.request(path, {"sql": "EXPLAIN SELECT avg(value) FROM raw GROUP BY time_bucket(?) LIMIT ?",
                                    "params": [500, 2]})["plan"]
    assert "block contained in one bucket, stored sum available" in grouped
    for invalid in ({"sql": "EXPLAIN ANALYZE SELECT * FROM raw LIMIT 1"},
                    {"sql": "EXPLAIN SELECT * FROM raw; DELETE FROM raw"},
                    {"sql": "EXPLAIN SELECT * FROM raw WHERE timestamp < ?", "params": [1.0]},
                    {"sql": "EXPLAIN SELECT * FROM \"" + "x" * 1025 + "\""}):
        server.request(path, invalid, status=400)
    assert server.request("/v1/status")["completed_operations"] == before
    assert server.request(path, {"sql": "SELECT count(*) FROM raw"})["rows"] == scalar["rows"]

    extremes = [{"ts": -(2**63), "value": -0.0}, {"ts": 2**63 - 1, "value": 4}]
    server.request("/v1/write", {"series": "extreme", "points": extremes})
    result = server.request(path, {
        "sql": "SELECT * FROM extreme WHERE timestamp >= ? AND timestamp <= ? LIMIT ?",
        "params": [-(2**63), 2**63 - 1, 100000],
    })
    assert result["columns"] == ["timestamp", "value"]
    assert result["rows"] == [[-(2**63), -0.0], [2**63 - 1, 4.0]]
    assert math.copysign(1.0, result["rows"][0][1]) == -1.0
    server.request("/v1/write", {"series": "dense", "points": [
        {"ts": ts, "value": 1} for ts in range(4097)
    ]})
    dense_join = "SELECT * FROM extreme LEFT JOIN dense USING (timestamp)"
    server.request(path, {"sql": dense_join + " LIMIT 2"}, status=413)
    assert server.request(path, {"sql": dense_join + " LIMIT 1"})["rows"] == [[-(2**63), -0.0, None]]
    server.request("/v1/write", {"series": "large", "points": [{"ts": 1, "value": 1e308}, {"ts": 2, "value": 1e308}]})
    assert server.request(path, {"sql": "SELECT sum(value) FROM large"})["rows"] == [["inf"]]

    value_param = "SELECT value FROM raw WHERE value > ? LIMIT 1"
    for params in (None, {}, "2", [], ["2"], [True], [None], [[2]], [{}], [2**63], [-(2**63) - 1], [2**64], [0, 1], [0] * 67):
        server.request(path, {"sql": value_param, "params": params}, status=400)
    server.request(path, raw=b'{"sql":"SELECT value FROM raw WHERE value > ? LIMIT 1","params":[1e999]}', status=400)
    server.request(path, raw=b'{"sql":"SELECT * FROM raw LIMIT 1","sql":"SELECT * FROM raw LIMIT 1"}', status=400)
    for body in ({}, ["SELECT * FROM raw LIMIT 1", []], {"sql": "SELECT * FROM raw LIMIT 1", "extra": 1},
                 {"sql": "SELECT * FROM raw"}, {"sql": "SELECT count(*) FROM raw GROUP BY time_bucket(1)"},
                 {"sql": "SELECT * FROM raw LIMIT ?", "params": [100001]},
                 {"sql": "SELECT * FROM raw WHERE timestamp > ? LIMIT 1", "params": [2.0]},
                 {"sql": "SELECT * FROM raw LIMIT ?", "params": [1.0]},
                 {"sql": "SELECT * FROM raw LIMIT ?", "params": [-1]},
                 {"sql": "DELETE FROM raw"}, {"sql": "SELECT * FROM raw LIMIT 1; SELECT * FROM raw LIMIT 1"}):
        server.request(path, body, status=400)
    server.stop()


def exercise_retention_policy(server):
    # Policy is disabled by default. Expired values first recover from the WAL.
    server.start()
    now = time.time_ns() // 1_000_000
    future = {"ts": now + 60000, "value": 2.0}
    server.request("/v1/write", {"series": "policy", "points": [{"ts": now - 20000, "value": 1.0}, future]})
    server.stop(crash=True)
    server.environment = {"SHRUNK_RETENTION_MS": "1200", "SHRUNK_RETENTION_INTERVAL_MS": "100"}
    if not server.image:
        # A failed bind must not run the destructive startup sweep.
        with socket.socket() as occupied:
            occupied.bind(("127.0.0.1", 0))
            occupied.listen()
            env = dict(os.environ, SHRUNK_TOKEN=TOKEN,
                       SHRUNK_LISTEN=f"127.0.0.1:{occupied.getsockname()[1]}",
                       SHRUNK_DATA_DIR=server.temp.name)
            env.pop("SHRUNK_TOKEN_FILE", None)
            env.update(server.environment)
            failed = subprocess.run([server.binary], env=env, capture_output=True, timeout=10)
            # libc variants use different text for EADDRINUSE; Rust also
            # includes the platform's numeric OS error in the diagnostic.
            address_in_use = f"(os error {errno.EADDRINUSE})".encode()
            assert failed.returncode != 0 and address_in_use in failed.stderr, failed.stderr
        server.environment = {}
        server.start()
        assert server.request("/v1/query", {"series": "policy"})["points"] == [
            {"ts": now - 20000, "value": 1.0}, future
        ]
        server.stop(crash=True)
        server.environment = {"SHRUNK_RETENTION_MS": "1200", "SHRUNK_RETENTION_INTERVAL_MS": "100"}
    server.start()
    assert server.request("/v1/query", {"series": "policy"})["points"] == [future]
    fresh = {"ts": time.time_ns() // 1_000_000, "value": 3.0}
    server.request("/v1/write", {"series": "aging", "points": [fresh]})
    # The periodic sweep can briefly occupy the only available operation slot.
    deadline = time.monotonic() + 10

    def aging_points():
        return server.request("/v1/query", {"series": "aging"}, retry_busy_until=deadline)["points"]

    assert aging_points() == [fresh]
    while aging_points():
        assert time.monotonic() < deadline, "periodic retention did not expire the sample"
        time.sleep(0.1)
    assert server.request("/v1/query", {"series": "policy"})["points"] == [future]
    if not server.image:
        snapshot = Path(server.temp.name) / "shrunk.db"
        before = snapshot.stat()
        time.sleep(0.35)
        after = snapshot.stat()
        assert (before.st_ino, before.st_mtime_ns) == (after.st_ino, after.st_mtime_ns), "no-op policy rewrote snapshot"
    server.stop(crash=True)
    server.start()
    assert server.request("/v1/query", {"series": "aging"})["points"] == []
    assert server.request("/v1/query", {"series": "policy"})["points"] == [future]
    server.stop()


def raw_status(server):
    with socket.create_connection(("127.0.0.1", server.port), timeout=5) as sock:
        sock.sendall(("GET /v1/status HTTP/1.1\r\nHost: localhost\r\n"
                      "Authorization: Bearer " + TOKEN + "\r\nConnection: close\r\n\r\n").encode())
        response = http.client.HTTPResponse(sock)
        response.begin()
        return response.status, dict(response.getheaders()), response.read()


def admitted_socket(server, minimum_connections):
    # A TCP connect may finish at Docker's forwarder before the server accepts
    # it. A complete keep-alive response confirms that this socket holds a permit.
    deadline = time.monotonic() + 5
    while True:
        sock = socket.create_connection(("127.0.0.1", server.port), timeout=5)
        try:
            sock.sendall(("GET /v1/status HTTP/1.1\r\nHost: localhost\r\n"
                          "Authorization: Bearer " + TOKEN + "\r\nConnection: keep-alive\r\n\r\n").encode())
            with http.client.HTTPResponse(sock) as response:
                response.begin()
                assert response.status == 200, response.status
                assert response.version == 11 and not response.will_close, response.getheaders()
                snapshot = json.loads(response.read())
            assert minimum_connections <= snapshot["active_connections"] <= snapshot["max_connections"], snapshot
            return sock
        except (ConnectionResetError, BrokenPipeError, http.client.RemoteDisconnected):
            # A just-closed readiness/request socket can briefly retain its
            # permit. Retry only transport rejection, never an invalid response.
            sock.close()
            if time.monotonic() >= deadline:
                raise
            time.sleep(0.01)
        except BaseException:
            sock.close()
            raise


def exercise_admission(server):
    server.environment = {"SHRUNK_MAX_CONNECTIONS": "4",
                          "SHRUNK_MAX_INFLIGHT_OPERATIONS": "2",
                          "SHRUNK_QUEUE_TIMEOUT_MS": "250"}
    server.start()
    server.request("/v1/status", auth=False, status=401)
    snapshot = server.request("/v1/status")
    assert snapshot["max_connections"] == 4
    assert snapshot["max_inflight_operations"] == 2
    assert snapshot["queue_timeout_ms"] == 250
    server.request("/v1/write", {"series": "survives", "points": [{"ts": 1, "value": 1}]})
    held = []
    try:
        # Confirm all four permits before probing overflow; then leave partial
        # headers on each keep-alive socket before HTTP authentication/admission.
        for _ in range(4):
            sock = admitted_socket(server, len(held) + 1)
            held.append(sock)
            sock.sendall(b"GET /v1/status HTTP/1.1\r\nHost: localhost\r\n")
        with socket.create_connection(("127.0.0.1", server.port), timeout=5) as overflow:
            try:
                overflow.sendall(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n")
                assert overflow.recv(1) == b"", "overflow socket received an HTTP response"
            except (ConnectionResetError, BrokenPipeError):
                pass
    finally:
        for sock in held:
            sock.close()
    deadline = time.monotonic() + 5
    while True:
        try:
            snapshot = server.request("/v1/status")
            break
        except (OSError, http.client.HTTPException):
            if time.monotonic() >= deadline:
                raise
            time.sleep(0.01)
    assert snapshot["active_connections"] <= 4
    assert snapshot["connection_rejections"] >= 1
    assert snapshot["running_operations"] == 0
    assert snapshot["queued_operations"] == 0
    server.stop()
    server.environment["SHRUNK_MAX_CONNECTIONS"] = "20"
    server.start()
    assert server.request("/v1/query", {"series": "survives"})["points"] == [{"ts": 1, "value": 1.0}]
    held = []
    try:
        # First confirm all sockets, then confirm each body reader has entered
        # its handler. A 100 Continue is emitted when the body is polled, after
        # authentication and HTTP admission, so a probe cannot steal its slot.
        for _ in range(16):
            held.append(admitted_socket(server, len(held) + 1))
        for sock in held:
            sock.sendall(("POST /v1/write HTTP/1.1\r\nHost: localhost\r\n"
                          "Authorization: Bearer " + TOKEN + "\r\nContent-Type: application/json\r\n"
                          "Content-Length: 100\r\nExpect: 100-continue\r\n\r\n").encode())
            with sock.makefile("rb") as response:
                status_line = response.readline()
                assert status_line == b"HTTP/1.1 100 Continue\r\n", status_line
                assert response.readline() == b"\r\n", "unexpected interim response headers"
            sock.sendall(b"{")
        # All sixteen authenticated, incomplete bodies now hold handler slots,
        # leaving the database executor idle and socket headroom for this probe.
        status, headers, payload = raw_status(server)
        assert status == 503, (status, payload)
        assert headers.get("retry-after") == "1", headers
        assert json.loads(payload)["error"]["code"] == "busy"
    finally:
        for sock in held:
            sock.close()
    deadline = time.monotonic() + 5
    while True:
        status, _, payload = raw_status(server)
        if status == 200:
            snapshot = json.loads(payload)
            break
        assert status == 503 and time.monotonic() < deadline
        time.sleep(0.01)
    assert snapshot["http_rejections"] >= 1
    assert snapshot["running_operations"] == 0
    assert snapshot["queued_operations"] == 0
    server.stop()
    server.start()
    assert server.request("/v1/query", {"series": "survives"})["points"] == [{"ts": 1, "value": 1.0}]
    server.stop()


def main():
    parser = argparse.ArgumentParser()
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--binary", type=lambda p: str(Path(p).resolve()))
    source.add_argument("--image")
    scenarios = {"base": exercise, "lifecycle": exercise_lifecycle, "select": exercise_select,
                 "retention": exercise_retention_policy, "admission": exercise_admission}
    parser.add_argument("--scenario", choices=["all", *scenarios], default="all")
    args = parser.parse_args()
    for name, scenario in scenarios.items():
        if args.scenario not in ("all", name):
            continue
        server = Server(args.binary, args.image)
        try:
            scenario(server)
            print("PASS: " + name + " HTTP process, durability, and validation smoke")
        except BaseException:
            if args.image:
                subprocess.run(["docker", "logs", server.name], check=False)
            else:
                log = Path(server.temp.name) / "server.log"
                if log.exists():
                    print(log.read_text())
            raise
        finally:
            server.close()


if __name__ == "__main__":
    main()
