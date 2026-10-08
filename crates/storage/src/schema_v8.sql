-- Fixed-kind immutable event discovery for bounded native owner census.
-- This index creates no execution, settlement or archive-activation authority.
CREATE INDEX IF NOT EXISTS events_kind_sequence ON events(kind, sequence);
