use anyhow::{bail, ensure, Result};
use clap::Parser;
use futures::future::try_join_all;
use localtable::adapters::{airtable::Record, unix::protocol::Request};
use localtable::application::ParsedQueryParams;
use localtable::testing::live_bench::{run_benchmarks, BenchObservation, BenchScenario};
use localtable::testing::live_runtime::{
    prepare_live_runtime, PreparedLiveRuntime, TransportSummary,
};
use reqwest::Method;
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const BASE_ID: &str = "appLIVEBENCH";
const TABLE_ID: &str = "tblCACHEDREADS";
const DEFAULT_MEASURED_RUNS: usize = 8;
const DEFAULT_RECORD_COUNT: usize = 500;
const DEFAULT_WARMUP_RUNS: usize = 2;
const MAX_RECORDS_VARIANT_LIMIT: usize = 50;

#[derive(Debug, Parser)]
#[command(about = "Run live cached-read benchmarks against an in-process localtable daemon")]
struct Cli {
    #[arg(long, default_value = "1")]
    concurrency: String,
    #[arg(long)]
    json: bool,
    #[arg(long)]
    list: bool,
    #[arg(long, default_value_t = DEFAULT_RECORD_COUNT)]
    records: usize,
    #[arg(long, default_value_t = DEFAULT_MEASURED_RUNS)]
    rounds: usize,
    #[arg(long)]
    targets: Option<String>,
    #[arg(long, default_value_t = DEFAULT_WARMUP_RUNS)]
    warmups: usize,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum TransportKind {
    Http,
    Unix,
}

#[derive(Clone)]
struct CachedReadVariant {
    id_suffix: &'static str,
    label_suffix: &'static str,
    params: ParsedQueryParams,
    path: String,
    records: Vec<Record>,
}

#[derive(Debug, Clone, Serialize)]
struct CachedReadTarget {
    concurrency: usize,
    id: String,
    label: String,
    path: String,
    transport: TransportKind,
}

#[derive(Debug, Serialize)]
struct JsonReport {
    records_seeded: usize,
    rounds: usize,
    summaries: Vec<localtable::testing::live_bench::BenchSummary>,
    targets: Vec<CachedReadTarget>,
    warmups: usize,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    ensure!(cli.records > 0, "records must be greater than zero");
    ensure!(cli.rounds > 0, "rounds must be greater than zero");

    let variants = build_variants(cli.records);
    let targets = build_targets(&variants);

    if cli.list {
        print_target_list(&targets, cli.json)?;
        return Ok(());
    }

    let concurrency_levels = parse_concurrency_levels(&cli.concurrency)?;
    let selected_targets = select_targets(&targets, cli.targets.as_deref())?;
    let expanded_targets = expand_targets_for_concurrency(&selected_targets, &concurrency_levels);
    let runtime = Arc::new(prepare_live_runtime().await?);
    seed_variants(runtime.as_ref(), &variants).await?;

    let scenarios = build_scenarios(runtime, &expanded_targets);
    let summaries = run_benchmarks(&scenarios, cli.warmups, cli.rounds).await?;

