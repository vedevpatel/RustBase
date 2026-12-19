//! PostgreSQL latency harness (P2.1a0). Test and benchmark code only.
//!
//! `relay` adds a fixed round trip between RustBase and a local PostgreSQL
//! without touching TLS. `bench` drives RustBase's own connect and page-read
//! code through it at several round trips and writes one JSON line per
//! sample; `scripts/bench-latency.py` runs it inside
//! `scripts/check-postgres.sh` and summarises the results.
//!
//! How round trips are counted, from strongest to weakest evidence:
//!
//! 1. Measured: the slope of an operation's latency against the added round
//!    trip. A request that must wait for an answer before the next one can
//!    leave adds one RTT per dependency, however many packets, reads or TLS
//!    records carry it.
//! 2. Observed: the relay's exchanges, response bursts from the server that
//!    follow client bytes. They match round trips for strictly sequential
//!    traffic, and may differ for pipelined or asynchronous messages.
//! 3. Theoretical: counted from the source, in the PR and Notion.

#[cfg(all(test, feature = "trace"))]
mod bench;
#[cfg(all(test, feature = "trace"))]
mod cache_bench;
#[cfg(all(test, feature = "trace"))]
mod filter_bench;
#[cfg(all(test, feature = "trace"))]
mod keyset_bench;
pub(crate) mod relay;
