//! A local TCP relay that adds network latency between a client and a
//! server, for the latency harness. Test-only: the app never uses it.
//!
//! Each direction has a reader and a writer joined by a bounded queue. The
//! reader stamps every chunk it reads with an absolute delivery deadline
//! (arrival plus half the round trip, plus optional seeded jitter) and moves
//! on; the writer delivers chunks in order as their deadlines pass. Many
//! chunks are in flight at once, so the relay adds latency without capping
//! bandwidth, which a sleep after each read would do. A full queue stops the
//! reader, so TCP backpressure reaches the sender and memory stays bounded.
//!
//! The relay passes bytes through untouched: TLS stays end to end, so the
//! client still verifies the server's certificate and hostname, and the
//! relay sees no credentials or queries.
//!
//! What it cannot simulate, and how that is handled: the client's TCP
//! handshake completes locally at once. With `handshake` set, the client's
//! first bytes are held until one round trip after the connection was
//! accepted, which is when they could have been sent over a real link, and
//! then take their half round trip. Bandwidth, loss and reordering are not
//! simulated.

use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::Instant;
use tokio_util::task::AbortOnDropHandle;

#[derive(Clone, Debug)]
pub struct Config {
    /// The round trip to add: half on the way to the server, half back.
    pub rtt: Duration,
    /// Extra one-way delay drawn uniformly from `0..=jitter` per chunk.
    /// Zero (the default) keeps the latency deterministic.
    pub jitter: Duration,
    /// Seeds the jitter; each connection gets its own stream from it.
    pub seed: u64,
    /// Hold the client's first bytes for one round trip, as the TCP
    /// handshake the relay cannot delay would have.
    pub handshake: bool,
    /// Largest chunk read at once.
    pub chunk: usize,
    /// Chunks queued per direction before the reader waits. It also caps
    /// the bytes in flight (`queue × chunk`), which acts like a TCP window:
    /// the default 16 MiB keeps it from limiting a single large answer.
    pub queue: usize,
    /// Wake at each deadline to within microseconds. Tokio's timer fires on
    /// millisecond ticks, so without this every hop arrives up to about 1 ms
    /// late. Off only on the paused test clock, where sleeping is exact and
    /// spinning would never see time pass.
    pub precise: bool,
}

impl Config {
    pub fn rtt(rtt: Duration) -> Self {
        Self {
            rtt,
            jitter: Duration::ZERO,
            seed: 0,
            handshake: true,
            chunk: 16 * 1024,
            queue: 1024,
            precise: true,
        }
    }

    /// The most bytes one direction of one connection can hold: a full
    /// queue, the chunk its writer is delivering and the chunk its reader is
    /// waiting to enqueue.
    pub fn bound_per_direction(&self) -> usize {
        (self.queue + 2) * self.chunk
    }
}

/// When each chunk is due. Pure, so its rules are tested without sockets.
struct Schedule {
    one_way: Duration,
    jitter: Duration,
    rng: SplitMix64,
    /// Nothing is delivered before this (the simulated handshake).
    not_before: Option<Instant>,
    /// The previous chunk's deadline: delivery never reorders bytes.
    last: Option<Instant>,
}

impl Schedule {
    fn new(config: &Config, seed: u64, not_before: Option<Instant>) -> Self {
        Self {
            one_way: config.rtt / 2,
            jitter: config.jitter,
            rng: SplitMix64(seed),
            not_before,
            last: None,
        }
    }

    /// The deadline of a chunk that arrived at `arrived`. It depends only on
    /// the arrival, never on when earlier chunks were delivered, except that
    /// it is never earlier than the previous deadline.
    fn deadline(&mut self, arrived: Instant) -> Instant {
        let jitter = if self.jitter.is_zero() {
            Duration::ZERO
        } else {
            let nanos = self.jitter.as_nanos() as u64;
            Duration::from_nanos(self.rng.next() % (nanos + 1))
        };
        let mut due = arrived + self.one_way + jitter;
        if let Some(not_before) = self.not_before {
            due = due.max(not_before);
        }
        if let Some(last) = self.last {
            due = due.max(last);
        }
        self.last = Some(due);
        due
    }
}

/// The generator B.2's benchmark uses, so seeds mean the same thing.
pub(super) struct SplitMix64(pub u64);