    if cli.json {
        let report = JsonReport {
            records_seeded: cli.records,
            rounds: cli.rounds,
            summaries,
            targets: expanded_targets,
            warmups: cli.warmups,
        };
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    print_human_summary(
        &expanded_targets,
        &summaries,
        cli.records,
        cli.rounds,
        cli.warmups,
    );
    Ok(())
}

fn build_scenarios(
    runtime: Arc<PreparedLiveRuntime>,
    targets: &[CachedReadTarget],
) -> Vec<BenchScenario> {
    targets
        .iter()
        .map(|target| {
            let runtime = runtime.clone();
            let target = target.clone();
            BenchScenario::new(target.id.clone(), target.label.clone(), move || {
                let runtime = runtime.clone();
                let target = target.clone();
                async move { run_target(runtime.as_ref(), &target).await }
            })
        })
        .collect()
}

fn build_targets(variants: &[CachedReadVariant]) -> Vec<CachedReadTarget> {
    let mut targets = Vec::with_capacity(variants.len() * 2);
    for variant in variants {
        targets.push(CachedReadTarget {
            concurrency: 1,
            id: format!("http:records:{}", variant.id_suffix),
            label: format!("HTTP cached records {}", variant.label_suffix),
            path: variant.path.clone(),
            transport: TransportKind::Http,
        });
        targets.push(CachedReadTarget {
            concurrency: 1,
            id: format!("unix:records:{}", variant.id_suffix),
            label: format!("Unix cached records {}", variant.label_suffix),
            path: variant.path.clone(),
            transport: TransportKind::Unix,
        });
    }
    targets
}

fn build_variants(record_count: usize) -> Vec<CachedReadVariant> {
    let full_records = create_sample_records(record_count);
    let projected_records = project_records(&full_records, &["Name", "Status"]);
    let mut sorted_records = projected_records.clone();
    sorted_records.sort_by(|left, right| name_field(right).cmp(name_field(left)));
    let limited_records = sorted_records
        .iter()
        .take(MAX_RECORDS_VARIANT_LIMIT)
        .cloned()
        .collect::<Vec<_>>();

    let default_params = ParsedQueryParams::default();
    let projected_params = ParsedQueryParams::from_pairs(&[
        ("fields[]".to_string(), "Name".to_string()),
        ("fields[]".to_string(), "Status".to_string()),
    ]);
    let sorted_params = ParsedQueryParams::from_pairs(&[
        ("fields[]".to_string(), "Name".to_string()),
        ("fields[]".to_string(), "Status".to_string()),
        ("sort[0][field]".to_string(), "Name".to_string()),
        ("sort[0][direction]".to_string(), "desc".to_string()),
    ]);
    let limited_params = ParsedQueryParams {
        max_records: Some(MAX_RECORDS_VARIANT_LIMIT as u32),
        ..sorted_params.clone()
    };

    vec![
        CachedReadVariant {
            id_suffix: "default",
            label_suffix: "full dataset",
            path: build_records_path(BASE_ID, TABLE_ID, &default_params),
            params: default_params,
            records: full_records,
        },
        CachedReadVariant {
            id_suffix: "fields",
            label_suffix: "projected fields",
            path: build_records_path(BASE_ID, TABLE_ID, &projected_params),
            params: projected_params,
            records: projected_records,
        },
        CachedReadVariant {
            id_suffix: "fields-sort",
            label_suffix: "projected fields with sort",
            path: build_records_path(BASE_ID, TABLE_ID, &sorted_params),
            params: sorted_params,
            records: sorted_records,
        },
        CachedReadVariant {
            id_suffix: "fields-sort-max",
            label_suffix: "projected fields with sort and maxRecords",
            path: build_records_path(BASE_ID, TABLE_ID, &limited_params),
            params: limited_params,
            records: limited_records,
        },
    ]
}

fn build_records_path(base_id: &str, table_id: &str, params: &ParsedQueryParams) -> String {
    let mut query_parts = Vec::new();
    if let Some(view) = &params.view {
        query_parts.push(format!("view={}", encode_query_component(view)));
    }
    if let Some(filter) = &params.filter {
        query_parts.push(format!(
            "filterByFormula={}",
            encode_query_component(filter)
        ));
    }
    if let Some(max_records) = params.max_records {
        query_parts.push(format!("maxRecords={max_records}"));
    }
    for field in &params.fields {
        query_parts.push(format!("fields%5B%5D={}", encode_query_component(field)));
    }
    for (index, sort) in params.sort.iter().enumerate() {
        query_parts.push(format!(
            "sort%5B{index}%5D%5Bfield%5D={}",
            encode_query_component(&sort.field)
        ));
        query_parts.push(format!(
            "sort%5B{index}%5D%5Bdirection%5D={}",
            encode_query_component(&sort.direction)
        ));
    }
    if params.return_fields_by_field_id {
        query_parts.push("returnFieldsByFieldId=1".to_string());
    }

    let route = format!("/v0/{base_id}/{table_id}");
    if query_parts.is_empty() {
        route
    } else {
        format!("{route}?{}", query_parts.join("&"))
    }
}

fn create_sample_records(count: usize) -> Vec<Record> {
    let statuses = ["Active", "Pending", "Done", "Archived"];
    (0..count)
        .map(|index| {
            let basename = format!("note-{:04}", index);
            Record {
                created_time: "2024-01-01T00:00:00.000Z".to_string(),
                fields: HashMap::from([
                    (
                        "Category".to_string(),
                        serde_json::json!(format!("Group {}", index % 7)),
                    ),
                    ("Name".to_string(), serde_json::json!(basename)),
                    (
                        "Notes".to_string(),
                        serde_json::json!(format!(
                            "Benchmark payload {} repeated text for cached reads",
                            index
                        )),
                    ),
                    (
                        "Priority".to_string(),
                        serde_json::json!(1 + (index % 5) as i64),
                    ),
                    (
                        "Status".to_string(),
                        serde_json::json!(statuses[index % statuses.len()]),
                    ),
                ]),
                id: format!("rec{:05}", index),
            }
        })
        .collect()
}

fn encode_query_component(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'-' | b'.' | b'_' | b'~' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' => {
                encoded.push(char::from(byte));
            }
            b' ' => encoded.push('+'),
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

fn format_number(value: f64) -> String {
    format!("{value:.3}")
}

fn name_field(record: &Record) -> &str {
    record
        .fields
        .get("Name")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn parse_csv(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(str::to_string)
        .collect()
}

fn parse_concurrency_levels(value: &str) -> Result<Vec<usize>> {
    let mut levels = Vec::new();
    for entry in parse_csv(value) {
        let level = entry
            .parse::<usize>()
            .map_err(|_| anyhow::anyhow!("invalid concurrency level: {entry}"))?;
        ensure!(level > 0, "concurrency must be greater than zero");
        if !levels.contains(&level) {
            levels.push(level);
        }
    }
    ensure!(
        !levels.is_empty(),
        "at least one concurrency level is required"
    );
    Ok(levels)
}

fn expand_targets_for_concurrency(
    targets: &[CachedReadTarget],
    concurrency_levels: &[usize],
) -> Vec<CachedReadTarget> {
    let mut expanded = Vec::with_capacity(targets.len() * concurrency_levels.len());
    for target in targets {
        for &concurrency in concurrency_levels {
            let mut expanded_target = target.clone();
            expanded_target.concurrency = concurrency;
            expanded_target.id = format!("{}:c{}", target.id, concurrency);
            expanded_target.label = format!("{} (c={})", target.label, concurrency);
            expanded.push(expanded_target);
        }
    }
    expanded
}

fn print_human_summary(
    targets: &[CachedReadTarget],
    summaries: &[localtable::testing::live_bench::BenchSummary],
    record_count: usize,
    rounds: usize,
    warmups: usize,
) {
    println!(
        "Live cached-read benchmark results ({} measured runs, {} warmups, {} seeded records)",
        rounds, warmups, record_count
    );
    println!("Runtime surface: HTTP and Unix cached `/v0/{{base}}/{{table}}` reads");
    println!();
    println!(
        "{:<32} {:>9} {:>9} {:>9} {:>9} {:>9} {:>9} {:>9}",
        "target", "avg ms", "med ms", "min ms", "max ms", "ops/s", "records", "bytes"
    );
    for summary in summaries {
        println!(
            "{:<32} {:>9} {:>9} {:>9} {:>9} {:>9} {:>9} {:>9}",
            summary.id,
            format_number(summary.average_ms),
            format_number(summary.median_ms),
            format_number(summary.min_ms),
            format_number(summary.max_ms),
            format_number(summary.ops_per_second),
            summary.last_observation.record_count,
            summary.last_observation.encoded_len,
        );
    }

    println!();
    println!("Selected targets:");
    for target in targets {
        println!("- {} -> {}", target.id, target.path);
    }
}

fn print_target_list(targets: &[CachedReadTarget], as_json: bool) -> Result<()> {
    if as_json {
        println!("{}", serde_json::to_string_pretty(targets)?);
        return Ok(());
    }

    for target in targets {
        println!("{}  {}", target.id, target.label);
    }
    Ok(())
}

fn project_records(records: &[Record], allowed_fields: &[&str]) -> Vec<Record> {
    let allowed = allowed_fields.iter().copied().collect::<HashSet<_>>();
    records
        .iter()
        .map(|record| Record {
            created_time: record.created_time.clone(),
            fields: record
                .fields
                .iter()
                .filter(|(field, _)| allowed.contains(field.as_str()))
                .map(|(field, value)| (field.clone(), value.clone()))
                .collect(),
            id: record.id.clone(),
        })
        .collect()
}

async fn run_target(
    runtime: &PreparedLiveRuntime,
    target: &CachedReadTarget,
) -> Result<BenchObservation> {
    let responses = if target.concurrency == 1 {
        vec![run_single_target(runtime, target).await?]
    } else {
        let futures = (0..target.concurrency).map(|_| run_single_target(runtime, target));
        try_join_all(futures).await?
    };

    let response = responses
        .first()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("benchmark run produced no responses"))?;

    Ok(BenchObservation {
        encoded_len: response.encoded_len,
        operation_count: target.concurrency,
        record_count: response.record_count,
        status: response.status,
    })
}

async fn run_single_target(
    runtime: &PreparedLiveRuntime,
    target: &CachedReadTarget,
) -> Result<TransportSummary> {
    match target.transport {
        TransportKind::Http => runtime.http_summary(Method::GET, &target.path, None).await,
        TransportKind::Unix => {
            let request = Request {
                id: None,
                method: "GET".to_string(),
                path: target.path.clone(),
                body: None,
                headers: Default::default(),
            };
            if target.concurrency > 1 {
                runtime.unix_summary_isolated(request).await
            } else {
                runtime.unix_summary(request).await
            }
        }
    }
}

fn select_targets(
    targets: &[CachedReadTarget],
    selection: Option<&str>,
) -> Result<Vec<CachedReadTarget>> {
    let Some(selection) = selection else {
        return Ok(targets.to_vec());
    };

    let requested = parse_csv(selection);
    let target_map = targets
        .iter()
        .map(|target| (target.id.as_str(), target))
        .collect::<HashMap<_, _>>();
    let mut selected_targets = Vec::with_capacity(requested.len());
    let mut missing = Vec::new();

    for id in requested {
        if let Some(target) = target_map.get(id.as_str()) {
            selected_targets.push((*target).clone());
        } else {
            missing.push(id);
        }
    }

    if !missing.is_empty() {
        bail!("Unknown benchmark target ids: {}", missing.join(", "));
    }

    Ok(selected_targets)
}

async fn seed_variants(
    runtime: &PreparedLiveRuntime,
    variants: &[CachedReadVariant],
) -> Result<()> {
    for variant in variants {
        runtime
            .seed_cached_records(BASE_ID, TABLE_ID, &variant.params, variant.records.clone())
            .await?;
    }
    Ok(())
}
