//! A query's result, as a visual reads it.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Arc;

use arrow_array::cast::AsArray;
use arrow_array::types::{
    Decimal128Type, Float32Type, Float64Type, Int16Type, Int32Type, Int64Type, Int8Type,
    TimestampMicrosecondType, TimestampMillisecondType, TimestampNanosecondType,
    TimestampSecondType, UInt16Type, UInt32Type, UInt64Type, UInt8Type,
};
use arrow_array::{Array, RecordBatch};
use arrow_ipc::reader::StreamReader;
use arrow_schema::{DataType, Field, Schema, SchemaRef, TimeUnit};

use dash_model::code;

use crate::{names, text};

/// **A result**: columns by their place, rows from 0. The batches are
/// there for a visual that reads them as they are.
#[derive(Debug, Clone)]
pub struct Frame {
    pub schema: SchemaRef,
    pub batches: Vec<RecordBatch>,
    /// The first row of each batch.
    starts: Vec<usize>,
    rows: usize,
}

/// A number as its column holds it.
enum Number {
    Whole(i128),
    Real(f64),
}

impl Number {
    fn real(self) -> f64 {
        match self {
            Number::Whole(n) => n as f64,
            Number::Real(n) => n,
        }
    }
}

/// The number at `row`; none where the column holds no number.
fn number(array: &dyn Array, row: usize) -> Option<Number> {
    let whole = match array.data_type() {
        DataType::Int8 => array.as_primitive::<Int8Type>().value(row).into(),
        DataType::Int16 => array.as_primitive::<Int16Type>().value(row).into(),
        DataType::Int32 => array.as_primitive::<Int32Type>().value(row).into(),
        DataType::Int64 => array.as_primitive::<Int64Type>().value(row).into(),
        DataType::UInt8 => array.as_primitive::<UInt8Type>().value(row).into(),
        DataType::UInt16 => array.as_primitive::<UInt16Type>().value(row).into(),
        DataType::UInt32 => array.as_primitive::<UInt32Type>().value(row).into(),
        DataType::UInt64 => array.as_primitive::<UInt64Type>().value(row).into(),
        DataType::Float32 => {
            let value = array.as_primitive::<Float32Type>().value(row);
            return Some(Number::Real(value.into()));
        }
        DataType::Float64 => {
            return Some(Number::Real(array.as_primitive::<Float64Type>().value(row)));
        }
        // What a sum of `u64` becomes beside a plain number.
        DataType::Decimal128(_, scale) => {
            let value = array.as_primitive::<Decimal128Type>().value(row);
            if *scale != 0 {
                let ten = 10f64.powi(i32::from(*scale));
                return Some(Number::Real(value as f64 / ten));
            }
            value
        }
        _ => return None,
    };
    Some(Number::Whole(whole))
}

/// A time's Unix milliseconds; none of another type.
fn moment(array: &dyn Array, row: usize) -> Option<f64> {
    let DataType::Timestamp(unit, _) = array.data_type() else {
        return None;
    };
    Some(match unit {
        TimeUnit::Second => array.as_primitive::<TimestampSecondType>().value(row) as f64 * 1e3,
        TimeUnit::Millisecond => array.as_primitive::<TimestampMillisecondType>().value(row) as f64,
        TimeUnit::Microsecond => {
            array.as_primitive::<TimestampMicrosecondType>().value(row) as f64 / 1e3
        }
        TimeUnit::Nanosecond => {
            array.as_primitive::<TimestampNanosecondType>().value(row) as f64 / 1e6
        }
    })
}

impl Frame {
    /// The result in `bytes`, an Arrow IPC stream.
    pub fn read(bytes: &[u8]) -> Result<Frame, String> {
        let reader = StreamReader::try_new(Cursor::new(bytes), None).map_err(|e| e.to_string())?;
        let schema = reader.schema();
        let batches: Result<Vec<RecordBatch>, _> = reader.collect();
        Ok(Frame::new(schema, batches.map_err(|e| e.to_string())?))
    }

    pub fn new(schema: SchemaRef, batches: Vec<RecordBatch>) -> Frame {
        let mut rows = 0;
        let starts = batches
            .iter()
            .map(|b| {
                rows += b.num_rows();
                rows - b.num_rows()
            })
            .collect();
        Frame {
            schema,
            batches,
            starts,
            rows,
        }
    }

