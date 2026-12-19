#!/usr/bin/env bash
# Exercise RustBase against a disposable PostgreSQL server and private test CA.
set -euo pipefail
cd "$(dirname "$0")/.."

if [[ -n "${POSTGRES_BIN:-}" ]]; then
    export PATH="$POSTGRES_BIN:$PATH"
fi
commands=(openssl)
if [[ -n "${POSTGRES_IMAGE:-}" ]]; then
    commands+=(docker)
else
    commands+=(initdb pg_ctl psql python3)
fi
for command in "${commands[@]}"; do
    command -v "$command" >/dev/null || { echo "Missing $command (set POSTGRES_BIN to the PostgreSQL bin directory)." >&2; exit 1; }
done

fixture=$(mktemp -d /tmp/rustbase-postgres.XXXXXX)
container=
cleanup() {
    local status=$?
    # The server log is deleted with the fixture, so show its end when a run
    # fails. It holds no secrets: the fixture is disposable and logs no passwords.
    if [[ $status -ne 0 && -f "$fixture/server.log" ]]; then
        echo "--- PostgreSQL server log, last 80 lines ---" >&2
        tail -n 80 "$fixture/server.log" >&2
    fi
    if [[ -n "$container" ]]; then
        docker stop --time 3 "$container" >/dev/null 2>&1 || true
        docker rm -v "$container" >/dev/null 2>&1 || true
    fi
    if [[ -f "$fixture/data/postmaster.pid" ]]; then
        pg_ctl -D "$fixture/data" -m immediate -w stop >/dev/null
    fi
    rm -rf -- "$fixture"
}
trap cleanup EXIT

openssl req -x509 -newkey rsa:2048 -nodes -keyout "$fixture/ca.key" -out "$fixture/ca.pem" \
    -days 2 -subj /CN=RustBase-test-CA 2>"$fixture/openssl.log"
openssl req -newkey rsa:2048 -nodes -keyout "$fixture/server.key" -out "$fixture/server.csr" \
    -subj /CN=localhost 2>>"$fixture/openssl.log"
printf 'subjectAltName=DNS:localhost\nextendedKeyUsage=serverAuth\n' >"$fixture/server.ext"
openssl x509 -req -in "$fixture/server.csr" -CA "$fixture/ca.pem" -CAkey "$fixture/ca.key" \
    -CAcreateserial -out "$fixture/server.pem" -days 2 -extfile "$fixture/server.ext" 2>>"$fixture/openssl.log"
chmod 600 "$fixture/server.key"
RUSTBASE_TEST_PG_PASSWORD=$(openssl rand -hex 24)
export RUSTBASE_TEST_PG_PASSWORD

