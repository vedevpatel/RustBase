# PostgreSQL latency baseline

- Commit `182bb7faf8ff55e453259ce3b9bca1cd522bd9ca`; test binary sha256 `ba09d5dba04836bd…`
- Machine: Mac16,12 · Apple M4 · 16 GiB; macOS 15.5; power: Battery Power; Low Power Mode: on
- PostgreSQL 15.15 (Homebrew) (local fixture, realistic workloads); TLS end to end through the relay
- Added RTTs [0, 20, 50, 100, 200] ms; 2 rounds; seed 42; network jitter 0.0 ms
- Benchmark time 20.0 s; skipped blocks: 0; errors: 0
- Every percentile here comes from fewer than 100 samples and is indicative only.

## Checks

| Check | Result | Detail |
| --- | --- | --- |
| unreachable server through the relay fails fast | pass | Some("Could not reach PostgreSQL. Check the address and your network.") in 1.5 ms; upstream failures 1, open 0 |
| hostname verification holds through the relay | pass | wrong name: Some("Could not connect over verified TLS. Check the address, certificate and hostname."); right name: Ok(318) |

## Relay calibration (added time per known round trip, p50)

| Operation | Round trips | 20 ms | 50 ms | 100 ms | 200 ms |
| --- | --- | --- | --- | --- | --- |
| calibrate.query | 1 | – | – | – | – |
| calibrate.sequential5 | 5 | – | – | – | – |
| calibrate.pipelined5 | 1 | – | – | – | – |
| calibrate.large | 1 | – | – | – | – |

Relay at 0 ms minus direct, p50 (ms): connect 3.26, page.first -0.90, page.next 0.58, page.previous 0.31, page.refresh 0.06, page.reopen 0.76, page.switch 0.32, value.orders -3.15, value.users -1.10

## Sequential round trips

Measured = slope of latency against added RTT (least squares over every sample). Observed = relay exchanges at 0 ms (server bursts after client bytes; not round trips for pipelined traffic). Theoretical = counted from source.

| Operation | Measured | r² | Observed | Theoretical |
| --- | --- | --- | --- | --- |
| connect | 14.04 | 1.0000 | 13 | 14 |
| page.first | 2.01 | 0.9999 | 2 | 2 |
| page.next | 1.00 | 1.0000 | 1 | 1 |
| page.previous | 1.00 | 1.0000 | 1 | 1 |
| page.refresh | 1.01 | 0.9976 | 1 | 1 |
| page.switch | 2.01 | 1.0000 | 2 | 2 |
| page.reopen | 1.00 | 1.0000 | 1 | 1 |
| value.orders | 1.01 | 1.0000 | 1 | 1 |
| value.users | 1.01 | 1.0000 | 1 | 1 |
| connect:catalog | 7.02 | 1.0000 | – | – |
| connect:handshake | 7.02 | 0.9999 | – | – |

## Latency p50 (ms), n per cell in brackets

| Operation | direct | +0 ms | +20 ms | +50 ms | +100 ms | +200 ms |
| --- | --- | --- | --- | --- | --- | --- |
| connect | 16.3 (2) | 19.6 (2) | 306.9 (2) | 731.1 (2) | 1437.0 (2) | 2829.7 (2) |
| page.first | 6.2 (2) | 5.3 (2) | 47.4 (2) | 109.0 (2) | 208.6 (2) | 408.7 (2) |
| page.next | 1.7 (2) | 2.3 (2) | 22.5 (2) | 53.4 (2) | 103.1 (2) | 203.0 (2) |
| page.previous | 1.8 (2) | 2.1 (2) | 22.5 (2) | 52.9 (2) | 103.3 (2) | 202.7 (2) |
| page.refresh | 1.8 (2) | 1.9 (2) | 22.5 (2) | 53.2 (2) | 109.1 (2) | 203.0 (2) |
| page.switch | 3.4 (2) | 3.8 (2) | 45.4 (2) | 105.5 (2) | 206.1 (2) | 406.5 (2) |
| page.reopen | 1.7 (2) | 2.5 (2) | 22.9 (2) | 52.8 (2) | 103.2 (2) | 203.3 (2) |
| value.orders | 5.1 (2) | 2.0 (2) | 22.4 (2) | 52.3 (2) | 102.7 (2) | 203.3 (2) |
| value.users | 2.8 (2) | 1.7 (2) | 22.1 (2) | 53.0 (2) | 102.6 (2) | 203.2 (2) |

## Where the time goes (p50 ms)

Database request = total minus client decode. Server turnaround is what the relay saw between the last client bytes and the first answer on the server side: it includes PostgreSQL's execution, protocol and TLS work and loopback, so it is not pure execution time. Network = measured slope × added RTT. Model update and presentation are not measured headless (see Performance lab for the window-based 0 ms numbers).

| Operation | RTT | Total | Database request | Client decode | Server turnaround | Network (est.) |
| --- | --- | --- | --- | --- | --- | --- |
| connect | +0 | 19.6 | – | – | 10.2 | 0.0 |
| connect | +100 | 1437.0 | – | – | 14.4 | 1404.2 |
| page.first | +0 | 5.3 | 5.2 | 0.09 | 3.4 | 0.0 |
| page.first | +100 | 208.6 | 208.5 | 0.10 | 5.6 | 201.2 |
| page.next | +0 | 2.3 | 2.2 | 0.08 | 0.6 | 0.0 |
| page.next | +100 | 103.1 | 103.0 | 0.10 | 0.9 | 100.3 |
| page.previous | +0 | 2.1 | 2.1 | 0.08 | 0.6 | 0.0 |
| page.previous | +100 | 103.3 | 103.2 | 0.10 | 0.9 | 100.3 |
| page.refresh | +0 | 1.9 | 1.8 | 0.08 | 0.5 | 0.0 |
| page.refresh | +100 | 109.1 | 109.1 | 0.09 | 1.8 | 101.0 |
| page.switch | +0 | 3.8 | 3.7 | 0.09 | 1.9 | 0.0 |
| page.switch | +100 | 206.1 | 206.0 | 0.09 | 2.9 | 201.1 |
| page.reopen | +0 | 2.5 | 2.4 | 0.08 | 0.7 | 0.0 |
| page.reopen | +100 | 103.2 | 103.1 | 0.10 | 0.9 | 100.4 |
| value.orders | +0 | 2.0 | – | – | 0.3 | 0.0 |
| value.orders | +100 | 102.7 | – | – | 0.4 | 100.6 |
| value.users | +0 | 1.7 | – | – | 0.2 | 0.0 |
| value.users | +100 | 102.6 | – | – | 0.4 | 100.6 |

## Metadata cache

Summed over every read of each operation, direct and relayed. Flights = groups of requests sent together, each waiting one round trip (p50).

| Operation | Reads | Hits | Misses | Invalidations | Evictions | Flights | Entries (max) | Bytes (max) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| page.first | 12 | 0 | 12 | 0 | 0 | 2 | 1 | 1841 |
| page.next | 12 | 12 | 0 | 0 | 0 | 1 | 1 | 1841 |
| page.previous | 12 | 12 | 0 | 0 | 0 | 1 | 1 | 1841 |
| page.refresh | 12 | 12 | 0 | 0 | 0 | 1 | 1 | 1841 |
| page.switch | 12 | 0 | 12 | 0 | 0 | 2 | 2 | 3622 |
| page.reopen | 12 | 12 | 0 | 0 | 0 | 1 | 2 | 3622 |
