use std::fmt::{self, Display, Formatter};

use super::{Projection, SelectStatement, TimeBounds, WhereExpr, MAX_ALIGNMENT_RIGHT_POINTS};
use crate::{Agg, Predicate};

/// The scan and remaining work for a parsed SELECT, before inspecting data.
#[derive(Debug)]
pub struct SelectPlan<'a>(pub(super) &'a SelectStatement);

impl Display for SelectPlan<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let query = self.0;
        let right = query.right_series();
        let projection = match (right, &query.projection) {
            (Some(_), _) => "timestamp, left_value, right_value",
            (_, Projection::Timestamp) => "timestamp",
            (_, Projection::Value) => "value",
            (_, Projection::TimestampValue) => "timestamp, value",
            (_, Projection::ValueTimestamp) => "value, timestamp",
            (_, Projection::Aggregate(Agg::Count)) => "count(*)",
            (_, Projection::Aggregate(Agg::Sum)) => "sum(value)",
            (_, Projection::Aggregate(Agg::Min)) => "min(value)",
            (_, Projection::Aggregate(Agg::Max)) => "max(value)",
            (_, Projection::Aggregate(Agg::Avg)) => "avg(value)",
        };
        writeln!(f, "series: {:?}", query.series())?;
        if let Some(right) = right {
            writeln!(f, "left join: {right:?} USING (timestamp)")?;
            writeln!(
                f,
                "right scan: same timestamp filters within the emitted left timestamp span"
            )?;
            writeln!(
                f,
                "right input limit: {MAX_ALIGNMENT_RIGHT_POINTS} points (error on excess)"
            )?;
        }
        if let Some(width) = query.bucket_width {
            writeln!(f, "projection: timestamp, {projection}")?;
            writeln!(
                f,
                "grouping: time_bucket({width} ms), aligned to timestamp 0"
            )?;
        } else {
            writeln!(f, "projection: {projection}")?;
        }
        let scan = if query.descending {
            "timestamp DESC (pending points, then compressed blocks)"
        } else {
            "timestamp ASC (compressed blocks, then pending points)"
        };
        writeln!(f, "scan order: {scan}")?;
        if let Some(limit) = query.limit() {
            writeln!(f, "limit: {limit} rows")?;
        } else {
            writeln!(f, "limit: none")?;
        }
        write!(f, "timestamp hull (inclusive ms): ")?;
        write_bounds(f, TimeBounds::new(query.start, query.end))?;
        writeln!(f, "\ntimestamp exclusions: {:?}", query.excluded)?;
        write!(f, "value filters: ")?;
        write_joined(
            f,
            query.predicates.iter().copied().map(ValueFilter),
            " AND ",
        )?;
        write!(f, "\nresidual filter: ")?;
        write_joined(f, &query.residual, " AND ")?;
        writeln!(f)?;

        if query.limit == Some(0) || query.start > query.end {
            writeln!(f, "aggregate metadata: unused (no scan)")?;
            return f.write_str("per-point work: none");
        }

        let point_action = if let Projection::Aggregate(agg) = query.projection {
            write_metadata_conditions(f, query, agg)?;
            if query.bucket_width.is_some() {
                "aggregate matching points by bucket"
            } else {
                "aggregate matching points"
            }
        } else {
            writeln!(f, "aggregate metadata: unused (point projection)")?;
            if right.is_some() {
                "merge by exact timestamp and output null for missing right values"
            } else {
                "project matching points"
            }
        };
        write!(
            f,
            "per-point work: decode remaining blocks, check filters on decoded and pending points, {point_action}"
        )
    }
}

fn write_metadata_conditions(
    f: &mut Formatter<'_>,
    query: &SelectStatement,
    aggregate: Agg,
) -> fmt::Result {
    if !query.predicates.is_empty() {
        return writeln!(f, "aggregate metadata: disabled by pushed value filters");
    }
    f.write_str("aggregate metadata: requires full block coverage within the hull")?;
    if !query.excluded.is_empty() {
        f.write_str(", no timestamp exclusion within the block")?;
    }
    if !query.residual.is_empty() {
        f.write_str(", residual filter proven true for the whole block")?;
    }
    if query.bucket_width.is_some() {
        f.write_str(", block contained in one bucket")?;
    }
    match aggregate {
        Agg::Sum | Agg::Avg => f.write_str(", stored sum available")?,
        Agg::Min | Agg::Max => f.write_str(", block without NaNs")?,
        Agg::Count => {}
    }
    writeln!(f)
}

fn write_bounds(f: &mut Formatter<'_>, bounds: TimeBounds) -> fmt::Result {
    if bounds.start > bounds.end {
        f.write_str("empty")
    } else {
        write!(f, "[{}, {}]", bounds.start, bounds.end)
    }
}

fn write_joined(
    f: &mut Formatter<'_>,
    items: impl IntoIterator<Item = impl Display>,
    separator: &str,
) -> fmt::Result {
    let mut items = items.into_iter();
    let Some(first) = items.next() else {
        return f.write_str("none");
    };
    write!(f, "{first}")?;
    for item in items {
        write!(f, "{separator}{item}")?;
    }
    Ok(())
}

struct ValueFilter(Predicate);

impl Display for ValueFilter {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let (op, value) = match self.0 {
            Predicate::Gt(v) => (">", v),
            Predicate::Ge(v) => (">=", v),
            Predicate::Lt(v) => ("<", v),
            Predicate::Le(v) => ("<=", v),
            Predicate::Eq(v) => ("=", v),
            Predicate::Ne(v) => ("!=", v),
        };
        write!(f, "value {op} {value:?}")
    }
}

impl Display for WhereExpr {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Time(bounds) if bounds.start > bounds.end => f.write_str("false"),
            Self::Time(bounds) => {
                f.write_str("timestamp in ")?;
                write_bounds(f, *bounds)
            }
            Self::ExcludeTime(ts) => write!(f, "timestamp != {ts}"),
            Self::Value(predicate) => write!(f, "{}", ValueFilter(*predicate)),
            Self::And(children) | Self::Or(children) => {
                let separator = if matches!(self, Self::And(_)) {
                    " AND "
                } else {
                    " OR "
                };
                f.write_str("(")?;
                write_joined(f, children, separator)?;
                f.write_str(")")
            }
        }
    }
}
