# PostgreSQL latency baseline

- Commit `0ad59275a72453e1349c81c262ce84d3d9ee0624` (main, built in a clean worktree; harness run from the branch); test binary sha256 `ba09d5dba04836bd…`
- Machine: Mac16,12 · Apple M4 · 16 GiB; macOS 15.5; power: Battery Power; Low Power Mode: on
- PostgreSQL 15.15 (Homebrew) (local fixture, realistic workloads); TLS end to end through the relay
- Added RTTs [0, 20, 50, 100, 200] ms; 5 rounds; seed 42; network jitter 0.0 ms
- Benchmark time 50.6 s; skipped blocks: 0; errors: 0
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

Relay at 0 ms minus direct, p50 (ms): connect 4.35, page.first 0.24, page.next 0.48, page.previous 0.49, page.refresh 0.34, page.reopen 0.48, page.switch 0.86, value.orders 0.73, value.users -0.00

## Sequential round trips

Measured = slope of latency against added RTT (least squares over every sample). Observed = relay exchanges at 0 ms (server bursts after client bytes; not round trips for pipelined traffic). Theoretical = counted from source.

| Operation | Measured | r² | Observed | Theoretical |
| --- | --- | --- | --- | --- |
| connect | 14.10 | 0.9999 | 13 | 14 |
| page.first | 2.02 | 0.9999 | 2 | 2 |
| page.next | 1.01 | 0.9999 | 1 | 1 |
| page.previous | 1.01 | 0.9999 | 1 | 1 |
| page.refresh | 1.01 | 0.9998 | 1 | 1 |
| page.switch | 2.02 | 0.9999 | 2 | 2 |
| page.reopen | 1.01 | 0.9999 | 1 | 1 |
| value.orders | 1.01 | 0.9999 | 1 | 1 |
| value.users | 1.00 | 0.9999 | 1 | 1 |
| connect:catalog | 7.06 | 0.9999 | – | – |
| connect:handshake | 7.04 | 0.9999 | – | – |

## Latency p50 (ms), n per cell in brackets

| Operation | direct | +0 ms | +20 ms | +50 ms | +100 ms | +200 ms |
| --- | --- | --- | --- | --- | --- | --- |
| connect | 16.6 (5) | 21.0 (5) | 324.4 (5) | 747.7 (5) | 1451.4 (5) | 2850.4 (5) |
| page.first | 5.6 (5) | 5.8 (5) | 49.1 (5) | 110.5 (5) | 210.2 (5) | 411.5 (5) |
| page.next | 1.8 (5) | 2.3 (5) | 23.8 (5) | 53.3 (5) | 103.6 (5) | 204.4 (5) |
| page.previous | 1.7 (5) | 2.2 (5) | 24.2 (5) | 53.8 (5) | 104.7 (5) | 203.9 (5) |
| page.refresh | 1.8 (5) | 2.1 (5) | 23.8 (5) | 53.4 (5) | 103.5 (5) | 204.5 (5) |
| page.switch | 3.3 (5) | 4.1 (5) | 47.4 (5) | 108.5 (5) | 208.5 (5) | 408.1 (5) |
| page.reopen | 1.8 (5) | 2.3 (5) | 24.0 (5) | 53.0 (5) | 104.2 (5) | 203.7 (5) |
| value.orders | 1.3 (5) | 2.1 (5) | 23.4 (5) | 52.9 (5) | 103.9 (5) | 203.6 (5) |
| value.users | 1.5 (5) | 1.5 (5) | 23.4 (5) | 53.7 (5) | 103.4 (5) | 202.8 (5) |

## Where the time goes (p50 ms)

Database request = total minus client decode. Server turnaround is what the relay saw between the last client bytes and the first answer on the server side: it includes PostgreSQL's execution, protocol and TLS work and loopback, so it is not pure execution time. Network = measured slope × added RTT. Model update and presentation are not measured headless (see Performance lab for the window-based 0 ms numbers).

| Operation | RTT | Total | Database request | Client decode | Server turnaround | Network (est.) |
| --- | --- | --- | --- | --- | --- | --- |
| connect | +0 | 21.0 | – | – | 11.3 | 0.0 |
| connect | +100 | 1451.4 | – | – | 15.0 | 1410.0 |
| page.first | +0 | 5.8 | 5.7 | 0.08 | 3.9 | 0.0 |
| page.first | +100 | 210.2 | 210.1 | 0.11 | 5.9 | 201.9 |
| page.next | +0 | 2.3 | 2.2 | 0.09 | 0.5 | 0.0 |
| page.next | +100 | 103.6 | 103.5 | 0.09 | 0.9 | 100.8 |
| page.previous | +0 | 2.2 | 2.1 | 0.08 | 0.5 | 0.0 |
| page.previous | +100 | 104.7 | 104.6 | 0.09 | 0.8 | 100.6 |
| page.refresh | +0 | 2.1 | 2.0 | 0.07 | 0.5 | 0.0 |
| page.refresh | +100 | 103.5 | 103.4 | 0.09 | 0.9 | 100.7 |
| page.switch | +0 | 4.1 | 4.0 | 0.09 | 2.0 | 0.0 |
| page.switch | +100 | 208.5 | 208.4 | 0.11 | 3.7 | 201.5 |
| page.reopen | +0 | 2.3 | 2.2 | 0.08 | 0.6 | 0.0 |
| page.reopen | +100 | 104.2 | 104.1 | 0.10 | 0.9 | 100.6 |
| value.orders | +0 | 2.1 | – | – | 0.2 | 0.0 |
| value.orders | +100 | 103.9 | – | – | 0.4 | 100.6 |
| value.users | +0 | 1.5 | – | – | 0.2 | 0.0 |
| value.users | +100 | 103.4 | – | – | 0.4 | 100.2 |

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
