use serde::de::DeserializeOwned;
use std::collections::HashMap;
use std::sync::Arc;

use crate::adapters::unix::protocol::{Request, Response, ResponseBody};

use super::routes::{
    parse_local_cache_table_route, parse_local_search_route, parse_v0_base_metadata_route,
    parse_v0_fields_route, parse_v0_record_route, parse_v0_records_route, parse_v0_schema_route,
    split_path_qs,
};
use crate::adapters::{airtable::CreateFieldRequest, query::parse_query};
use crate::application::{
    cache_service, crud_service, metadata_service, AppState, ParsedQueryParams, SearchQueryParams,
};

/// Dispatch a Unix transport request into the shared service layer.
pub async fn handle_request(state: Arc<AppState>, request: Request) -> Response {
    let api_key = extract_upstream_token(&request.headers);
    let (route, query_string) = split_path_qs(&request.path);

    let result = match (request.method.as_str(), route) {
        ("GET", "/_local/health") => Ok(serde_json::json!({
            "status": "ok",
            "version": env!("CARGO_PKG_VERSION"),
        })
        .into()),
        ("GET", "/_local/stats") => state
            .cache
            .stats()
            .await
            .and_then(|stats| serde_json::to_value(stats).map_err(Into::into))
            .map(Into::into),
        ("POST", "/_local/cache/clear") => {
            match parse_body::<cache_service::ClearCacheRequest>(request.body.clone()) {
                Ok(payload) => cache_service::clear(state.clone(), payload)
                    .await
                    .map(Into::into),
                Err(error) => Err(error),
            }
        }
        ("GET", current) if current.starts_with("/_local/search/") => {
            match parse_local_search_route(current) {
                Ok((base_id, table_id)) => {
                    match SearchQueryParams::from_pairs(&parse_query(query_string)) {
                        Ok(search) => cache_service::search_records(
                            state.clone(),
                            base_id,
                            table_id,
                            &search.query,
                            &search.fields,
                            api_key.as_deref(),
                        )
                        .await
                        .map(Into::into),
                        Err(error) => Err(error),
                    }
                }
                Err(error) => Err(error),
            }
        }
        ("POST", current) if current.starts_with("/_local/cache/") => {
            match parse_local_cache_table_route(current) {
                Ok((base_id, table_id)) => {
                    match parse_body::<cache_service::SetRecordsRequest>(request.body.clone()) {
                        Ok(payload) => cache_service::set_records(
                            state.clone(),
                            base_id,
                            table_id,
                            &ParsedQueryParams::default(),
                            payload,
                        )
                        .await
                        .map(Into::into),
                        Err(error) => Err(error),
                    }
                }
                Err(error) => Err(error),
            }
        }
        ("DELETE", current) if current.starts_with("/_local/cache/") => {
            match parse_local_cache_table_route(current) {
                Ok((base_id, table_id)) => cache_service::delete_records(
                    state.clone(),
                    base_id,
                    table_id,
                    &ParsedQueryParams::default(),
                )
                .await
                .map(Into::into),
                Err(error) => Err(error),
            }
        }
        ("GET", current)
            if current.starts_with("/v0/meta/bases/") && current.ends_with("/tables") =>
        {
            match parse_v0_schema_route(current) {
                Ok(base_id) => {
                    metadata_service::get_schema(state.clone(), base_id, api_key.as_deref())
                        .await
                        .map(Into::into)
                }
                Err(error) => Err(error),
            }
        }
        ("GET", current) if current.starts_with("/v0/meta/bases/") => {
            match parse_v0_base_metadata_route(current) {
                Ok(base_id) => {
                    metadata_service::get_base_metadata(state.clone(), base_id, api_key.as_deref())
                        .await
                        .map(Into::into)
                }
                Err(error) => Err(error),
            }
        }
        ("POST", current) if current.starts_with("/v0/meta/bases/") => {
            match parse_v0_fields_route(current).and_then(|(base_id, table_id)| {
                Ok((
                    base_id.to_string(),
                    table_id.to_string(),
                    require_typed_body::<CreateFieldRequest>(request.body.clone())?,
                ))
            }) {
                Ok((base_id, table_id, payload)) => metadata_service::create_field(
                    state.clone(),
                    &base_id,
                    &table_id,
                    payload,
                    api_key.as_deref(),
                )
                .await
                .map(Into::into),
                Err(error) => Err(error),
            }
        }
        ("GET", current) if current.starts_with("/v0/") => match parse_v0_record_route(current) {
            Ok((base_id, table_id, record_id)) => crud_service::get_record(
                state.clone(),
                base_id,
                table_id,
                record_id,
                api_key.as_deref(),
            )
            .await
            .map(Into::into),
            Err(_) => match parse_v0_records_route(current) {
                Ok((base_id, table_id)) => {
                    let mut params = ParsedQueryParams::from_pairs(&parse_query(query_string));
                    params.apply_local_controls(
                        extract_header(&request.headers, "x-localtable-cache-control").as_deref(),
                        extract_header(&request.headers, "x-localtable-resolve-links").as_deref(),
                    );
                    cache_service::get_records_response(
                        state.clone(),
                        base_id,
                        table_id,
                        &params,
                        api_key.as_deref(),
                    )
                    .await
                    .map(Into::into)
                }
                Err(error) => Err(error),
            },
        },
        ("POST", current) if current.starts_with("/v0/") => match parse_v0_records_route(current) {
            Ok((base_id, table_id)) => {
                let payload = require_body(request.body.clone());
                match payload {
                    Ok(payload) if payload.get("records").is_some() => {
                        match serde_json::from_value::<crud_service::BatchCreateRequest>(payload) {
                            Ok(parsed) => crud_service::create_batch_records(
                                state.clone(),
                                base_id,
                                table_id,
                                parsed,
                                api_key.as_deref(),
                            )
                            .await
                            .map(Into::into),
                            Err(error) => Err(anyhow::anyhow!("Invalid request body: {error}")),
                        }
                    }
                    Ok(payload) => {
                        match serde_json::from_value::<crud_service::CreateRecordRequest>(payload) {
                            Ok(parsed) => crud_service::create_single_record(
                                state.clone(),
                                base_id,
                                table_id,
                                parsed,
                                api_key.as_deref(),
                            )
                            .await
                            .map(Into::into),
                            Err(error) => Err(anyhow::anyhow!("Invalid request body: {error}")),
                        }
                    }
                    Err(error) => Err(error),
                }
            }
            Err(error) => Err(error),
        },
        ("PATCH", current) if current.starts_with("/v0/") => match parse_v0_record_route(current) {
            Ok((base_id, table_id, record_id)) => {
                match require_typed_body::<crud_service::UpdateRecordRequest>(request.body.clone())
                {
                    Ok(payload) => crud_service::update_single_record(
                        state.clone(),
                        base_id,
                        table_id,
                        record_id,
                        payload,
                        api_key.as_deref(),
                    )
                    .await
                    .map(Into::into),
                    Err(error) => Err(error),
                }
            }
            Err(_) => match parse_v0_records_route(current) {
                Ok((base_id, table_id)) => match require_typed_body::<
                    crud_service::BatchUpdateRequest,
                >(request.body.clone())
                {
                    Ok(payload) => crud_service::update_batch_records(
                        state.clone(),
                        base_id,
                        table_id,
                        payload,
                        api_key.as_deref(),
                    )
                    .await
                    .map(Into::into),
                    Err(error) => Err(error),
                },
                Err(error) => Err(error),
            },
        },
        ("DELETE", current) if current.starts_with("/v0/") => {
            match parse_v0_record_route(current) {
                Ok((base_id, table_id, record_id)) => crud_service::delete_record(
                    state.clone(),
                    base_id,
                    table_id,
                    record_id,
                    api_key.as_deref(),
                )
                .await
                .map(Into::into),
                Err(error) => Err(error),
            }
        }
        _ => Err(anyhow::anyhow!("Not found")),
    };

    let (status, body) = match result {
        Ok(body) => (200, body),
        Err(error) if error.to_string() == "Not found" => (
            404,
            ResponseBody::from(serde_json::json!({ "error": "Not found", "code": "NOT_FOUND" })),
        ),
        Err(error) => error_response(error),
    };

    tracing::debug!(method = %request.method, status, "Request handled");

    Response {
        id: request.id,
        status,
        body,
    }
}