    /// The same, the columns named in `units` read in them.
    #[must_use]
    pub fn with_units(self, units: &BTreeMap<String, String>) -> Frame {
        if units.is_empty() {
            return self;
        }
        let fields: Vec<Field> = (self.schema.fields().iter())
            .map(|f| {
                let mut said = f.metadata().clone();
                if let Some(unit) = units.get(f.name()) {
                    said.insert("unit".to_string(), unit.clone());
                }
                Field::clone(f).with_metadata(said)
            })
            .collect();
        let schema = Schema::new_with_metadata(fields, self.schema.metadata().clone());
        Frame {
            schema: Arc::new(schema),
            ..self
        }
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn columns(&self) -> usize {
        self.schema.fields().len()
    }

    pub fn name(&self, column: usize) -> &str {
        self.schema.field(column).name()
    }

    /// The place of the column named `name`.
    pub fn find(&self, name: &str) -> Option<usize> {
        self.schema.index_of(name).ok()
    }

    /// The column's unit, empty for none.
    pub fn unit(&self, column: usize) -> &str {
        let unit = self.schema.field(column).metadata().get("unit");
        unit.map_or("", String::as_str)
    }

    pub fn is_time(&self, column: usize) -> bool {
        matches!(
            self.schema.field(column).data_type(),
            DataType::Timestamp(_, _)
        )
    }

    pub fn is_number(&self, column: usize) -> bool {
        self.schema.field(column).data_type().is_numeric()
    }

    fn said(&self, name: &str) -> Option<f64> {
        self.schema.metadata().get(name)?.parse().ok()
    }

    /// The range the query was asked, in Unix milliseconds.
    pub fn range(&self) -> Option<(f64, f64)> {
        Some((self.said("from_ms")?, self.said("to_ms")?))
    }

    /// What `$step` was in the query, in milliseconds.
    pub fn step(&self) -> Option<f64> {
        self.said("step_ms").filter(|s| *s > 0.0)
    }

    /// Whether the server cut the result short.
    pub fn is_cut(&self) -> bool {
        self.schema
            .metadata()
            .get("cut")
            .is_some_and(|c| c == "true")
    }

    fn at(&self, column: usize, row: usize) -> Option<(&dyn Array, usize)> {
        let batch = self.starts.partition_point(|s| *s <= row).checked_sub(1)?;
        let (batch, row) = (&self.batches[batch], row - self.starts[batch]);
        let array: &dyn Array = batch.columns().get(column)?;
        (row < array.len() && !array.is_null(row)).then_some((array, row))
    }

    /// A number, for a sum or an axis: a time is its Unix milliseconds. A
    /// `u64` past 2^53 is rounded: [`Frame::text`] writes it whole.
    pub fn number(&self, column: usize, row: usize) -> Option<f64> {
        let (array, row) = self.at(column, row)?;
        if let Some(ms) = moment(array, row) {
            return Some(ms);
        }
        number(array, row).map(|n| n.real())
    }

    /// [`Frame::number`] of every row, not a number where there is none:
    /// for whoever draws them all.
    pub fn numbers(&self, column: usize) -> Vec<f64> {
        let mut out = Vec::with_capacity(self.rows);
        for batch in &self.batches {
            let Some(array) = batch.columns().get(column) else {
                continue;
            };
            let floats = match array.data_type() {
                DataType::Timestamp(_, _) => None,
                _ => array.as_primitive_opt::<Float64Type>(),
            };
            match floats {
                Some(all) if all.null_count() == 0 => out.extend_from_slice(all.values()),
                _ => out.extend((0..array.len()).map(|row| {
                    if array.is_null(row) {
                        return f64::NAN;
                    }
                    let number = moment(array, row).or_else(|| Some(number(array, row)?.real()));
                    number.unwrap_or(f64::NAN)
                })),
            }
        }
        out
    }

    /// The words of every row, as they are read: what splits a drawing.
    pub fn words(&self, column: usize) -> Vec<String> {
        (0..self.rows).map(|row| self.text(column, row)).collect()
    }

    /// The value as it is, whole: what is copied, and what tells two
    /// apart. Empty for none.
    pub fn plain(&self, column: usize, row: usize) -> String {
        let Some((array, row)) = self.at(column, row) else {
            return String::new();
        };
        match array.data_type() {
            DataType::Utf8 => array.as_string::<i32>().value(row).to_string(),
            DataType::LargeUtf8 => array.as_string::<i64>().value(row).to_string(),
            DataType::Utf8View => array.as_string_view().value(row).to_string(),
            DataType::Boolean => array.as_boolean().value(row).to_string(),
            DataType::Timestamp(_, _) => text::time(moment(array, row).unwrap_or(0.0), true),
            other => match number(array, row) {
                Some(Number::Whole(n)) => n.to_string(),
                Some(Number::Real(n)) => n.to_string(),
                None => format!("{other} is not shown"),
            },
        }
    }

    /// The value as it is read, by its type and its unit; empty for none.
    pub fn text(&self, column: usize, row: usize) -> String {
        if self.is_time(column) {
            let ms = self.number(column, row);
            return ms.map_or(String::new(), |ms| text::time(ms, false));
        }
        let plain = self.plain(column, row);
        match self.unit(column) {
            "mint" => names::mint(&plain),
            "venue" => names::venue(&plain),
            "address" | "signature" | "id" => text::short(&plain),
            unit if self.is_number(column) && !plain.is_empty() => match self.number(column, row) {
                Some(value) if self.schema.field(column).data_type().is_floating() => {
                    text::round(value, unit)
                }
                _ => text::number(&plain, unit),
            },
            _ => plain,
        }
    }

    /// The whole of a value that [`Frame::text`] cuts or names: what a
    /// pointer over it shows. None where the text says it all.
    pub fn more(&self, column: usize, row: usize) -> Option<String> {
        let plain = self.plain(column, row);
        let more = match self.unit(column) {
            "mint" => names::whole(&plain),
            "code" => {
                let words = code::words(&plain)?;
                format!("{}\n{}", words.0, words.1).trim_end().to_string()
            }
            _ => plain,
        };
        (more != self.text(column, row)).then_some(more)
    }

    /// Whether the column's values are names of something, which are looked
    /// up elsewhere and so copied.
    pub fn is_name(&self, column: usize) -> bool {
        matches!(self.unit(column), "mint" | "address" | "signature" | "id")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use arrow_array::{Decimal128Array, StringArray, TimestampMicrosecondArray, UInt64Array};

    fn frame() -> Frame {
        let us = HashMap::from([("unit".to_string(), "us".to_string())]);
        let schema = Arc::new(Schema::new(vec![
            Field::new("at", DataType::Timestamp(TimeUnit::Microsecond, None), true),
            Field::new("word", DataType::Utf8, true),
            Field::new("took", DataType::UInt64, true).with_metadata(us),
        ]));
        let batch = |at: i64, word: Option<&str>, took: u64| {
            RecordBatch::try_new(
                schema.clone(),
                vec![
                    Arc::new(TimestampMicrosecondArray::from(vec![at])),
                    Arc::new(StringArray::from(vec![word])),
                    Arc::new(UInt64Array::from(vec![took])),
                ],
            )
            .expect("a batch")
        };
        Frame::new(
            schema.clone(),
            vec![
                batch(1_000, Some("a"), u64::MAX),
                batch(2_000_000, None, 1_500),
            ],
        )
    }

    #[test]
    fn a_value_is_read_from_whichever_batch_holds_it() {
        let f = frame();
        assert_eq!((f.rows(), f.columns()), (2, 3));
        assert_eq!((f.number(0, 0), f.number(0, 1)), (Some(1.0), Some(2_000.0)));
        assert_eq!((f.plain(1, 0), f.plain(1, 1)), ("a".into(), String::new()));
        assert_eq!(f.plain(2, 0), u64::MAX.to_string(), "whole");
        assert_eq!(f.text(2, 1), "1.50 ms");
        assert_eq!(f.plain(0, 1), "1970-01-01 00:00:02.000");
        assert_eq!(f.number(2, 2), None, "past the last");
    }

    #[test]
    fn a_sum_of_whole_numbers_is_whole() {
        let sum = Decimal128Array::from(vec![Some(12_345), None]);
        for (scale, said) in [(0, "12345"), (2, "123.45")] {
            let sum = sum.clone().with_precision_and_scale(20, scale);
            let sum: Arc<dyn Array> = Arc::new(sum.expect("a decimal"));
            let batch = RecordBatch::try_from_iter([("sum", sum)]).expect("a batch");
            let f = Frame::new(batch.schema(), vec![batch]);
            assert_eq!((f.plain(0, 0), f.plain(0, 1)), (said.into(), String::new()));
        }
    }
}
