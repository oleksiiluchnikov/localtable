use std::path::PathBuf;

use anyhow::Result;

use localtable::{
    adapters::airtable::discovery::{
        FieldExplanation, SchemaAnnotations, SchemaGraph, SchemaModel, SchemaPathExplanation,
        SchemaSummary, TableFieldCatalog,
    },
    application::AppState,
    config::Config,
};

use crate::cli::commands::SchemaCommands;

pub(crate) async fn run(command: SchemaCommands) -> Result<()> {
    match command {
        SchemaCommands::Summary {
            base_id,
            annotations,
            json,
        } => run_summary(&base_id, annotations, json).await,
        SchemaCommands::Table {
            base_id,
            table_id,
            annotations,
            json,
        } => run_table(&base_id, &table_id, annotations, json).await,
        SchemaCommands::Graph {
            base_id,
            annotations,
            json,
        } => run_graph(&base_id, annotations, json).await,
        SchemaCommands::ExplainField {
            base_id,
            table_id,
            field_id,
            annotations,
            json,
        } => run_explain_field(&base_id, &table_id, &field_id, annotations, json).await,
        SchemaCommands::Path {
            base_id,
            from_table_id,
            to_table_id,
            annotations,
            json,
        } => run_path(&base_id, &from_table_id, &to_table_id, annotations, json).await,
    }
}

async fn run_summary(base_id: &str, annotations: Option<PathBuf>, json: bool) -> Result<()> {
    let (schema, annotations) = load_schema(base_id, annotations).await?;
    let summary = SchemaSummary::from_schema(&schema, annotations.as_ref());

    if json {
        println!("{}", serde_json::to_string_pretty(&summary)?);
    } else {
        println!("{}", summary.render_text());
    }

    Ok(())
}

async fn run_table(
    base_id: &str,
    table_id: &str,
    annotations: Option<PathBuf>,
    json: bool,
) -> Result<()> {
    let (schema, annotations) = load_schema(base_id, annotations).await?;
    let catalog = TableFieldCatalog::from_schema(&schema, table_id, annotations.as_ref())?;

    if json {
        println!("{}", serde_json::to_string_pretty(&catalog)?);
    } else {
        println!("{}", catalog.render_text());
    }

    Ok(())
}

async fn run_graph(base_id: &str, annotations: Option<PathBuf>, json: bool) -> Result<()> {
    let (schema, annotations) = load_schema(base_id, annotations).await?;
    let graph = SchemaGraph::from_schema(&schema, annotations.as_ref());

    if json {
        println!("{}", serde_json::to_string_pretty(&graph)?);
    } else {
        println!("{}", graph.render_text());
    }

    Ok(())
}

async fn run_explain_field(
    base_id: &str,
    table_id: &str,
    field_id: &str,
    annotations: Option<PathBuf>,
    json: bool,
) -> Result<()> {
    let (schema, annotations) = load_schema(base_id, annotations).await?;
    let explanation =
        FieldExplanation::from_schema(&schema, table_id, field_id, annotations.as_ref())?;

    if json {
        println!("{}", serde_json::to_string_pretty(&explanation)?);
    } else {
        println!("{}", explanation.render_text());
    }

    Ok(())
}

async fn run_path(
    base_id: &str,
    from_table_id: &str,
    to_table_id: &str,
    annotations: Option<PathBuf>,
    json: bool,
) -> Result<()> {
    let (schema, annotations) = load_schema(base_id, annotations).await?;
    let graph = SchemaGraph::from_schema(&schema, annotations.as_ref());
    let explanation = SchemaPathExplanation::from_graph(&graph, from_table_id, to_table_id)?;

    if json {
        println!("{}", serde_json::to_string_pretty(&explanation)?);
    } else {
        println!("{}", explanation.render_text());
    }

    Ok(())
}

async fn load_schema(
    base_id: &str,
    annotations: Option<PathBuf>,
) -> Result<(
    SchemaModel,
    Option<localtable::adapters::airtable::discovery::AppliedAnnotations>,
)> {
    let config = Config::load()?;
    let state = AppState::new(config)?;
    let raw_schema = state.airtable.fetch_schema_cached(base_id).await?;
    let schema = SchemaModel::from_schema_value(base_id, &raw_schema)?;
    let annotations = match annotations {
        Some(path) => Some(SchemaAnnotations::load_from_path(&path)?.apply_to_schema(&schema)),
        None => None,
    };
    Ok((schema, annotations))
}