fn extract_header(headers: &HashMap<String, String>, name: &str) -> Option<String> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.clone())
}

fn extract_upstream_token(headers: &HashMap<String, String>) -> Option<String> {
    extract_header(headers, "authorization")
        .and_then(|value| value.strip_prefix("Bearer ").map(str::to_string))
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn parse_body<T: DeserializeOwned>(body: Option<serde_json::Value>) -> anyhow::Result<T> {
    match body {
        Some(body) => serde_json::from_value(body)
            .map_err(|error| anyhow::anyhow!("Invalid request body: {error}")),
        None => serde_json::from_value(serde_json::json!({}))
            .map_err(|error| anyhow::anyhow!("Invalid request body: {error}")),
    }
}

fn require_typed_body<T: DeserializeOwned>(body: Option<serde_json::Value>) -> anyhow::Result<T> {
    serde_json::from_value(require_body(body)?)
        .map_err(|error| anyhow::anyhow!("Invalid request body: {error}"))
}

fn require_body(body: Option<serde_json::Value>) -> anyhow::Result<serde_json::Value> {
    body.ok_or_else(|| anyhow::anyhow!("Missing request body"))
}

fn error_response(error: anyhow::Error) -> (u16, ResponseBody) {
    let message = error.to_string();
    let (code, status) = if message.contains("Invalid path")
        || message.contains("Invalid cache scope")
        || message.contains("Invalid request body")
        || message.contains("must not be empty")
        || message.contains("Missing request body")
        || message.contains("Missing required query parameter")
    {
        ("BAD_REQUEST", 400u16)
    } else {
        ("INTERNAL_ERROR", 500u16)
    };

    (
        status,
        ResponseBody::from(serde_json::json!({ "error": message, "code": code })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorization_uses_only_the_standard_bearer_header() {
        let mut headers = HashMap::new();
        headers.insert("Authorization".into(), "Bearer test-token".into());
        assert_eq!(
            extract_upstream_token(&headers).as_deref(),
            Some("test-token")
        );
        headers.clear();
        headers.insert("x-airtable-api-key".into(), "test-token".into());
        assert!(extract_upstream_token(&headers).is_none());
    }

    #[tokio::test]
    async fn malformed_create_record_body_returns_400() {
        let dir = tempfile::TempDir::new().unwrap();
        let state = Arc::new(AppState::new(crate::testing::test_config(dir.path())).unwrap());
        let response = handle_request(
            state,
            Request {
                id: Some("req-bad".into()),
                method: "POST".into(),
                path: "/v0/appTEST/tblTEST".into(),
                body: Some(serde_json::json!({ "unexpected": true })),
                headers: HashMap::new(),
            },
        )
        .await;
        assert_eq!(response.status, 400);
    }
}
