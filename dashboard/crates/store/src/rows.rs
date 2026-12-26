//! A table's newest rows: what is not yet in a part ([`crate::parts`]).

use std::collections::HashMap;
use std::sync::Arc;

use dash_model::table::{common, Column, Kind, Table};
use dash_model::Map;
use datafusion::arrow::array::{
    new_null_array, ArrayRef, BooleanArray, Float64Array, Int64Array, RecordBatch, StringArray,
    TimestampMicrosecondArray, UInt64Array,
};
use datafusion::arrow::compute::concat_batches;
use datafusion::arrow::datatypes::{DataType, Field, Schema, SchemaRef, TimeUnit};
use serde_json::Value;

use crate::parts::Span;

/// The rows a batch is filled to.
const BATCH: usize = 4_096;

pub(crate) struct Row {
    pub at: i64,
    pub router: Arc<str>,
    pub run: Arc<str>,
    pub event: u64,
    pub values: Map,
}

/// A table, and its rows since the last part: in batches, oldest first, and
/// those that wait for one.
pub(crate) struct Held {
    pub table: Table,
    pub schema: SchemaRef,
    batches: Vec<RecordBatch>,
    /// What `batches` take.
    bytes: usize,
    waiting: Vec<Row>,
    /// What the text in them takes.
    text: usize,
    /// How many, and their first and last `at`.
    rows: u64,
    from: i64,
    to: i64,
    /// Every row it ever took.
    pub taken: u64,
}

fn field(column: &Column) -> Field {
    let kind = match column.kind {
        Kind::Text | Kind::Other => DataType::Utf8,
        Kind::U64 => DataType::UInt64,
        Kind::I64 => DataType::Int64,
        Kind::F64 => DataType::Float64,
        Kind::Bool => DataType::Boolean,
        Kind::Time => DataType::Timestamp(TimeUnit::Microsecond, Some("UTC".into())),
    };
    let field = Field::new(&column.name, kind, true);
    if column.unit.is_empty() {
        return field;
    }
    field.with_metadata(HashMap::from([("unit".to_string(), column.unit.clone())]))
}

fn schema(table: &Table) -> SchemaRef {
    let columns = common();
    let fields: Vec<Field> = columns.iter().chain(&table.columns).map(field).collect();
    Arc::new(Schema::new(fields))
}

/// The column `c` of `rows`.
fn array(c: &Column, rows: &[Row]) -> ArrayRef {
    let values = || rows.iter().map(|r| r.values.get(&c.name));
    match c.kind {
        Kind::Text => Arc::new(StringArray::from_iter(
            values().map(|v| v.and_then(Value::as_str)),
        )),
        Kind::U64 => Arc::new(UInt64Array::from_iter(
            values().map(|v| v.and_then(Value::as_u64)),
        )),
        Kind::I64 => Arc::new(Int64Array::from_iter(
            values().map(|v| v.and_then(Value::as_i64)),
        )),
        Kind::F64 => Arc::new(Float64Array::from_iter(
            values().map(|v| v.and_then(Value::as_f64)),
        )),
        Kind::Bool => Arc::new(BooleanArray::from_iter(
            values().map(|v| v.and_then(Value::as_bool)),
        )),
        Kind::Time => Arc::new(
            TimestampMicrosecondArray::from_iter(values().map(|v| v.and_then(Value::as_i64)))
                .with_timezone("UTC"),
        ),
        Kind::Other => Arc::new(StringArray::from_iter(
            values().map(|v| v.map(Value::to_string)),
        )),
    }
}

/// `batch` with the columns of `schema`, by name: none in the ones it was
/// made before.
pub(crate) fn fit(batch: &RecordBatch, schema: &SchemaRef) -> RecordBatch {
    if batch.schema_ref() == schema {
        return batch.clone();
    }
    let rows = batch.num_rows();
    let column = |f: &Arc<Field>| match batch.column_by_name(f.name()) {
        Some(c) if c.data_type() == f.data_type() => c.clone(),
        _ => new_null_array(f.data_type(), rows),
    };
    RecordBatch::try_new(schema.clone(), schema.fields().iter().map(column).collect())
        .unwrap_or_else(|e| unreachable!("columns made of the schema's types: {e}"))
}

/// The bytes of a value's text.
fn text(value: &Value) -> usize {
    match value {
        Value::String(s) => s.len(),
        Value::Array(of) => of.iter().map(|v| 32 + text(v)).sum(),
        Value::Object(of) => of.iter().map(|(k, v)| 64 + k.len() + text(v)).sum(),
        _ => 0,
    }
}

