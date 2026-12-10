use std::fmt;

use axum::{extract::State, Json};
use serde::de::{self, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;
use serde_json::{json, Value};
use shrunk::{
    Agg, SelectCommand, SelectParam, SelectResult, SelectRows, SelectStatement, SelectValue,
};

use crate::{check_ref, stats_json, ApiError, AppState, Body, MAX_QUERY};

pub(super) struct SelectReq {
    sql: String,
    params: Params,
}

#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "lowercase")]
enum Field {
    Sql,
    Params,
}

impl<'de> Deserialize<'de> for SelectReq {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Object;
        impl<'de> Visitor<'de> for Object {
            type Value = SelectReq;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a SELECT request object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<SelectReq, A::Error> {
                let mut sql = None;
                let mut params = None;
                while let Some(field) = map.next_key()? {
                    match field {
                        Field::Sql if sql.is_none() => sql = Some(map.next_value()?),
                        Field::Params if params.is_none() => params = Some(map.next_value()?),
                        Field::Sql => return Err(de::Error::duplicate_field("sql")),
                        Field::Params => return Err(de::Error::duplicate_field("params")),
                    }
                }
                Ok(SelectReq {
                    sql: sql.ok_or_else(|| de::Error::missing_field("sql"))?,
                    params: params.unwrap_or_default(),
                })
            }
        }
        deserializer.deserialize_map(Object)
    }
}

#[derive(Default)]
struct Params(Vec<SelectParam>);

impl<'de> Deserialize<'de> for Params {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Array;
        impl<'de> Visitor<'de> for Array {
            type Value = Params;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an array of finite JSON numbers")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Params, A::Error> {
                let mut params = Vec::new();
                for _ in 0..SelectStatement::MAX_PARAMS {
                    let Some(raw) = seq.next_element::<&RawValue>()? else {
                        return Ok(Params(params));
                    };
                    params.push(parse_param(raw).map_err(de::Error::custom)?);
                }
                if seq.next_element::<IgnoredAny>()?.is_some() {
                    return Err(de::Error::custom(format_args!(
                        "SELECT exceeds {} parameters",
                        SelectStatement::MAX_PARAMS
                    )));
                }
                Ok(Params(params))
            }
        }
        deserializer.deserialize_seq(Array)
    }
}

fn parse_param(raw: &RawValue) -> Result<SelectParam, &'static str> {
    // A JSON number's spelling distinguishes large integers from real parameters.
    let token = raw.get();
    if !token.starts_with(|c: char| c == '-' || c.is_ascii_digit()) {
        return Err("SELECT parameter must be a JSON number");
    }
    if token.contains(['.', 'e', 'E']) {
        token
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .map(SelectParam::Real)
            .ok_or("SELECT real parameter must be finite")
    } else {
        token
            .parse::<i64>()
            .map(SelectParam::Integer)
            .map_err(|_| "SELECT integer parameter is out of i64 range")
    }
}

impl SelectReq {
    fn command(self) -> Result<SelectCommand, ApiError> {
        let command = SelectCommand::parse(&self.sql, &self.params.0)?;
        let stmt = match &command {
            SelectCommand::Select(stmt) | SelectCommand::Explain(stmt) => stmt,
        };
        check_ref(stmt.series())?;
        if let Some(right) = stmt.right_series() {
            check_ref(right)?;
        }
        Ok(command)
    }
}

pub(super) async fn select(
    State(st): State<AppState>,
    Body(req): Body<SelectReq>,
) -> Result<Json<Value>, ApiError> {
    let stmt = match req.command()? {
        SelectCommand::Select(stmt) => stmt,
        SelectCommand::Explain(stmt) => return Ok(Json(json!({"plan": stmt.plan().to_string()}))),
    };
    if !stmt.is_scalar() && stmt.limit().is_none_or(|limit| limit > MAX_QUERY) {
        return Err(ApiError::bad(format!(
            "point and bucket SELECT require LIMIT between 0 and {MAX_QUERY}"
        )));
    }
    st.run(move |store| Ok(select_json(stmt.execute(&store.db)?)))
        .await
}