if [[ -n "${POSTGRES_IMAGE:-}" ]]; then
    container="${fixture##*/}"
    mount=$(cd "$fixture" && pwd -P)
    POSTGRES_PASSWORD=$(openssl rand -hex 24) docker run -d --name "$container" \
        --publish 127.0.0.1::5432 --mount "type=bind,src=$mount,dst=/fixture,readonly" \
        --env POSTGRES_PASSWORD --entrypoint bash "$POSTGRES_IMAGE" -euc '
            install -o postgres -m 600 /fixture/server.key /tmp/server.key
            exec docker-entrypoint.sh postgres -c listen_addresses=0.0.0.0 \
                -c ssl=on -c ssl_cert_file=/fixture/server.pem -c ssl_key_file=/tmp/server.key
        ' >/dev/null
    port=$(docker port "$container" 5432/tcp)
    port=${port##*:}
    ready=false
    for ((attempt=0; attempt<60; attempt++)); do
        if docker exec "$container" pg_isready -q -h 127.0.0.1 -p 5432; then
            ready=true
            break
        fi
        sleep 1
    done
    if [[ $ready != true ]]; then
        echo "The Docker PostgreSQL fixture did not start." >&2
        docker logs --tail 20 "$container" >&2
        exit 1
    fi
    # Supabase's image keeps superuser rights for supabase_admin:
    # POSTGRES_ADMIN_USER=supabase_admin with POSTGRES_IMAGE=supabase/postgres:….
    fixture_psql=(docker exec -i --env RUSTBASE_TEST_PG_PASSWORD "$container" psql -U "${POSTGRES_ADMIN_USER:-postgres}")
else
    initdb -D "$fixture/data" --auth-local=trust --auth-host=scram-sha-256 --no-locale --encoding=UTF8 >/dev/null
    port=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
    pg_ctl -D "$fixture/data" -l "$fixture/server.log" \
        -o "-p $port -k $fixture -c listen_addresses=127.0.0.1 -c ssl=on -c ssl_cert_file=$fixture/server.pem -c ssl_key_file=$fixture/server.key" \
        -w start >/dev/null
    fixture_psql=(psql -h "$fixture" -p "$port")
fi

"${fixture_psql[@]}" -d postgres -v ON_ERROR_STOP=1 >/dev/null <<'SQL'
\getenv fixture_password RUSTBASE_TEST_PG_PASSWORD
CREATE ROLE rustbase_reader LOGIN PASSWORD :'fixture_password';
CREATE ROLE rustbase_other LOGIN PASSWORD :'fixture_password';
-- Watches the other sessions (pg_stat_activity) and takes locks, for the
-- cancellation checks. Never used by the app.
CREATE ROLE rustbase_observer LOGIN PASSWORD :'fixture_password' IN ROLE pg_read_all_stats;
-- Owns the tables in rustbase_schema and changes them under the reader, for
-- the metadata cache checks. Never used by the app.
CREATE ROLE rustbase_owner LOGIN PASSWORD :'fixture_password';
CREATE SCHEMA "Demo Space";
CREATE TABLE "Demo Space"."Events ""archive""" (id integer PRIMARY KEY, note text, extra jsonb);
INSERT INTO "Demo Space"."Events ""archive"""
SELECT i, CASE i WHEN 1 THEN NULL WHEN 2 THEN '' WHEN 3 THEN repeat('🦀', 1000) ELSE 'Event ' || i END,
       jsonb_build_object('id', i)
FROM generate_series(1, 205) AS i;
ALTER TABLE "Demo Space"."Events ""archive""" ENABLE ROW LEVEL SECURITY;
CREATE POLICY visible_events ON "Demo Space"."Events ""archive""" FOR SELECT TO rustbase_reader USING (id < 205);
CREATE TABLE "Demo Space"."Payloads" (id integer PRIMARY KEY, doc jsonb, bytes bytea);
INSERT INTO "Demo Space"."Payloads"
SELECT i, jsonb_build_object('large', repeat('🦀', 65536)), decode(repeat('00ab', 131072), 'hex')
FROM generate_series(1, 205) AS i;
CREATE TABLE "Demo Space"."Composite" (
    seq integer, family integer, note text, PRIMARY KEY (family, seq) INCLUDE (note)
);
INSERT INTO "Demo Space"."Composite"
SELECT seq, family, 'composite' FROM generate_series(3, 1, -1) AS family,
                                      generate_series(75, 1, -1) AS seq;
DO $fixture$
DECLARE
    columns text;
    values text;
BEGIN
    SELECT string_agg(format('c%s text', i), ', '),
           string_agg(format('repeat(%L, 512)', 'column ' || i || ' '), ', ')
      INTO columns, values FROM generate_series(1, 127) AS i;
    EXECUTE 'CREATE TABLE "Demo Space"."Wide" (id integer PRIMARY KEY, ' || columns || ')';
    EXECUTE 'INSERT INTO "Demo Space"."Wide" SELECT i, ' || values || ' FROM generate_series(1, 120) AS i';
END
$fixture$;
CREATE TABLE "Demo Space"."Restricted" (private_id integer PRIMARY KEY, public_value text, private_value text);
INSERT INTO "Demo Space"."Restricted" VALUES (1, 'visible', 'hidden');
CREATE DOMAIN "Demo Space".exact_amount AS numeric;
CREATE DOMAIN "Demo Space".nested_amount AS "Demo Space".exact_amount;
CREATE TABLE "Demo Space"."Empty" (id integer PRIMARY KEY, note "Demo Space".nested_amount);
CREATE TABLE "Demo Space"."Other session" (id integer PRIMARY KEY, marker text);
INSERT INTO "Demo Space"."Other session" VALUES (1, 'second role only');
-- Whitespace and boundary values for the clipboard checks, and a table whose
-- first and second pages differ at every coordinate for the pagination check.
-- Their own schema keeps the "Demo Space" stress fixtures and baselines as they were.
CREATE SCHEMA "Fidelity";
CREATE DOMAIN "Fidelity".code AS char(4);
CREATE TABLE "Fidelity"."Whitespace" (
    id integer PRIMARY KEY, fixed char(8), varying varchar(40), body text,
    coded "Fidelity".code, edge char(512), over char(513)
);
INSERT INTO "Fidelity"."Whitespace" VALUES
    (1, 'ab', 'ab  ', '  ab  ', 'ab', 'edge', 'over'),
    (2, ' ', '   ', E' \t\n ', ' ', NULL, NULL),
    (3, NULL, NULL, E'\u00a0\u3000', NULL, NULL, NULL),
    (4, '', '', '', '', NULL, NULL),
    (5, NULL, NULL, NULL, NULL, NULL, NULL),
    (6, NULL, NULL, E'\n lead\ttrail \n', NULL, NULL, NULL),
    (7, NULL, NULL, ' ' || repeat('b', 509) || ' ', NULL, NULL, NULL),
    (8, NULL, NULL, ' ' || repeat('c', 510) || ' ', NULL, NULL, NULL),
    (9, NULL, NULL, ' ' || repeat('d', 511) || ' ', NULL, NULL, NULL),
    (10, NULL, NULL, ' ' || repeat('e', 512) || ' ', NULL, NULL, NULL),
    (11, NULL, NULL, repeat('🦀', 512), NULL, NULL, NULL),
    (12, NULL, NULL, repeat('🦀', 513), NULL, NULL, NULL),
    (13, NULL, NULL, NULL, NULL, repeat('z', 512), repeat('y', 513));
CREATE TABLE "Fidelity"."Paged" (id integer PRIMARY KEY, code text, kind text);
INSERT INTO "Fidelity"."Paged"
SELECT i, 'code-' || lpad(i::text, 3, '0'), 'same' FROM generate_series(1, 130) AS i;
GRANT USAGE ON SCHEMA "Fidelity" TO rustbase_reader;
CREATE TABLE "Fidelity"."Keyless" (label text);
INSERT INTO "Fidelity"."Keyless" VALUES ('b'), ('a');
GRANT SELECT ON "Fidelity"."Whitespace", "Fidelity"."Paged", "Fidelity"."Keyless" TO rustbase_reader;
GRANT USAGE ON SCHEMA "Demo Space" TO rustbase_reader;
GRANT USAGE ON SCHEMA "Demo Space" TO rustbase_other;
GRANT SELECT, INSERT ON "Demo Space"."Events ""archive""" TO rustbase_reader;
GRANT SELECT ON "Demo Space"."Payloads", "Demo Space"."Composite", "Demo Space"."Wide",
                "Demo Space"."Empty" TO rustbase_reader;
GRANT SELECT (public_value) ON "Demo Space"."Restricted" TO rustbase_reader;
GRANT SELECT ON "Demo Space"."Other session" TO rustbase_other;
SQL

# Optional representative workloads, kept out of the default fixture so the
# stress fixtures and their recorded baselines stay comparable.
workloads=false
case "${RUSTBASE_FIXTURE_WORKLOADS:-}" in
    "") ;;
    realistic)
        workloads=true
        "${fixture_psql[@]}" -d postgres -v ON_ERROR_STOP=1 >/dev/null <scripts/fixtures/workloads.sql
        export RUSTBASE_TEST_PG_WORKLOADS=realistic
        ;;
    *) echo "RUSTBASE_FIXTURE_WORKLOADS must be empty or 'realistic'." >&2; exit 1 ;;
