//! Read-only SQL over the tables, on threads of its own that run last: it
//! delays another query, and never the rows that come in, nor a router on
//! the same machine. A query of the program's own runs here ([`Store::query`]);
//! a stranger's takes its rows ([`Store::moment`]) to another process.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use dash_model::code;
use dash_model::query::Ask;
use datafusion::arrow::array::{AsArray, RecordBatch, StringArray};
use datafusion::arrow::datatypes::{DataType, Schema, SchemaRef};
use datafusion::arrow::error::ArrowError;
use datafusion::arrow::ipc::reader::StreamReader;
use datafusion::arrow::ipc::writer::StreamWriter;
use datafusion::catalog::{Session, TableProvider};
use datafusion::common::{DataFusionError, ParamValues, ScalarValue};
use datafusion::datasource::file_format::parquet::ParquetFormat;
use datafusion::datasource::listing::{
    ListingOptions, ListingTable, ListingTableConfig, ListingTableUrl,
};
use datafusion::datasource::MemTable;
use datafusion::execution::context::SQLOptions;
use datafusion::execution::disk_manager::{DiskManagerBuilder, DiskManagerMode};
use datafusion::execution::memory_pool::{MemoryConsumer, MemoryReservation};
use datafusion::execution::runtime_env::{RuntimeEnv, RuntimeEnvBuilder};
use datafusion::logical_expr::{
    create_udf, BinaryExpr, ColumnarValue, Expr, Operator, ScalarUDF, TableProviderFilterPushDown,
    TableType, Volatility,
};
use datafusion::physical_plan::union::UnionExec;
use datafusion::physical_plan::{execute_stream, ExecutionPlan};
use datafusion::prelude::{SessionConfig, SessionContext};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::runtime::Runtime;
use tokio::task::JoinHandle;

use crate::parts::Files;
use crate::rows::fit;
use crate::{goes_last, lock, now, Store};

/// **What a query answers.**
pub struct Answer {
    pub schema: SchemaRef,
    pub batches: Vec<RecordBatch>,
    /// The range it was asked, in Unix milliseconds.
    pub from_ms: i64,
    pub to_ms: i64,
    /// What `$step` was, in milliseconds; 0 where the query has it not.
    pub step_ms: u64,
    /// It had more than the rows asked.
    pub cut: bool,
    /// The tables it read.
    pub tables: Vec<String>,
    /// Its rows are the queries' memory for as long as it is held.
    _held: MemoryReservation,
}

/// **What runs queries**: a memory they share, and the functions they have.
/// It counts the rows a query holds, not all it takes: a query of a
/// stranger's runs in a process the machine holds to a memory, and stops.
#[derive(Clone)]
pub struct Engine {
    env: Arc<RuntimeEnv>,
    /// The functions of the dashboard's own.
    functions: Arc<[ScalarUDF; 2]>,
    cores: usize,
}

/// A function of a code: `code_means`, or `code_next`, what to do of it.
fn of_code(name: &str, word: fn(&code::Words) -> &str) -> ScalarUDF {
    let of = move |codes: &[ColumnarValue]| {
        let codes = ColumnarValue::values_to_arrays(codes)?;
        let codes = codes[0].as_string::<i32>().iter();
        let words = codes.map(|c| c.and_then(code::words).map(word));
        let words: StringArray = words.map(|w| w.filter(|w| !w.is_empty())).collect();
        Ok(ColumnarValue::Array(Arc::new(words)))
    };
    let text = DataType::Utf8;
    create_udf(
        name,
        vec![text.clone()],
        text,
        Volatility::Immutable,
        Arc::new(of),
    )
}

impl Engine {
    /// One whose queries hold `memory` bytes of rows at most, each on
    /// `cores`.
    pub fn new(memory: usize, cores: usize) -> Result<Engine, String> {
        // Nothing is spilled: the files' ceiling would not count it.
        let env = RuntimeEnvBuilder::new()
            .with_memory_limit(memory, 1.0)
            .with_disk_manager_builder(
                DiskManagerBuilder::default().with_mode(DiskManagerMode::Disabled),
            )
            .build_arc()
            .map_err(|e| e.to_string())?;
        Ok(Engine {
            env,
            functions: Arc::new([
                of_code("code_means", |w| &w.0),
                of_code("code_next", |w| &w.1),
            ]),
            cores: cores.max(1),
        })
    }
}

/// A thread for each of `cores`, and one that reads files while the others
/// wait for it: all run last.
pub fn threads(cores: usize) -> Result<Runtime, String> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(cores.max(1))
        .max_blocking_threads(1)
        .thread_name("query")
        // What a long chain of `or` is read with.
        .thread_stack_size(8 << 20)
        .on_thread_start(goes_last)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())
}