fn select_json(result: SelectResult) -> Value {
    let (columns, rows) = match result.rows {
        SelectRows::Timestamp(rows) => (
            json!(["timestamp"]),
            rows.into_iter()
                .map(|ts| Value::Array(vec![ts.into()]))
                .collect(),
        ),
        SelectRows::Value(rows) => (
            json!(["value"]),
            rows.into_iter()
                .map(|value| Value::Array(vec![number_json(value)]))
                .collect(),
        ),
        SelectRows::TimestampValue(rows) => (
            json!(["timestamp", "value"]),
            rows.into_iter()
                .map(|p| Value::Array(vec![p.ts.into(), number_json(p.value)]))
                .collect(),
        ),
        SelectRows::ValueTimestamp(rows) => (
            json!(["value", "timestamp"]),
            rows.into_iter()
                .map(|(value, ts)| Value::Array(vec![number_json(value), ts.into()]))
                .collect(),
        ),
        SelectRows::Aligned(rows) => (
            json!(["timestamp", "left_value", "right_value"]),
            rows.into_iter()
                .map(|row| {
                    Value::Array(vec![
                        row.ts.into(),
                        number_json(row.left),
                        row.right.map_or(Value::Null, number_json),
                    ])
                })
                .collect(),
        ),
        SelectRows::Aggregate { function, value } => (
            json!([aggregate_column(function)]),
            value
                .into_iter()
                .map(|value| Value::Array(vec![aggregate_json(value)]))
                .collect(),
        ),
        SelectRows::Buckets { function, rows } => (
            json!(["timestamp", aggregate_column(function)]),
            rows.into_iter()
                .map(|(ts, value)| Value::Array(vec![ts.into(), aggregate_json(value)]))
                .collect(),
        ),
    };
    Value::Object(
        [
            ("columns".into(), columns),
            ("rows".into(), Value::Array(rows)),
            ("stats".into(), stats_json(result.stats)),
        ]
        .into_iter()
        .collect(),
    )
}

fn aggregate_column(function: Agg) -> &'static str {
    match function {
        Agg::Count => "count(*)",
        Agg::Sum => "sum(value)",
        Agg::Min => "min(value)",
        Agg::Max => "max(value)",
        Agg::Avg => "avg(value)",
    }
}

fn aggregate_json(value: SelectValue) -> Value {
    match value {
        SelectValue::Count(count) => count.into(),
        SelectValue::Number(number) => number_json(number),
        SelectValue::Null => Value::Null,
    }
}

fn number_json(value: f64) -> Value {
    if value.is_finite() {
        value.into()
    } else {
        value.to_string().into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_integer_and_real_parameter_types() {
        let Params(params) = serde_json::from_str(
            "[-9223372036854775808,9223372036854775807,-0,-0.0,5e-324,0.30000000000000004]",
        )
        .unwrap();
        assert_eq!(params[0], SelectParam::Integer(i64::MIN));
        assert_eq!(params[1], SelectParam::Integer(i64::MAX));
        assert_eq!(params[2], SelectParam::Integer(0));
        let SelectParam::Real(zero) = params[3] else {
            panic!("expected a real zero");
        };
        assert_eq!(zero.to_bits(), (-0.0_f64).to_bits());
        assert_eq!(params[4], SelectParam::Real(f64::from_bits(1)));
        assert_eq!(params[5], SelectParam::Real(0.30000000000000004));
    }

    #[test]
    fn bounds_parameter_array_deserialization() {
        let max = SelectStatement::MAX_PARAMS;
        let valid = format!("[{}0]", "0,".repeat(max - 1));
        let Params(params) = serde_json::from_str(&valid).unwrap();
        assert_eq!(params.len(), max);

        // Reject the first excess parameter before reading the rest of the array.
        let excess = format!("[{}0,invalid]", "0,".repeat(max));
        let error = serde_json::from_str::<Params>(&excess).err().unwrap();
        assert!(error.to_string().contains("exceeds 66 parameters"));
    }

    #[test]
    fn encodes_nonfinite_values_separately_from_sql_null() {
        let result = select_json(SelectResult {
            rows: SelectRows::Buckets {
                function: Agg::Sum,
                rows: vec![
                    (0, SelectValue::Number(f64::NAN)),
                    (1, SelectValue::Number(f64::INFINITY)),
                    (2, SelectValue::Number(f64::NEG_INFINITY)),
                    (3, SelectValue::Null),
                    (4, SelectValue::Number(-0.0)),
                ],
            },
            stats: Default::default(),
        });
        assert_eq!(result["columns"], json!(["timestamp", "sum(value)"]));
        assert_eq!(
            result["rows"].to_string(),
            r#"[[0,"NaN"],[1,"inf"],[2,"-inf"],[3,null],[4,-0.0]]"#
        );
    }

    #[test]
    fn encodes_aligned_nan_and_missing_matches() {
        use shrunk::AlignedRow;

        let result = select_json(SelectResult {
            rows: SelectRows::Aligned(vec![
                AlignedRow {
                    ts: -1,
                    left: f64::INFINITY,
                    right: Some(f64::NAN),
                },
                AlignedRow {
                    ts: 0,
                    left: -0.0,
                    right: None,
                },
            ]),
            stats: Default::default(),
        });
        assert_eq!(
            result["columns"],
            json!(["timestamp", "left_value", "right_value"])
        );
        assert_eq!(
            result["rows"].to_string(),
            r#"[[-1,"inf","NaN"],[0,-0.0,null]]"#
        );
    }
}
