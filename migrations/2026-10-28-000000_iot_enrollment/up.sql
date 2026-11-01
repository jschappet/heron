CREATE TABLE iot_metrics_next (
    id INTEGER PRIMARY KEY NOT NULL,
    host_id INTEGER NOT NULL REFERENCES hosts(id),
    device_id TEXT NOT NULL,
    report_id TEXT NOT NULL,
    boot_id TEXT NOT NULL,
    schema_name TEXT NOT NULL,
    schema_version INTEGER NOT NULL,
    observed_at_unix BIGINT NOT NULL,
    received_at_unix BIGINT NOT NULL,
    window_start_ms BIGINT NOT NULL,
    window_end_ms BIGINT NOT NULL,
    window_duration_ms BIGINT NOT NULL,
    gpio INTEGER,
    count BIGINT,
    total_count BIGINT,
    temperature_c DOUBLE,
    humidity_percent DOUBLE,
    reading_json TEXT NOT NULL,
    UNIQUE(host_id, device_id, report_id)
);
INSERT INTO iot_metrics_next (id, host_id, device_id, report_id, boot_id, schema_name, schema_version, observed_at_unix, received_at_unix, window_start_ms, window_end_ms, window_duration_ms, gpio, count, total_count, temperature_c, humidity_percent, reading_json) SELECT id, host_id, device_id, report_id, boot_id, schema_name, schema_version, observed_at_unix, received_at_unix, window_start_ms, window_end_ms, window_duration_ms, gpio, count, total_count, temperature_c, humidity_percent, reading_json FROM iot_metrics;
DROP TABLE iot_metrics;
ALTER TABLE iot_metrics_next RENAME TO iot_metrics;
CREATE INDEX iot_metrics_device_time ON iot_metrics(host_id, device_id, observed_at_unix);

CREATE TABLE iot_enrollments (
 id INTEGER PRIMARY KEY NOT NULL,
 host_id INTEGER NOT NULL REFERENCES hosts(id),
 device_id TEXT NOT NULL,
 token_hash TEXT NOT NULL UNIQUE,
 status TEXT NOT NULL CHECK(status IN ('provisional','approved','revoked')),
 metadata_json TEXT NOT NULL,
 created_at_unix BIGINT NOT NULL
);
CREATE UNIQUE INDEX iot_one_approved ON iot_enrollments(host_id, device_id) WHERE status = 'approved';
CREATE INDEX iot_enrollment_host ON iot_enrollments(host_id, id);
CREATE INDEX iot_enrollment_recent ON iot_enrollments(host_id, created_at_unix);
CREATE TABLE iot_samples (
 enrollment_id INTEGER NOT NULL REFERENCES iot_enrollments(id),
 report_id TEXT NOT NULL,
 reading_json TEXT NOT NULL,
 received_at_unix BIGINT NOT NULL,
 PRIMARY KEY(enrollment_id, report_id)
);
CREATE TABLE iot_enrollment_events (
 id INTEGER PRIMARY KEY NOT NULL,
 enrollment_id INTEGER NOT NULL REFERENCES iot_enrollments(id),
 actor_user_id INTEGER NOT NULL,
 action TEXT NOT NULL,
 created_at_unix BIGINT NOT NULL
);
CREATE INDEX iot_events_enrollment ON iot_enrollment_events(enrollment_id, id);
CREATE TABLE iot_request_limits (
 host_id INTEGER NOT NULL REFERENCES hosts(id),
 bucket INTEGER NOT NULL,
 minute BIGINT NOT NULL,
 requests INTEGER NOT NULL,
 PRIMARY KEY(host_id, bucket)
);
