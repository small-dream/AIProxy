use rusqlite::Connection;

use crate::DbError;
use serde::Serialize;

// ---------------------------------------------------------------------------
// Insights result types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InsightsResult {
    pub total_requests: i64,
    pub total_errors: i64,
    pub error_rate: f64,
    pub avg_duration_ms: f64,
    pub p50_duration_ms: f64,
    pub p95_duration_ms: f64,
    pub p99_duration_ms: f64,
    pub total_bytes: i64,
    pub by_host: Vec<HostInsight>,
    pub by_status_code: Vec<StatusCodeDistribution>,
    pub by_method: Vec<MethodDistribution>,
    pub by_failure_kind: Vec<FailureKindDistribution>,
    pub groups: Vec<InsightGroup>,
    pub slow_requests: Vec<SlowRequest>,
    pub largest_requests: Vec<SlowRequest>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InsightGroup {
    pub key: String,
    pub request_count: i64,
    pub error_count: i64,
    pub error_rate: f64,
    pub avg_duration_ms: f64,
    pub p50_duration_ms: f64,
    pub p95_duration_ms: f64,
    pub total_bytes: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostInsight {
    pub host: String,
    pub request_count: i64,
    pub error_count: i64,
    pub avg_duration_ms: f64,
    pub p95_duration_ms: f64,
    pub total_bytes: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusCodeDistribution {
    pub status_code: i64,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MethodDistribution {
    pub method: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FailureKindDistribution {
    pub kind: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SlowRequest {
    pub session_id: String,
    pub url: String,
    pub method: String,
    pub status_code: i64,
    pub duration_ms: i64,
    pub size_bytes: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InsightGroupBy {
    #[default]
    None,
    Host,
    Path,
    QueryParam,
}

#[derive(Debug, Clone, Default)]
pub struct InsightsFilter {
    pub excluded_hosts: Vec<String>,
    pub host_exact: Option<String>,
    pub session_ids: Vec<String>,
    pub host_keyword: Option<String>,
    pub path_keyword: Option<String>,
    pub query_params: Vec<(String, String)>,
    pub methods: Vec<String>,
    pub status_min: Option<u16>,
    pub status_max: Option<u16>,
    pub started_after: Option<String>,
    pub started_before: Option<String>,
    pub group_by: InsightGroupBy,
    pub group_query_param: Option<String>,
    /// Optional cap for slow/largest request rankings. None preserves legacy behavior.
    pub top_n: Option<usize>,
    /// Optional cap for grouped insights. None preserves the 50-group cap.
    pub max_groups: Option<usize>,
    /// Optional cap for host distribution. None preserves the 50-host cap.
    pub max_hosts: Option<usize>,
}

fn build_where(filter: &InsightsFilter) -> (String, Vec<rusqlite::types::Value>) {
    let mut conditions: Vec<String> = Vec::new();
    let mut params: Vec<rusqlite::types::Value> = Vec::new();
    let mut param_idx = 1;

    if !filter.session_ids.is_empty() {
        // Bind the id list in batches of DELETE_SESSIONS_BATCH_SIZE (same
        // bound as delete_sessions_by_ids): a single IN (...) with more
        // placeholders than SQLITE_LIMIT_VARIABLE_NUMBER makes every insights
        // query fail at prepare time.
        let groups: Vec<String> = filter
            .session_ids
            .chunks(crate::sessions::DELETE_SESSIONS_BATCH_SIZE)
            .map(|chunk| {
                let placeholders: Vec<String> = chunk
                    .iter()
                    .map(|_| {
                        let p = format!("?{param_idx}");
                        param_idx += 1;
                        p
                    })
                    .collect();
                format!("id IN ({})", placeholders.join(", "))
            })
            .collect();
        conditions.push(format!("({})", groups.join(" OR ")));
        for id in &filter.session_ids {
            params.push(rusqlite::types::Value::Text(id.clone()));
        }
    }

    if let Some(kw) = filter
        .host_keyword
        .as_ref()
        .map(|keyword| keyword.trim().to_lowercase())
        .filter(|keyword| !keyword.is_empty())
    {
        conditions.push(format!("LOWER(host) LIKE ?{param_idx} ESCAPE '\\'"));
        params.push(rusqlite::types::Value::Text(format!(
            "%{}%",
            crate::sessions::escape_like_pattern(&kw)
        )));
        param_idx += 1;
    }

    if let Some(host) = filter
        .host_exact
        .as_ref()
        .map(|host| host.trim().to_lowercase())
        .filter(|host| !host.is_empty())
    {
        conditions.push(format!("LOWER(host) = ?{param_idx}"));
        params.push(rusqlite::types::Value::Text(host));
        param_idx += 1;
    }

    if let Some(keyword) = filter
        .path_keyword
        .as_ref()
        .map(|value| value.trim().to_lowercase())
        .filter(|value| !value.is_empty())
    {
        conditions.push(format!("LOWER(path) LIKE ?{param_idx} ESCAPE '\\'"));
        params.push(rusqlite::types::Value::Text(format!(
            "%{}%",
            crate::sessions::escape_like_pattern(&keyword)
        )));
        param_idx += 1;
    }

    for (name, value) in &filter.query_params {
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        conditions.push(format!(
            "EXISTS (SELECT 1 FROM session_details d \
             WHERE d.session_summary_id = session_summaries.id \
             AND json_valid(d.query_params) \
             AND EXISTS (SELECT 1 FROM json_each(d.query_params) qp \
                         WHERE json_extract(qp.value, '$.name') = ?{param_idx} \
                         AND json_extract(qp.value, '$.value') = ?{next}))",
            next = param_idx + 1
        ));
        params.push(rusqlite::types::Value::Text(name.to_string()));
        params.push(rusqlite::types::Value::Text(value.clone()));
        param_idx += 2;
    }

    if !filter.methods.is_empty() {
        let placeholders: Vec<String> = filter
            .methods
            .iter()
            .filter(|method| !method.trim().is_empty())
            .map(|_| {
                let placeholder = format!("?{param_idx}");
                param_idx += 1;
                placeholder
            })
            .collect();
        if !placeholders.is_empty() {
            conditions.push(format!("UPPER(method) IN ({})", placeholders.join(", ")));
            for method in &filter.methods {
                let method = method.trim();
                if !method.is_empty() {
                    params.push(rusqlite::types::Value::Text(method.to_uppercase()));
                }
            }
        }
    }

    if let Some(status_min) = filter.status_min {
        conditions.push(format!("status_code >= ?{param_idx}"));
        params.push(rusqlite::types::Value::Integer(i64::from(status_min)));
        param_idx += 1;
    }

    if let Some(status_max) = filter.status_max {
        conditions.push(format!("status_code <= ?{param_idx}"));
        params.push(rusqlite::types::Value::Integer(i64::from(status_max)));
        param_idx += 1;
    }

    if let Some(started_after) = filter
        .started_after
        .as_ref()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    {
        conditions.push(crate::session_search::request_time_bound(
            "started_at",
            param_idx,
            true,
        ));
        params.push(rusqlite::types::Value::Text(started_after.to_string()));
        param_idx += 1;
    }

    if let Some(started_before) = filter
        .started_before
        .as_ref()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    {
        conditions.push(crate::session_search::request_time_bound(
            "started_at",
            param_idx,
            false,
        ));
        params.push(rusqlite::types::Value::Text(started_before.to_string()));
        param_idx += 1;
    }

    let excluded_hosts: Vec<String> = filter
        .excluded_hosts
        .iter()
        .map(|host| host.trim().to_lowercase())
        .filter(|host| !host.is_empty())
        .collect();

    if !excluded_hosts.is_empty() {
        let placeholders: Vec<String> = excluded_hosts
            .iter()
            .map(|_| {
                let p = format!("?{param_idx}");
                param_idx += 1;
                p
            })
            .collect();
        conditions.push(format!("LOWER(host) NOT IN ({})", placeholders.join(", ")));
        for host in excluded_hosts {
            params.push(rusqlite::types::Value::Text(host));
        }
    }

    if conditions.is_empty() {
        (String::new(), params)
    } else {
        (format!(" WHERE {}", conditions.join(" AND ")), params)
    }
}

/// A positive host filter (exact host or host keyword) scopes the view to one or
/// a few hosts; in that case the slow/largest rankings show every matching
/// request instead of the top-20 overview cap.
fn is_host_scoped(filter: &InsightsFilter) -> bool {
    let host_exact_active = filter
        .host_exact
        .as_ref()
        .map(|host| !host.trim().is_empty())
        .unwrap_or(false);
    let host_keyword_active = filter
        .host_keyword
        .as_ref()
        .map(|keyword| !keyword.trim().is_empty())
        .unwrap_or(false);
    host_exact_active || host_keyword_active
}

// ---------------------------------------------------------------------------
// Aggregation query
// ---------------------------------------------------------------------------

/// Compute aggregated insights over all sessions in the database.
///
/// Returns zeroed defaults when the `session_summaries` table is empty.
pub fn compute_insights(
    conn: &Connection,
    filter: &InsightsFilter,
) -> Result<InsightsResult, DbError> {
    let (where_clause, where_params) = build_where(filter);
    let (start_ms, start_ns) = crate::session_search::request_time_parts("started_at");
    let params = || -> Vec<rusqlite::types::Value> { where_params.clone() };
    let ranking_limit = filter.top_n.map(|limit| limit.clamp(1, 101));
    let ranking_limit_clause = if let Some(limit) = ranking_limit {
        format!(" LIMIT {limit}")
    } else if is_host_scoped(filter) {
        String::new()
    } else {
        " LIMIT 20".to_string()
    };

    // --- Overview stats ---
    let query = format!(
        "SELECT COUNT(*),
                SUM(CASE WHEN status_code >= 400 THEN 1 ELSE 0 END),
                AVG(duration_ms),
                SUM(size_bytes)
         FROM session_summaries{where_clause}"
    );
    let (total_requests, total_errors, avg_duration_ms, total_bytes) = conn
        .query_row(&query, rusqlite::params_from_iter(params()), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, Option<f64>>(2)?,
                row.get::<_, Option<i64>>(3)?,
            ))
        })
        .map_err(|e| DbError::query("insights overview query", e))?;

    let total_errors = total_errors.unwrap_or(0);
    let avg_duration_ms = avg_duration_ms.unwrap_or(0.0);
    let total_bytes = total_bytes.unwrap_or(0);
    let error_rate = if total_requests > 0 {
        total_errors as f64 / total_requests as f64
    } else {
        0.0
    };

    // --- Percentiles (compute in Rust by sorting durations) ---
    let p50_duration_ms;
    let p95_duration_ms;
    let p99_duration_ms;

    {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT duration_ms FROM session_summaries{where_clause} ORDER BY duration_ms"
            ))
            .map_err(|e| DbError::query("insights percentile prepare", e))?;

        let durations: Result<Vec<i64>, DbError> = stmt
            .query_map(rusqlite::params_from_iter(params()), |row| {
                row.get::<_, i64>(0)
            })
            .map_err(|e| DbError::query("insights percentile query", e))?
            .map(|r| r.map_err(|e| DbError::query("decode insight row", e)))
            .collect();
        let durations = durations?;

        p50_duration_ms = percentile(&durations, 50);
        p95_duration_ms = percentile(&durations, 95);
        p99_duration_ms = percentile(&durations, 99);
    }

    // --- By host (top 50) ---
    let by_host = {
        let host_limit = filter
            .max_hosts
            .map(|limit| limit.clamp(1, 51))
            .unwrap_or(50);
        let mut stmt = conn
            .prepare(&format!(
                "SELECT LOWER(host) AS host,
                        COUNT(*) AS request_count,
                        SUM(CASE WHEN status_code >= 400 THEN 1 ELSE 0 END) AS error_count,
                        AVG(duration_ms) AS avg_duration_ms,
                        SUM(size_bytes) AS total_bytes
                 FROM session_summaries{where_clause}
                 GROUP BY LOWER(host)
                 ORDER BY request_count DESC, host
                 LIMIT {host_limit}"
            ))
            .map_err(|e| DbError::query("insights by_host prepare", e))?;

        let host_rows: Result<Vec<HostInsightRaw>, DbError> = stmt
            .query_map(rusqlite::params_from_iter(params()), |row| {
                Ok(HostInsightRaw {
                    host: row.get("host")?,
                    request_count: row.get("request_count")?,
                    error_count: row.get::<_, Option<i64>>("error_count")?.unwrap_or(0),
                    avg_duration_ms: row.get::<_, Option<f64>>("avg_duration_ms")?.unwrap_or(0.0),
                    total_bytes: row.get::<_, Option<i64>>("total_bytes")?.unwrap_or(0),
                })
            })
            .map_err(|e| DbError::query("insights by_host query", e))?
            .map(|r| r.map_err(|e| DbError::query("decode insight row", e)))
            .collect();
        let host_rows = host_rows?;

        // M6: compute per-host P95 in ONE pass instead of N+1. Previously each
        // of the (up to 50) hosts triggered its own `SELECT ... ORDER BY
        // duration_ms` full scan of session_summaries (no index on host or
        // duration_ms), so the insights dashboard amplified table I/O 50× on
        // large DBs. Now we fetch all filtered (host, duration_ms) pairs once,
        // group by host in memory, and apply the same nearest-rank percentile.
        let mut per_host_durations: std::collections::HashMap<String, Vec<i64>> =
            std::collections::HashMap::new();
        {
            let query = format!(
                "SELECT LOWER(host) AS host, duration_ms
                 FROM session_summaries{where_clause}"
            );
            let mut stmt = conn
                .prepare(&query)
                .map_err(|e| DbError::query("insights per-host durations prepare", e))?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(params()), |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                })
                .map_err(|e| DbError::query("insights per-host durations query", e))?;
            for row in rows {
                let (host, duration) =
                    row.map_err(|e| DbError::query("decode per-host duration row", e))?;
                per_host_durations.entry(host).or_default().push(duration);
            }
        }

        let mut result = Vec::with_capacity(host_rows.len());
        for hr in &host_rows {
            // The aggregation above groups by LOWER(host) (the selected host is
            // already lowercased) and the per-host duration map is keyed by
            // LOWER(host), so the P95 lookup matches case-insensitively.
            let durations = per_host_durations
                .get(hr.host.as_str())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            // `percentile` expects a sorted slice; sort the in-memory vector in
            // place once per host (the original SQL did `ORDER BY duration_ms`).
            let mut sorted = durations.to_vec();
            sorted.sort_unstable();
            let p95 = percentile(&sorted, 95);
            result.push(HostInsight {
                host: hr.host.clone(),
                request_count: hr.request_count,
                error_count: hr.error_count,
                avg_duration_ms: hr.avg_duration_ms,
                p95_duration_ms: p95,
                total_bytes: hr.total_bytes,
            });
        }
        result
    };

    // --- By status code ---
    let by_status_code: Vec<StatusCodeDistribution> = {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT status_code, COUNT(*) AS count
                 FROM session_summaries{where_clause}
                 GROUP BY status_code
                 HAVING status_code > 0
                 ORDER BY count DESC, status_code"
            ))
            .map_err(|e| DbError::query("insights by_status_code prepare", e))?;

        let rows: Result<Vec<StatusCodeDistribution>, DbError> = stmt
            .query_map(rusqlite::params_from_iter(params()), |row| {
                Ok(StatusCodeDistribution {
                    status_code: row.get("status_code")?,
                    count: row.get("count")?,
                })
            })
            .map_err(|e| DbError::query("insights by_status_code query", e))?
            .map(|r| r.map_err(|e| DbError::query("decode insight row", e)))
            .collect();
        rows?
    };

    // --- By method ---
    let by_method: Vec<MethodDistribution> = {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT method, COUNT(*) AS count
                 FROM session_summaries{where_clause}
                 GROUP BY method
                 ORDER BY count DESC, method"
            ))
            .map_err(|e| DbError::query("insights by_method prepare", e))?;

        let rows: Result<Vec<MethodDistribution>, DbError> = stmt
            .query_map(rusqlite::params_from_iter(params()), |row| {
                Ok(MethodDistribution {
                    method: row.get("method")?,
                    count: row.get("count")?,
                })
            })
            .map_err(|e| DbError::query("insights by_method query", e))?
            .map(|r| r.map_err(|e| DbError::query("decode insight row", e)))
            .collect();
        rows?
    };

    // --- By failure kind ---
    let by_failure_kind =
        if crate::connection::table_has_columns(conn, "session_summaries", &["failure_kind"])? {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT failure_kind AS kind, COUNT(*) AS count
                 FROM session_summaries{where_clause}
                 GROUP BY failure_kind
                 HAVING failure_kind IS NOT NULL
                 ORDER BY count DESC, failure_kind"
                ))
                .map_err(|e| DbError::query("insights by_failure_kind prepare", e))?;
            let rows: Result<Vec<FailureKindDistribution>, DbError> = stmt
                .query_map(rusqlite::params_from_iter(params()), |row| {
                    Ok(FailureKindDistribution {
                        kind: row.get("kind")?,
                        count: row.get("count")?,
                    })
                })
                .map_err(|e| DbError::query("insights by_failure_kind query", e))?
                .map(|r| r.map_err(|e| DbError::query("decode insight row", e)))
                .collect();
            rows?
        } else {
            Vec::new()
        };

    // --- Slow requests (top 20) ---
    let slow_requests: Vec<SlowRequest> = {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT id, url, method, status_code, duration_ms, size_bytes
                 FROM session_summaries{where_clause}
                 ORDER BY duration_ms DESC, {start_ms} DESC, {start_ns} DESC, id{ranking_limit_clause}"
            ))
            .map_err(|e| DbError::query("insights slow_requests prepare", e))?;

        let rows: Result<Vec<SlowRequest>, DbError> = stmt
            .query_map(rusqlite::params_from_iter(params()), |row| {
                Ok(SlowRequest {
                    session_id: row.get("id")?,
                    url: row.get("url")?,
                    method: row.get("method")?,
                    status_code: row.get("status_code")?,
                    duration_ms: row.get("duration_ms")?,
                    size_bytes: row.get("size_bytes")?,
                })
            })
            .map_err(|e| DbError::query("insights slow_requests query", e))?
            .map(|r| r.map_err(|e| DbError::query("decode insight row", e)))
            .collect();
        rows?
    };

    // --- Largest requests (top 20) ---
    let largest_requests: Vec<SlowRequest> = {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT id, url, method, status_code, duration_ms, size_bytes
                 FROM session_summaries{where_clause}
                 ORDER BY size_bytes DESC, {start_ms} DESC, {start_ns} DESC, id{ranking_limit_clause}"
            ))
            .map_err(|e| DbError::query("insights largest_requests prepare", e))?;

        let rows: Result<Vec<SlowRequest>, DbError> = stmt
            .query_map(rusqlite::params_from_iter(params()), |row| {
                Ok(SlowRequest {
                    session_id: row.get("id")?,
                    url: row.get("url")?,
                    method: row.get("method")?,
                    status_code: row.get("status_code")?,
                    duration_ms: row.get("duration_ms")?,
                    size_bytes: row.get("size_bytes")?,
                })
            })
            .map_err(|e| DbError::query("insights largest_requests query", e))?
            .map(|r| r.map_err(|e| DbError::query("decode insight row", e)))
            .collect();
        rows?
    };

    let groups = compute_groups(conn, &where_clause, &where_params, filter)?;

    Ok(InsightsResult {
        total_requests,
        total_errors,
        error_rate,
        avg_duration_ms,
        p50_duration_ms,
        p95_duration_ms,
        p99_duration_ms,
        total_bytes,
        by_host,
        by_status_code,
        by_method,
        by_failure_kind,
        groups,
        slow_requests,
        largest_requests,
    })
}