/// A query on the engine's threads, given up when nobody waits for it.
struct Running(JoinHandle<Result<Answer, String>>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// **A table's rows at one moment**: those in memory, and the files of the
/// others, which stay until the query is over.
#[derive(Debug)]
struct Rows {
    memory: MemTable,
    files: Vec<OnDisk>,
}

/// A file of a table, and the first and the last `at` in it, Unix
/// microseconds.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct OnDisk {
    path: PathBuf,
    from: i64,
    to: i64,
}

/// **Every table at one moment**, with the rows a query may read: those in
/// no file, and the names of the files of the others, which stay for as
/// long as it is held.
pub struct Moment {
    tables: Vec<Taken>,
    _files: Vec<Arc<Files>>,
}

impl Moment {
    /// What [`Store::version`] said of `tables` at that moment.
    pub fn version(&self, tables: &[String]) -> u64 {
        let of = self.tables.iter().filter(|t| tables.contains(&t.name));
        of.map(|t| t.version).sum()
    }

    /// Writes it for another process of this machine: a stream of Arrow for
    /// each table.
    pub fn write(&self) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        for table in &self.tables {
            let files = serde_json::to_string(&table.files).map_err(|e| e.to_string())?;
            let said = [
                ("table".to_string(), table.name.clone()),
                ("files".to_string(), files),
            ];
            let schema = Schema::clone(&table.schema).with_metadata(said);
            let schema = Arc::new(schema);
            let mut to = StreamWriter::try_new(&mut out, &schema).map_err(|e| e.to_string())?;
            for batch in &table.batches {
                let batch = fit(batch, &table.schema).with_schema(schema.clone());
                let written = batch.and_then(|b| to.write(&b));
                written.map_err(|e| e.to_string())?;
            }
            to.finish().map_err(|e| e.to_string())?;
        }
        Ok(out)
    }

    /// Reads what [`Moment::write`] wrote.
    pub fn read(mut from: &[u8]) -> Result<Moment, String> {
        let mut tables = Vec::new();
        while !from.is_empty() {
            let mut rows = StreamReader::try_new(&mut from, None).map_err(|e| e.to_string())?;
            let whole = rows.schema();
            let said = |what: &str| whole.metadata().get(what).cloned().unwrap_or_default();
            // Without what is said of the table: an answer would have it too.
            let schema = Arc::new(Schema::new(whole.fields().clone()));
            let batches = rows.by_ref();
            let batches =
                batches.map(|b| RecordBatch::try_new(schema.clone(), b?.columns().into()));
            let batches: Result<_, ArrowError> = batches.collect();
            tables.push(Taken {
                name: said("table"),
                files: serde_json::from_str(&said("files")).map_err(|e| e.to_string())?,
                batches: batches.map_err(|e| e.to_string())?,
                schema,
                version: 0,
            });
        }
        Ok(Moment {
            tables,
            _files: Vec::new(),
        })
    }
}

/// A table's rows, before the engine is told of them.
struct Taken {
    name: String,
    schema: SchemaRef,
    batches: Vec<RecordBatch>,
    files: Vec<OnDisk>,
    /// Every row the table ever took.
    version: u64,
}

impl Taken {
    fn rows(self) -> Result<Rows, DataFusionError> {
        let fitted = self.batches.iter().map(|b| fit(b, &self.schema)).collect();
        let memory = MemTable::try_new(self.schema.clone(), vec![fitted])?;
        Ok(Rows {
            memory,
            files: self.files,
        })
    }
}

/// The first and the last `at` a row may have, Unix microseconds, to be let
/// through by all of `filters`.
fn lets(filters: &[Expr]) -> (i64, i64) {
    let (mut from, mut to) = (i64::MIN, i64::MAX);
    for filter in filters {
        let Expr::BinaryExpr(BinaryExpr { left, op, right }) = filter else {
            continue;
        };
        let (
            Expr::Column(column),
            Expr::Literal(ScalarValue::TimestampMicrosecond(Some(at), _), _),
        ) = (&**left, &**right)
        else {
            continue;
        };
        match op {
            Operator::Gt | Operator::GtEq if column.name == "at" => from = from.max(*at),
            Operator::Lt | Operator::LtEq if column.name == "at" => to = to.min(*at),
            _ => {}
        }
    }
    (from, to)
}

