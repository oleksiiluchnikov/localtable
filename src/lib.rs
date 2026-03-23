//! Library entry point for the Airtable cache daemon.

/// Airtable API client, schema helpers, and rate limiting.
pub mod airtable;
/// Two-tier cache implementation.
pub mod cache;
/// Runtime configuration loading and path resolution.
pub mod config;
/// Shared server state plus HTTP/Unix transports.
pub mod server;
/// Shared test fixtures for unit and integration tests.
pub mod testing;
/// Public transport and cache data types.
pub mod types;
