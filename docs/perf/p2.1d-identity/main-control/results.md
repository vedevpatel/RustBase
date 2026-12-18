# PostgreSQL latency baseline

- Commit `62a26fc7834632e774ea3b1ac57abd588f7010b2`; test binary sha256 `8567dd593197bca6…`
- Machine: Mac16,12 · Apple M4 · 16 GiB; macOS 15.5; power: Battery Power; Low Power Mode: on
- PostgreSQL 15.15 (Homebrew) (local fixture, realistic workloads); TLS end to end through the relay
- Added RTTs [0, 20, 50, 100, 200] ms; 5 rounds; seed 42; network jitter 0.0 ms
- Benchmark time 46.1 s; skipped blocks: 0; errors: 0
- Every percentile here comes from fewer than 100 samples and is indicative only.

## Checks

| Check | Result | Detail |
| --- | --- | --- |
| unreachable server through the relay fails fast | pass | Some("Could not reach PostgreSQL. Check the address and your network.") in 1.7 ms; upstream failures 1, open 0 |
| hostname verification holds through the relay | pass | wrong name: Some("Could not connect over verified TLS. Check the address, certificate and hostname."); right name: Ok(318) |

## Relay calibration (added time per known round trip, p50)

| Operation | Round trips | 20 ms | 50 ms | 100 ms | 200 ms |
| --- | --- | --- | --- | --- | --- |
| calibrate.query | 1 | – | – | – | – |
| calibrate.sequential5 | 5 | – | – | – | – |
| calibrate.pipelined5 | 1 | – | – | – | – |
| calibrate.large | 1 | – | – | – | – |

Relay at 0 ms minus direct, p50 (ms): connect 3.95, page.first 0.34, page.next 0.45, page.previous 0.62, page.refresh 0.46, page.reopen 0.06, page.switch 0.46

## Sequential round trips

Measured = slope of latency against added RTT (least squares over every sample). Observed = relay exchanges at 0 ms (server bursts after client bytes; not round trips for pipelined traffic). Theoretical = counted from source.

| Operation | Measured | r² | Observed | Theoretical |
| --- | --- | --- | --- | --- |
| connect | 14.10 | 0.9999 | 13 | 14 |
| page.first | 2.02 | 0.9999 | 2 | 2 |
| page.next | 1.01 | 0.9999 | 1 | 1 |
| page.previous | 1.01 | 0.9999 | 1 | 1 |
| page.refresh | 1.01 | 0.9999 | 1 | 1 |
| page.switch | 2.02 | 0.9998 | 2 | 2 |
| page.reopen | 1.01 | 0.9999 | 1 | 1 |
| connect:catalog | 7.06 | 0.9999 | – | – |
| connect:handshake | 7.04 | 0.9999 | – | – |

## Latency p50 (ms), n per cell in brackets

| Operation | direct | +0 ms | +20 ms | +50 ms | +100 ms | +200 ms |
| --- | --- | --- | --- | --- | --- | --- |
| connect | 16.7 (5) | 20.7 (5) | 324.2 (5) | 747.4 (5) | 1450.5 (5) | 2851.9 (5) |
| page.first | 4.1 (5) | 4.5 (5) | 48.5 (5) | 109.4 (5) | 208.7 (5) | 409.9 (5) |
| page.next | 1.5 (5) | 2.0 (5) | 23.3 (5) | 53.8 (5) | 104.0 (5) | 204.6 (5) |
| page.previous | 1.5 (5) | 2.1 (5) | 23.5 (5) | 53.0 (5) | 104.2 (5) | 204.2 (5) |
| page.refresh | 1.5 (5) | 1.9 (5) | 23.4 (5) | 53.7 (5) | 103.3 (5) | 203.4 (5) |
| page.switch | 2.7 (5) | 3.2 (5) | 47.0 (5) | 108.0 (5) | 208.6 (5) | 408.0 (5) |
| page.reopen | 1.6 (5) | 1.7 (5) | 23.0 (5) | 53.6 (5) | 103.4 (5) | 204.1 (5) |

## Where the time goes (p50 ms)

Database request = total minus client decode. Server turnaround is what the relay saw between the last client bytes and the first answer on the server side: it includes PostgreSQL's execution, protocol and TLS work and loopback, so it is not pure execution time. Network = measured slope × added RTT. Model update and presentation are not measured headless (see Performance lab for the window-based 0 ms numbers).

| Operation | RTT | Total | Database request | Client decode | Server turnaround | Network (est.) |
| --- | --- | --- | --- | --- | --- | --- |
| connect | +0 | 20.7 | – | – | 11.3 | 0.0 |
| connect | +100 | 1450.5 | – | – | 14.9 | 1410.2 |
| page.first | +0 | 4.5 | 4.4 | 0.08 | 2.6 | 0.0 |
| page.first | +100 | 208.7 | 208.7 | 0.09 | 4.9 | 201.7 |
| page.next | +0 | 2.0 | 1.9 | 0.08 | 0.5 | 0.0 |
| page.next | +100 | 104.0 | 103.9 | 0.09 | 0.8 | 100.9 |
| page.previous | +0 | 2.1 | 2.0 | 0.07 | 0.5 | 0.0 |
| page.previous | +100 | 104.2 | 104.1 | 0.08 | 0.9 | 100.8 |
| page.refresh | +0 | 1.9 | 1.8 | 0.07 | 0.4 | 0.0 |
| page.refresh | +100 | 103.3 | 103.3 | 0.09 | 0.9 | 100.7 |
| page.switch | +0 | 3.2 | 3.1 | 0.07 | 1.6 | 0.0 |
| page.switch | +100 | 208.6 | 208.6 | 0.08 | 2.9 | 201.8 |
| page.reopen | +0 | 1.7 | 1.6 | 0.07 | 0.4 | 0.0 |
| page.reopen | +100 | 103.4 | 103.3 | 0.08 | 0.7 | 100.9 |

## Metadata cache

Summed over every read of each operation, direct and relayed. Flights = groups of requests sent together, each waiting one round trip (p50).

| Operation | Reads | Hits | Misses | Invalidations | Evictions | Flights | Entries (max) | Bytes (max) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| page.first | 30 | 0 | 30 | 0 | 0 | 2 | 1 | 1467 |
| page.next | 30 | 30 | 0 | 0 | 0 | 1 | 1 | 1467 |
| page.previous | 30 | 30 | 0 | 0 | 0 | 1 | 1 | 1467 |
| page.refresh | 30 | 30 | 0 | 0 | 0 | 1 | 1 | 1467 |
| page.switch | 30 | 0 | 30 | 0 | 0 | 2 | 2 | 2874 |
| page.reopen | 30 | 30 | 0 | 0 | 0 | 1 | 2 | 2874 |