fn compute_groups(
    conn: &Connection,
    where_clause: &str,
    where_params: &[rusqlite::types::Value],
    filter: &InsightsFilter,
) -> Result<Vec<InsightGroup>, DbError> {
    if filter.group_by == InsightGroupBy::None {
        return Ok(Vec::new());
    }

    let mut params = where_params.to_vec();
    let key_expression = match filter.group_by {
        InsightGroupBy::None => return Ok(Vec::new()),
        InsightGroupBy::Host => "LOWER(host)".to_string(),
        InsightGroupBy::Path => "path".to_string(),
        InsightGroupBy::QueryParam => {
            let name = filter
                .group_query_param
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    DbError::Validation(
                        "groupQueryParam is required when groupBy=queryParam".to_string(),
                    )
                })?;
            let index = params.len() + 1;
            params.push(rusqlite::types::Value::Text(name.to_string()));
            format!(
                "COALESCE((SELECT json_extract(qp.value, '$.value') \
                  FROM session_details d, json_each(d.query_params) qp \
                  WHERE d.session_summary_id = session_summaries.id \
                  AND json_valid(d.query_params) \
                  AND json_extract(qp.value, '$.name') = ?{index} \
                  LIMIT 1), '(missing)')"
            )
        }
    };
    let query = format!(
        "SELECT {key_expression} AS group_key, status_code, duration_ms, size_bytes
         FROM session_summaries{where_clause}"
    );
    let mut statement = conn
        .prepare(&query)
        .map_err(|error| DbError::query("insights groups prepare", error))?;
    let rows = statement
        .query_map(rusqlite::params_from_iter(params), |row| {
            Ok((
                row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                row.get::<_, i64>(1)?.max(0),
                row.get::<_, i64>(2)?.max(0),
                row.get::<_, i64>(3)?.max(0),
            ))
        })
        .map_err(|error| DbError::query("insights groups query", error))?;

    #[derive(Default)]
    struct Accumulator {
        count: i64,
        errors: i64,
        durations: Vec<i64>,
        total_bytes: i64,
    }

    let mut groups: std::collections::BTreeMap<String, Accumulator> =
        std::collections::BTreeMap::new();
    for row in rows {
        let (key, status_code, duration_ms, size_bytes) =
            row.map_err(|error| DbError::query("decode insight group row", error))?;
        let accumulator = groups.entry(key).or_default();
        accumulator.count += 1;
        accumulator.errors += i64::from(status_code >= 400);
        accumulator.durations.push(duration_ms);
        accumulator.total_bytes += size_bytes;
    }

    let mut output = groups
        .into_iter()
        .map(|(key, mut accumulator)| {
            accumulator.durations.sort_unstable();
            let request_count = accumulator.count;
            InsightGroup {
                key,
                request_count,
                error_count: accumulator.errors,
                error_rate: if request_count > 0 {
                    accumulator.errors as f64 / request_count as f64
                } else {
                    0.0
                },
                avg_duration_ms: if request_count > 0 {
                    accumulator.durations.iter().sum::<i64>() as f64 / request_count as f64
                } else {
                    0.0
                },
                p50_duration_ms: percentile(&accumulator.durations, 50),
                p95_duration_ms: percentile(&accumulator.durations, 95),
                total_bytes: accumulator.total_bytes,
            }
        })
        .collect::<Vec<_>>();
    output.sort_by(|left, right| {
        right
            .request_count
            .cmp(&left.request_count)
            .then_with(|| left.key.cmp(&right.key))
    });
    output.truncate(
        filter
            .max_groups
            .map(|limit| limit.clamp(1, 51))
            .unwrap_or(50),
    );
    Ok(output)
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

