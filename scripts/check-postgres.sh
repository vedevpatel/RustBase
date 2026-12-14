#!/usr/bin/env bash
# Exercise RustBase against a disposable PostgreSQL server and private test CA.
set -euo pipefail
cd "$(dirname "$0")/.."

if [[ -n "${POSTGRES_BIN:-}" ]]; then
    export PATH="$POSTGRES_BIN:$PATH"
fi
for command in initdb pg_ctl psql openssl python3; do
    command -v "$command" >/dev/null || { echo "Missing $command (set POSTGRES_BIN to the PostgreSQL bin directory)." >&2; exit 1; }
done

fixture=$(mktemp -d /tmp/rustbase-postgres.XXXXXX)
cleanup() {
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

initdb -D "$fixture/data" --auth-local=trust --auth-host=scram-sha-256 --no-locale --encoding=UTF8 >/dev/null
port=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
pg_ctl -D "$fixture/data" -l "$fixture/server.log" \
    -o "-p $port -k $fixture -c listen_addresses=127.0.0.1 -c ssl=on -c ssl_cert_file=$fixture/server.pem -c ssl_key_file=$fixture/server.key" \
    -w start >/dev/null

psql -h "$fixture" -p "$port" -d postgres -v ON_ERROR_STOP=1 >/dev/null <<'SQL'
CREATE ROLE rustbase_reader LOGIN PASSWORD 'fixture-only';
CREATE SCHEMA "Demo Space";
CREATE TABLE "Demo Space"."Events ""archive""" (id integer PRIMARY KEY, note text, extra jsonb);
INSERT INTO "Demo Space"."Events ""archive"""
SELECT i, CASE i WHEN 1 THEN NULL WHEN 2 THEN '' WHEN 3 THEN repeat('🦀', 1000) ELSE 'Event ' || i END,
       jsonb_build_object('id', i)
FROM generate_series(1, 205) AS i;
ALTER TABLE "Demo Space"."Events ""archive""" ENABLE ROW LEVEL SECURITY;
CREATE POLICY visible_events ON "Demo Space"."Events ""archive""" FOR SELECT TO rustbase_reader USING (id < 205);
CREATE TABLE "Demo Space"."Restricted" (public_value text, private_value text);
GRANT USAGE ON SCHEMA "Demo Space" TO rustbase_reader;
GRANT SELECT, INSERT ON "Demo Space"."Events ""archive""" TO rustbase_reader;
GRANT SELECT (public_value) ON "Demo Space"."Restricted" TO rustbase_reader;
SQL

RUSTBASE_TEST_PG_PORT="$port" RUSTBASE_TEST_PG_CA="$fixture/ca.pem" \
    cargo test --locked browses_postgres_over_verified_tls -- --ignored
