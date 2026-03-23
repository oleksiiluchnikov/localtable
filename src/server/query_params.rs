use anyhow::Result;

/// A single sort specification from query parameters.
#[derive(Default, Clone)]
pub struct SortSpec {
    pub field: String,
    pub direction: String,
}

/// Parsed query parameters relevant to Airtable record fetching.
#[derive(Default, Clone)]
pub struct ParsedQueryParams {
    pub view: Option<String>,
    pub filter: Option<String>,
    pub max_records: Option<u32>,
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

/// Parse a query string into key/value pairs.
pub fn parse_query(qs: &str) -> Vec<(String, String)> {
    if qs.is_empty() {
        return Vec::new();
    }

    qs.split('&')
        .filter_map(|pair| {
            let mut parts = pair.splitn(2, '=');
            let key = percent_decode(parts.next()?);
            let value = percent_decode(parts.next().unwrap_or(""));
            Some((key, value))
        })
        .collect()
}

/// Split a path into route + raw query string.
pub fn split_path_qs(path: &str) -> (&str, &str) {
    match path.find('?') {
        Some(index) => (&path[..index], &path[index + 1..]),
        None => (path, ""),
    }
}

/// Parse `/v0/{base_id}/{table_id}` routes.
pub fn parse_v0_records_route(route: &str) -> Result<(&str, &str)> {
    let parts: Vec<&str> = route.split('/').collect();
    if parts.len() != 4 || parts[1] != "v0" {
        return Err(anyhow::anyhow!(
            "Invalid path format: expected /v0/{{base_id}}/{{table_id}}"
        ));
    }

    Ok((parts[2], parts[3]))
}

/// Parse `/v0/{base_id}/{table_id}/{record_id}` routes.
pub fn parse_v0_record_route(route: &str) -> Result<(&str, &str, &str)> {
    let parts: Vec<&str> = route.split('/').collect();
    if parts.len() != 5 || parts[1] != "v0" {
        return Err(anyhow::anyhow!(
            "Invalid path format: expected /v0/{{base_id}}/{{table_id}}/{{record_id}}"
        ));
    }

    Ok((parts[2], parts[3], parts[4]))
}

/// Parse `/v0/meta/bases/{base_id}` routes.
pub fn parse_v0_base_metadata_route(route: &str) -> Result<&str> {
    let parts: Vec<&str> = route.split('/').collect();
    if parts.len() != 5 || parts[1] != "v0" || parts[2] != "meta" || parts[3] != "bases" {
        return Err(anyhow::anyhow!(
            "Invalid path format: expected /v0/meta/bases/{{base_id}}"
        ));
    }

    Ok(parts[4])
}

/// Parse `/v0/meta/bases/{base_id}/tables` routes.
pub fn parse_v0_schema_route(route: &str) -> Result<&str> {
    let parts: Vec<&str> = route.split('/').collect();
    if parts.len() != 6
        || parts[1] != "v0"
        || parts[2] != "meta"
        || parts[3] != "bases"
        || parts[5] != "tables"
    {
        return Err(anyhow::anyhow!(
            "Invalid path format: expected /v0/meta/bases/{{base_id}}/tables"
        ));
    }

    Ok(parts[4])
}

/// Parse `/v0/meta/bases/{base_id}/tables/{table_id}/fields` routes.
pub fn parse_v0_fields_route(route: &str) -> Result<(&str, &str)> {
    let parts: Vec<&str> = route.split('/').collect();
    if parts.len() != 8
        || parts[1] != "v0"
        || parts[2] != "meta"
        || parts[3] != "bases"
        || parts[5] != "tables"
        || parts[7] != "fields"
    {
        return Err(anyhow::anyhow!(
            "Invalid path format: expected /v0/meta/bases/{{base_id}}/tables/{{table_id}}/fields"
        ));
    }

    Ok((parts[4], parts[6]))
}

/// Parse `/_local/search/bases/{base_id}/tables/{table_id}` routes.
pub fn parse_local_search_route(route: &str) -> Result<(&str, &str)> {
    let parts: Vec<&str> = route.split('/').collect();
    if parts.len() != 7
        || parts[1] != "_local"
        || parts[2] != "search"
        || parts[3] != "bases"
        || parts[5] != "tables"
    {
        return Err(anyhow::anyhow!(
            "Invalid path format: expected /_local/search/bases/{{base_id}}/tables/{{table_id}}"
        ));
    }

    Ok((parts[4], parts[6]))
}

/// Parse `/_local/cache/bases/{base_id}/tables/{table_id}` routes.
pub fn parse_local_cache_table_route(route: &str) -> Result<(&str, &str)> {
    let parts: Vec<&str> = route.split('/').collect();
    if parts.len() != 7
        || parts[1] != "_local"
        || parts[2] != "cache"
        || parts[3] != "bases"
        || parts[5] != "tables"
    {
        return Err(anyhow::anyhow!(
            "Invalid path format: expected /_local/cache/bases/{{base_id}}/tables/{{table_id}}"
        ));
    }

    Ok((parts[4], parts[6]))
}

/// Build a cache key matching the daemon cache layout.
pub fn build_cache_key(base_id: &str, table_id: &str, params: &ParsedQueryParams) -> String {
    let mut key = format!("base:{}:table:{}", base_id, table_id);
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
        self.force_refresh = matches!(cache_control, Some(value) if value.eq_ignore_ascii_case("bypass") || value.eq_ignore_ascii_case("refresh"));
        self.resolve_links = matches!(resolve_links, Some(value) if value == "1" || value.eq_ignore_ascii_case("true"));
    }

    /// Convert transport query params to Airtable fetch params.
    pub fn to_fetch_params(&self) -> crate::airtable::FetchParams {
        crate::airtable::FetchParams {
            view: self.view.clone(),
            filter: self.filter.clone(),
            max_records: self.max_records,
            sort: self
                .sort
                .iter()
                .map(|sort| crate::airtable::SortSpec {
                    field: sort.field.clone(),
                    direction: sort.direction.clone(),
                })
                .collect(),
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

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;

    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[index + 1..index + 3]) {
                if let Ok(byte) = u8::from_str_radix(hex, 16) {
                    decoded.push(byte);
                    index += 3;
                    continue;
                }
            }
            decoded.push(bytes[index]);
            index += 1;
        } else if bytes[index] == b'+' {
            decoded.push(b' ');
            index += 1;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }

    String::from_utf8_lossy(&decoded).into_owned()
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
            "base:appXXX:table:tblYYY"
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
    fn parse_search_query_requires_q() {
        assert!(SearchQueryParams::from_pairs(&[]).is_err());
    }
}