esac

# Two more databases for the connection experience checks: one with nothing
# the role may read, and one whose only table is too slow to read in time
# (its row policy sleeps), for the read-timeout state. The second also has a
# refused read for the PostgreSQL fixture.
"${fixture_psql[@]}" -d postgres -v ON_ERROR_STOP=1 >/dev/null <<'SQL'
CREATE DATABASE rustbase_bare;
CREATE DATABASE rustbase_slow;
SQL
"${fixture_psql[@]}" -d rustbase_slow -v ON_ERROR_STOP=1 >/dev/null <<'SQL'
CREATE FUNCTION public.slow() RETURNS boolean LANGUAGE plpgsql VOLATILE
    AS $$ BEGIN PERFORM pg_sleep(0.5); RETURN true; END $$;
CREATE TABLE public.slow_rows (id integer PRIMARY KEY);
INSERT INTO public.slow_rows SELECT generate_series(1, 100);
ALTER TABLE public.slow_rows ENABLE ROW LEVEL SECURITY;
CREATE POLICY slow_reads ON public.slow_rows FOR SELECT TO rustbase_reader USING (public.slow());
GRANT SELECT ON public.slow_rows TO rustbase_reader;
-- For rustbase_other only, so the reader's catalog here stays as it was: a
-- read the server refuses (its row policy raises), and slow_rows, where no
-- policy lets this role see a row, for a read that succeeds after it.
CREATE FUNCTION public.refuse() RETURNS boolean LANGUAGE plpgsql VOLATILE
    AS $$ BEGIN RAISE EXCEPTION 'refused by fixture'; END $$;
