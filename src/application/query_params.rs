use anyhow::Result;

use crate::adapters::airtable::SortSpec;

/// Parsed query parameters relevant to Airtable record fetching.
#[derive(Default, Clone)]
pub struct ParsedQueryParams {
    pub view: Option<String>,
    pub filter: Option<String>,
    pub max_records: Option<u32>,
    pub offset: Option<String>,
    pub fields: Vec<String>,
    pub sort: Vec<SortSpec>,
    pub return_fields_by_field_id: bool,
    pub force_refresh: bool,
    pub resolve_links: bool,
}

/// Parsed local-search query parameters.
#[derive(Default, Clone)]
pub struct SearchQueryParams {
    pub query: String,
    pub fields: Vec<String>,
}

/// Build a cache key matching the daemon cache layout.
pub fn build_cache_key(base_id: &str, table_id: &str, params: &ParsedQueryParams) -> String {
    let mut key = format!("base:{}:table:{}:records", base_id, table_id);
    if let Some(view) = &params.view {
        key.push_str(&format!(":view:{}", view));
    }
    if let Some(filter) = &params.filter {
        let hash = format!("{:x}", md5::compute(filter.as_bytes()));
        key.push_str(&format!(":filter:{}", hash));
    }
    if !params.sort.is_empty() {
        let sort_repr = params
            .sort
            .iter()
            .map(|sort| format!("{}:{}", sort.field, sort.direction))
            .collect::<Vec<_>>()
            .join(",");
        let hash = format!("{:x}", md5::compute(sort_repr.as_bytes()));
        key.push_str(&format!(":sort:{}", hash));
    }
    if let Some(max_records) = params.max_records {
        key.push_str(&format!(":max:{}", max_records));
    }
    if let Some(offset) = &params.offset {
        let hash = format!("{:x}", md5::compute(offset.as_bytes()));
        key.push_str(&format!(":offset:{}", hash));
    }
    if params.resolve_links {
        key.push_str(":resolved");
    }
    if !params.fields.is_empty() {
        let mut sorted_fields = params.fields.clone();
        sorted_fields.sort();
        let hash = format!("{:x}", md5::compute(sorted_fields.join(",").as_bytes()));
        key.push_str(&format!(":fields:{}", hash));
    }
    if params.return_fields_by_field_id {
        key.push_str(":by_field_id");
    }
    key
}

impl ParsedQueryParams {
    /// Return the equivalent params without link resolution enabled.
    ///
    /// This preserves every cache-affecting dimension except the resolved
    /// payload flag so callers can probe for a compatible unresolved entry.
    #[must_use]
    pub fn unresolved_variant(&self) -> Option<Self> {
        if !self.resolve_links {
            return None;
        }

        let mut params = self.clone();
        params.resolve_links = false;
        Some(params)
    }

    /// Build query params from Airtable-compatible raw query-string pairs.
    pub fn from_pairs(pairs: &[(String, String)]) -> Self {
        let mut params = Self::default();
        let mut sort_map: std::collections::BTreeMap<usize, (Option<String>, Option<String>)> =
            std::collections::BTreeMap::new();

        for (key, value) in pairs {
            if let Some(rest) = key.strip_prefix("sort[") {
                if let Some(bracket) = rest.find(']') {
                    let index_str = &rest[..bracket];
                    let suffix = &rest[bracket + 1..];
                    if let Ok(index) = index_str.parse::<usize>() {
                        let entry = sort_map.entry(index).or_insert((None, None));
                        if suffix == "[field]" {
                            entry.0 = Some(value.clone());
                        } else if suffix == "[direction]" {
                            entry.1 = Some(value.clone());
                        }
                    }
                }
                continue;
            }

            match key.as_str() {
                "view" => params.view = Some(value.clone()),
                "filterByFormula" => params.filter = Some(value.clone()),
                "maxRecords" => params.max_records = value.parse().ok(),
                "offset" => params.offset = Some(value.clone()),
                "fields[]" => params.fields.push(value.clone()),
                "returnFieldsByFieldId" => {
                    params.return_fields_by_field_id = value == "true" || value == "1"
                }
                _ => {}
            }
        }

        for (_, (field, direction)) in sort_map {
            if let Some(field) = field {
                params.sort.push(SortSpec {
                    field,
                    direction: direction.unwrap_or_else(|| "asc".to_string()),
                });
            }
        }

        params
    }

    /// Apply local-only daemon controls supplied via request headers.
    pub fn apply_local_controls(
        &mut self,
        cache_control: Option<&str>,
        resolve_links: Option<&str>,
    ) {
        self.force_refresh =
            matches!(cache_control, Some(value) if value.eq_ignore_ascii_case("refresh"));
        self.resolve_links = matches!(resolve_links, Some(value) if value == "1" || value.eq_ignore_ascii_case("true"));
    }

