-- Disposable data for the catalog screenshots (`--script catalog-gallery`).
-- Invented names only: nothing here describes a real database.
CREATE SCHEMA app;
CREATE SCHEMA analytics;
CREATE SCHEMA "reports.v2";
CREATE SCHEMA données;

CREATE DOMAIN app.extended_currency_precision_for_international_invoices AS numeric;
CREATE DOMAIN app.extended_json_fulfillment_configuration_metadata AS json;

CREATE TABLE app.orders (
    id bigint PRIMARY KEY,
    customer text NOT NULL,
    user_id uuid NOT NULL,
    total numeric(12, 2) NOT NULL,
    status text NOT NULL,
    created_at timestamptz NOT NULL,
    customer_lifetime_value_materialized_snapshot_2026_q4 app.extended_currency_precision_for_international_invoices,
    fulfilled boolean,
    current_fulfillment_configuration_with_an_extended_identifier app.extended_json_fulfillment_configuration_metadata
);
INSERT INTO app.orders (id, customer, user_id, total, status, created_at)
SELECT i,
       (ARRAY['Northwind', 'Contoso', 'Fabrikam', 'Initech', 'Hooli', 'Umbrella'])[1 + i % 6],
       md5('user' || (i % 40))::uuid,
       round((i * 37 % 9000)::numeric / 7, 2),
       (ARRAY['paid', 'pending', 'refunded', 'failed'])[1 + i % 4],
       timestamptz '2026-01-01 08:00+00' + (i || ' minutes')::interval * 17
FROM generate_series(1, 500) AS i;

CREATE TABLE app.audit_log (id bigint PRIMARY KEY, actor text, action text, at timestamptz);
CREATE TABLE app.customers (id bigint PRIMARY KEY, name text, email text);
CREATE TABLE app.documents (id bigint PRIMARY KEY, title text, body text);
CREATE TABLE app.invoices (id bigint PRIMARY KEY, order_id bigint, issued_on date);
CREATE TABLE app.order_items (id bigint PRIMARY KEY, order_id bigint, sku text, quantity int);
CREATE TABLE app.payments (id bigint PRIMARY KEY, order_id bigint, amount numeric);
CREATE TABLE app.products (id bigint PRIMARY KEY, sku text, title text);
CREATE TABLE app.refunds (id bigint PRIMARY KEY, payment_id bigint, reason text);
CREATE TABLE app.subscriptions (id bigint PRIMARY KEY, customer_id bigint, plan text);
CREATE TABLE app.users (id uuid PRIMARY KEY, handle text);
CREATE TABLE app.customer_lifetime_value_materialized_snapshot_2026_q4 (
    customer_id bigint PRIMARY KEY, value numeric
);

CREATE TABLE analytics.events (id bigint PRIMARY KEY, name text, at timestamptz);
CREATE TABLE analytics.measurements_2025_01 (id bigint PRIMARY KEY, value double precision);
CREATE TABLE analytics.measurements_2025_02 (id bigint PRIMARY KEY, value double precision);
CREATE TABLE analytics.measurements_2025_03 (id bigint PRIMARY KEY, value double precision);
CREATE TABLE analytics.page_views (id bigint PRIMARY KEY, path text);
CREATE TABLE analytics.orders (id bigint PRIMARY KEY, day date, total numeric);

CREATE TABLE public.profiles (id uuid PRIMARY KEY, display_name text);
CREATE TABLE public.settings (key text PRIMARY KEY, value jsonb);
CREATE TABLE public.orders (id bigint PRIMARY KEY, note text);

CREATE TABLE "reports.v2".summary (id int PRIMARY KEY, label text);
CREATE TABLE "reports.v2"."orders.by.week" (week date PRIMARY KEY, total numeric);
CREATE TABLE données.écoles (id int PRIMARY KEY, nom text);
CREATE TABLE données."élèves" (id int PRIMARY KEY, nom text);

CREATE FUNCTION app.pause_sort() RETURNS boolean LANGUAGE sql VOLATILE
AS $$ SELECT true FROM pg_sleep(0.35) $$;
DO $slow$
DECLARE
    suffix text;
BEGIN
    FOREACH suffix IN ARRAY ARRAY['1280', '900', '720'] LOOP
        EXECUTE format('CREATE TABLE app.slow_sort_%s AS SELECT id, total FROM app.orders ORDER BY id LIMIT 3', suffix);
        EXECUTE format('ALTER TABLE app.slow_sort_%s ADD PRIMARY KEY (id)', suffix);
        EXECUTE format('ALTER TABLE app.slow_sort_%s ENABLE ROW LEVEL SECURITY', suffix);
        EXECUTE format('CREATE POLICY slow_sort_read ON app.slow_sort_%s FOR SELECT TO rustbase_reader USING (app.pause_sort())', suffix);
    END LOOP;
END
$slow$;

DO $wide$
BEGIN
    EXECUTE 'CREATE TABLE app.sort_wide (id integer PRIMARY KEY, ' ||
        (SELECT string_agg(format('sort_field_%s integer', n), ',') FROM generate_series(1, 498) n) || ', z_unique_match integer)';
END
$wide$;
INSERT INTO app.sort_wide (id) VALUES (1), (2), (3);

GRANT USAGE ON SCHEMA app, analytics, public, "reports.v2", données TO rustbase_reader;
GRANT SELECT ON ALL TABLES IN SCHEMA app, analytics, public, "reports.v2", données TO rustbase_reader;
