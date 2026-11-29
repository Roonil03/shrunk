import { createArchive } from '../demo/archive.mjs';
import { encodeBatch } from '../demo/codec.mjs';
import { createLiveSnapshotCache, liveSnapshot } from '../demo/live.mjs';

function isManualRefresh(req) {
  if (Object.hasOwn(req.query ?? {}, 'refresh')) return true;
  const queryStart = req.url?.indexOf('?') ?? -1;
  return queryStart !== -1 && new URLSearchParams(req.url.slice(queryStart + 1)).has('refresh');
}

export function createDemoHandler({ makeArchive = createArchive, now = Date.now, read } = {}) {
  const getSnapshot = createLiveSnapshotCache(() => {
    const archive = makeArchive();
    if (!archive) throw new Error('Archive unavailable');
    return liveSnapshot(archive, encodeBatch, { now, read });
  }, { now });

  return async function handler(req, res) {
    res.setHeader('Cache-Control', 'no-store');
    res.setHeader('Vercel-CDN-Cache-Control', 'no-store');
    if (req.method !== 'GET') {
      res.setHeader('Allow', 'GET');
      return res.status(405).json({ error: 'Method not allowed' });
    }
    const manualRefresh = isManualRefresh(req);
    try {
      const snapshot = await getSnapshot();
      // Keep stale snapshots at the origin so the edge cannot extend fallback expiry.
      if (!manualRefresh && snapshot.count && !snapshot.stale) {
        res.setHeader('Vercel-CDN-Cache-Control', 'public, s-maxage=30');
      }
      return res.status(200).json(snapshot);
    } catch {
      res.setHeader('Retry-After', '60');
      return res.status(503).json({ error: 'Live observations are temporarily unavailable' });
    }
  };
}

export default createDemoHandler();