CREATE TABLE public.refused_rows (id integer PRIMARY KEY);
INSERT INTO public.refused_rows VALUES (1);
ALTER TABLE public.refused_rows ENABLE ROW LEVEL SECURITY;
CREATE POLICY refused_reads ON public.refused_rows FOR SELECT TO rustbase_other USING (public.refuse());
GRANT SELECT ON public.refused_rows, public.slow_rows TO rustbase_other;
SQL

# A database for query cancellation, so no other check's catalog changes.
# `sleepy` keeps a read genuinely executing (its row policy sleeps 0.5 s per
# row, 50 s in all), `timed` finishes by itself in about 200 ms (10 ms per
# row), and the observer may lock `paged`.
"${fixture_psql[@]}" -d postgres -v ON_ERROR_STOP=1 >/dev/null <<'SQL'
CREATE DATABASE rustbase_cancel;
SQL
"${fixture_psql[@]}" -d rustbase_cancel -v ON_ERROR_STOP=1 >/dev/null <<'SQL'
CREATE FUNCTION public.pause(seconds float8) RETURNS boolean LANGUAGE plpgsql VOLATILE
    AS $$ BEGIN PERFORM pg_sleep(seconds); RETURN true; END $$;
CREATE TABLE public.sleepy (id integer PRIMARY KEY);
INSERT INTO public.sleepy SELECT generate_series(1, 100);
ALTER TABLE public.sleepy ENABLE ROW LEVEL SECURITY;
CREATE POLICY sleepy_reads ON public.sleepy FOR SELECT TO rustbase_reader USING (public.pause(0.5));
CREATE TABLE public.timed (id integer PRIMARY KEY);
INSERT INTO public.timed SELECT generate_series(1, 20);
ALTER TABLE public.timed ENABLE ROW LEVEL SECURITY;
CREATE POLICY timed_reads ON public.timed FOR SELECT TO rustbase_reader USING (public.pause(0.01));
CREATE TABLE public.paged (id integer PRIMARY KEY, note text);
INSERT INTO public.paged SELECT n, 'row ' || n FROM generate_series(1, 300) AS n;
GRANT SELECT ON public.sleepy, public.timed, public.paged TO rustbase_reader;
-- LOCK TABLE ... ACCESS EXCLUSIVE needs one of UPDATE, DELETE or TRUNCATE.
GRANT UPDATE ON public.paged TO rustbase_observer;
SQL

