# PostgreSQL latency baseline

- Commit `e4076affe47d641c9e0e4f096af56f55cd16e24a`; test binary sha256 `8567dd593197bca6…`
- Machine: Mac16,12 · Apple M4 · 16 GiB; macOS 15.5; power: Battery Power; Low Power Mode: on
- PostgreSQL 15.15 (Homebrew) (local fixture, realistic workloads); TLS end to end through the relay
- Added RTTs [0, 20, 50, 100, 200] ms; 2 rounds; seed 42; network jitter 0.0 ms
- Benchmark time 18.6 s; skipped blocks: 0; errors: 0
- Every percentile here comes from fewer than 100 samples and is indicative only.

## Checks

| Check | Result | Detail |
| --- | --- | --- |
| unreachable server through the relay fails fast | pass | Some("Could not reach PostgreSQL. Check the address and your network.") in 1.0 ms; upstream failures 1, open 0 |
| hostname verification holds through the relay | pass | wrong name: Some("Could not connect over verified TLS. Check the address, certificate and hostname."); right name: Ok(318) |

## Relay calibration (added time per known round trip, p50)

| Operation | Round trips | 20 ms | 50 ms | 100 ms | 200 ms |
| --- | --- | --- | --- | --- | --- |
| calibrate.query | 1 | – | – | – | – |
| calibrate.sequential5 | 5 | – | – | – | – |
| calibrate.pipelined5 | 1 | – | – | – | – |
| calibrate.large | 1 | – | – | – | – |

Relay at 0 ms minus direct, p50 (ms): connect 4.66, page.first 0.09, page.next 0.07, page.previous 0.16, page.refresh 0.40, page.reopen 0.14, page.switch 0.74

## Sequential round trips

Measured = slope of latency against added RTT (least squares over every sample). Observed = relay exchanges at 0 ms (server bursts after client bytes; not round trips for pipelined traffic). Theoretical = counted from source.

| Operation | Measured | r² | Observed | Theoretical |
| --- | --- | --- | --- | --- |
| connect | 14.13 | 0.9999 | 13 | 14 |
| page.first | 2.03 | 0.9997 | 2 | 2 |
| page.next | 1.02 | 0.9998 | 1 | 1 |
| page.previous | 1.01 | 0.9997 | 1 | 1 |
| page.refresh | 1.01 | 0.9997 | 1 | 1 |
| page.switch | 2.03 | 0.9998 | 2 | 2 |
| page.reopen | 1.01 | 0.9997 | 1 | 1 |
| connect:catalog | 7.06 | 0.9999 | – | – |
| connect:handshake | 7.07 | 0.9999 | – | – |

## Latency p50 (ms), n per cell in brackets

| Operation | direct | +0 ms | +20 ms | +50 ms | +100 ms | +200 ms |
| --- | --- | --- | --- | --- | --- | --- |
| connect | 18.3 (2) | 22.9 (2) | 323.5 (2) | 751.2 (2) | 1460.8 (2) | 2855.7 (2) |
| page.first | 4.6 (2) | 4.7 (2) | 51.2 (2) | 111.9 (2) | 212.3 (2) | 413.3 (2) |
| page.next | 1.7 (2) | 1.8 (2) | 24.5 (2) | 54.1 (2) | 105.4 (2) | 206.1 (2) |
| page.previous | 1.6 (2) | 1.8 (2) | 24.6 (2) | 55.7 (2) | 105.7 (2) | 205.8 (2) |
| page.refresh | 1.6 (2) | 2.0 (2) | 24.2 (2) | 55.3 (2) | 105.5 (2) | 205.1 (2) |
| page.switch | 3.4 (2) | 4.1 (2) | 47.8 (2) | 109.2 (2) | 210.5 (2) | 410.7 (2) |
| page.reopen | 1.8 (2) | 2.0 (2) | 25.1 (2) | 54.3 (2) | 105.2 (2) | 205.0 (2) |

## Where the time goes (p50 ms)

Database request = total minus client decode. Server turnaround is what the relay saw between the last client bytes and the first answer on the server side: it includes PostgreSQL's execution, protocol and TLS work and loopback, so it is not pure execution time. Network = measured slope × added RTT. Model update and presentation are not measured headless (see Performance lab for the window-based 0 ms numbers).

| Operation | RTT | Total | Database request | Client decode | Server turnaround | Network (est.) |
| --- | --- | --- | --- | --- | --- | --- |
| connect | +0 | 22.9 | – | – | 12.5 | 0.0 |
| connect | +100 | 1460.8 | – | – | 24.0 | 1413.0 |
| page.first | +0 | 4.7 | 4.6 | 0.09 | 2.8 | 0.0 |
| page.first | +100 | 212.3 | 212.2 | 0.13 | 7.0 | 203.0 |
| page.next | +0 | 1.8 | 1.7 | 0.10 | 0.4 | 0.0 |
| page.next | +100 | 105.4 | 105.2 | 0.16 | 1.3 | 101.7 |
| page.previous | +0 | 1.8 | 1.7 | 0.07 | 0.4 | 0.0 |
| page.previous | +100 | 105.7 | 105.5 | 0.14 | 1.4 | 101.4 |
| page.refresh | +0 | 2.0 | 1.9 | 0.10 | 0.5 | 0.0 |
| page.refresh | +100 | 105.5 | 105.4 | 0.10 | 1.4 | 101.1 |
| page.switch | +0 | 4.1 | 4.0 | 0.09 | 2.1 | 0.0 |
| page.switch | +100 | 210.5 | 210.3 | 0.18 | 4.2 | 202.6 |
| page.reopen | +0 | 2.0 | 1.9 | 0.11 | 0.5 | 0.0 |
| page.reopen | +100 | 105.2 | 105.1 | 0.10 | 1.4 | 100.9 |

## Metadata cache

Summed over every read of each operation, direct and relayed. Flights = groups of requests sent together, each waiting one round trip (p50).

| Operation | Reads | Hits | Misses | Invalidations | Evictions | Flights | Entries (max) | Bytes (max) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| page.first | 12 | 0 | 12 | 0 | 0 | 2 | 1 | 1467 |
| page.next | 12 | 12 | 0 | 0 | 0 | 1 | 1 | 1467 |
| page.previous | 12 | 12 | 0 | 0 | 0 | 1 | 1 | 1467 |
| page.refresh | 12 | 12 | 0 | 0 | 0 | 1 | 1 | 1467 |
| page.switch | 12 | 0 | 12 | 0 | 0 | 2 | 2 | 2874 |
| page.reopen | 12 | 12 | 0 | 0 | 0 | 1 | 2 | 2874 |