struct HostInsightRaw {
    host: String,
    request_count: i64,
    error_count: i64,
    avg_duration_ms: f64,
    total_bytes: i64,
}

/// Nearest-rank percentile. Returns 0.0 for empty slices.
fn percentile(sorted: &[i64], p: u8) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = (p as f64 / 100.0 * (sorted.len() - 1) as f64).round() as usize;
    sorted[rank.min(sorted.len() - 1)] as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::run_migrations(&conn).unwrap();
        conn
    }

    fn insert_session(
        conn: &Connection,
        id: &str,
        host: &str,
        method: &str,
        status_code: i32,
        duration_ms: i64,
        size_bytes: i64,
    ) {
        let url = format!("https://{host}/");
        conn.execute(
            "INSERT INTO session_summaries
                (id, method, host, path, protocol, scheme, http_version,
                 transport_protocol, application_protocol, started_at, finished_at,
                 duration_ms, size_bytes, status_code, url)
             VALUES (?1, ?2, ?3, '/', 'HTTP/1.1', 'https', '1.1', 'tcp', 'http',
                     '2026-05-25T00:00:00Z', '2026-05-25T00:00:01Z', ?4, ?5, ?6, ?7)",
            params![id, method, host, duration_ms, size_bytes, status_code, url],
        )
        .unwrap();
    }

    // Like `insert_session` but with an explicit `started_at`, so tiebreak
    // ordering (started_at DESC, id ASC) can be exercised in tests.
    #[allow(clippy::too_many_arguments)]
    fn insert_session_started_at(
        conn: &Connection,
        id: &str,
        host: &str,
        method: &str,
        status_code: i32,
        duration_ms: i64,
        size_bytes: i64,
        started_at: &str,
    ) {
        let url = format!("https://{host}/");
        conn.execute(
            "INSERT INTO session_summaries
                (id, method, host, path, protocol, scheme, http_version,
                 transport_protocol, application_protocol, started_at, finished_at,
                 duration_ms, size_bytes, status_code, url)
             VALUES (?1, ?2, ?3, '/', 'HTTP/1.1', 'https', '1.1', 'tcp', 'http',
                     ?8, '2026-05-25T00:00:01Z', ?4, ?5, ?6, ?7)",
            params![
                id,
                method,
                host,
                duration_ms,
                size_bytes,
                status_code,
                url,
                started_at
            ],
        )
        .unwrap();
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_session_path_query(
        conn: &Connection,
        id: &str,
        path: &str,
        status_code: i32,
        duration_ms: i64,
        size_bytes: i64,
        query_params: &str,
    ) {
        let host = "api.example.com";
        conn.execute(
            "INSERT INTO session_summaries
                (id, method, host, path, protocol, scheme, http_version,
                 transport_protocol, application_protocol, started_at, finished_at,
                 duration_ms, size_bytes, status_code, url)
             VALUES (?1, 'POST', ?2, ?3, 'HTTP/1.1', 'https', '1.1', 'tcp', 'http',
                     '2026-05-25T00:00:00Z', '2026-05-25T00:00:01Z', ?4, ?5, ?6, ?7)",
            params![
                id,
                host,
                path,
                duration_ms,
                size_bytes,
                status_code,
                format!("https://{host}{path}")
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_details (id, session_summary_id, query_params)
             VALUES (?1, ?2, ?3)",
            params![format!("{id}-detail"), id, query_params],
        )
        .unwrap();
    }

    #[test]
    fn empty_table_returns_zeros() {
        let conn = test_conn();
        let result = compute_insights(&conn, &InsightsFilter::default()).unwrap();

        assert_eq!(result.total_requests, 0);
        assert_eq!(result.total_errors, 0);
        assert_eq!(result.error_rate, 0.0);
        assert_eq!(result.avg_duration_ms, 0.0);
        assert_eq!(result.p50_duration_ms, 0.0);
        assert_eq!(result.p95_duration_ms, 0.0);
        assert_eq!(result.p99_duration_ms, 0.0);
        assert_eq!(result.total_bytes, 0);
        assert!(result.by_host.is_empty());
        assert!(result.by_status_code.is_empty());
        assert!(result.by_method.is_empty());
        assert!(result.slow_requests.is_empty());
        assert!(result.largest_requests.is_empty());
    }

    #[test]
    fn aggregates_basic_stats() {
        let conn = test_conn();
        insert_session(&conn, "s1", "api.example.com", "GET", 200, 100, 500);
        insert_session(&conn, "s2", "api.example.com", "POST", 500, 200, 1000);
        insert_session(&conn, "s3", "cdn.example.com", "GET", 200, 50, 200);

        let result = compute_insights(&conn, &InsightsFilter::default()).unwrap();

        assert_eq!(result.total_requests, 3);
        assert_eq!(result.total_errors, 1);
        assert!((result.error_rate - 1.0 / 3.0).abs() < 1e-9);
        assert!((result.avg_duration_ms - 116.666_666_666_666_67).abs() < 1e-9);
        assert_eq!(result.total_bytes, 1700);
        assert_eq!(result.by_host.len(), 2);
        assert_eq!(result.by_host[0].host, "api.example.com");
        assert_eq!(result.by_host[0].request_count, 2);
        assert_eq!(result.by_host[0].error_count, 1);
        assert_eq!(result.by_status_code.len(), 2);
        assert_eq!(result.by_method.len(), 2);
        assert_eq!(result.slow_requests.len(), 3);
        assert_eq!(result.slow_requests[0].session_id, "s2"); // highest duration
        assert_eq!(result.slow_requests[0].size_bytes, 1000);
        assert_eq!(result.largest_requests.len(), 3);
        assert_eq!(result.largest_requests[0].session_id, "s2"); // largest size
        assert_eq!(result.largest_requests[0].size_bytes, 1000);
    }

    // Rankings only sort on their primary key (duration / size / count). Without
    // a deterministic tiebreaker, SQLite returns tied rows in an undefined order
    // that also differs from the frontend stable sort — so the view would reorder
    // tied rows whenever it flips between the backend and frontend paths. These
    // tests pin the shared tiebreaker rule (started_at DESC, then id ASC for the
    // request lists; the natural key ASC for the distributions).
    #[test]
    fn insights_time_bounds_compare_instants_across_offsets() {
        let conn = test_conn();
        insert_session_started_at(
            &conn,
            "a",
            "test",
            "GET",
            200,
            10,
            1,
            "2026-12-21T11:00:00+01:00",
        );
        insert_session_started_at(
            &conn,
            "b",
            "test",
            "GET",
            200,
            10,
            1,
            "2026-12-21T10:00:00.500+00:00",
        );
        let boundary = Some("2026-12-21T10:00:00Z".to_string());
        let filter = InsightsFilter {
            started_after: boundary.clone(),
            started_before: boundary,
            ..Default::default()
        };

        let result = compute_insights(&conn, &filter).unwrap();

        assert_eq!(result.total_requests, 1);
        assert_eq!(result.slow_requests[0].session_id, "a");
    }

    #[test]
    fn slow_requests_tiebreak_follows_started_at_then_id() {
        let conn = test_conn();
        // Identical duration: order is started_at DESC.
        insert_session_started_at(
            &conn,
            "a",
            "h.com",
            "GET",
            200,
            100,
            10,
            "2026-05-25T00:00:01Z",
        );
        insert_session_started_at(
            &conn,
            "b",
            "h.com",
            "GET",
            200,
            100,
            10,
            "2026-05-25T00:00:03Z",
        );
        insert_session_started_at(
            &conn,
            "c",
            "h.com",
            "GET",
            200,
            100,
            10,
            "2026-05-25T00:00:02Z",
        );

        let result = compute_insights(&conn, &InsightsFilter::default()).unwrap();
        let ids: Vec<&str> = result
            .slow_requests
            .iter()
            .map(|r| r.session_id.as_str())
            .collect();
        assert_eq!(ids, vec!["b", "c", "a"]);
    }

    #[test]
    fn slow_requests_tiebreak_falls_back_to_id_when_started_at_equal() {
        let conn = test_conn();
        insert_session_started_at(
            &conn,
            "x2",
            "h.com",
            "GET",
            200,
            100,
            10,
            "2026-05-25T00:00:00Z",
        );
        insert_session_started_at(
            &conn,
            "x1",
            "h.com",
            "GET",
            200,
            100,
            10,
            "2026-05-25T00:00:00Z",
        );

        let result = compute_insights(&conn, &InsightsFilter::default()).unwrap();
        let ids: Vec<&str> = result
            .slow_requests
            .iter()
            .map(|r| r.session_id.as_str())
            .collect();
        assert_eq!(ids, vec!["x1", "x2"]); // id ASC
    }

    #[test]
    fn largest_requests_tiebreak_follows_started_at() {
        let conn = test_conn();
        insert_session_started_at(
            &conn,
            "a",
            "h.com",
            "GET",
            200,
            10,
            500,
            "2026-05-25T00:00:01Z",
        );
        insert_session_started_at(
            &conn,
            "b",
            "h.com",
            "GET",
            200,
            10,
            500,
            "2026-05-25T00:00:03Z",
        );

        let result = compute_insights(&conn, &InsightsFilter::default()).unwrap();
        let ids: Vec<&str> = result
            .largest_requests
            .iter()
            .map(|r| r.session_id.as_str())
            .collect();
        assert_eq!(ids, vec!["b", "a"]); // size_bytes tie -> started_at DESC
    }

    #[test]
    fn by_host_tiebreak_by_host_name() {
        let conn = test_conn();
        // One request per host -> equal request_count -> host ASC.
        insert_session(&conn, "1", "zebra.com", "GET", 200, 10, 10);
        insert_session(&conn, "2", "alpha.com", "GET", 200, 10, 10);
        insert_session(&conn, "3", "mango.com", "GET", 200, 10, 10);

        let result = compute_insights(&conn, &InsightsFilter::default()).unwrap();
        let hosts: Vec<&str> = result.by_host.iter().map(|h| h.host.as_str()).collect();
        assert_eq!(hosts, vec!["alpha.com", "mango.com", "zebra.com"]);
    }

    #[test]
    fn distributions_tiebreak_by_key() {
        let conn = test_conn();
        // Each status code / method appears once -> count tie -> key ASC.
        insert_session(&conn, "1", "h.com", "DELETE", 500, 10, 10);
        insert_session(&conn, "2", "h.com", "GET", 200, 10, 10);

        let result = compute_insights(&conn, &InsightsFilter::default()).unwrap();
        let codes: Vec<i64> = result
            .by_status_code
            .iter()
            .map(|s| s.status_code)
            .collect();
        assert_eq!(codes, vec![200, 500]);

        let methods: Vec<String> = result.by_method.iter().map(|m| m.method.clone()).collect();
        assert_eq!(methods, vec!["DELETE", "GET"]);
    }

    #[test]
    fn pending_request_excluded_from_status_distribution() {
        let conn = test_conn();
        insert_session(&conn, "d1", "api.example.com", "GET", 200, 100, 500);
        insert_session(&conn, "d2", "api.example.com", "GET", 0, 100, 500);

        let result = compute_insights(&conn, &InsightsFilter::default()).unwrap();

        // The in-flight request (status 0) still counts toward volume...
        assert_eq!(result.total_requests, 2);
        // ...but status code 0 is not a real HTTP status, so it is excluded from
        // the status-code distribution, which only reflects completed responses.
        assert_eq!(result.by_status_code.len(), 1);
        assert_eq!(result.by_status_code[0].status_code, 200);
        assert_eq!(result.by_status_code[0].count, 1);
    }

    #[test]
    fn host_scoped_ranking_is_not_capped_at_twenty() {
        let conn = test_conn();
        for i in 0..25 {
            let n = i as i64 + 1;
            insert_session(
                &conn,
                &format!("h{i}"),
                "api.example.com",
                "GET",
                200,
                n * 10,
                n * 100,
            );
        }
        for i in 0..5 {
            insert_session(
                &conn,
                &format!("o{i}"),
                "other.example.com",
                "GET",
                200,
                10,
                100,
            );
        }

        // Unscoped overview: rankings are capped at 20.
        let unscoped = compute_insights(&conn, &InsightsFilter::default()).unwrap();
        assert_eq!(unscoped.slow_requests.len(), 20);
        assert_eq!(unscoped.largest_requests.len(), 20);

        // Scoped to a host (focused debugging): no cap, all 25 for that host.
        let scoped = compute_insights(
            &conn,
            &InsightsFilter {
                host_exact: Some("api.example.com".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(scoped.slow_requests.len(), 25);
        assert_eq!(scoped.largest_requests.len(), 25);
    }

    #[test]
    fn percentile_nearest_rank() {
        let conn = test_conn();
        // Insert 10 sessions with durations 10..=100
        for i in 0..10 {
            insert_session(
                &conn,
                &format!("p{i}"),
                "host.com",
                "GET",
                200,
                (i + 1) * 10,
                100,
            );
        }

        let result = compute_insights(&conn, &InsightsFilter::default()).unwrap();

        // 10 items: indices 0..9, values 10,20,..,100
        assert_eq!(result.p50_duration_ms, 60.0); // index 5
        assert_eq!(result.p95_duration_ms, 100.0); // index 9
        assert_eq!(result.p99_duration_ms, 100.0); // index 9
    }

    #[test]
    fn filter_by_session_ids() {
        let conn = test_conn();
        insert_session(&conn, "s1", "api.example.com", "GET", 200, 100, 500);
        insert_session(&conn, "s2", "api.example.com", "POST", 500, 200, 1000);
        insert_session(&conn, "s3", "cdn.example.com", "GET", 200, 50, 200);

        let filter = InsightsFilter {
            session_ids: vec!["s1".into(), "s3".into()],
            host_keyword: None,
            ..InsightsFilter::default()
        };
        let result = compute_insights(&conn, &filter).unwrap();

        assert_eq!(result.total_requests, 2);
        assert_eq!(result.total_errors, 0);
        assert_eq!(result.total_bytes, 700);
        assert_eq!(result.by_host.len(), 2);
    }

    #[test]
    fn filter_by_host_keyword() {
        let conn = test_conn();
        insert_session(&conn, "s1", "api.example.com", "GET", 200, 100, 500);
        insert_session(&conn, "s2", "api.example.com", "POST", 500, 200, 1000);
        insert_session(&conn, "s3", "cdn.example.com", "GET", 200, 50, 200);

        let filter = InsightsFilter {
            session_ids: vec![],
            host_keyword: Some("API".into()),
            ..InsightsFilter::default()
        };
        let result = compute_insights(&conn, &filter).unwrap();

        assert_eq!(result.total_requests, 2);
        assert_eq!(result.total_errors, 1);
    }

    #[test]
    fn filter_by_exact_and_excluded_hosts() {
        let conn = test_conn();
        insert_session(&conn, "s1", "api.example.com", "GET", 200, 100, 500);
        insert_session(&conn, "s2", "api.example.com", "POST", 500, 200, 1000);
        insert_session(&conn, "s3", "cdn.example.com", "GET", 200, 50, 200);

        let exact_filter = InsightsFilter {
            host_exact: Some("API.EXAMPLE.COM".into()),
            ..InsightsFilter::default()
        };
        let exact_result = compute_insights(&conn, &exact_filter).unwrap();

        assert_eq!(exact_result.total_requests, 2);
        assert_eq!(exact_result.by_host.len(), 1);
        assert_eq!(exact_result.by_host[0].host, "api.example.com");

        let excluded_filter = InsightsFilter {
            excluded_hosts: vec!["api.example.com".into()],
            ..InsightsFilter::default()
        };
        let excluded_result = compute_insights(&conn, &excluded_filter).unwrap();

        assert_eq!(excluded_result.total_requests, 1);
        assert_eq!(excluded_result.by_host[0].host, "cdn.example.com");
    }

    #[test]
    fn filter_by_both() {
        let conn = test_conn();
        insert_session(&conn, "s1", "api.example.com", "GET", 200, 100, 500);
        insert_session(&conn, "s2", "api.example.com", "POST", 500, 200, 1000);
        insert_session(&conn, "s3", "cdn.example.com", "GET", 200, 50, 200);

        let filter = InsightsFilter {
            session_ids: vec!["s1".into(), "s2".into()],
            host_keyword: Some("cdn".into()),
            ..InsightsFilter::default()
        };
        let result = compute_insights(&conn, &filter).unwrap();

        assert_eq!(result.total_requests, 0);
    }

    // The by_host aggregation and the per-host P95 lookup must share one key:
    // both group by LOWER(host). Case-variant spellings of one host merge into
    // a single (lowercased) row whose P95 spans all variants.
    #[test]
    fn by_host_merges_case_variant_hosts() {
        let conn = test_conn();
        insert_session(&conn, "c1", "API.example.com", "GET", 200, 100, 500);
        insert_session(&conn, "c2", "api.EXAMPLE.com", "GET", 500, 300, 700);
        insert_session(&conn, "c3", "cdn.example.com", "GET", 200, 50, 200);

        let result = compute_insights(&conn, &InsightsFilter::default()).unwrap();

        assert_eq!(result.by_host.len(), 2);
        let api = result
            .by_host
            .iter()
            .find(|h| h.host == "api.example.com")
            .expect("case variants must merge into one lowercased host row");
        assert_eq!(api.request_count, 2);
        assert_eq!(api.error_count, 1);
        // P95 over [100, 300] (nearest-rank: index round(0.95 * 1) = 1) = 300.
        assert_eq!(api.p95_duration_ms, 300.0);
    }

    // Regression: the session_ids IN (...) filter must be chunked (same bound
    // as delete_sessions_by_ids) so a filter longer than
    // SQLITE_LIMIT_VARIABLE_NUMBER does not fail at prepare time.
    #[test]
    fn filter_by_session_ids_spans_multiple_batches() {
        let conn = test_conn();
        let total = crate::sessions::DELETE_SESSIONS_BATCH_SIZE + 1;
        let mut ids = Vec::with_capacity(total);
        for i in 0..total {
            let id = format!("bulk-{i}");
            insert_session(&conn, &id, "api.example.com", "GET", 200, 10, 10);
            ids.push(id);
        }

        let filter = InsightsFilter {
            session_ids: ids,
            ..InsightsFilter::default()
        };
        let result = compute_insights(&conn, &filter).unwrap();
        assert_eq!(result.total_requests, total as i64);
    }

    // Regression: the host_keyword LIKE pattern must escape %, _ and \ so the
    // keyword matches literally — searching "50%" must not match every host
    // that merely contains "50".
    #[test]
    fn host_keyword_escapes_like_wildcards() {
        let conn = test_conn();
        insert_session(&conn, "k1", "50percent.example.com", "GET", 200, 10, 10);
        insert_session(&conn, "k2", "api501.example.com", "GET", 200, 10, 10);
        insert_session(&conn, "k3", "50%.example.com", "GET", 200, 10, 10);

        let filter = InsightsFilter {
            host_keyword: Some("50%".into()),
            ..InsightsFilter::default()
        };
        let result = compute_insights(&conn, &filter).unwrap();
        assert_eq!(result.total_requests, 1);
        assert_eq!(result.by_host[0].host, "50%.example.com");

        // Underscore is a single-char LIKE wildcard and must also match
        // literally.
        insert_session(&conn, "k4", "api_example.com", "GET", 200, 10, 10);
        insert_session(&conn, "k5", "apixexample.com", "GET", 200, 10, 10);
        let filter = InsightsFilter {
            host_keyword: Some("api_example".into()),
            ..InsightsFilter::default()
        };
        let result = compute_insights(&conn, &filter).unwrap();
        assert_eq!(result.total_requests, 1);
        assert_eq!(result.by_host[0].host, "api_example.com");
    }

    #[test]
    fn path_and_query_filters_skip_malformed_details() {
        let conn = test_conn();
        insert_session_path_query(&conn, "broken", "/v1/app.launch", 200, 100, 10, "not-json");
        insert_session_path_query(
            &conn,
            "valid",
            "/v1/app.launch",
            500,
            200,
            20,
            r#"[{"name":"_method","value":"app.launch"}]"#,
        );
        insert_session_path_query(
            &conn,
            "other",
            "/v1/other",
            200,
            50,
            30,
            r#"[{"name":"_method","value":"app.launch"}]"#,
        );

        let by_path = compute_insights(
            &conn,
            &InsightsFilter {
                path_keyword: Some("app.launch".into()),
                query_params: vec![("_method".into(), "app.launch".into())],
                ..InsightsFilter::default()
            },
        )
        .unwrap();
        assert_eq!(by_path.total_requests, 1);
        assert_eq!(by_path.by_host[0].request_count, 1);

        let by_query = compute_insights(
            &conn,
            &InsightsFilter {
                query_params: vec![("_method".into(), "app.launch".into())],
                ..InsightsFilter::default()
            },
        )
        .unwrap();
        assert_eq!(by_query.total_requests, 2);
    }

    #[test]
    fn groups_by_path_and_query_param_with_stats() {
        let conn = test_conn();
        insert_session_path_query(
            &conn,
            "a1",
            "/a",
            200,
            100,
            10,
            r#"[{"name":"env","value":"A"}]"#,
        );
        insert_session_path_query(
            &conn,
            "a2",
            "/a",
            500,
            300,
            20,
            r#"[{"name":"env","value":"A"}]"#,
        );
        insert_session_path_query(
            &conn,
            "b1",
            "/b",
            200,
            200,
            30,
            r#"[{"name":"env","value":"B"}]"#,
        );
        insert_session_path_query(&conn, "b2", "/b", 200, 400, 40, "[]");

        let by_path = compute_insights(
            &conn,
            &InsightsFilter {
                group_by: InsightGroupBy::Path,
                ..InsightsFilter::default()
            },
        )
        .unwrap();
        let path_a = by_path
            .groups
            .iter()
            .find(|group| group.key == "/a")
            .unwrap();
        assert_eq!(path_a.request_count, 2);
        assert_eq!(path_a.error_count, 1);
        assert_eq!(path_a.p95_duration_ms, 300.0);
        assert_eq!(path_a.total_bytes, 30);
        let path_b = by_path
            .groups
            .iter()
            .find(|group| group.key == "/b")
            .unwrap();
        assert_eq!(path_b.request_count, 2);
        assert_eq!(path_b.error_rate, 0.0);
        assert_eq!(path_b.p95_duration_ms, 400.0);
        assert_eq!(path_b.total_bytes, 70);

        let by_query = compute_insights(
            &conn,
            &InsightsFilter {
                group_by: InsightGroupBy::QueryParam,
                group_query_param: Some("env".into()),
                ..InsightsFilter::default()
            },
        )
        .unwrap();
        let group_a = by_query
            .groups
            .iter()
            .find(|group| group.key == "A")
            .unwrap();
        assert_eq!(group_a.request_count, 2);
        assert_eq!(group_a.error_count, 1);
        assert_eq!(group_a.total_bytes, 30);
        assert_eq!(
            by_query
                .groups
                .iter()
                .find(|group| group.key == "(missing)")
                .unwrap()
                .request_count,
            1
        );
    }
}