# A database whose owner creates, alters and grants tables while the reader
# has them open, for the metadata cache checks. Each check makes its own tables.
"${fixture_psql[@]}" -d postgres -v ON_ERROR_STOP=1 >/dev/null <<'SQL'
CREATE DATABASE rustbase_schema OWNER rustbase_owner;
SQL

# Invented tables for the catalog screenshots; see scripts/catalog-gallery.sh.
if [[ -n "${RUSTBASE_FIXTURE_GALLERY:-}" ]]; then
    "${fixture_psql[@]}" -d postgres -v ON_ERROR_STOP=1 >/dev/null <scripts/fixtures/catalog-gallery.sql
fi

export RUSTBASE_TEST_PG_PORT="$port" RUSTBASE_TEST_PG_CA="$fixture/ca.pem"
if [[ $# -gt 0 ]]; then
    "$@"
else
    # The connection tests, and the typed identity (P2.1d), keyset
    # pagination (P2.1b.1), page cache (P2.1b.2) and filtering and sorting
    # (P2.1c.1) tests beside them.
    cargo test --locked --color never postgres::connection:: -- --ignored | tee "$fixture/results"
    for test in browses_postgres_over_verified_tls preserves_whitespace_through_the_read_path recovers_from_interrupted_reads classifies_connection_failures address_order_never_hides_what_a_server_said \
        stops_an_executing_read_on_the_server stops_a_read_waiting_on_a_lock stop_races_with_normal_completion \
        ambiguous_delivery_never_exposes_the_next_query normal_cancel_connections_close_or_reset \
        recovery_guarantees a_57014_from_another_source_never_lets_a_late_cancel_through a_withdrawn_cancel_is_never_sent a_read_whose_connection_closes_under_it_is_still_cancelled stale_cancels_reach_no_other_session \
        the_client_deadline_stops_the_read an_undeliverable_cancel_retires_the_connection \
        an_abandoned_read_is_cancelled_on_the_server \
        reads_a_cached_table_in_one_flight the_next_read_follows_schema_changes the_next_read_follows_permission_changes \
        reads_stay_read_only_without_session_settings a_cached_read_stops_like_any_other each_session_keeps_its_own_metadata rejects_sort_drafts_after_schema_changes \
        a_failed_start_runs_nothing_after_it a_replaced_table_is_never_read_as_the_original; do
        if ! grep -Fqx "test postgres::connection::tests::$test ... ok" "$fixture/results"; then
            echo "PostgreSQL integration test did not pass: $test" >&2
            exit 1
        fi
    done
    for test in every_key_type_round_trips_exactly full_values_load_exactly values_are_read_under_pinned_settings \
        composite_keys_keep_their_declared_order key_size_limits_and_truncation value_size_limits_hold_on_the_server \
        loads_follow_what_happened_since_the_page_was_read a_value_load_never_reads_outside_its_transaction \
        a_value_load_stops_like_a_read keyless_tables_stay_read_only_and_keys_stay_small \
        traditional_inheritance_parents_have_no_identity declarative_partitions_keep_identity; do
        if ! grep -Fqx "test postgres::connection::identity_tests::$test ... ok" "$fixture/results"; then
            echo "Typed identity test did not pass: $test" >&2
            exit 1
        fi
    done
    # Keyset pagination (P2.1b.1).
    for test in keyset_travel_matches_the_order_by_oracle keyset_negative_controls_fail_the_oracle \
        keyset_reads_take_one_flight_when_warm keyset_pages_go_beyond_the_preview_limit \
        ineligible_tables_keep_the_offset_preview oversized_cursors_never_move_the_reader \
        keyset_follows_concurrent_changes keyset_plans_start_at_the_cursor; do
        if ! grep -Fqx "test postgres::connection::keyset_tests::$test ... ok" "$fixture/results"; then
            echo "Keyset pagination test did not pass: $test" >&2
            exit 1
        fi
    done
    # Page cache, prefetching and deduplication (P2.1b.2).
    for test in sequential_and_reversed_navigation_reuse_cached_pages a_request_for_a_page_in_flight_joins_it \
        refresh_is_authoritative_even_during_a_prefetch a_timed_out_prefetch_keeps_the_session_and_is_never_shown \
        a_revoked_permission_drops_the_tables_pages_once_a_read_sees_it \
        a_schema_change_drops_the_tables_pages_once_a_read_sees_it pages_never_cross_connections_or_panes \
        oversized_cursor_steps_are_cached_by_their_own_keys rapid_navigation_never_queues_prefetches \
        real_pages_are_charged_what_they_hold an_old_page_on_screen_is_never_cached_again_after_an_invalidation \
        expired_pages_and_their_aliases_are_never_served; do
        if ! grep -Fqx "test postgres::connection::page_flow_tests::$test ... ok" "$fixture/results"; then
            echo "Page cache test did not pass: $test" >&2
            exit 1
        fi
    done
    # Filtering and sorting (P2.1c.1).
    for test in filters_match_the_where_oracle sorts_match_the_order_by_oracle_with_either_strategy \
        filter_negative_controls_fail_the_oracle filtered_reads_take_one_flight_when_warm \
        filtered_views_follow_schema_and_permission_changes filter_values_are_parsed_by_the_server_and_never_echoed \
        fallback_and_row_security_keep_the_filter_and_order union_seeks_are_bounded_at_depth \
        array_membership_matches_whole_array_equality; do
        if ! grep -Fqx "test postgres::connection::filter_tests::$test ... ok" "$fixture/results"; then
            echo "Filtering and sorting test did not pass: $test" >&2
            exit 1
        fi
    done
    # The filter builder's drafts (P2.1c.2).
    for test in drafts_match_the_where_oracle \
        applying_and_clearing_a_filter_keep_the_sort_and_the_sort_keeps_the_filter \
        a_draft_the_server_rejects_leaves_the_session_and_never_echoes_the_value \
        the_largest_supported_draft_applies_and_one_more_is_refused \
        equal_drafts_are_one_view_and_different_groupings_are_never_shared \
        a_draft_made_before_a_schema_or_permission_change_is_refused; do
        if ! grep -Fqx "test postgres::connection::filter_draft_tests::$test ... ok" "$fixture/results"; then
            echo "Filter builder test did not pass: $test" >&2
            exit 1
        fi
    done
    for test in views_never_share_pages_cursors_or_flights a_key_without_the_filter_would_serve_another_views_page; do
        if ! grep -Fqx "test postgres::connection::page_flow_tests::$test ... ok" "$fixture/results"; then
            echo "Page cache test did not pass: $test" >&2
            exit 1
        fi
    done
    # Reads queued behind a prefetch (P2.1b.2 review).
    for test in dropping_a_waiting_read_retires_nothing_and_cancels_nothing \
        a_read_queued_behind_a_retiring_prefetch_never_runs stop_is_heard_while_waiting_and_spares_the_prefetch \
        the_deadline_counts_the_wait_for_the_connection; do
        if ! grep -Fqx "test postgres::connection::queued_read_tests::$test ... ok" "$fixture/results"; then
            echo "Queued read test did not pass: $test" >&2
            exit 1
        fi
    done
    if [[ $workloads == true ]]; then
        cargo test --locked --color never postgres::workloads:: -- --ignored --nocapture | tee "$fixture/workload-results"
        if ! grep -Fqx "test postgres::workloads::browses_representative_workloads ... ok" "$fixture/workload-results"; then
            echo "The representative workload test did not pass." >&2
            exit 1
        fi
    fi
fi