    /// Convert transport query params to Airtable fetch params.
    pub fn to_fetch_params(&self) -> crate::adapters::airtable::FetchParams {
        crate::adapters::airtable::FetchParams {
            view: self.view.clone(),
            filter: self.filter.clone(),
            max_records: self.max_records,
            offset: self.offset.clone(),
            sort: self.sort.clone(),
            fields: self.fields.clone(),
            return_fields_by_field_id: self.return_fields_by_field_id,
        }
    }
}

impl SearchQueryParams {
    /// Build search params from raw query-string pairs.
    pub fn from_pairs(pairs: &[(String, String)]) -> Result<Self> {
        let mut query = None;
        let mut fields = Vec::new();

        for (key, value) in pairs {
            match key.as_str() {
                "q" => query = Some(value.clone()),
                "fields[]" => fields.push(value.clone()),
                _ => {}
            }
        }

        Ok(Self {
            query: query.ok_or_else(|| anyhow::anyhow!("Missing required query parameter 'q'"))?,
            fields,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_return_fields_by_field_id() {
        let params = ParsedQueryParams::from_pairs(&[("returnFieldsByFieldId".into(), "1".into())]);
        assert!(params.return_fields_by_field_id);
    }

    #[test]
    fn parse_fields_projection() {
        let params = ParsedQueryParams::from_pairs(&[
            ("fields[]".into(), "Name".into()),
            ("fields[]".into(), "Status".into()),
        ]);
        assert_eq!(params.fields, vec!["Name", "Status"]);
    }

    #[test]
    fn to_fetch_params_forwards_fields_and_flags() {
        let params = ParsedQueryParams::from_pairs(&[
            ("fields[]".into(), "Name".into()),
            ("fields[]".into(), "Status".into()),
            ("returnFieldsByFieldId".into(), "1".into()),
            ("view".into(), "Grid".into()),
        ]);
        let fetch = params.to_fetch_params();
        assert_eq!(fetch.fields, vec!["Name", "Status"]);
        assert!(fetch.return_fields_by_field_id);
        assert_eq!(fetch.view.as_deref(), Some("Grid"));
    }

    #[test]
    fn cache_key_includes_fields_and_by_field_id() {
        let mut params = ParsedQueryParams::default();
        assert_eq!(
            build_cache_key("appXXX", "tblYYY", &params),
            "base:appXXX:table:tblYYY:records"
        );

        params.return_fields_by_field_id = true;
        assert!(build_cache_key("appXXX", "tblYYY", &params).ends_with(":by_field_id"));

        params.return_fields_by_field_id = false;
        params.fields = vec!["Status".into(), "Name".into()];
        let key = build_cache_key("appXXX", "tblYYY", &params);
        params.fields = vec!["Name".into(), "Status".into()];
        assert_eq!(key, build_cache_key("appXXX", "tblYYY", &params));
    }

    #[test]
    fn unresolved_variant_removes_only_resolved_dimension() {
        let params = ParsedQueryParams {
            view: Some("Grid".into()),
            filter: Some("{Status}='Open'".into()),
            max_records: Some(20),
            offset: Some("itrNEXT".into()),
            fields: vec!["Name".into(), "Status".into()],
            sort: vec![SortSpec {
                field: "Name".into(),
                direction: "asc".into(),
            }],
            return_fields_by_field_id: true,
            force_refresh: false,
            resolve_links: true,
        };

        let unresolved = params
            .unresolved_variant()
            .expect("resolved params should produce unresolved variant");

        assert!(!unresolved.resolve_links);
        assert_eq!(unresolved.view, params.view);
        assert_eq!(unresolved.filter, params.filter);
        assert_eq!(unresolved.max_records, params.max_records);
        assert_eq!(unresolved.offset, params.offset);
        assert_eq!(unresolved.fields, params.fields);
        assert_eq!(unresolved.sort.len(), params.sort.len());
        assert!(unresolved.return_fields_by_field_id);

        let resolved_key = build_cache_key("appXXX", "tblYYY", &params);
        let unresolved_key = build_cache_key("appXXX", "tblYYY", &unresolved);
        assert!(resolved_key.contains(":resolved"));
        assert!(!unresolved_key.contains(":resolved"));
        assert_ne!(resolved_key, unresolved_key);
    }

    #[test]
    fn parse_search_query_requires_q() {
        assert!(SearchQueryParams::from_pairs(&[]).is_err());
    }
}