pub(crate) fn bytes(batches: &[RecordBatch]) -> usize {
    batches.iter().map(RecordBatch::get_array_memory_size).sum()
}

impl Held {
    pub fn new(table: Table) -> Held {
        Held {
            schema: schema(&table),
            table,
            batches: Vec::new(),
            bytes: 0,
            waiting: Vec::new(),
            text: 0,
            rows: 0,
            from: i64::MAX,
            to: i64::MIN,
            taken: 0,
        }
    }

    /// The table with its common columns.
    pub fn whole(&self) -> Table {
        let mut table = self.table.clone();
        table.columns.splice(0..0, common());
        table
    }

    /// Takes the columns of `table` it lacks: none, in the rows there are.
    pub fn widen(&mut self, table: &Table) -> Result<(), String> {
        let mut wide = self.table.clone();
        for c in &table.columns {
            match wide.columns.iter_mut().find(|have| have.name == c.name) {
                None => wide.columns.push(c.clone()),
                // The later says best what it is.
                Some(have) if have.kind == c.kind => have.clone_from(c),
                Some(have) => {
                    return Err(format!(
                        "`{}.{}` is {:?} here, and {:?} there",
                        table.name, c.name, have.kind, c.kind
                    ))
                }
            }
        }
        if wide == self.table {
            return Ok(());
        }
        self.settle();
        self.table = wide;
        self.schema = schema(&self.table);
        for batch in &mut self.batches {
            *batch = fit(batch, &self.schema);
        }
        self.bytes = bytes(&self.batches);
        Ok(())
    }

    pub fn put(&mut self, row: Row) {
        self.from = self.from.min(row.at);
        self.to = self.to.max(row.at);
        self.rows += 1;
        self.taken += 1;
        self.text += row.values.values().map(text).sum::<usize>();
        self.waiting.push(row);
        if self.waiting.len() >= BATCH {
            self.settle();
        }
    }

    /// The memory its rows take: those that wait, by a rule of thumb.
    pub fn bytes(&self) -> usize {
        self.bytes + self.text + self.waiting.len() * (128 + 96 * self.table.columns.len())
    }

    /// Puts the rows that wait in a batch: with the last one, while it is
    /// not full.
    fn settle(&mut self) {
        if self.waiting.is_empty() {
            return;
        }
        let rows = std::mem::take(&mut self.waiting);
        self.text = 0;
        let mut columns: Vec<ArrayRef> = vec![
            Arc::new(
                TimestampMicrosecondArray::from_iter_values(rows.iter().map(|r| r.at))
                    .with_timezone("UTC"),
            ),
            Arc::new(StringArray::from_iter_values(
                rows.iter().map(|r| r.router.as_ref()),
            )),
            Arc::new(StringArray::from_iter_values(
                rows.iter().map(|r| r.run.as_ref()),
            )),
            Arc::new(UInt64Array::from_iter_values(rows.iter().map(|r| r.event))),
        ];
        columns.extend(self.table.columns.iter().map(|c| array(c, &rows)));
        let mut batch = RecordBatch::try_new(self.schema.clone(), columns)
            .unwrap_or_else(|e| unreachable!("columns made of the schema's types: {e}"));
        if let Some(last) = self.batches.pop_if(|b| b.num_rows() < BATCH) {
            self.bytes -= last.get_array_memory_size();
            batch = concat_batches(&self.schema, [&last, &batch])
                .unwrap_or_else(|e| unreachable!("two batches of one schema: {e}"));
        }
        self.bytes += batch.get_array_memory_size();
        self.batches.push(batch);
    }

    /// Its rows, as batches that share the store's memory.
    pub fn batches(&mut self) -> &[RecordBatch] {
        self.settle();
        &self.batches
    }

    /// What it has, if it has a row.
    pub fn span(&self) -> Option<Span> {
        (self.rows > 0).then(|| Span {
            table: self.table.clone(),
            rows: self.rows,
            from: self.from,
            to: self.to,
        })
    }

    /// Its rows, which leave it.
    pub fn take(&mut self) -> Option<(Span, Vec<RecordBatch>)> {
        let span = self.span()?;
        self.settle();
        (self.bytes, self.rows) = (0, 0);
        (self.from, self.to) = (i64::MAX, i64::MIN);
        Some((span, std::mem::take(&mut self.batches)))
    }
}
