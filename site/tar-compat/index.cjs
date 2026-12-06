'use strict';

const { PassThrough, Writable } = require('node:stream');
const tar = require('tar-v8');

function extract({ sync, ...options }, files) {
  if (sync) return tar.extractSync(options, files);
  if (options.file || options.input) return tar.extract(options, files);

  const input = new PassThrough();
  // tar can stop reading at the end marker while the caller still has padding to send.
  const archive = input.iterator({ destroyOnReturn: false });
  const extraction = tar.extract({ ...options, input: archive }, files).then(() => {
    input.resume();
  });
  const output = new Writable({
    // node-pre-gyp treats close and error as alternative completion events.
    emitClose: false,
    write(chunk, encoding, callback) {
      input.write(chunk, encoding, callback);
    },
    final(callback) {
      input.end();
      extraction.then(() => callback(), callback);
    },
    destroy(error, callback) {
      input.destroy();
      callback(error);
      if (!error) process.nextTick(() => output.emit('close'));
    },
  });
  extraction.catch(error => output.destroy(error));
  return output;
}

function create(options, files, callback) {
  const result = tar.create(options, files);
  if (callback) return result.then(() => callback(), callback);
  return result;
}

// Vercel's optional JavaScript CLI still uses the tar 7 calling conventions.
module.exports = { ...tar, create, c: create, extract, x: extract };