impl SplitMix64 {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// Counters for all of a relay's connections.
#[derive(Default)]
struct Stats {
    accepted: AtomicUsize,
    active: AtomicUsize,
    upstream_failures: AtomicUsize,
    bytes_up: AtomicU64,
    bytes_down: AtomicU64,
    queued_bytes: AtomicUsize,
    max_queued_bytes: AtomicUsize,
    in_flight: AtomicUsize,
    max_in_flight: AtomicUsize,
    exchanges: AtomicU64,
    turnaround_nanos: AtomicU64,
}

/// A copy of the counters, so an operation's share is `after - before`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Snapshot {
    pub accepted: usize,
    pub active: usize,
    pub upstream_failures: usize,
    /// Bytes delivered to the server and to the client.
    pub bytes_up: u64,
    pub bytes_down: u64,
    /// Most bytes held at once, over all connections and directions.
    pub max_queued_bytes: usize,
    /// Most chunks waiting at once.
    pub max_in_flight: usize,
    /// Server response bursts that followed client bytes. Not protocol round
    /// trips: TLS records, pipelined requests and asynchronous messages all
    /// shape them. See `latency` for how round trips are counted.
    pub exchanges: u64,
    /// Total time from the last client bytes delivered to the server to the
    /// first bytes back, over those exchanges, measured on the server side
    /// of the relay where nothing is delayed. Includes PostgreSQL's work,
    /// its protocol and TLS handling, and loopback: not pure execution time.
    pub turnaround: Duration,
}

impl Snapshot {
    pub fn since(&self, before: &Snapshot) -> Snapshot {
        Snapshot {
            accepted: self.accepted - before.accepted,
            active: self.active,
            upstream_failures: self.upstream_failures - before.upstream_failures,
            bytes_up: self.bytes_up - before.bytes_up,
            bytes_down: self.bytes_down - before.bytes_down,
            max_queued_bytes: self.max_queued_bytes,
            max_in_flight: self.max_in_flight,
            exchanges: self.exchanges - before.exchanges,
            turnaround: self.turnaround - before.turnaround,
        }
    }
}

impl Stats {
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            accepted: self.accepted.load(Ordering::Acquire),
            active: self.active.load(Ordering::Acquire),
            upstream_failures: self.upstream_failures.load(Ordering::Acquire),
            bytes_up: self.bytes_up.load(Ordering::Acquire),
            bytes_down: self.bytes_down.load(Ordering::Acquire),
            max_queued_bytes: self.max_queued_bytes.load(Ordering::Acquire),
            max_in_flight: self.max_in_flight.load(Ordering::Acquire),
            exchanges: self.exchanges.load(Ordering::Acquire),
            turnaround: Duration::from_nanos(self.turnaround_nanos.load(Ordering::Acquire)),
        }
    }

    fn enqueued(&self, bytes: usize) {
        let queued = self.queued_bytes.fetch_add(bytes, Ordering::AcqRel) + bytes;
        self.max_queued_bytes.fetch_max(queued, Ordering::AcqRel);
        let chunks = self.in_flight.fetch_add(1, Ordering::AcqRel) + 1;
        self.max_in_flight.fetch_max(chunks, Ordering::AcqRel);
    }

    fn delivered(&self, bytes: usize) {
        self.queued_bytes.fetch_sub(bytes, Ordering::AcqRel);
        self.in_flight.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Counts a connection while it is served, however its task ends.
struct Active(Arc<Stats>);

impl Active {
    fn new(stats: &Arc<Stats>) -> Self {
        stats.active.fetch_add(1, Ordering::AcqRel);
        Self(stats.clone())
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::AcqRel);
    }
}

/// One connection's exchange tracking, seen from the server side.
#[derive(Default)]
struct Exchanges {
    /// When client bytes last reached the server.
    last_up: Mutex<Option<std::time::Instant>>,
    /// Client bytes reached the server since its last answer.
    awaiting: AtomicBool,
}

impl Exchanges {
    fn client_delivered(&self) {
        *self.last_up.lock().unwrap() = Some(std::time::Instant::now());
        self.awaiting.store(true, Ordering::Release);
    }