impl Rows {
    /// The files that may have a row `filters` let through, as the engine
    /// reads them.
    fn files(&self, filters: &[Expr]) -> Result<Option<ListingTable>, DataFusionError> {
        let (from, to) = lets(filters);
        let mut urls = Vec::new();
        for file in self.files.iter().filter(|f| f.from <= to && from <= f.to) {
            // A path is taken as it is: a `*` in it is no pattern.
            let url = reqwest::Url::from_file_path(&file.path);
            let url = url.map_err(|()| {
                let path = file.path.display();
                DataFusionError::Execution(format!("{path}: not a whole path"))
            })?;
            urls.push(ListingTableUrl::try_new(url, None)?);
        }
        if urls.is_empty() {
            return Ok(None);
        }
        let options = ListingOptions::new(Arc::new(ParquetFormat::default()));
        let config = ListingTableConfig::new_with_multi_paths(urls)
            .with_listing_options(options)
            .with_schema(self.memory.schema());
        ListingTable::try_new(config).map(Some)
    }
}

#[async_trait]
impl TableProvider for Rows {
    fn schema(&self) -> SchemaRef {
        self.memory.schema()
    }

    fn table_type(&self) -> TableType {
        TableType::Base
    }

    fn supports_filters_pushdown(
        &self,
        filters: &[&Expr],
    ) -> Result<Vec<TableProviderFilterPushDown>, DataFusionError> {
        Ok(vec![TableProviderFilterPushDown::Inexact; filters.len()])
    }

    async fn scan(
        &self,
        state: &dyn Session,
        projection: Option<&[usize]>,
        filters: &[Expr],
        limit: Option<usize>,
    ) -> Result<Arc<dyn ExecutionPlan>, DataFusionError> {
        let memory = self.memory.scan(state, projection, &[], limit).await?;
        let Some(files) = self.files(filters)? else {
            return Ok(memory);
        };
        let files = files.scan(state, projection, filters, limit).await?;
        UnionExec::try_new(vec![files, memory])
    }
}

fn time(ms: i64) -> ScalarValue {
    ScalarValue::TimestampMicrosecond(Some(ms.saturating_mul(1_000)), Some("UTC".into()))
}

/// A variable's value, as the engine takes it.
fn scalar(name: &str, value: &Value) -> Result<ScalarValue, String> {
    Ok(match value {
        Value::Null => ScalarValue::Utf8(None),
        Value::Bool(b) => ScalarValue::Boolean(Some(*b)),
        Value::String(s) => ScalarValue::Utf8(Some(s.clone())),
        Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(n), _, _) => ScalarValue::Int64(Some(n)),
            (_, Some(n), _) => ScalarValue::UInt64(Some(n)),
            (_, _, n) => ScalarValue::Float64(n),
        },
        Value::Array(words) => {
            let word = |w: &Value| w.as_str().map(|w| ScalarValue::Utf8(Some(w.to_string())));
            let words: Option<Vec<ScalarValue>> = words.iter().map(word).collect();
            let words = words.ok_or(format!("${name}: a list is of words"))?;
            ScalarValue::List(ScalarValue::new_list_nullable(&words, &DataType::Utf8))
        }
        Value::Object(_) => return Err(format!("${name}: not a value")),
    })
}

impl Store {
    /// **Runs `ask`** on the rows held now, in this process: for the
    /// program's own questions. It reads tables and nothing else: no file,
    /// no statement that changes a thing. The error is in words for who
    /// wrote the query.
    pub async fn query(&self, ask: &Ask) -> Result<Answer, String> {
        let Some(threads) = &self.0.threads else {
            return Err("the store is closing".to_string());
        };
        let (engine, ask, moment) = (self.0.engine.clone(), ask.clone(), self.moment(&ask.sql));
        let mut running = Running(threads.spawn(async move { engine.answer(&ask, moment).await }));
        let most = self.0.limits.query;
        match tokio::time::timeout(most, &mut running.0).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err("the query broke the engine".to_string()),
            Err(_) => Err(stopped(most)),
        }
    }

    /// Every table, with its rows where `sql` has its name, all of one
    /// moment.
    pub fn moment(&self, sql: &str) -> Moment {
        let sql = sql.to_ascii_lowercase();
        let mut state = lock(&self.0.state);
        let state = &mut *state;
        let mut tables = Vec::new();
        for (name, held) in &mut state.tables {
            let (mut batches, mut files) = (Vec::new(), Vec::new());
            if sql.contains(&name.to_ascii_lowercase()) {
                for part in &state.parts {
                    match (&part.memory, &part.files) {
                        (Some(memory), _) => {
                            batches.extend(memory.tables.get(name).into_iter().flatten().cloned());
                        }
                        (None, Some(on)) => {
                            let span = part.spans.iter().find(|s| s.table.name == *name);
                            files.extend(span.map(|s| OnDisk {
                                path: on.table(name),
                                from: s.from,
                                to: s.to,
                            }));
                        }
                        _ => {}
                    }
                }
                batches.extend_from_slice(held.batches());
            }
            tables.push(Taken {
                name: name.clone(),
                schema: held.schema.clone(),
                batches,
                files,
                version: held.taken,
            });
        }
        let kept = state.parts.iter().filter(|p| p.memory.is_none());
        let files = kept.filter_map(|p| p.files.clone()).collect();
        Moment {
            tables,
            _files: files,
        }
    }
}

