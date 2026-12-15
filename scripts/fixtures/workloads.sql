-- Representative application workloads, loaded by scripts/check-postgres.sh
-- when RUSTBASE_FIXTURE_WORKLOADS=realistic. They sit beside the stress
-- fixtures (huge JSONB/BYTEA, 128 columns), not instead of them: the stress
-- fixtures bound the worst case, these model what a Supabase project
-- usually looks like. All data is generated deterministically.
--
--   app.users            50k rows, uuid key, timestamps, jsonb, text[]
--   app.orders           100k rows, identity key, enum, numeric, inet, FK
--   app.order_items      200k rows, composite key
--   app.documents        5k rows, KB-sized text and nested jsonb, tsvector
--   analytics.events     200k rows, far past the 10,000-row preview limit
--   analytics.page_views no primary key (unordered preview)
--   analytics.measurements  partitioned parent, 3 partitions, composite key
--   tenant_NN.*          300 small tables over 20 schemas (catalog size)
CREATE SCHEMA app;
CREATE SCHEMA analytics;
CREATE TYPE app.order_status AS ENUM ('pending', 'paid', 'shipped', 'refunded');

CREATE TABLE app.users (
    id uuid PRIMARY KEY,
    email text NOT NULL UNIQUE,
    full_name text,
    created_at timestamptz NOT NULL,
    last_seen timestamptz,
    is_admin boolean NOT NULL DEFAULT false,
    raw_user_meta jsonb NOT NULL DEFAULT '{}',
    tags text[]
);
INSERT INTO app.users
SELECT ('00000000-0000-4000-8000-' || lpad(to_hex(i), 12, '0'))::uuid,
       'user' || i || '@example.com',
       CASE WHEN i % 7 = 0 THEN NULL ELSE 'User Number ' || i END,
       timestamptz '2024-01-01 00:00:00+00' + make_interval(secs => i * 37),
       CASE WHEN i % 3 = 0 THEN NULL ELSE timestamptz '2025-06-01 00:00:00+00' + make_interval(secs => i * 11) END,
       i % 500 = 0,
       jsonb_build_object('provider', CASE i % 3 WHEN 0 THEN 'email' WHEN 1 THEN 'github' ELSE 'google' END,
                          'plan', CASE WHEN i % 10 = 0 THEN 'pro' ELSE 'free' END),
       CASE WHEN i % 4 = 0 THEN NULL ELSE ARRAY['t' || (i % 5), 'region-' || (i % 3)] END
FROM generate_series(1, 50000) AS i;

CREATE TABLE app.orders (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES app.users (id),
    status app.order_status NOT NULL,
    total numeric(12, 2) NOT NULL,
    currency char(3) NOT NULL DEFAULT 'USD',
    placed_at timestamptz NOT NULL,
    shipping jsonb,
    client_ip inet
);
INSERT INTO app.orders (user_id, status, total, placed_at, shipping, client_ip)
SELECT ('00000000-0000-4000-8000-' || lpad(to_hex(1 + (i * 7919) % 50000), 12, '0'))::uuid,
       (ARRAY['pending', 'paid', 'shipped', 'refunded'])[1 + i % 4]::app.order_status,
       round(((i::bigint * 104729) % 100000) / 100.0 + 5, 2),
       timestamptz '2025-01-01 00:00:00+00' + make_interval(secs => i * 53),
       CASE WHEN i % 5 = 0 THEN NULL
            ELSE jsonb_build_object('city', 'City ' || (i % 200), 'zip', lpad((i % 99999)::text, 5, '0'),
                                    'express', i % 9 = 0) END,
       ('10.' || (i % 250) || '.' || (i % 200) || '.' || (1 + i % 250))::inet
FROM generate_series(1, 100000) AS i;

CREATE TABLE app.order_items (
    order_id bigint NOT NULL REFERENCES app.orders (id),
    line integer NOT NULL,
    sku text NOT NULL,
    qty integer NOT NULL,
    unit_price numeric(10, 2) NOT NULL,
    PRIMARY KEY (order_id, line)
);
INSERT INTO app.order_items
SELECT o, l, 'SKU-' || lpad(((o * 31 + l * 17) % 5000)::text, 5, '0'), 1 + (o + l) % 5,
       round(((o * 13 + l * 7) % 9000) / 100.0 + 1, 2)
FROM generate_series(1, 100000) AS o, generate_series(1, 2) AS l;

