# PostgreSQL latency baseline

- Commit `89206eb1f11977fd2d12a29c122f52859cb10b4b`; test binary sha256 `ad16a090d85cde27…`
- Machine: Mac16,12 · Apple M4 · 16 GiB; macOS 15.5; power: Battery Power; Low Power Mode: on
- PostgreSQL 15.15 (Homebrew) (local fixture, realistic workloads); TLS end to end through the relay
- Added RTTs [0, 20, 50, 100, 200] ms; 2 rounds; seed 42; network jitter 0.0 ms
- Benchmark time 26.6 s; skipped blocks: 0; errors: 0
- Every percentile here comes from fewer than 100 samples and is indicative only.

## Checks

| Check | Result | Detail |
| --- | --- | --- |
| unreachable server through the relay fails fast | pass | Some("Could not reach PostgreSQL. Check the address and your network.") in 1.8 ms; upstream failures 1, open 0 |
| hostname verification holds through the relay | pass | wrong name: Some("Could not connect over verified TLS. Check the address, certificate and hostname."); right name: Ok(318) |

## Relay calibration (added time per known round trip, p50)

| Operation | Round trips | 20 ms | 50 ms | 100 ms | 200 ms |
| --- | --- | --- | --- | --- | --- |
| calibrate.query | 1 | – | – | – | – |
| calibrate.sequential5 | 5 | – | – | – | – |
| calibrate.pipelined5 | 1 | – | – | – | – |
| calibrate.large | 1 | – | – | – | – |

Relay at 0 ms minus direct, p50 (ms): connect 3.94, keyset.first 0.05, keyset.last 0.31, keyset.next 0.55, keyset.open 0.32, keyset.previous -0.07, keyset.refresh 0.20, page.first 0.01, page.next 0.48, page.previous 0.31, page.refresh 0.37, page.reopen 0.23, page.switch 0.36, value.orders 0.19, value.users 0.27

## Sequential round trips

Measured = slope of latency against added RTT (least squares over every sample). Observed = relay exchanges at 0 ms (server bursts after client bytes; not round trips for pipelined traffic). Theoretical = counted from source.

| Operation | Measured | r² | Observed | Theoretical |
| --- | --- | --- | --- | --- |
| connect | 14.11 | 0.9999 | 13 | 14 |
| page.first | 2.03 | 0.9999 | 2 | 2 |
| page.next | 1.01 | 0.9999 | 1 | 1 |
| page.previous | 1.01 | 0.9999 | 1 | 1 |
| page.refresh | 1.01 | 0.9999 | 1 | 1 |
| page.switch | 2.03 | 0.9998 | 2 | 2 |
| page.reopen | 1.01 | 0.9999 | 1 | 1 |
| value.orders | 1.01 | 0.9999 | 1 | 1 |
| value.users | 1.01 | 0.9998 | 1 | 1 |
| keyset.open | 2.02 | 0.9997 | 2 | 2 |
| keyset.next | 1.01 | 0.9999 | 1 | 1 |
| keyset.previous | 1.02 | 0.9999 | 1 | 1 |
| keyset.refresh | 1.01 | 0.9999 | 1 | 1 |
| keyset.last | 1.01 | 0.9998 | 1 | 1 |
| keyset.first | 1.01 | 0.9999 | 1 | 1 |
| connect:catalog | 7.06 | 0.9999 | – | – |
| connect:handshake | 7.04 | 0.9999 | – | – |

## Latency p50 (ms), n per cell in brackets

| Operation | direct | +0 ms | +20 ms | +50 ms | +100 ms | +200 ms |
| --- | --- | --- | --- | --- | --- | --- |
| connect | 17.7 (2) | 21.7 (2) | 325.2 (2) | 750.8 (2) | 1449.4 (2) | 2853.3 (2) |
| page.first | 8.6 (2) | 8.6 (2) | 52.5 (2) | 112.9 (2) | 214.7 (2) | 415.4 (2) |
| page.next | 2.7 (2) | 3.2 (2) | 24.6 (2) | 54.9 (2) | 105.5 (2) | 204.7 (2) |
| page.previous | 2.7 (2) | 3.0 (2) | 24.6 (2) | 55.1 (2) | 106.0 (2) | 205.6 (2) |
| page.refresh | 2.5 (2) | 2.9 (2) | 24.7 (2) | 55.5 (2) | 105.8 (2) | 205.8 (2) |
| page.switch | 4.7 (2) | 5.1 (2) | 50.0 (2) | 111.1 (2) | 211.6 (2) | 413.6 (2) |
| page.reopen | 3.0 (2) | 3.2 (2) | 24.9 (2) | 54.7 (2) | 106.0 (2) | 206.0 (2) |
| value.orders | 2.5 (2) | 2.7 (2) | 24.5 (2) | 54.8 (2) | 105.0 (2) | 204.9 (2) |
| value.users | 2.5 (2) | 2.7 (2) | 24.1 (2) | 55.1 (2) | 106.3 (2) | 205.2 (2) |
| keyset.open | 4.5 (2) | 4.8 (2) | 49.0 (2) | 110.6 (2) | 211.6 (2) | 409.8 (2) |
| keyset.next | 2.2 (2) | 2.8 (2) | 24.8 (2) | 54.9 (2) | 105.7 (2) | 205.8 (2) |
| keyset.previous | 2.4 (2) | 2.3 (2) | 23.5 (2) | 54.3 (2) | 106.0 (2) | 206.2 (2) |
| keyset.refresh | 2.5 (2) | 2.7 (2) | 24.5 (2) | 55.0 (2) | 105.4 (2) | 205.2 (2) |
| keyset.last | 2.2 (2) | 2.5 (2) | 24.5 (2) | 55.6 (2) | 106.0 (2) | 205.5 (2) |
| keyset.first | 2.2 (2) | 2.3 (2) | 24.2 (2) | 54.9 (2) | 104.8 (2) | 205.1 (2) |

