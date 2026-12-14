use std::fs::File;
use std::io::Read as _;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use native_tls::{Certificate, TlsConnector};
use postgres_native_tls::MakeTlsConnector;
use tokio::runtime::{Builder, Runtime};
use tokio::sync::{Mutex, oneshot};
use tokio_postgres::{Client, Config, config::SslMode};
use tokio_util::task::AbortOnDropHandle;
use zeroize::Zeroizing;

use crate::grid::{Cell, GridSource};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_TABLES: usize = 1_000;
const MAX_PREVIEW_ROWS: usize = 10_000;
const MAX_CELL_CHARS: usize = 512;

const TABLES_SQL: &str = "
    SELECT c.oid, n.nspname::text, c.relname::text
    FROM pg_class c
    JOIN pg_namespace n ON n.oid = c.relnamespace
    WHERE c.relkind IN ('r', 'p')
      AND n.nspname !~ '^pg_' AND n.nspname <> 'information_schema'
      AND has_schema_privilege(n.oid, 'USAGE')
      AND (has_table_privilege(c.oid, 'SELECT') OR has_any_column_privilege(c.oid, 'SELECT'))
    ORDER BY n.nspname, c.relname
    LIMIT $1
";

const COLUMNS_SQL: &str = "
    WITH primary_key AS (
        SELECT array_agg(k.attnum ORDER BY k.position) AS columns
        FROM pg_index i
        CROSS JOIN LATERAL unnest(i.indkey) WITH ORDINALITY AS k(attnum, position)
        WHERE i.indrelid = $1 AND i.indisprimary AND i.indisvalid
          AND k.position <= i.indnkeyatts
    )
    SELECT a.attname::text, t.typcategory = 'N',
           array_position(primary_key.columns, a.attnum),
           coalesce(cardinality(primary_key.columns), 0)
    FROM pg_attribute a
    JOIN pg_type t ON t.oid = a.atttypid
    CROSS JOIN primary_key
    WHERE a.attrelid = $1 AND a.attnum > 0 AND NOT a.attisdropped
      AND has_column_privilege(a.attrelid, a.attnum, 'SELECT')
    ORDER BY a.attnum
";

pub(super) fn runtime() -> Result<&'static Runtime, String> {
    static RUNTIME: OnceLock<std::io::Result<Runtime>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            Builder::new_multi_thread()
                .thread_name("rustbase-postgres")
                .worker_threads(2)
                .enable_all()
                .build()
        })
        .as_ref()
        .map_err(|_| "Could not start PostgreSQL workers.".into())
}

pub(super) struct Endpoint {
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub ca_file: Option<PathBuf>,
}

impl Endpoint {
    pub fn validate(&self) -> Result<(), String> {
        let dns_name = !self.host.is_empty()
            && self
                .host
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'));
        if !dns_name && self.host.parse::<IpAddr>().is_err() {
            return Err("Enter a single PostgreSQL hostname or IP address.".into());
        }
        if self.port == 0 {
            return Err("Enter a port from 1 to 65535.".into());
        }
        if self.database.is_empty() || self.user.is_empty() {
            return Err("Enter a database name and PostgreSQL user.".into());
        }
        Ok(())
    }

    // GPUI's Keychain lookup is by server key. Length-prefix every text
    // field so different endpoints and users cannot share the same entry.
    pub fn keychain_key(&self) -> String {
        format!(
            "rustbase-postgres:{}:{}:{}:{}:{}:{}:{}",
            self.host.len(),
            self.host,
            self.port,
            self.database.len(),
            self.database,
            self.user.len(),
            self.user
        )
    }
}

#[derive(Clone)]
pub(super) struct TableRef {
    oid: u32,
    schema: String,
    name: String,
}

impl TableRef {
    pub fn label(&self) -> String {
        format!("{}.{}", self.schema, self.name)
    }
}

pub(super) struct Session {
    pub client: Arc<Mutex<Client>>,
    pub role: String,
    pub tables: Vec<TableRef>,
    pub catalog_truncated: bool,
    _driver: AbortOnDropHandle<()>,
}

