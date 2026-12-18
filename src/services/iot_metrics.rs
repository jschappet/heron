use diesel::{
    prelude::*,
    sql_types::{BigInt, Integer, Text},
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeQuality {
    Synchronized,
    Estimated,
    Unknown,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reading {
    pub schema: String,
    pub schema_version: u32,
    pub report_id: String,
    pub boot_id: String,
    pub observed_at_unix: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_quality: Option<TimeQuality>,
    pub window_start_ms: u32,
    pub window_end_ms: u32,
    pub window_duration_ms: u32,
    pub data: serde_json::Value,
}

impl Reading {
    pub fn is_valid(&self) -> bool {
        let valid_id =
            |s: &str| !s.trim().is_empty() && s.len() <= 160 && !s.chars().any(char::is_control);
        (1..=i32::MAX as u32).contains(&self.schema_version)
            && !self.schema.is_empty()
            && self.schema.len() <= 80
            && self
                .schema
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
            && valid_id(&self.report_id)
            && valid_id(&self.boot_id)
            && match self.time_quality {
                Some(TimeQuality::Unknown) => self.observed_at_unix == 0,
                _ => self.observed_at_unix > 0,
            }
            && self.window_duration_ms > 0
            && self.window_end_ms.wrapping_sub(self.window_start_ms) == self.window_duration_ms
            && self.data.is_object()
            && bounded_json(&self.data, 0)
            && serde_json::to_vec(&self.data).is_ok_and(|v| v.len() <= 12 * 1024)
    }
}

// Explicit application limit, independent of the JSON parser's recursion limit.
fn bounded_json(value: &serde_json::Value, depth: usize) -> bool {
    if depth > 8 {
        return false;
    }
    match value {
        serde_json::Value::Object(map) => map.values().all(|v| bounded_json(v, depth + 1)),
        serde_json::Value::Array(items) => items.iter().all(|v| bounded_json(v, depth + 1)),
        _ => true,
    }
}

/// Compare JSON values without losing large integer precision. Object order and
/// equivalent integer/float spellings (22 vs 22.0 in legacy reports) are immaterial.
pub fn same_json(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    use serde_json::Value;
    if a == b {
        return true;
    }
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(k, v)| b.get(k).is_some_and(|w| same_json(v, w)))
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(v, w)| same_json(v, w))
        }
        (Value::Number(a), Value::Number(b)) if a.is_f64() != b.is_f64() => {
            let (float, integer) = if a.is_f64() { (a, b) } else { (b, a) };
            let f = float.as_f64().unwrap();
            if f.fract() != 0.0 {
                return false;
            }
            if let Some(i) = integer.as_i64() {
                f >= i64::MIN as f64 && f < -(i64::MIN as f64) && f as i64 == i
            } else if let Some(i) = integer.as_u64() {
                f >= 0.0 && f < 18446744073709551616.0 && f as u64 == i
            } else {
                false
            }
        }
        _ => false,
    }
}

#[derive(Debug, PartialEq)]
pub enum SaveOutcome {
    Created,
    Duplicate,
    Conflict,
}

#[derive(QueryableByName)]
struct StoredReading {
    #[diesel(sql_type = Text)]
    reading_json: String,
}

/// The unique key makes concurrent retries safe; changed readings cannot reuse an ID.
pub fn save(
    conn: &mut SqliteConnection,
    host_id: i32,
    device_id: &str,
    reading: &Reading,
    received_at_unix: i64,
) -> QueryResult<SaveOutcome> {
    let canonical = serde_json::to_string(reading)
        .map_err(|e| diesel::result::Error::SerializationError(Box::new(e)))?;
    let inserted = diesel::sql_query(
        "INSERT INTO iot_metrics
        (host_id, device_id, report_id, boot_id, schema_name, schema_version,
         observed_at_unix, received_at_unix, window_start_ms, window_end_ms,
         window_duration_ms, reading_json)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(host_id, device_id, report_id) DO NOTHING",
    )
    .bind::<Integer, _>(host_id)
    .bind::<Text, _>(device_id)
    .bind::<Text, _>(&reading.report_id)
    .bind::<Text, _>(&reading.boot_id)
    .bind::<Text, _>(&reading.schema)
    .bind::<Integer, _>(reading.schema_version as i32)
    .bind::<BigInt, _>(reading.observed_at_unix)
    .bind::<BigInt, _>(received_at_unix)
    .bind::<BigInt, _>(i64::from(reading.window_start_ms))
    .bind::<BigInt, _>(i64::from(reading.window_end_ms))
    .bind::<BigInt, _>(i64::from(reading.window_duration_ms))
    .bind::<Text, _>(&canonical)
    .execute(conn)?;
    if inserted == 1 {
        return Ok(SaveOutcome::Created);
    }
    let stored = diesel::sql_query(
        "SELECT reading_json FROM iot_metrics
        WHERE host_id = ? AND device_id = ? AND report_id = ?",
    )
    .bind::<Integer, _>(host_id)
    .bind::<Text, _>(device_id)
    .bind::<Text, _>(&reading.report_id)
    .get_result::<StoredReading>(conn)?;
    let previous: serde_json::Value = serde_json::from_str(&stored.reading_json)
        .map_err(|e| diesel::result::Error::DeserializationError(Box::new(e)))?;
    let current: serde_json::Value = serde_json::from_str(&canonical)
        .map_err(|e| diesel::result::Error::SerializationError(Box::new(e)))?;
    Ok(if same_json(&previous, &current) {
        SaveOutcome::Duplicate
    } else {
        SaveOutcome::Conflict
    })
}