CREATE TABLE app.documents (
    id uuid PRIMARY KEY,
    title text NOT NULL,
    body text NOT NULL,
    search tsvector,
    metadata jsonb NOT NULL
);
INSERT INTO app.documents
SELECT ('00000000-0000-4000-8000-' || lpad(to_hex(i), 12, '0'))::uuid,
       'Document ' || i,
       (SELECT string_agg('Paragraph ' || i || '.' || p || ' lorem ipsum dolor sit amet consectetur ' || repeat('x', 40), E'\n')
          FROM generate_series(1, 60) AS p),
       to_tsvector('english', 'Document ' || i || ' lorem ipsum dolor sit amet'),
       jsonb_build_object('author', 'author' || (i % 40),
                          'revisions', (SELECT jsonb_agg(jsonb_build_object('rev', r, 'note', 'revision note ' || r || ' ' || repeat('y', 60)))
                                          FROM generate_series(1, 20) AS r),
                          'labels', jsonb_build_array('a', 'b', 'c' || (i % 9)))
FROM generate_series(1, 5000) AS i;

CREATE TABLE analytics.events (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    at timestamptz NOT NULL,
    name text NOT NULL,
    props jsonb
);
INSERT INTO analytics.events (at, name, props)
SELECT timestamptz '2025-03-01 00:00:00+00' + make_interval(secs => i),
       (ARRAY['page_view', 'click', 'signup', 'purchase', 'logout'])[1 + i % 5],
       jsonb_build_object('path', '/p/' || (i % 300), 'ms', (i * 7) % 900)
FROM generate_series(1, 200000) AS i;

CREATE TABLE analytics.page_views (at timestamptz NOT NULL, path text, user_agent text);
INSERT INTO analytics.page_views
SELECT timestamptz '2025-03-01 00:00:00+00' + make_interval(secs => i),
       '/p/' || (i % 300), 'Mozilla/5.0 (X11; Linux) RustBaseFixture/' || (i % 12)
FROM generate_series(1, 100000) AS i;

CREATE TABLE analytics.measurements (
    device_id integer NOT NULL,
    at timestamptz NOT NULL,
    reading double precision,
    PRIMARY KEY (device_id, at)
) PARTITION BY RANGE (at);
CREATE TABLE analytics.measurements_2025_01 PARTITION OF analytics.measurements
    FOR VALUES FROM ('2025-01-01 00:00:00+00') TO ('2025-02-01 00:00:00+00');
CREATE TABLE analytics.measurements_2025_02 PARTITION OF analytics.measurements
    FOR VALUES FROM ('2025-02-01 00:00:00+00') TO ('2025-03-01 00:00:00+00');
CREATE TABLE analytics.measurements_2025_03 PARTITION OF analytics.measurements
    FOR VALUES FROM ('2025-03-01 00:00:00+00') TO ('2025-04-01 00:00:00+00');
INSERT INTO analytics.measurements
SELECT d, timestamptz '2025-01-01 00:00:00+00' + make_interval(mins => m), (d * m) % 1000 / 10.0
FROM generate_series(1, 20) AS d, generate_series(0, 120000, 120) AS m;

DO $fixture$
DECLARE
    schema_name text;
    table_name text;
BEGIN
    FOR s IN 1..20 LOOP
        schema_name := format('tenant_%s', lpad(s::text, 2, '0'));
        EXECUTE format('CREATE SCHEMA %I', schema_name);
        EXECUTE format('GRANT USAGE ON SCHEMA %I TO rustbase_reader', schema_name);
        FOR t IN 1..15 LOOP
            table_name := format('table_%s', lpad(t::text, 2, '0'));
            EXECUTE format('CREATE TABLE %I.%I (id serial PRIMARY KEY, name text, created_at timestamptz DEFAULT timestamptz ''2025-01-01 00:00:00+00'')',
                           schema_name, table_name);
            EXECUTE format('INSERT INTO %I.%I (name) SELECT ''row '' || g FROM generate_series(1, 5) AS g',
                           schema_name, table_name);
            EXECUTE format('GRANT SELECT ON %I.%I TO rustbase_reader', schema_name, table_name);
        END LOOP;
    END LOOP;
END
$fixture$;

GRANT USAGE ON SCHEMA app, analytics TO rustbase_reader;
GRANT SELECT ON ALL TABLES IN SCHEMA app, analytics TO rustbase_reader;
ANALYZE;
