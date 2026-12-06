'use strict';

const assert = require('node:assert/strict');
const { createReadStream, readFileSync } = require('node:fs');
const { link, mkdir, mkdtemp, readFile, rm, writeFile } = require('node:fs/promises');
const { tmpdir } = require('node:os');
const { join } = require('node:path');
const { Readable } = require('node:stream');
const { finished, pipeline } = require('node:stream/promises');
const test = require('node:test');
const { setImmediate, setTimeout } = require('node:timers/promises');
const { createGunzip, gzipSync } = require('node:zlib');
const tar = require('./index.cjs');

test('preserves the archive calls used by the optional Vercel CLI dependencies', async (t) => {
  const root = await mkdtemp(join(tmpdir(), 'shrunk-tar-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const gzip = join(root, 'package.tgz');
  const source = join(root, 'package');
  const streamed = join(root, 'streamed');
  const observed = join(root, 'observed');
  const synced = join(root, 'synced');
  const filtered = join(root, 'filtered');
  await Promise.all([source, streamed, observed, synced, filtered].map(dir => mkdir(dir)));
  await writeFile(join(source, 'payload'), 'archive contents');
  await link(join(source, 'payload'), join(source, 'linked'));

  await new Promise((resolve, reject) => {
    tar.create({ cwd: root, file: gzip, gzip: true }, ['package/payload', 'package/linked'], error => {
      if (error) reject(error);
      else resolve();
    });
  });

  await pipeline(createReadStream(gzip), createGunzip(), tar.extract({ C: streamed, strip: 1 }));
  assert.equal(await readFile(join(streamed, 'payload'), 'utf8'), 'archive contents');

  await t.test('drains archive padding that arrives after the tar end marker', { timeout: 5000 }, async () => {
    const destination = join(root, 'padded');
    await mkdir(destination);
    const archive = await readFile(gzip);
    const body = Readable.from((async function* () {
      yield archive;
      await setTimeout(40);
      yield gzipSync(Buffer.alloc(64 * 1024));
    })());
    await pipeline(body, createGunzip(), tar.extract({ C: destination, strip: 1 }));
    assert.equal(await readFile(join(destination, 'payload'), 'utf8'), 'archive contents');
  });

  const entries = [];
  await pipeline(createReadStream(gzip), tar.extract({ cwd: observed, strip: 1, onentry: entry => entries.push(entry.path) }));
  assert.equal(entries.length, 2);
  assert.equal(await readFile(join(observed, 'linked'), 'utf8'), 'archive contents');

  tar.extract({ file: gzip, cwd: synced, sync: true });
  assert.equal(readFileSync(join(synced, 'package/payload'), 'utf8'), 'archive contents');

  await tar.extract({
    file: gzip,
    cwd: filtered,
    strict: true,
    filter(_path, entry) {
      entry.path = entry.path.replace(/^package\//, 'prefixed/');
      if (entry.type === 'Link') entry.linkpath = entry.linkpath.replace(/^package\//, 'prefixed/');
      return true;
    },
  });
  assert.equal(await readFile(join(filtered, 'prefixed/linked'), 'utf8'), 'archive contents');

  await assert.rejects(
    pipeline(createReadStream(join(root, 'missing.tgz')), tar.extract({ cwd: streamed })),
    { code: 'ENOENT' },
  );

  await t.test('notifies node-pre-gyp once after streaming success or failure', { timeout: 5000 }, async () => {
    const missing = join(root, 'missing-directory');
    for (const [destination, expected] of [[observed, 'close'], [missing, 'CwdError']]) {
      const notifications = [];
      await new Promise(resolve => {
        const callback = error => {
          notifications.push(error?.name ?? 'close');
          resolve();
        };
        createReadStream(gzip).pipe(tar.extract({ cwd: destination }))
          .on('close', callback)
          .on('error', callback);
      });
      await setImmediate();
      assert.deepEqual(notifications, [expected]);
    }
    assert.equal(await readFile(join(observed, 'package/payload'), 'utf8'), 'archive contents');

    await assert.rejects(
      pipeline(createReadStream(gzip), tar.extract({ cwd: missing })),
      { name: 'CwdError' },
    );

    const output = tar.extract({ cwd: observed });
    const completion = finished(output);
    output.destroy();
    await assert.rejects(completion, { code: 'ERR_STREAM_PREMATURE_CLOSE' });
  });
});