/// The words for a query that ran longer than it may.
pub fn stopped(most: Duration) -> String {
    let most = most.as_secs();
    format!("the query ran for {most} s and was stopped: ask for a shorter range")
}

impl Engine {
    /// **Runs `ask`** on the rows of a moment, for as long as it takes.
    pub async fn answer(&self, ask: &Ask, moment: Moment) -> Result<Answer, String> {
        let said = |e: DataFusionError| match e.find_root() {
            DataFusionError::ResourcesExhausted(_) => "the query needs more memory than it may \
                have: ask for a shorter range or fewer rows, or start the dashboard with more \
                --memory"
                .to_string(),
            _ => e.strip_backtrace(),
        };
        let config = SessionConfig::new()
            .with_information_schema(true)
            .with_target_partitions(self.cores);
        let context = SessionContext::new_with_config_rt(config, self.env.clone());
        for function in self.functions.iter() {
            context.register_udf(function.clone());
        }
        let state = context.state();
        let dialect = state.config_options().sql_parser.dialect;
        let statement = state.sql_to_statement(&ask.sql, &dialect).map_err(said)?;
        let named = state.resolve_table_references(&statement).map_err(said)?;
        let named: Vec<String> = named.iter().map(|t| t.table().to_string()).collect();
        let mut tables = Vec::new();
        for table in moment.tables {
            let name = table.name.clone();
            if named.contains(&name) {
                tables.push(name.clone());
            }
            let rows = Arc::new(table.rows().map_err(said)?);
            context.register_table(name, rows).map_err(said)?;
        }

        let (from_ms, to_ms, step_ms) = ask.times(now() / 1_000);
        let mut values = HashMap::from([
            ("from".to_string(), time(from_ms)),
            ("to".to_string(), time(to_ms)),
            (
                "step".to_string(),
                ScalarValue::new_interval_mdn(0, 0, step_ms as i64 * 1_000_000),
            ),
        ]);
        for (name, value) in &ask.variables {
            values.insert(name.clone(), scalar(name, value)?);
        }
        let reads = SQLOptions::new()
            .with_allow_ddl(false)
            .with_allow_dml(false)
            .with_allow_statements(false);
        let plan = context.state().statement_to_plan(statement).await;
        let plan = plan.map_err(said)?;
        reads.verify_plan(&plan).map_err(said)?;
        let plan = plan
            .with_param_values(ParamValues::from(values))
            .map_err(said)?;

        let frame = context.execute_logical_plan(plan).await.map_err(said)?;
        let tasks = Arc::new(frame.task_ctx());
        let plan = frame.create_physical_plan().await.map_err(said)?;
        let mut stream = execute_stream(plan, tasks).map_err(said)?;
        let held = MemoryConsumer::new("answer").register(&context.runtime_env().memory_pool);
        let (schema, mut batches, mut rows) = (stream.schema(), Vec::new(), 0);
        let most = ask.rows as usize;
        let mut cut = false;
        while let Some(batch) = stream.next().await {
            let mut batch = batch.map_err(said)?;
            if rows + batch.num_rows() > most {
                batch = batch.slice(0, most - rows);
                cut = true;
            }
            rows += batch.num_rows();
            held.try_grow(batch.get_array_memory_size()).map_err(said)?;
            batches.push(batch);
            if cut {
                break;
            }
        }
        Ok(Answer {
            schema,
            batches,
            from_ms,
            to_ms,
            // Cut by it, or by a time of the query's own, or by none.
            step_ms: ask.step_ms(to_ms).unwrap_or(0),
            cut,
            tables,
            _held: held,
        })
    }
}

#[cfg(test)]
mod tests {
    use datafusion::prelude::{col, lit};

    use super::*;

    #[test]
    fn what_a_filter_says_of_the_time_says_which_files_are_read() {
        let at = |at| {
            lit(ScalarValue::TimestampMicrosecond(
                Some(at),
                Some("UTC".into()),
            ))
        };
        let asked = [
            col("at").gt_eq(at(5)),
            col("at").lt_eq(at(9)),
            // Neither says when.
            col("sent").gt_eq(at(7)),
            col("at").gt(at(8)).or(col("venue").eq(lit("a"))),
        ];
        assert_eq!(lets(&asked), (5, 9));
        assert_eq!(lets(&asked[2..]), (i64::MIN, i64::MAX));
    }
}
