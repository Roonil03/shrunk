import assert from 'node:assert/strict';
import test from 'node:test';
import { createDemoHandler } from '../api/demo.js';

const minute = 60_000;
const start = Date.parse('2026-01-03T12:00:00Z');
const point = { ts: start - minute, value: 2e-7 };
const stored = {
  points: [point], count: 1, rawBytes: 16, compressedBytes: 60,
  updatedAt: start, latestTs: point.ts, codec: 'gorilla',
};
const readAndRefresh = ['archive', 'lease', 'snapshot', 'feed', 'release'];

function setup(overrides = {}) {
  let now = start;
  const calls = [];
  const operations = {
    lease: () => 'lease', snapshot: () => stored, feed: () => [], release: () => {},
    append: () => ({ stored: true }), ...overrides,
  };
  const track = name => async (...args) => {
    calls.push(name);
    return operations[name](...args);
  };
  const handler = createDemoHandler({
    now: () => now,
    read: track('feed'),
    makeArchive: () => {
      calls.push('archive');
      return {
        lease: track('lease'), readSnapshot: track('snapshot'),
        append: track('append'), release: track('release'),
      };
    },
  });

  return {
    calls,
    advance: ms => { now += ms; },
    async request(url = '/api/demo', options = {}) {
      const result = { headers: {} };
      await handler({ method: 'GET', url, ...options }, {
        setHeader: (name, value) => { result.headers[name] = value; },
        status(code) { result.status = code; return this; },
        json(body) { result.body = body; return this; },
      });
      return result;
    },
  };
}

test('ordinary polls and manual requests reuse the same origin snapshot until refresh is eligible', async () => {
  const next = { ts: start + minute, value: 3e-7 };
  let persisted = stored;
  const demo = setup({
    snapshot: () => persisted,
    feed: (_cursor, time) => time === start ? [] : [next],
    append: ({ points }) => {
      assert.deepEqual(points, [next]);
      persisted = { ...stored, points: [point, next], count: 2, latestTs: next.ts };
      return { stored: true };
    },
  });
  const first = await demo.request();
  assert.equal(first.status, 200);
  assert.equal(first.headers['Cache-Control'], 'no-store');
  assert.equal(first.headers['Vercel-CDN-Cache-Control'], 'public, s-maxage=30');

  demo.advance(minute - 1);
  assert.deepEqual(await demo.request('/api/demo?hint=refresh=1&arbitrary=2'), first);
  for (const manual of [await demo.request('/api/demo?refresh=123'), await demo.request('/api/demo', { query: { refresh: '456' } })]) {
    assert.equal(manual.status, 200);
    assert.equal(manual.headers['Vercel-CDN-Cache-Control'], 'no-store');
    assert.deepEqual(manual.body, first.body);
  }
  assert.deepEqual(demo.calls, readAndRefresh);

  demo.advance(1);
  const refreshed = await demo.request('/api/demo?refresh=789');
  assert.equal(refreshed.status, 200);
  assert.deepEqual(refreshed.body.points, [point, next]);
  assert.deepEqual((await demo.request()).body, refreshed.body);
  assert.deepEqual(demo.calls, [...readAndRefresh, 'archive', 'lease', 'snapshot', 'feed', 'append', 'snapshot', 'release']);
});

test('a mixed concurrent burst joins one refresh and cooldown starts when it finishes', async () => {
  const lease = Promise.withResolvers();
  const demo = setup({ lease: () => lease.promise });
  const pending = Array.from({ length: 25 }, (_, i) => demo.request(i % 2 ? `/api/demo?refresh=${i}` : '/api/demo'));
  await Promise.resolve();
  assert.deepEqual(demo.calls, ['archive', 'lease']);

  demo.advance(2 * minute);
  pending.push(demo.request('/api/demo?refresh=later'));
  lease.resolve('lease');
  for (const response of await Promise.all(pending)) {
    assert.equal(response.status, 200);
    assert.deepEqual(response.body.points, [point]);
  }
  demo.advance(minute - 1);
  assert.equal((await demo.request('/api/demo?refresh=again')).status, 200);
  assert.deepEqual(demo.calls, readAndRefresh);
});