impl Session {
    pub async fn connect(
        endpoint: &Endpoint,
        password: &[u8],
    ) -> Result<(Self, oneshot::Receiver<()>), String> {
        tokio::time::timeout(CONNECT_TIMEOUT, Self::open(endpoint, password))
            .await
            .map_err(|_| "The PostgreSQL connection timed out.".to_string())?
    }

    async fn open(
        endpoint: &Endpoint,
        password: &[u8],
    ) -> Result<(Self, oneshot::Receiver<()>), String> {
        let ca_file = endpoint.ca_file.clone();
        let tls = tokio::task::spawn_blocking(move || tls_connector(ca_file.as_deref()))
            .await
            .map_err(|_| "Could not initialize PostgreSQL TLS.".to_string())??;
        let mut config = Config::new();
        config
            .host(&endpoint.host)
            .port(endpoint.port)
            .dbname(&endpoint.database)
            .user(&endpoint.user)
            .application_name("RustBase")
            .ssl_mode(SslMode::Require)
            .connect_timeout(CONNECT_TIMEOUT);
        if !password.is_empty() {
            config.password(password);
        }

        let (mut client, connection) = config.connect(tls).await.map_err(connect_error)?;
        let (ended, connection_ended) = oneshot::channel();
        let driver = AbortOnDropHandle::new(tokio::spawn(async move {
            let _ = connection.await;
            let _ = ended.send(());
        }));

        client
            .batch_execute(
                "SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY;
                 SET search_path TO pg_catalog;
                 SET statement_timeout TO '10s';",
            )
            .await
            .map_err(|err| query_error("Could not set up the read-only session", err))?;
        let transaction = client
            .build_transaction()
            .read_only(true)
            .start()
            .await
            .map_err(|err| query_error("Could not start a read-only transaction", err))?;
        let settings = transaction
            .query_one(
                "SELECT current_user::text, current_setting('transaction_read_only')",
                &[],
            )
            .await
            .map_err(|err| query_error("Could not verify the read-only session", err))?;
        let role = settings.get(0);
        if settings.get::<_, &str>(1) != "on" {
            return Err("PostgreSQL did not confirm read-only mode.".into());
        }

        let limit = (MAX_TABLES + 1) as i64;
        let rows = transaction
            .query(TABLES_SQL, &[&limit])
            .await
            .map_err(|err| query_error("Could not list tables", err))?;
        let catalog_truncated = rows.len() > MAX_TABLES;
        let tables = rows
            .into_iter()
            .take(MAX_TABLES)
            .map(|row| TableRef {
                oid: row.get(0),
                schema: row.get(1),
                name: row.get(2),
            })
            .collect();
        transaction
            .commit()
            .await
            .map_err(|err| query_error("Could not finish reading the table catalog", err))?;
        let session = Self {
            client: Arc::new(Mutex::new(client)),
            role,
            tables,
            catalog_truncated,
            _driver: driver,
        };
        Ok((session, connection_ended))
    }
}

fn tls_connector(ca_file: Option<&Path>) -> Result<MakeTlsConnector, String> {
    let mut builder = TlsConnector::builder();
    if let Some(path) = ca_file {
        const MAX_PEM_BYTES: u64 = 128 * 1024;
        let regular_file = std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file());
        if !regular_file {
            return Err("The TLS CA path must point to a readable PEM certificate.".into());
        }
        let mut pem = Vec::new();
        File::open(path)
            .and_then(|file| file.take(MAX_PEM_BYTES + 1).read_to_end(&mut pem))
            .map_err(|_| "Could not read the TLS CA certificate.".to_string())?;
        if pem.len() as u64 > MAX_PEM_BYTES {
            return Err("The TLS CA certificate exceeds 128 KiB.".into());
        }
        let ca = Certificate::from_pem(&pem)
            .map_err(|_| "The TLS CA file must contain a PEM certificate.".to_string())?;
        builder.add_root_certificate(ca);
    }
    builder
        .build()
        .map(MakeTlsConnector::new)
        .map_err(|_| "Could not initialize verified TLS.".into())
}

