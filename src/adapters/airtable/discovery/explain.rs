use std::collections::{HashMap, HashSet, VecDeque};

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    AppliedAnnotations, FieldClassificationTag, FieldSourceKind, SchemaGraph, SchemaGraphEdge,
    SchemaModel,
};

/// Focused explanation for one schema field.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FieldExplanation {
    pub base_id: String,
    pub table_id: String,
    pub table_name: String,
    pub field_id: String,
    pub field_name: String,
    pub field_type: String,
    pub source: FieldSourceKind,
    pub tags: Vec<FieldClassificationTag>,
    pub linked_table_id: Option<String>,
    pub choices: Vec<super::SelectChoice>,
    pub options: Option<Value>,
    pub role: Option<String>,
    pub explanation: String,
}

impl FieldExplanation {
    pub fn from_schema(
        schema: &SchemaModel,
        table_id: &str,
        field_id: &str,
        annotations: Option<&AppliedAnnotations>,
    ) -> Result<Self> {
        let table = schema
            .table(table_id)
            .ok_or_else(|| anyhow!("Unknown table `{}` in base `{}`", table_id, schema.base_id))?;
        let field = table
            .fields
            .iter()
            .find(|field| field.id == field_id)
            .ok_or_else(|| anyhow!("Unknown field `{}` in table `{}`", field_id, table_id))?;
        let role = annotations
            .and_then(|applied| applied.tables.get(table_id))
            .and_then(|table_entry| table_entry.fields.get(field_id))
            .and_then(|field_entry| field_entry.role.as_ref())
            .cloned();
        let explanation = match field.source {
            FieldSourceKind::Stored => "Stored field; values are entered directly.".to_string(),
            FieldSourceKind::Linked => format!(
                "Linked-record field; stores references into `{}`.",
                field.linked_table_id.as_deref().unwrap_or("unknown-table")
            ),
            FieldSourceKind::Lookup => {
                "Derived lookup field; Airtable computes it from linked record values.".to_string()
            }
            FieldSourceKind::Rollup => {
                "Derived rollup field; Airtable aggregates linked record values.".to_string()
            }
            FieldSourceKind::Formula => {
                "Derived formula field; Airtable computes it from formula logic.".to_string()
            }
            FieldSourceKind::Computed => "Field computed or managed by Airtable.".to_string(),
        };

        Ok(Self {
            base_id: schema.base_id.clone(),
            table_id: table.id.clone(),
            table_name: table.name.clone(),
            field_id: field.id.clone(),
            field_name: field.name.clone(),
            field_type: field.field_type.clone(),
            source: field.source,
            tags: field.classification_tags(),
            linked_table_id: field.linked_table_id.clone(),
            choices: field.choices.clone(),
            options: field.options.clone(),
            role,
            explanation,
        })
    }

    pub fn render_text(&self) -> String {
        let tags = self
            .tags
            .iter()
            .map(|tag| format!("{:?}", tag))
            .collect::<Vec<_>>()
            .join(", ");
        let linked = self
            .linked_table_id
            .as_ref()
            .map(|table_id| format!("\nLinked table: {}", table_id))
            .unwrap_or_default();
        let role = self
            .role
            .as_ref()
            .map(|role| format!("\nRole: {}", role))
            .unwrap_or_default();
        format!(
            "Field: {} ({})\nTable: {} ({})\nType: {}\nSource: {:?}\nTags: {}{}{}\nExplanation: {}",
            self.field_name,
            self.field_id,
            self.table_name,
            self.table_id,
            self.field_type,
            self.source,
            tags,
            linked,
            role,
            self.explanation,
        )
    }
}

/// Directed path explanation between two tables.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SchemaPathExplanation {
    pub base_id: String,
    pub from_table_id: String,
    pub to_table_id: String,
    pub steps: Vec<SchemaPathStep>,
}

