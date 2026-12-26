//! An answer's bytes, in the format asked.

use std::collections::HashMap;
use std::sync::Arc;

use arrow::array::RecordBatch;
use arrow::datatypes::Schema;
use dash_store::Answer;
use parquet::arrow::ArrowWriter;
use parquet::basic::Compression;
use parquet::file::properties::WriterProperties;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Format {
    /// An Arrow IPC stream.
    #[default]
    Arrow,
    /// An array of objects. Amounts are written whole: a reader that keeps
    /// numbers as doubles rounds those past 2^53.
    Json,
    Csv,
    /// A file: what DuckDB, ClickHouse and pandas read with its types.
    Parquet,
}

impl Format {
    pub fn content_type(self) -> &'static str {
        match self {
            Format::Arrow => "application/vnd.apache.arrow.stream",
            Format::Json => "application/json",
            Format::Csv => "text/csv; charset=utf-8",
            Format::Parquet => "application/vnd.apache.parquet",
        }
    }
}

/// Writes `answer` to `out`.
pub(crate) fn write(
    answer: &Answer,
    format: Format,
    out: &mut (impl std::io::Write + Send),
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    match format {
        Format::Arrow => {
            let said = HashMap::from([
                ("from_ms".to_string(), answer.from_ms.to_string()),
                ("to_ms".to_string(), answer.to_ms.to_string()),
                ("step_ms".to_string(), answer.step_ms.to_string()),
                ("cut".to_string(), answer.cut.to_string()),
            ]);
            let schema = Schema::clone(&answer.schema).with_metadata(said);
            let schema = Arc::new(schema);
            let mut to = arrow::ipc::writer::StreamWriter::try_new(out, &schema)?;
            for batch in &answer.batches {
                to.write(&RecordBatch::try_new(
                    schema.clone(),
                    batch.columns().to_vec(),
                )?)?;
            }
            Ok(to.finish()?)
        }
        Format::Json => {
            let mut to = arrow::json::ArrayWriter::new(out);
            for batch in &answer.batches {
                to.write(batch)?;
            }
            Ok(to.finish()?)
        }
        Format::Csv => {
            let mut to = arrow::csv::Writer::new(out);
            if answer.batches.is_empty() {
                to.write(&RecordBatch::new_empty(answer.schema.clone()))?;
            }
            for batch in &answer.batches {
                to.write(batch)?;
            }
            Ok(())
        }
        Format::Parquet => {
            let how = WriterProperties::builder()
                .set_compression(Compression::ZSTD(Default::default()))
                .build();
            let mut to = ArrowWriter::try_new(out, answer.schema.clone(), Some(how))?;
            for batch in &answer.batches {
                to.write(batch)?;
            }
            to.close()?;
            Ok(())
        }
    }
}
