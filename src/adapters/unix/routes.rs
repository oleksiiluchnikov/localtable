use anyhow::Result;

/// Split a path into route + raw query string.
pub(super) fn split_path_qs(path: &str) -> (&str, &str) {
    match path.find('?') {
        Some(index) => (&path[..index], &path[index + 1..]),
        None => (path, ""),
    }
}

/// Parse `/v0/{base_id}/{table_id}` routes.
pub(super) fn parse_v0_records_route(route: &str) -> Result<(&str, &str)> {
    let parts: Vec<&str> = route.split('/').collect();
    if parts.len() != 4 || parts[1] != "v0" {
        return Err(anyhow::anyhow!(
            "Invalid path format: expected /v0/{{base_id}}/{{table_id}}"
        ));
    }

    Ok((parts[2], parts[3]))
}

/// Parse `/v0/{base_id}/{table_id}/{record_id}` routes.
pub(super) fn parse_v0_record_route(route: &str) -> Result<(&str, &str, &str)> {
    let parts: Vec<&str> = route.split('/').collect();
    if parts.len() != 5 || parts[1] != "v0" {
        return Err(anyhow::anyhow!(
            "Invalid path format: expected /v0/{{base_id}}/{{table_id}}/{{record_id}}"
        ));
    }

    Ok((parts[2], parts[3], parts[4]))
}

/// Parse `/v0/meta/bases/{base_id}` routes.
pub(super) fn parse_v0_base_metadata_route(route: &str) -> Result<&str> {
    let parts: Vec<&str> = route.split('/').collect();
    if parts.len() != 5 || parts[1] != "v0" || parts[2] != "meta" || parts[3] != "bases" {
        return Err(anyhow::anyhow!(
            "Invalid path format: expected /v0/meta/bases/{{base_id}}"
        ));
    }

    Ok(parts[4])
}

/// Parse `/v0/meta/bases/{base_id}/tables` routes.
pub(super) fn parse_v0_schema_route(route: &str) -> Result<&str> {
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
pub(super) fn parse_v0_fields_route(route: &str) -> Result<(&str, &str)> {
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
pub(super) fn parse_local_search_route(route: &str) -> Result<(&str, &str)> {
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
pub(super) fn parse_local_cache_table_route(route: &str) -> Result<(&str, &str)> {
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
