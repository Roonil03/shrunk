//! Opt-in parallel decode/filter for long filtered aggregates; caller folds in order.

use super::{Block, Error, Point, Predicate, QueryStats, Result};
use std::thread;

const MAX_WORKERS: usize = 4;
const CHUNK_BLOCKS: usize = 8;

pub(super) fn try_fold(
    blocks: &[Block],
    start: i64,
    end: i64,
    pred: Predicate,
    mut fold: impl FnMut(Point),
) -> Result<Option<QueryStats>> {
    let blocks = &blocks[..blocks.partition_point(|b| b.t_min <= end)];
    let workers = thread::available_parallelism()
        .map(|n| n.get().saturating_sub(1).min(MAX_WORKERS))
        .unwrap_or(0);
    if workers < 2 || blocks.len() < CHUNK_BLOCKS * 2 {
        return Ok(None);
    }
    let mut stats = QueryStats::default();
    for round in blocks.chunks(CHUNK_BLOCKS * workers) {
        let batches: Vec<Result<(QueryStats, Vec<Point>)>> = thread::scope(|scope| {
            let hs: Vec<_> = round
                .chunks(CHUNK_BLOCKS)
                .map(|c| scope.spawn(move || decode_chunk(c, start, end, pred)))
                .collect();
            hs.into_iter()
                .map(|h| {
                    h.join()
                        .map_err(|_| Error::Io(std::io::Error::other("worker panic")))?
                })
                .collect()
        });
        for batch in batches {
            let (s, pts) = batch?;
            stats.blocks_visited += s.blocks_visited;
            stats.blocks_skipped_value += s.blocks_skipped_value;
            stats.blocks_decoded += s.blocks_decoded;
            stats.points_decoded += s.points_decoded;
            stats.bytes_decoded += s.bytes_decoded;
            pts.into_iter().for_each(&mut fold);
        }
    }
    Ok(Some(stats))
}

fn decode_chunk(
    blocks: &[Block],
    start: i64,
    end: i64,
    pred: Predicate,
) -> Result<(QueryStats, Vec<Point>)> {
    let (mut s, mut out) = (QueryStats::default(), Vec::new());
    for b in blocks {
        s.blocks_visited += 1;
        if !pred.may_match(b) {
            s.blocks_skipped_value += 1;
            continue;
        }
        let pts = b.decode().map_err(Error::Format)?;
        s.blocks_decoded += 1;
        s.points_decoded += pts.len();
        s.bytes_decoded += b.payload.len();
        out.extend(
            pts.into_iter()
                .filter(|p| p.ts >= start && p.ts <= end && pred.matches(p.value)),
        );
    }
    Ok((s, out))
}