    fn server_answered(&self, stats: &Stats) {
        if self.awaiting.swap(false, Ordering::AcqRel)
            && let Some(sent) = *self.last_up.lock().unwrap()
        {
            stats.exchanges.fetch_add(1, Ordering::AcqRel);
            stats
                .turnaround_nanos
                .fetch_add(sent.elapsed().as_nanos() as u64, Ordering::AcqRel);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    /// Client to server.
    Up,
    /// Server to client.
    Down,
}

/// A running relay. Dropping it stops accepting and closes every connection.
pub struct Relay {
    port: u16,
    stats: Arc<Stats>,
    _task: AbortOnDropHandle<()>,
}

impl Relay {
    /// Listens on a free loopback port and relays each connection to
    /// `upstream`. Must be called on a Tokio runtime.
    pub async fn start(upstream: SocketAddr, config: Config) -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let stats = Arc::new(Stats::default());
        let task = tokio::spawn(accept(listener, upstream, config, stats.clone()));
        Ok(Self {
            port,
            stats,
            _task: AbortOnDropHandle::new(task),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn snapshot(&self) -> Snapshot {
        self.stats.snapshot()
    }
}

/// Accepts until aborted. The connections live in a `JoinSet`, so aborting
/// this task (dropping the relay) aborts them, and their sockets close.
async fn accept(listener: TcpListener, upstream: SocketAddr, config: Config, stats: Arc<Stats>) {
    let mut connections = JoinSet::new();
    let mut seeds = SplitMix64(config.seed);
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((client, _)) = accepted else { continue };
                stats.accepted.fetch_add(1, Ordering::AcqRel);
                let seed = seeds.next();
                connections.spawn(serve(client, upstream, config.clone(), seed, stats.clone()));
            }
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
        }
    }
}

async fn serve(
    client: TcpStream,
    upstream: SocketAddr,
    config: Config,
    seed: u64,
    stats: Arc<Stats>,
) {
    let accepted = Instant::now();
    let _active = Active::new(&stats);
    let server = match TcpStream::connect(upstream).await {
        Ok(server) => server,
        Err(_) => {
            // Dropping the client closes it: the client sees the failure.
            stats.upstream_failures.fetch_add(1, Ordering::AcqRel);
            return;
        }
    };
    // Delay is the relay's job; Nagle's algorithm would add its own.
    let _ = client.set_nodelay(true);
    let _ = server.set_nodelay(true);
    let (from_client, to_client) = client.into_split();
    let (from_server, to_server) = server.into_split();
    let exchanges = Arc::new(Exchanges::default());
    let one_way = config.rtt / 2;
    let up = Schedule::new(
        &config,
        seed,
        config.handshake.then(|| accepted + config.rtt + one_way),
    );
    let down = Schedule::new(&config, seed.rotate_left(32) ^ 0x5DEE_CE66, None);
    // Either direction failing (a reset, a closed peer) ends both, which
    // drops both sockets. A clean end of stream is passed on as a half-close.
    let _ = tokio::try_join!(
        pump(
            from_client,
            to_server,
            up,
            &config,
            &stats,
            &exchanges,
            Direction::Up
        ),
        pump(
            from_server,
            to_client,
            down,
            &config,
            &stats,
            &exchanges,
            Direction::Down
        ),
    );
}

async fn pump(
    mut reader: impl AsyncRead + Unpin,
    mut writer: impl AsyncWrite + Unpin,
    mut schedule: Schedule,
    config: &Config,
    stats: &Stats,
    exchanges: &Exchanges,
    direction: Direction,
) -> io::Result<()> {
    let (queue, mut due) = mpsc::channel::<(Instant, Vec<u8>)>(config.queue);
    let read = async move {
        loop {
            let mut chunk = vec![0; config.chunk];
            let read = reader.read(&mut chunk).await?;
            if read == 0 {
                // Dropping `queue` lets the writer finish and half-close.
                return Ok::<_, io::Error>(());
            }
            if direction == Direction::Down {
                exchanges.server_answered(stats);
            }
            chunk.truncate(read);
            let deadline = schedule.deadline(Instant::now());
            stats.enqueued(read);
            if queue.send((deadline, chunk)).await.is_err() {
                stats.delivered(read);
                return Ok(());
            }
        }
    };
    let write = async move {
        while let Some((deadline, chunk)) = due.recv().await {
            wait_until(deadline, config.precise).await;
            let written = writer.write_all(&chunk).await;
            stats.delivered(chunk.len());
            written?;
            match direction {
                Direction::Up => {
                    stats
                        .bytes_up
                        .fetch_add(chunk.len() as u64, Ordering::AcqRel);
                    exchanges.client_delivered();
                }
                Direction::Down => {
                    stats
                        .bytes_down
                        .fetch_add(chunk.len() as u64, Ordering::AcqRel);
                }
            }
        }
        writer.shutdown().await
    };
    tokio::try_join!(read, write).map(|_| ())
}

/// Waits for `deadline`, returning at once if it has passed. Precise waits
/// sleep to about 2 ms before it, then yield until it arrives.
async fn wait_until(deadline: Instant, precise: bool) {
    const SLACK: Duration = Duration::from_millis(2);
    if !precise {
        tokio::time::sleep_until(deadline).await;
        return;
    }
    if deadline.saturating_duration_since(Instant::now()) > SLACK {
        tokio::time::sleep_until(deadline - SLACK).await;
    }
    while Instant::now() < deadline {
        tokio::task::yield_now().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpStream;

    fn millis(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn each_chunk_waits_its_own_delay_not_the_ones_before_it() {
        let config = Config::rtt(millis(100));
        let start = Instant::now();
        let mut schedule = Schedule::new(&config, 1, None);
        // Ten chunks a millisecond apart are due a millisecond apart, 50 ms
        // after each arrived: delivering one does not delay the next.
        for i in 0..10 {
            let arrived = start + millis(i);
            assert_eq!(schedule.deadline(arrived), arrived + millis(50));
        }
    }

    #[test]
    fn jitter_is_seeded_bounded_and_never_reorders() {
        let mut config = Config::rtt(millis(20));
        config.jitter = millis(30);
        let start = Instant::now();
        let run = |seed| {
            let mut schedule = Schedule::new(&config, seed, None);
            (0..200)
                .map(|i| schedule.deadline(start + Duration::from_micros(100 * i)))
                .collect::<Vec<_>>()
        };
        let first = run(7);
        assert_eq!(first, run(7), "the same seed gives the same delays");
        assert_ne!(first, run(8), "another seed gives other delays");
        for (i, due) in first.iter().enumerate() {
            let arrived = start + Duration::from_micros(100 * i as u64);
            assert!(*due >= arrived + millis(10), "never less than half the RTT");
            assert!(
                i == 0 || *due >= first[i - 1],
                "never earlier than the chunk before"
            );
        }
        // Without the ordering rule some would overtake their predecessor.
        assert!(first.windows(2).any(|pair| pair[0] == pair[1]));
    }

    #[test]
    fn the_first_client_bytes_wait_for_the_simulated_handshake() {
        let config = Config::rtt(millis(80));
        let accepted = Instant::now();
        let mut schedule = Schedule::new(&config, 1, Some(accepted + millis(80) + millis(40)));
        // Sent at once over loopback, they arrive as if sent after a round
        // trip of handshake: 1.5 RTT after accept.
        assert_eq!(schedule.deadline(accepted), accepted + millis(120));
        // Bytes sent later than that only take their half round trip.
        assert_eq!(
            schedule.deadline(accepted + millis(500)),
            accepted + millis(540)
        );
    }

    /// One direction of the relay between in-memory pipes, on Tokio's paused
    /// clock, so delivery times are exact and the test is deterministic.
    struct Piped {
        sender: tokio::io::DuplexStream,
        receiver: tokio::io::DuplexStream,
        stats: Arc<Stats>,
        _pump: tokio::task::JoinHandle<io::Result<()>>,
    }

    fn piped(mut config: Config) -> Piped {
        config.precise = false;
        let (sender, relay_in) = tokio::io::duplex(1 << 20);
        let (relay_out, receiver) = tokio::io::duplex(1 << 20);
        let stats = Arc::new(Stats::default());
        let pump_stats = stats.clone();
        let task = tokio::spawn(async move {
            let schedule = Schedule::new(&config, 1, None);
            let exchanges = Exchanges::default();
            pump(
                relay_in,
                relay_out,
                schedule,
                &config,
                &pump_stats,
                &exchanges,
                Direction::Up,
            )
            .await
        });
        Piped {
            sender,
            receiver,
            stats,
            _pump: task,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn chunks_in_flight_together_arrive_together() {
        let mut config = Config::rtt(millis(100));
        config.chunk = 100;
        let mut pipe = piped(config);
        let start = Instant::now();
        // Twenty chunks sent at once.
        for i in 0..20u8 {
            pipe.sender.write_all(&[i; 100]).await.unwrap();
        }
        pipe.sender.shutdown().await.unwrap();
        let mut received = Vec::new();
        let mut last = start;
        let mut chunk = [0u8; 100];
        while let Ok(n @ 1..) = pipe.receiver.read(&mut chunk).await {
            received.extend_from_slice(&chunk[..n]);
            last = Instant::now();
        }
        // All of them after exactly half the RTT: a relay that slept after
        // each chunk would deliver the last one after 20 × 50 ms.
        assert_eq!(last - start, millis(50));
        let expected: Vec<u8> = (0..20u8).flat_map(|i| [i; 100]).collect();
        assert_eq!(received, expected);
        assert!(pipe.stats.snapshot().max_in_flight >= 19);
    }

    #[tokio::test(start_paused = true)]
    async fn later_chunks_wait_only_their_own_delay() {
        let Piped {
            mut sender,
            mut receiver,
            _pump,
            ..
        } = piped(Config::rtt(millis(100)));
        let start = Instant::now();
        let reader = tokio::spawn(async move {
            let mut arrivals = Vec::new();
            let mut byte = [0u8; 1];
            for _ in 0..5 {
                receiver.read_exact(&mut byte).await.unwrap();
                arrivals.push(Instant::now() - start);
            }
            arrivals
        });
        for i in 0..5u64 {
            // Sent 30 ms apart, while earlier ones are still in flight.
            tokio::time::sleep_until(start + millis(30 * i)).await;
            sender.write_all(b"x").await.unwrap();
        }
        assert_eq!(reader.await.unwrap(), [50, 80, 110, 140, 170].map(millis));
    }

    /// Echoes every connection; returns its address and its task.
    async fn echo_server() -> (SocketAddr, AbortOnDropHandle<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let (mut read, mut write) = socket.into_split();
                    let _ = tokio::io::copy(&mut read, &mut write).await;
                    let _ = write.shutdown().await;
                });
            }
        });
        (address, AbortOnDropHandle::new(task))
    }

