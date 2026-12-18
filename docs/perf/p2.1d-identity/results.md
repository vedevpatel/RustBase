# PostgreSQL latency baseline

- Commit `d96180e9fc390de41674ec93a08e05c2de8711c6`; test binary sha256 `7ee6fb3c4fb78d82…`
- Machine: Mac16,12 · Apple M4 · 16 GiB; macOS 15.5; power: Battery Power; Low Power Mode: on
- PostgreSQL 15.15 (Homebrew) (local fixture, realistic workloads); TLS end to end through the relay
- Added RTTs [0, 20, 50, 100, 200] ms; 5 rounds; seed 42; network jitter 0.0 ms
- Benchmark time 50.5 s; skipped blocks: 0; errors: 0
- Every percentile here comes from fewer than 100 samples and is indicative only.

## Checks

| Check | Result | Detail |
| --- | --- | --- |
| unreachable server through the relay fails fast | pass | Some("Could not reach PostgreSQL. Check the address and your network.") in 1.3 ms; upstream failures 1, open 0 |
| hostname verification holds through the relay | pass | wrong name: Some("Could not connect over verified TLS. Check the address, certificate and hostname."); right name: Ok(318) |

## Relay calibration (added time per known round trip, p50)

| Operation | Round trips | 20 ms | 50 ms | 100 ms | 200 ms |
| --- | --- | --- | --- | --- | --- |
| calibrate.query | 1 | – | – | – | – |
| calibrate.sequential5 | 5 | – | – | – | – |
| calibrate.pipelined5 | 1 | – | – | – | – |
| calibrate.large | 1 | – | – | – | – |

Relay at 0 ms minus direct, p50 (ms): connect 3.50, page.first 0.59, page.next 0.24, page.previous 0.24, page.refresh 0.50, page.reopen 0.21, page.switch 0.31, value.orders 0.29, value.users 0.31

## Sequential round trips

Measured = slope of latency against added RTT (least squares over every sample). Observed = relay exchanges at 0 ms (server bursts after client bytes; not round trips for pipelined traffic). Theoretical = counted from source.

| Operation | Measured | r² | Observed | Theoretical |
| --- | --- | --- | --- | --- |
| connect | 14.10 | 0.9999 | 13 | 14 |
| page.first | 2.01 | 0.9999 | 2 | 2 |
| page.next | 1.01 | 0.9999 | 1 | 1 |
| page.previous | 1.01 | 0.9999 | 1 | 1 |
| page.refresh | 1.01 | 0.9999 | 1 | 1 |
| page.switch | 2.01 | 0.9999 | 2 | 2 |
| page.reopen | 1.01 | 0.9999 | 1 | 1 |
| value.orders | 1.01 | 0.9999 | 1 | 1 |
| value.users | 1.01 | 0.9999 | 1 | 1 |
| connect:catalog | 7.05 | 0.9999 | – | – |
| connect:handshake | 7.05 | 0.9999 | – | – |

## Latency p50 (ms), n per cell in brackets

| Operation | direct | +0 ms | +20 ms | +50 ms | +100 ms | +200 ms |
| --- | --- | --- | --- | --- | --- | --- |
| connect | 17.4 (5) | 20.9 (5) | 326.2 (5) | 747.6 (5) | 1450.2 (5) | 2850.0 (5) |
| page.first | 4.9 (5) | 5.5 (5) | 48.7 (5) | 110.3 (5) | 209.5 (5) | 409.5 (5) |
| page.next | 1.7 (5) | 2.0 (5) | 23.7 (5) | 53.8 (5) | 104.2 (5) | 203.4 (5) |
| page.previous | 1.7 (5) | 2.0 (5) | 23.4 (5) | 53.9 (5) | 103.9 (5) | 204.3 (5) |
| page.refresh | 1.7 (5) | 2.2 (5) | 23.3 (5) | 53.7 (5) | 104.1 (5) | 203.8 (5) |
| page.switch | 3.2 (5) | 3.5 (5) | 47.0 (5) | 108.8 (5) | 208.0 (5) | 407.6 (5) |
| page.reopen | 1.6 (5) | 1.8 (5) | 23.8 (5) | 54.0 (5) | 103.9 (5) | 204.4 (5) |
| value.orders | 1.3 (5) | 1.6 (5) | 22.9 (5) | 53.3 (5) | 103.6 (5) | 203.7 (5) |
| value.users | 1.3 (5) | 1.6 (5) | 23.1 (5) | 53.4 (5) | 103.4 (5) | 203.7 (5) |

## Where the time goes (p50 ms)

Database request = total minus client decode. Server turnaround is what the relay saw between the last client bytes and the first answer on the server side: it includes PostgreSQL's execution, protocol and TLS work and loopback, so it is not pure execution time. Network = measured slope × added RTT. Model update and presentation are not measured headless (see Performance lab for the window-based 0 ms numbers).

| Operation | RTT | Total | Database request | Client decode | Server turnaround | Network (est.) |
| --- | --- | --- | --- | --- | --- | --- |
| connect | +0 | 20.9 | – | – | 11.3 | 0.0 |
| connect | +100 | 1450.2 | – | – | 14.4 | 1409.9 |
| page.first | +0 | 5.5 | 5.4 | 0.08 | 3.5 | 0.0 |
| page.first | +100 | 209.5 | 209.4 | 0.09 | 5.2 | 201.2 |
| page.next | +0 | 2.0 | 1.9 | 0.08 | 0.6 | 0.0 |
| page.next | +100 | 104.2 | 104.1 | 0.10 | 0.9 | 100.7 |
| page.previous | +0 | 2.0 | 1.9 | 0.08 | 0.5 | 0.0 |
| page.previous | +100 | 103.9 | 103.7 | 0.10 | 0.9 | 100.7 |
| page.refresh | +0 | 2.2 | 2.1 | 0.09 | 0.6 | 0.0 |
| page.refresh | +100 | 104.1 | 103.9 | 0.11 | 1.0 | 100.7 |
| page.switch | +0 | 3.5 | 3.4 | 0.09 | 1.8 | 0.0 |
| page.switch | +100 | 208.0 | 207.9 | 0.10 | 3.1 | 201.5 |
| page.reopen | +0 | 1.8 | 1.7 | 0.09 | 0.5 | 0.0 |
| page.reopen | +100 | 103.9 | 103.7 | 0.10 | 0.9 | 100.8 |
| value.orders | +0 | 1.6 | – | – | 0.2 | 0.0 |
| value.orders | +100 | 103.6 | – | – | 0.4 | 100.9 |
| value.users | +0 | 1.6 | – | – | 0.3 | 0.0 |
| value.users | +100 | 103.4 | – | – | 0.5 | 100.8 |

## Metadata cache

Summed over every read of each operation, direct and relayed. Flights = groups of requests sent together, each waiting one round trip (p50).

| Operation | Reads | Hits | Misses | Invalidations | Evictions | Flights | Entries (max) | Bytes (max) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| page.first | 30 | 0 | 30 | 0 | 0 | 2 | 1 | 1841 |
| page.next | 30 | 30 | 0 | 0 | 0 | 1 | 1 | 1841 |
| page.previous | 30 | 30 | 0 | 0 | 0 | 1 | 1 | 1841 |
| page.refresh | 30 | 30 | 0 | 0 | 0 | 1 | 1 | 1841 |
| page.switch | 30 | 0 | 30 | 0 | 0 | 2 | 2 | 3622 |
| page.reopen | 30 | 30 | 0 | 0 | 0 | 1 | 2 | 3622 |