## Where the time goes (p50 ms)

Database request = total minus client decode. Server turnaround is what the relay saw between the last client bytes and the first answer on the server side: it includes PostgreSQL's execution, protocol and TLS work and loopback, so it is not pure execution time. Network = measured slope × added RTT. Model update and presentation are not measured headless (see Performance lab for the window-based 0 ms numbers).

| Operation | RTT | Total | Database request | Client decode | Server turnaround | Network (est.) |
| --- | --- | --- | --- | --- | --- | --- |
| connect | +0 | 21.7 | – | – | 11.7 | 0.0 |
| connect | +100 | 1449.4 | – | – | 16.3 | 1410.7 |
| page.first | +0 | 8.6 | 8.5 | 0.09 | 5.7 | 0.0 |
| page.first | +100 | 214.7 | 214.6 | 0.09 | 8.6 | 202.7 |
| page.next | +0 | 3.2 | 3.1 | 0.12 | 0.6 | 0.0 |
| page.next | +100 | 105.5 | 105.3 | 0.13 | 1.0 | 100.5 |
| page.previous | +0 | 3.0 | 2.9 | 0.12 | 0.6 | 0.0 |
| page.previous | +100 | 106.0 | 105.8 | 0.11 | 1.3 | 101.0 |
| page.refresh | +0 | 2.9 | 2.8 | 0.09 | 0.5 | 0.0 |
| page.refresh | +100 | 105.8 | 105.7 | 0.10 | 1.0 | 101.1 |
| page.switch | +0 | 5.1 | 5.0 | 0.10 | 2.6 | 0.0 |
| page.switch | +100 | 211.6 | 211.5 | 0.10 | 4.5 | 203.3 |
| page.reopen | +0 | 3.2 | 3.1 | 0.09 | 0.6 | 0.0 |
| page.reopen | +100 | 106.0 | 105.8 | 0.13 | 1.0 | 101.2 |
| value.orders | +0 | 2.7 | – | – | 0.2 | 0.0 |
| value.orders | +100 | 105.0 | – | – | 0.4 | 100.7 |
| value.users | +0 | 2.7 | – | – | 0.2 | 0.0 |
| value.users | +100 | 106.3 | – | – | 0.4 | 101.1 |
| keyset.open | +0 | 4.8 | 4.8 | 0.05 | 1.9 | 0.0 |
| keyset.open | +100 | 211.6 | 211.5 | 0.06 | 3.2 | 201.7 |
| keyset.next | +0 | 2.8 | 2.7 | 0.05 | 0.3 | 0.0 |
| keyset.next | +100 | 105.7 | 105.6 | 0.08 | 0.4 | 101.1 |
| keyset.previous | +0 | 2.3 | 2.3 | 0.04 | 0.2 | 0.0 |
| keyset.previous | +100 | 106.0 | 105.9 | 0.06 | 0.4 | 101.9 |
| keyset.refresh | +0 | 2.7 | 2.6 | 0.04 | 0.3 | 0.0 |
| keyset.refresh | +100 | 105.4 | 105.3 | 0.07 | 0.4 | 101.0 |
| keyset.last | +0 | 2.5 | 2.4 | 0.05 | 0.2 | 0.0 |
| keyset.last | +100 | 106.0 | 105.9 | 0.07 | 0.5 | 101.1 |
| keyset.first | +0 | 2.3 | 2.3 | 0.04 | 0.2 | 0.0 |
| keyset.first | +100 | 104.8 | 104.8 | 0.06 | 0.5 | 101.0 |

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