test('a denied Redis lease serves the archived snapshot and caches it without touching the feed', async () => {
  const aging = { ...point, ts: start - 9.5 * minute };
  const demo = setup({ lease: () => null, snapshot: () => ({ ...stored, points: [aging], latestTs: aging.ts }) });
  const first = await demo.request('/api/demo?refresh=123');
  assert.equal(first.status, 200);
  assert.equal(first.body.stale, false);

  demo.advance(minute - 1);
  const cached = await demo.request();
  assert.equal(cached.status, 200);
  assert.equal(cached.body.stale, true);
  assert.equal(cached.headers['Vercel-CDN-Cache-Control'], 'no-store');
  assert.deepEqual(cached.body.points, [aging]);
  assert.deepEqual(demo.calls, ['archive', 'lease', 'snapshot']);
});

test('an unavailable archive returns 503 and retries only after the cooldown', async () => {
  let available = false;
  const demo = setup({ snapshot: () => {
    if (!available) throw new Error('Archive unavailable');
    return stored;
  } });
  const unavailable = await demo.request();
  assert.equal(unavailable.status, 503);
  assert.equal(unavailable.headers['Retry-After'], '60');
  assert.equal(unavailable.headers['Vercel-CDN-Cache-Control'], 'no-store');

  available = true;
  demo.advance(minute - 1);
  assert.deepEqual(await demo.request('/api/demo?refresh=123'), unavailable);
  const failedAttempt = ['archive', 'lease', 'snapshot', 'release'];
  assert.deepEqual(demo.calls, failedAttempt);

  demo.advance(1);
  assert.equal((await demo.request()).status, 200);
  assert.deepEqual(demo.calls, [...failedAttempt, ...readAndRefresh]);
});

test('a refresh failure serves a stale warm snapshot during cooldown and stops serving it after prolonged failure', async () => {
  let available = true;
  const demo = setup({ lease: () => {
    if (!available) throw new Error('Archive unavailable');
    return 'lease';
  } });
  assert.equal((await demo.request()).body.stale, false);

  available = false;
  demo.advance(minute);
  const fallback = await demo.request('/api/demo?refresh=123');
  assert.equal(fallback.status, 200);
  assert.equal(fallback.body.stale, true);
  assert.deepEqual(fallback.body.points, [point]);
  assert.deepEqual((await demo.request()).body, fallback.body);
  assert.deepEqual(demo.calls, [...readAndRefresh, 'archive', 'lease']);

  demo.advance(9 * minute);
  assert.equal((await demo.request()).status, 503);
  assert.deepEqual(demo.calls, [...readAndRefresh, 'archive', 'lease', 'archive', 'lease']);
});

test('a cached fallback expires during cooldown without triggering another refresh', async () => {
  let available = true;
  const demo = setup({ lease: () => {
    if (!available) throw new Error('Archive unavailable');
    return 'lease';
  } });
  assert.equal((await demo.request()).status, 200);

  available = false;
  demo.advance(10 * minute - 1000);
  const fallback = await demo.request();
  assert.equal(fallback.status, 200);
  assert.equal(fallback.body.stale, true);
  assert.equal(fallback.headers['Vercel-CDN-Cache-Control'], 'no-store');
  const attempts = [...readAndRefresh, 'archive', 'lease'];
  assert.deepEqual(demo.calls, attempts);

  demo.advance(999);
  assert.deepEqual(await demo.request(), fallback);
  demo.advance(1);
  assert.equal((await demo.request('/api/demo?refresh=expired')).status, 503);
  assert.deepEqual(demo.calls, attempts);

  available = true;
  demo.advance(minute - 1001);
  assert.equal((await demo.request()).status, 503);
  assert.deepEqual(demo.calls, attempts);
  demo.advance(1);
  assert.equal((await demo.request()).status, 200);
  assert.deepEqual(demo.calls, [...attempts, ...readAndRefresh]);
});

test('unsupported methods do not consume the refresh slot', async () => {
  const demo = setup();
  const response = await demo.request('/api/demo?refresh=123', { method: 'POST' });
  assert.equal(response.status, 405);
  assert.equal(response.headers.Allow, 'GET');
  assert.deepEqual(demo.calls, []);
  assert.equal((await demo.request()).status, 200);
  assert.deepEqual(demo.calls, readAndRefresh);
});