#[derive(Debug, QueryableByName, Serialize)]
pub struct DeviceSummary {
    #[diesel(sql_type = Text)]
    pub device_id: String,
    #[diesel(sql_type = diesel::sql_types::Nullable<Text>)]
    pub name: Option<String>,
    #[diesel(sql_type = diesel::sql_types::Nullable<Text>)]
    pub sensor_url: Option<String>,
    #[diesel(sql_type = BigInt)]
    pub last_seen_unix: i64,
}

pub fn save_device(
    conn: &mut SqliteConnection,
    host_id: i32,
    device_id: &str,
    name: &str,
    sensor_url: &str,
    received: i64,
) -> QueryResult<usize> {
    diesel::sql_query(
        "INSERT INTO iot_devices (host_id, device_id, name, sensor_url, last_seen_unix)
        VALUES (?, ?, ?, ?, ?) ON CONFLICT(host_id, device_id) DO UPDATE SET
        name=excluded.name, sensor_url=excluded.sensor_url, last_seen_unix=excluded.last_seen_unix
        WHERE excluded.last_seen_unix >= iot_devices.last_seen_unix",
    )
    .bind::<Integer, _>(host_id)
    .bind::<Text, _>(device_id)
    .bind::<Text, _>(name)
    .bind::<Text, _>(sensor_url)
    .bind::<BigInt, _>(received)
    .execute(conn)
}

pub fn devices(conn: &mut SqliteConnection, host_id: i32) -> QueryResult<Vec<DeviceSummary>> {
    diesel::sql_query("SELECT device_id, name, sensor_url, last_seen_unix FROM iot_devices WHERE host_id = ?
        UNION ALL SELECT m.device_id, NULL AS name, NULL AS sensor_url, MAX(m.received_at_unix) AS last_seen_unix
        FROM iot_metrics m WHERE m.host_id = ? AND NOT EXISTS
        (SELECT 1 FROM iot_devices d WHERE d.host_id = m.host_id AND d.device_id = m.device_id)
        GROUP BY m.device_id ORDER BY device_id")
        .bind::<Integer,_>(host_id).bind::<Integer,_>(host_id).load(conn)
}

#[derive(QueryableByName)]
pub struct MetricRecord {
    #[diesel(sql_type = BigInt)]
    pub observed_at_unix: i64,
    #[diesel(sql_type = BigInt)]
    pub id: i64,
    #[diesel(sql_type = BigInt)]
    pub received_at_unix: i64,
    #[diesel(sql_type = Text)]
    pub reading_json: String,
}

pub fn metrics(
    conn: &mut SqliteConnection,
    host_id: i32,
    device_id: &str,
    before_id: i64,
    limit: i64,
) -> QueryResult<Vec<MetricRecord>> {
    diesel::sql_query(
        "SELECT id, observed_at_unix, received_at_unix, reading_json FROM iot_metrics
        WHERE host_id = ? AND device_id = ? AND id < ? ORDER BY id DESC LIMIT ?",
    )
    .bind::<Integer, _>(host_id)
    .bind::<Text, _>(device_id)
    .bind::<BigInt, _>(before_id)
    .bind::<BigInt, _>(limit)
    .load(conn)
}

pub fn metrics_in_window(
    conn: &mut SqliteConnection,
    host_id: i32,
    device_id: &str,
    window: std::ops::RangeInclusive<i64>,
    before: (i64, i64),
    limit: i64,
) -> QueryResult<Vec<MetricRecord>> {
    diesel::sql_query(
        "SELECT id, observed_at_unix, received_at_unix, reading_json FROM iot_metrics
        WHERE host_id = ? AND device_id = ? AND observed_at_unix BETWEEN ? AND ?
          AND (observed_at_unix, id) < (?, ?)
        ORDER BY observed_at_unix DESC, id DESC LIMIT ?",
    )
    .bind::<Integer, _>(host_id)
    .bind::<Text, _>(device_id)
    .bind::<BigInt, _>(*window.start())
    .bind::<BigInt, _>(*window.end())
    .bind::<BigInt, _>(before.0)
    .bind::<BigInt, _>(before.1)
    .bind::<BigInt, _>(limit)
    .load(conn)
}
