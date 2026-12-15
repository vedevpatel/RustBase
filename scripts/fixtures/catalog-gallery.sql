-- Disposable data for the catalog screenshots (`--script catalog-gallery`).
-- Invented names only: nothing here describes a real database.
CREATE SCHEMA app;
CREATE SCHEMA analytics;
CREATE SCHEMA "reports.v2";
CREATE SCHEMA données;

CREATE TABLE app.orders (
    id bigint PRIMARY KEY,
    customer text NOT NULL,
    user_id uuid NOT NULL,
    total numeric(12, 2) NOT NULL,
    status text NOT NULL,
    created_at timestamptz NOT NULL
);
INSERT INTO app.orders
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

GRANT USAGE ON SCHEMA app, analytics, public, "reports.v2", données TO rustbase_reader;
GRANT SELECT ON ALL TABLES IN SCHEMA app, analytics, public, "reports.v2", données TO rustbase_reader;