fn connect_error(err: tokio_postgres::Error) -> String {
    use tokio_postgres::error::SqlState;
    match err.code() {
        Some(&SqlState::INVALID_PASSWORD | &SqlState::INVALID_AUTHORIZATION_SPECIFICATION) => {
            "PostgreSQL rejected the login. Check the user and password.".into()
        }
        Some(&SqlState::INVALID_CATALOG_NAME) => "PostgreSQL could not find that database.".into(),
        Some(_) => query_error("PostgreSQL rejected the connection", err),
        None => "Could not connect over verified TLS. Check the address, certificate and hostname."
            .into(),
    }
}

fn query_error(action: &str, err: tokio_postgres::Error) -> String {
    match err.code() {
        Some(code) => format!("{action} (SQLSTATE {}).", code.code()),
        None => format!("{action}. The PostgreSQL connection may have closed."),
    }
}

struct PreviewColumn {
    name: String,
    numeric: bool,
}

pub(super) struct TablePage {
    columns: Vec<PreviewColumn>,
    rows: Vec<Vec<Cell>>,
    pub offset: usize,
    pub limit: usize,
    pub has_more: bool,
    pub ordered: bool,
    pub preview_limit_reached: bool,
}

impl TablePage {
    pub async fn load(
        client: &Mutex<Client>,
        table: &TableRef,
        offset: usize,
    ) -> Result<Self, String> {
        let mut client = client.lock().await;
        let transaction = client
            .build_transaction()
            .read_only(true)
            .start()
            .await
            .map_err(|err| query_error("Could not start a read-only transaction", err))?;
        let metadata = transaction
            .query(COLUMNS_SQL, &[&table.oid])
            .await
            .map_err(|err| query_error("Could not list columns", err))?;
        let mut key = Vec::new();
        let columns: Vec<_> = metadata
            .iter()
            .enumerate()
            .map(|(index, row)| {
                if let Some(position) = row.get::<_, Option<i32>>(2) {
                    key.push((position, index));
                }
                PreviewColumn {
                    name: row.get(0),
                    numeric: row.get(1),
                }
            })
            .collect();
        if columns.is_empty() {
            return Err("This table has no readable columns.".into());
        }
        key.sort_unstable();
        let key_len: i32 = metadata[0].get(3);
        let ordered = key_len > 0 && key.len() == key_len as usize;
        // Bound the number of cells as well as the per-cell preview. Regular
        // tables get 100 rows; very wide tables get smaller pages.
        let limit = (6_400 / columns.len()).clamp(1, 100);
        let mut select = columns
            .iter()
            .map(|column| {
                let name = identifier(&column.name);
                format!("left(source.{name}::text, {})", MAX_CELL_CHARS + 1)
            })
            .collect::<Vec<_>>()
            .join(", ");
        let schema = identifier(&table.schema);
        let name = identifier(&table.name);
        select = format!("SELECT {select} FROM {schema}.{name} AS source");
        if ordered {
            let order = key
                .into_iter()
                .map(|(_, index)| format!("source.{}", identifier(&columns[index].name)))
                .collect::<Vec<_>>()
                .join(", ");
            select.push_str(" ORDER BY ");
            select.push_str(&order);
        }

        select.push_str(" LIMIT $1 OFFSET $2");
        let offset = if ordered {
            offset.min(MAX_PREVIEW_ROWS - 1)
        } else {
            0
        };
        let page_rows = limit.min(MAX_PREVIEW_ROWS - offset);
        let result = transaction
            .query(&select, &[&((page_rows + 1) as i64), &(offset as i64)])
            .await
            .map_err(|err| query_error("Could not load rows", err))?;
        transaction
            .commit()
            .await
            .map_err(|err| query_error("Could not finish reading rows", err))?;
        let more_rows = ordered && result.len() > page_rows;
        let preview_limit_reached = more_rows && offset + page_rows == MAX_PREVIEW_ROWS;
        let has_more = more_rows && !preview_limit_reached;
        let rows = result
            .iter()
            .take(page_rows)
            .map(|row| {
                (0..columns.len())
                    .map(|index| match row.get::<_, Option<&str>>(index) {
                        Some(text) => Cell::Text(preview(text)),
                        None => Cell::Null,
                    })
                    .collect()
            })
            .collect();
        Ok(Self {
            columns,
            rows,
            offset,
            limit,
            has_more,
            ordered,
            preview_limit_reached,
        })
    }
}

