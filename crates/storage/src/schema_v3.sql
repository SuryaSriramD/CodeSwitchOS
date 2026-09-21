-- Advisory ownership and reference inventory. Missing entries remain unknown;
-- migration never assigns project ownership to pre-existing data.
CREATE TABLE data_inventory_commits (
    command_id TEXT PRIMARY KEY NOT NULL REFERENCES commands(command_id),
    base_request_hash TEXT NOT NULL CHECK(length(base_request_hash) = 64),
    projection_bindings_json TEXT NOT NULL CHECK(json_valid(projection_bindings_json)),
    inventory_json TEXT NOT NULL CHECK(json_valid(inventory_json))
) STRICT;
CREATE TABLE data_inventory_records (
    record_kind TEXT NOT NULL CHECK(record_kind IN ('projection','command','event')),
    record_id TEXT NOT NULL,
    origin_command_id TEXT NOT NULL REFERENCES data_inventory_commits(command_id),
    content_hash TEXT NOT NULL CHECK(length(content_hash) = 64),
    ownership_json TEXT NOT NULL CHECK(json_valid(ownership_json)),
    PRIMARY KEY(record_kind, record_id)
) STRICT;
CREATE TABLE data_inventory_references (
    record_kind TEXT NOT NULL,
    record_id TEXT NOT NULL,
    resource_kind TEXT NOT NULL,
    resource_id TEXT NOT NULL,
    reference_json TEXT NOT NULL CHECK(json_valid(reference_json)),
    PRIMARY KEY(record_kind, record_id, resource_kind, resource_id),
    FOREIGN KEY(record_kind, record_id) REFERENCES data_inventory_records(record_kind, record_id) ON DELETE CASCADE
) STRICT;
CREATE INDEX data_inventory_resource ON data_inventory_references(resource_kind, resource_id, record_kind, record_id);