    async fn relay_to(upstream: SocketAddr, config: Config) -> (Relay, TcpStream) {
        let relay = Relay::start(upstream, config).await.unwrap();
        let client = TcpStream::connect(("127.0.0.1", relay.port()))
            .await
            .unwrap();
        (relay, client)
    }

    /// Waits up to 5 s for `done`, which must be true by then.
    async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
        for _ in 0..500 {
            if done() {
                return;
            }
            tokio::time::sleep(millis(10)).await;
        }
        panic!("{what}");
    }

    fn pattern(len: usize) -> Vec<u8> {
        let mut rng = SplitMix64(42);
        (0..len).map(|_| rng.next() as u8).collect()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn bytes_arrive_intact_and_in_order() {
        let (echo, _server) = echo_server().await;
        let mut config = Config::rtt(millis(4));
        config.jitter = millis(3);
        config.chunk = 7 * 1024;
        config.queue = 8;
        let (relay, client) = relay_to(echo, config).await;
        let sent = pattern(6 * 1024 * 1024);
        let (mut read, mut write) = client.into_split();
        let writer = {
            let sent = sent.clone();
            tokio::spawn(async move {
                for piece in sent.chunks(5_000) {
                    write.write_all(piece).await.unwrap();
                }
                write.shutdown().await.unwrap();
            })
        };
        let mut received = Vec::new();
        read.read_to_end(&mut received).await.unwrap();
        writer.await.unwrap();
        assert!(received == sent, "the echo differs from what was sent");
        let stats = relay.snapshot();
        assert_eq!(
            (stats.bytes_up, stats.bytes_down),
            (sent.len() as u64, sent.len() as u64)
        );
        // A small queue still let many chunks wait at once.
        assert!(stats.max_in_flight > 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn each_request_and_answer_counts_as_one_exchange() {
        let (echo, _server) = echo_server().await;
        let (relay, mut client) = relay_to(echo, Config::rtt(millis(10))).await;
        let mut answer = [0u8; 4];
        let mut before = Snapshot::default();
        for round in 0..3 {
            if round == 1 {
                before = relay.snapshot();
            }
            client.write_all(b"ping").await.unwrap();
            client.read_exact(&mut answer).await.unwrap();
        }
        let stats = relay.snapshot();
        assert_eq!((stats.accepted, stats.exchanges), (1, 3));
        // An operation's share is the difference of two snapshots.
        let last_two = stats.since(&before);
        assert_eq!(
            (last_two.exchanges, last_two.bytes_up, last_two.bytes_down),
            (2, 8, 8)
        );
        // Measured where nothing is delayed: the echo's own time, not the RTT.
        assert!(stats.turnaround > Duration::ZERO && stats.turnaround < millis(10 * 3));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn nothing_arrives_before_the_requested_round_trip() {
        let (echo, _server) = echo_server().await;
        let mut config = Config::rtt(millis(40));
        config.handshake = false;
        let (_relay, mut client) = relay_to(echo, config).await;
        let mut byte = [0u8; 1];
        for _ in 0..3 {
            let started = std::time::Instant::now();
            client.write_all(b"x").await.unwrap();
            client.read_exact(&mut byte).await.unwrap();
            // A lower bound only: the delay is a deadline, never early.
            assert!(started.elapsed() >= millis(40), "{:?}", started.elapsed());
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn buffers_stay_bounded_when_the_server_stops_reading() {
        // A server that accepts and never reads.
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let upstream = listener.local_addr().unwrap();
        let _held = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(30)).await;
            drop(socket);
        });
        let mut config = Config::rtt(millis(2));
        config.chunk = 4 * 1024;
        config.queue = 4;
        let bound = config.bound_per_direction();
        let (relay, mut client) = relay_to(upstream, config).await;
        let writer = tokio::spawn(async move {
            let block = vec![7u8; 64 * 1024];
            for _ in 0..1024 {
                // 64 MiB: far more than socket buffers hold.
                client.write_all(&block).await?;
            }
            Ok::<_, io::Error>(())
        });
        eventually("the relay's queue never filled", || {
            relay.snapshot().max_queued_bytes >= bound - 4 * 1024
        })
        .await;
        tokio::time::sleep(millis(200)).await;
        let stats = relay.snapshot();
        assert!(
            stats.max_queued_bytes <= bound,
            "{} > {bound}",
            stats.max_queued_bytes
        );
        assert!(!writer.is_finished(), "the client was never held back");
        writer.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_half_close_passes_through_and_the_answer_still_arrives() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let upstream = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            socket.read_to_end(&mut request).await.unwrap();
            socket.write_all(b"bye").await.unwrap();
            request
        });
        let (_relay, client) = relay_to(upstream, Config::rtt(millis(10))).await;
        let (mut read, mut write) = client.into_split();
        write.write_all(b"hello").await.unwrap();
        write.shutdown().await.unwrap();
        let mut answer = Vec::new();
        read.read_to_end(&mut answer).await.unwrap();
        assert_eq!(answer, b"bye");
        assert_eq!(server.await.unwrap(), b"hello");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn connections_end_with_their_peers_and_with_the_relay() {
        let (echo, _server) = echo_server().await;
        let (relay, mut client) = relay_to(echo, Config::rtt(millis(4))).await;
        client.write_all(b"ping").await.unwrap();
        let mut answer = [0u8; 4];
        client.read_exact(&mut answer).await.unwrap();
        assert_eq!(relay.snapshot().active, 1);
        drop(client);
        eventually("a closed client's connection stayed open", || {
            relay.snapshot().active == 0
        })
        .await;

        // Dropping the relay closes what it still carries and stops listening.
        let mut client = TcpStream::connect(("127.0.0.1", relay.port()))
            .await
            .unwrap();
        let port = relay.port();
        eventually("the second connection was not served", || {
            relay.snapshot().active == 1
        })
        .await;
        drop(relay);
        let mut rest = Vec::new();
        let ended =
            tokio::time::timeout(Duration::from_secs(5), client.read_to_end(&mut rest)).await;
        assert!(
            ended.is_ok(),
            "the client was left open after the relay stopped"
        );
        assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_unreachable_server_closes_the_client() {
        let closed = {
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            listener.local_addr().unwrap()
        };
        let (relay, mut client) = relay_to(closed, Config::rtt(millis(4))).await;
        let mut rest = Vec::new();
        let ended =
            tokio::time::timeout(Duration::from_secs(5), client.read_to_end(&mut rest)).await;
        assert!(ended.is_ok(), "the client was left waiting");
        assert!(rest.is_empty());
        let stats = relay.snapshot();
        assert_eq!((stats.upstream_failures, stats.active), (1, 0));
    }
}
