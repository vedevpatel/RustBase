ALTER TABLE app.users ADD COLUMN email text, ADD COLUMN enabled bool;
INSERT INTO app.users (id, handle, email, enabled)
SELECT ('550e8400-e29b-41d4-a716-' || lpad(to_hex(i), 12, '0'))::uuid,
       CASE i % 5 WHEN 0 THEN NULL WHEN 1 THEN '' WHEN 2 THEN 'NULL' ELSE 'User ' || i END,
       'user' || i || '@example.com', CASE i % 3 WHEN 0 THEN NULL ELSE i % 3 = 1 END
FROM generate_series(1,100) i;
CREATE TABLE app.values (
    id bigint PRIMARY KEY, amount numeric, enabled bool, caption text, day date,
    local_time timestamp, zoned_time timestamptz, tags text[], doc json,
    metadata jsonb, payload bytea, "long_unicode_and_multiline_description" text
);
INSERT INTO app.values
SELECT i, CASE i % 3 WHEN 0 THEN 0 WHEN 1 THEN 12345678901234567890.0000000001 ELSE -1234567890.0123456789 END,
       CASE i % 3 WHEN 0 THEN NULL WHEN 1 THEN true ELSE false END,
       CASE i % 4 WHEN 0 THEN NULL WHEN 1 THEN '' WHEN 2 THEN 'NULL' ELSE 'plain text' END,
       date '2026-12-15', timestamp '2026-12-15 01:02:03.120456',
       timestamptz '2026-12-15 01:02:03.120456-08',
       CASE WHEN i % 2 = 0 THEN '{}'::text[] ELSE ARRAY['👩🏽‍💻', 'שלום'] END,
       json_build_object('row', i, 'note', 'café'),
       jsonb_build_object('unicode', repeat('🦀 تعليم 👩🏽‍💻', i * 30)),
       decode(repeat('00ab', i * 58), 'hex'),
       CASE WHEN i % 2 = 0 THEN repeat('שלום café 👩🏽‍💻 ', 75) ELSE E'مرحبا 🌿\nEnglish and שלום\nCafé' END
FROM generate_series(1,100) i;
GRANT SELECT ON app.values TO rustbase_reader;