impl GridSource for TablePage {
    fn row_count(&self) -> usize {
        self.rows.len()
    }

    fn column_count(&self) -> usize {
        self.columns.len()
    }

    fn column_name(&self, col: usize) -> &str {
        &self.columns[col].name
    }

    fn numeric(&self, col: usize) -> bool {
        self.columns[col].numeric
    }

    fn cell(&self, row: usize, col: usize) -> Cell {
        self.rows[row][col].clone()
    }
}

fn identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn preview(text: &str) -> String {
    match text.char_indices().nth(MAX_CELL_CHARS) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

pub(super) type Password = Zeroizing<Vec<u8>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_catalog_identifiers_and_bounds_unicode_previews() {
        assert_eq!(identifier("demo.\"table\""), "\"demo.\"\"table\"\"\"");
        let text = "🦀".repeat(MAX_CELL_CHARS);
        assert_eq!(preview(&text), text);
        assert_eq!(preview(&format!("{text}🦀")), format!("{text}…"));
    }

    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn browses_postgres_over_verified_tls() {
        let mut endpoint = Endpoint {
            host: "localhost".into(),
            port: std::env::var("RUSTBASE_TEST_PG_PORT")
                .unwrap()
                .parse()
                .unwrap(),
            database: "postgres".into(),
            user: "rustbase_reader".into(),
            ca_file: Some(std::env::var_os("RUSTBASE_TEST_PG_CA").unwrap().into()),
        };
        runtime().unwrap().block_on(async {
            let (session, ended) = Session::connect(&endpoint, b"fixture-only").await.unwrap();
            assert_eq!(session.role, "rustbase_reader");
            assert!(!session.catalog_truncated);
            {
                let client = session.client.lock().await;
                let tls = client
                    .query_one(
                        "SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()",
                        &[],
                    )
                    .await
                    .unwrap();
                assert!(tls.get::<_, bool>(0));
                let write = client
                    .execute(
                        "INSERT INTO \"Demo Space\".\"Events \"\"archive\"\"\" (id) VALUES (999)",
                        &[],
                    )
                    .await
                    .unwrap_err();
                assert_eq!(
                    write.code(),
                    Some(&tokio_postgres::error::SqlState::READ_ONLY_SQL_TRANSACTION)
                );
            }
            let table = session
                .tables
                .iter()
                .find(|table| table.name == "Events \"archive\"")
                .unwrap();
            let page = TablePage::load(&session.client, table, 0).await.unwrap();
            assert_eq!(page.row_count(), 100);
            assert_eq!(page.column_count(), 3);
            assert_eq!(page.column_name(0), "id");
            assert!(page.numeric(0) && page.has_more && page.ordered);
            assert_eq!(page.cell(0, 0), Cell::Text("1".into()));
            assert_eq!(page.cell(0, 1), Cell::Null);
            assert_eq!(page.cell(1, 1), Cell::Text(String::new()));
            assert_eq!(page.cell(2, 1).text().chars().count(), MAX_CELL_CHARS + 1);
            let end = TablePage::load(&session.client, table, 200).await.unwrap();
            assert_eq!(end.cell(0, 0), Cell::Text("201".into()));
            assert_eq!(end.row_count(), 4); // Row 205 is hidden by the role's policy.
            assert!(!end.has_more);

            let restricted = session
                .tables
                .iter()
                .find(|table| table.name == "Restricted")
                .unwrap();
            let page = TablePage::load(&session.client, restricted, 0)
                .await
                .unwrap();
            assert_eq!(page.column_count(), 1);
            assert_eq!(page.column_name(0), "public_value");
            assert_eq!(page.row_count(), 0);
            assert!(!page.has_more && !page.ordered);

            drop(session);
            tokio::time::timeout(Duration::from_secs(2), ended)
                .await
                .unwrap()
                .unwrap_err();

            endpoint.host = "127.0.0.1".into();
            assert!(Session::connect(&endpoint, b"fixture-only").await.is_err());
            endpoint.host = "localhost".into();
            endpoint.ca_file = None;
            assert!(Session::connect(&endpoint, b"fixture-only").await.is_err());
        });
    }
}
