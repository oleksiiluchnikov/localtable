use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::{AppliedAnnotations, SchemaModel};

/// Compact table graph for one Airtable base.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SchemaGraph {
    pub base_id: String,
    pub nodes: Vec<SchemaGraphNode>,
    pub edges: Vec<SchemaGraphEdge>,
}

impl SchemaGraph {
    pub fn from_schema(schema: &SchemaModel, annotations: Option<&AppliedAnnotations>) -> Self {
        let nodes = schema
            .tables
            .iter()
            .map(|table| SchemaGraphNode {
                table_id: table.id.clone(),
                table_name: table.name.clone(),
                role: annotations
                    .and_then(|applied| applied.tables.get(&table.id))
                    .and_then(|entry| entry.role.as_ref())
                    .cloned(),
            })
            .collect::<Vec<_>>();

        let mut edges = schema
            .tables
            .iter()
            .flat_map(|table| {
                table.fields.iter().filter_map(|field| {
                    field
                        .linked_table_id
                        .as_ref()
                        .map(|target| SchemaGraphEdge {
                            from_table_id: table.id.clone(),
                            to_table_id: target.clone(),
                            kind: SchemaGraphEdgeKind::Link,
                            label: Some(field.name.clone()),
                        })
                })
            })
            .collect::<Vec<_>>();

        if let Some(applied) = annotations {
            for (table_id, table_annotations) in &applied.tables {
                if let Some(parent) = &table_annotations.parent_table_id {
                    edges.push(SchemaGraphEdge {
                        from_table_id: table_id.clone(),
                        to_table_id: parent.clone(),
                        kind: SchemaGraphEdgeKind::Parent,
                        label: Some("parent".to_string()),
                    });
                }
                for window in table_annotations.path.windows(2) {
                    edges.push(SchemaGraphEdge {
                        from_table_id: window[0].clone(),
                        to_table_id: window[1].clone(),
                        kind: SchemaGraphEdgeKind::Path,
                        label: Some("path".to_string()),
                    });
                }
            }
        }

        let mut seen = BTreeSet::new();
        edges.retain(|edge| {
            seen.insert((
                edge.from_table_id.clone(),
                edge.to_table_id.clone(),
                edge.kind.clone(),
                edge.label.clone(),
            ))
        });

        Self {
            base_id: schema.base_id.clone(),
            nodes,
            edges,
        }
    }

    pub fn render_text(&self) -> String {
        let mut lines = vec![
            format!("Base graph: {}", self.base_id),
            "Nodes:".to_string(),
        ];
        for node in &self.nodes {
            let role = node
                .role
                .as_ref()
                .map(|role| format!(" | role: {}", role))
                .unwrap_or_default();
            lines.push(format!("- {} ({}){}", node.table_name, node.table_id, role));
        }

        lines.push("Edges:".to_string());
        for edge in &self.edges {
            let label = edge
                .label
                .as_ref()
                .map(|label| format!(" [{}]", label))
                .unwrap_or_default();
            lines.push(format!(
                "- {} -> {} | {:?}{}",
                edge.from_table_id, edge.to_table_id, edge.kind, label
            ));
        }

        lines.join("\n")
    }
}

/// One table node in the schema graph.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SchemaGraphNode {
    pub table_id: String,
    pub table_name: String,
    pub role: Option<String>,
}

/// One directed edge between two tables.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct SchemaGraphEdge {
    pub from_table_id: String,
    pub to_table_id: String,
    pub kind: SchemaGraphEdgeKind,
    pub label: Option<String>,
}

/// Edge types supported by the schema graph.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum SchemaGraphEdgeKind {
    Link,
    Parent,
    Path,
}

#[cfg(test)]
mod tests {
    use crate::adapters::airtable::discovery::{
        SchemaAnnotations, SchemaGraph, SchemaGraphEdgeKind, SchemaModel,
    };

    #[test]
    fn graph_includes_links_and_annotated_parents_and_paths() {
        let schema = SchemaModel::from_schema_value(
            "appTasks",
            &serde_json::json!({
                "tables": [
                    {
                        "id": "tblTasks",
                        "name": "Tasks",
                        "primaryFieldId": "fldAction",
                        "fields": [
                            {"id": "fldAction", "name": "Action", "type": "singleLineText"},
                            {"id": "fldFeature", "name": "Feature", "type": "multipleRecordLinks", "options": {"linkedTableId": "tblFeatures"}}
                        ]
                    },
                    {
                        "id": "tblFeatures",
                        "name": "Features",
                        "primaryFieldId": "fldTitle",
                        "fields": [{"id": "fldTitle", "name": "Title", "type": "singleLineText"}]
                    }
                ]
            }),
        )
        .unwrap();
        let annotations: SchemaAnnotations = toml::from_str(
            r#"
                [bases.appTasks.tables.tblTasks]
                role = "task"
                parent_table_id = "tblFeatures"
                path = ["tblTasks", "tblFeatures"]
            "#,
        )
        .unwrap();
        let annotations = annotations.apply_to_schema(&schema);
        let graph = SchemaGraph::from_schema(&schema, Some(&annotations));

        assert_eq!(graph.nodes.len(), 2);
        for kind in [
            SchemaGraphEdgeKind::Link,
            SchemaGraphEdgeKind::Parent,
            SchemaGraphEdgeKind::Path,
        ] {
            assert!(graph.edges.iter().any(|edge| {
                edge.from_table_id == "tblTasks"
                    && edge.to_table_id == "tblFeatures"
                    && edge.kind == kind
            }));
        }
        assert!(graph
            .nodes
            .iter()
            .any(|node| node.role.as_deref() == Some("task")));
    }
}
