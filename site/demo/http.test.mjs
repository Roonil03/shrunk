import assert from 'node:assert/strict';
import test from 'node:test';
import { readJsonWithin } from './http.mjs';

test('readJsonWithin accepts a streaming response within the budget', async () => {
  assert.deepEqual(await readJsonWithin(Response.json({ ok: [1, 2] }), 1024, 'too large'), { ok: [1, 2] });
  // Chunks smaller than the JSON text exercise the buffered decoder path.
  const streamed = new Response(new Blob(['{"a":', '1}']), { headers: { 'content-type': 'application/json' } });
  assert.deepEqual(await readJsonWithin(streamed, 1024, 'too large'), { a: 1 });
});

test('readJsonWithin rejects a streaming body beyond the budget mid-read', async () => {
  const big = 'x'.repeat(4097);
  await assert.rejects(readJsonWithin(new Response(big), 4096, 'too large'), /too large/);
  // Exact budget still parses.
  assert.equal(await readJsonWithin(new Response('"' + 'a'.repeat(4094) + '"'), 4096, 'too large'),
    'a'.repeat(4094));
});

test('readJsonWithin rejects an oversized declared Content-Length without reading', async () => {
  const response = { ok: true, headers: { get: name => (name === 'content-length' ? '17' : null) } };
  await assert.rejects(readJsonWithin(response, 16, 'too large'), /too large/);
});

test('readJsonWithin falls back to json() for non-streaming stand-ins', async () => {
  const response = { ok: true, json: async () => ({ result: 7 }) };
  assert.deepEqual(await readJsonWithin(response, 16, 'too large'), { result: 7 });
});