impl SchemaPathExplanation {
    pub fn from_graph(graph: &SchemaGraph, from_table_id: &str, to_table_id: &str) -> Result<Self> {
        let mut queue = VecDeque::from([from_table_id.to_string()]);
        let mut visited = HashSet::from([from_table_id.to_string()]);
        let mut parents: HashMap<String, (String, SchemaGraphEdge)> = HashMap::new();

        while let Some(current) = queue.pop_front() {
            for edge in graph
                .edges
                .iter()
                .filter(|edge| edge.from_table_id == current)
            {
                if visited.insert(edge.to_table_id.clone()) {
                    parents.insert(edge.to_table_id.clone(), (current.clone(), edge.clone()));
                    if edge.to_table_id == to_table_id {
                        queue.clear();
                        break;
                    }
                    queue.push_back(edge.to_table_id.clone());
                }
            }
        }

        if from_table_id != to_table_id && !parents.contains_key(to_table_id) {
            return Err(anyhow!(
                "No directed path from `{}` to `{}` in base `{}`",
                from_table_id,
                to_table_id,
                graph.base_id
            ));
        }

        let mut steps = Vec::new();
        let mut current = to_table_id.to_string();
        while current != from_table_id {
            let (previous, edge) = parents
                .get(&current)
                .cloned()
                .ok_or_else(|| anyhow!("Failed to reconstruct path to `{}`", current))?;
            steps.push(SchemaPathStep {
                from_table_id: edge.from_table_id,
                to_table_id: edge.to_table_id,
                kind: edge.kind,
                label: edge.label,
            });
            current = previous;
        }
        steps.reverse();

        Ok(Self {
            base_id: graph.base_id.clone(),
            from_table_id: from_table_id.to_string(),
            to_table_id: to_table_id.to_string(),
            steps,
        })
    }

    pub fn render_text(&self) -> String {
        let mut lines = vec![format!(
            "Path: {} -> {} in {}",
            self.from_table_id, self.to_table_id, self.base_id
        )];
        for step in &self.steps {
            let label = step
                .label
                .as_ref()
                .map(|label| format!(" [{}]", label))
                .unwrap_or_default();
            lines.push(format!(
                "- {} -> {} | {:?}{}",
                step.from_table_id, step.to_table_id, step.kind, label
            ));
        }
        lines.join("\n")
    }
}

/// One edge in an explained table path.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SchemaPathStep {
    pub from_table_id: String,
    pub to_table_id: String,
    pub kind: super::SchemaGraphEdgeKind,
    pub label: Option<String>,
}

#[cfg(test)]
mod tests {
    use crate::adapters::airtable::discovery::{
        FieldExplanation, SchemaAnnotations, SchemaGraph, SchemaModel, SchemaPathExplanation,
    };

    #[test]
    fn explains_field_source_and_annotations_role() {
        let schema = SchemaModel::from_schema_value(
            "appTasks",
            &serde_json::json!({
                "tables": [{
                    "id": "tblTasks",
                    "name": "Tasks",
                    "primaryFieldId": "fldAction",
                    "fields": [
                        {"id": "fldAction", "name": "Action", "type": "singleLineText"},
                        {"id": "fldFeature", "name": "Feature", "type": "multipleRecordLinks", "options": {"linkedTableId": "tblFeatures"}}
                    ]
                }]
            }),
        )
        .unwrap();
        let annotations: SchemaAnnotations = toml::from_str(
            r#"
                [bases.appTasks.tables.tblTasks.fields.fldFeature]
                role = "parent-feature"
            "#,
        )
        .unwrap();
        let annotations = annotations.apply_to_schema(&schema);
        let explanation =
            FieldExplanation::from_schema(&schema, "tblTasks", "fldFeature", Some(&annotations))
                .unwrap();

        assert_eq!(explanation.role.as_deref(), Some("parent-feature"));
        assert_eq!(explanation.linked_table_id.as_deref(), Some("tblFeatures"));
    }

    #[test]
    fn explains_directed_path_between_tables() {
        let schema = SchemaModel::from_schema_value(
            "appTasks",
            &serde_json::json!({
                "tables": [
                    {"id": "tblTasks", "name": "Tasks", "primaryFieldId": "fldAction", "fields": [{"id": "fldFeature", "name": "Feature", "type": "multipleRecordLinks", "options": {"linkedTableId": "tblFeatures"}}]},
                    {"id": "tblFeatures", "name": "Features", "primaryFieldId": "fldTitle", "fields": [{"id": "fldProject", "name": "Project", "type": "multipleRecordLinks", "options": {"linkedTableId": "tblProjects"}}]},
                    {"id": "tblProjects", "name": "Projects", "primaryFieldId": "fldName", "fields": [{"id": "fldName", "name": "Name", "type": "singleLineText"}]}
                ]
            }),
        )
        .unwrap();
        let graph = SchemaGraph::from_schema(&schema, None);
        let path = SchemaPathExplanation::from_graph(&graph, "tblTasks", "tblProjects").unwrap();

        assert_eq!(path.steps.len(), 2);
        assert_eq!(path.steps[0].to_table_id, "tblFeatures");
        assert_eq!(path.steps[1].to_table_id, "tblProjects");
    }
}
