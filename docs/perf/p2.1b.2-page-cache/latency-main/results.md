# PostgreSQL latency baseline

- Commit `0d931fcb77b2856a240726ad2aecebc9e68900f3`; test binary sha256 `62c496a23dfc72e2…`
- Machine: Mac16,12 · Apple M4 · 16 GiB; macOS 15.5; power: Battery Power; Low Power Mode: on
- PostgreSQL 15.15 (Homebrew) (local fixture, realistic workloads); TLS end to end through the relay
- Added RTTs [0, 20, 50, 100, 200] ms; 2 rounds; seed 42; network jitter 0.0 ms
- Benchmark time 26.7 s; skipped blocks: 0; errors: 0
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

Relay at 0 ms minus direct, p50 (ms): connect 4.01, keyset.first -0.12, keyset.last 0.35, keyset.next 0.45, keyset.open 0.45, keyset.previous 0.30, keyset.refresh -0.08, page.first -0.70, page.next 0.07, page.previous 0.46, page.refresh -0.12, page.reopen 0.88, page.switch 1.35, value.orders 0.59, value.users 0.62

## Sequential round trips

Measured = slope of latency against added RTT (least squares over every sample). Observed = relay exchanges at 0 ms (server bursts after client bytes; not round trips for pipelined traffic). Theoretical = counted from source.

| Operation | Measured | r² | Observed | Theoretical |
| --- | --- | --- | --- | --- |
| connect | 14.09 | 0.9999 | 13 | 14 |
| page.first | 2.01 | 0.9998 | 2 | 2 |
| page.next | 1.01 | 0.9998 | 1 | 1 |
| page.previous | 1.01 | 0.9998 | 1 | 1 |
| page.refresh | 1.01 | 0.9998 | 1 | 1 |
| page.switch | 2.02 | 0.9999 | 2 | 2 |
| page.reopen | 1.01 | 0.9999 | 1 | 1 |
| value.orders | 1.01 | 0.9998 | 1 | 1 |
| value.users | 1.01 | 0.9999 | 1 | 1 |
| keyset.open | 2.02 | 0.9998 | 2 | 2 |
| keyset.next | 1.01 | 0.9998 | 1 | 1 |
| keyset.previous | 1.01 | 0.9998 | 1 | 1 |
| keyset.refresh | 1.01 | 0.9998 | 1 | 1 |
| keyset.last | 1.01 | 0.9999 | 1 | 1 |
| keyset.first | 1.01 | 0.9998 | 1 | 1 |
| connect:catalog | 7.05 | 0.9999 | – | – |
| connect:handshake | 7.04 | 0.9999 | – | – |

## Latency p50 (ms), n per cell in brackets

| Operation | direct | +0 ms | +20 ms | +50 ms | +100 ms | +200 ms |
| --- | --- | --- | --- | --- | --- | --- |
| connect | 17.4 (2) | 21.4 (2) | 324.9 (2) | 747.9 (2) | 1451.7 (2) | 2849.4 (2) |
| page.first | 9.3 (2) | 8.6 (2) | 54.1 (2) | 114.5 (2) | 215.0 (2) | 413.6 (2) |
| page.next | 2.6 (2) | 2.7 (2) | 25.3 (2) | 55.7 (2) | 105.1 (2) | 206.0 (2) |
| page.previous | 2.5 (2) | 3.0 (2) | 24.6 (2) | 56.2 (2) | 105.5 (2) | 205.6 (2) |
| page.refresh | 3.1 (2) | 3.0 (2) | 23.5 (2) | 55.4 (2) | 106.5 (2) | 205.1 (2) |
| page.switch | 4.8 (2) | 6.2 (2) | 48.4 (2) | 111.3 (2) | 210.5 (2) | 411.6 (2) |
| page.reopen | 2.4 (2) | 3.3 (2) | 25.0 (2) | 54.7 (2) | 106.0 (2) | 206.4 (2) |
| value.orders | 2.0 (2) | 2.6 (2) | 24.0 (2) | 54.8 (2) | 104.3 (2) | 205.0 (2) |
| value.users | 2.0 (2) | 2.6 (2) | 23.6 (2) | 55.0 (2) | 104.4 (2) | 204.9 (2) |
| keyset.open | 4.4 (2) | 4.8 (2) | 49.6 (2) | 110.5 (2) | 211.5 (2) | 410.2 (2) |
| keyset.next | 2.4 (2) | 2.9 (2) | 25.5 (2) | 55.5 (2) | 105.8 (2) | 205.8 (2) |
| keyset.previous | 2.3 (2) | 2.6 (2) | 24.9 (2) | 55.0 (2) | 105.4 (2) | 205.8 (2) |
| keyset.refresh | 2.5 (2) | 2.4 (2) | 24.2 (2) | 55.1 (2) | 105.2 (2) | 205.3 (2) |
| keyset.last | 2.5 (2) | 2.8 (2) | 23.8 (2) | 54.7 (2) | 105.3 (2) | 206.0 (2) |
| keyset.first | 2.6 (2) | 2.5 (2) | 24.8 (2) | 55.0 (2) | 105.4 (2) | 205.0 (2) |

## Where the time goes (p50 ms)

Database request = total minus client decode. Server turnaround is what the relay saw between the last client bytes and the first answer on the server side: it includes PostgreSQL's execution, protocol and TLS work and loopback, so it is not pure execution time. Network = measured slope × added RTT. Model update and presentation are not measured headless (see Performance lab for the window-based 0 ms numbers).

| Operation | RTT | Total | Database request | Client decode | Server turnaround | Network (est.) |
| --- | --- | --- | --- | --- | --- | --- |
| connect | +0 | 21.4 | – | – | 11.4 | 0.0 |
| connect | +100 | 1451.7 | – | – | 15.3 | 1409.4 |
| page.first | +0 | 8.6 | 8.5 | 0.10 | 5.7 | 0.0 |
| page.first | +100 | 215.0 | 214.9 | 0.09 | 8.7 | 201.4 |
| page.next | +0 | 2.7 | 2.6 | 0.08 | 0.5 | 0.0 |
| page.next | +100 | 105.1 | 105.0 | 0.09 | 0.9 | 101.1 |
| page.previous | +0 | 3.0 | 2.9 | 0.07 | 0.5 | 0.0 |
| page.previous | +100 | 105.5 | 105.4 | 0.11 | 0.9 | 100.9 |
| page.refresh | +0 | 3.0 | 2.9 | 0.08 | 0.5 | 0.0 |
| page.refresh | +100 | 106.5 | 106.4 | 0.11 | 1.1 | 101.0 |
| page.switch | +0 | 6.2 | 6.1 | 0.09 | 3.0 | 0.0 |
| page.switch | +100 | 210.5 | 210.4 | 0.12 | 4.5 | 202.2 |
| page.reopen | +0 | 3.3 | 3.2 | 0.09 | 0.6 | 0.0 |
| page.reopen | +100 | 106.0 | 105.9 | 0.11 | 1.0 | 101.3 |
| value.orders | +0 | 2.6 | – | – | 0.3 | 0.0 |
| value.orders | +100 | 104.3 | – | – | 0.4 | 100.9 |
| value.users | +0 | 2.6 | – | – | 0.3 | 0.0 |
| value.users | +100 | 104.4 | – | – | 0.5 | 100.9 |
| keyset.open | +0 | 4.8 | 4.8 | 0.04 | 1.8 | 0.0 |
| keyset.open | +100 | 211.5 | 211.4 | 0.07 | 3.5 | 201.8 |
| keyset.next | +0 | 2.9 | 2.8 | 0.05 | 0.3 | 0.0 |
| keyset.next | +100 | 105.8 | 105.7 | 0.06 | 0.4 | 100.9 |
| keyset.previous | +0 | 2.6 | 2.5 | 0.04 | 0.2 | 0.0 |
| keyset.previous | +100 | 105.4 | 105.4 | 0.07 | 0.5 | 101.2 |
| keyset.refresh | +0 | 2.4 | 2.4 | 0.04 | 0.2 | 0.0 |
| keyset.refresh | +100 | 105.2 | 105.1 | 0.05 | 0.4 | 101.1 |
| keyset.last | +0 | 2.8 | 2.8 | 0.05 | 0.3 | 0.0 |
| keyset.last | +100 | 105.3 | 105.2 | 0.06 | 0.6 | 101.4 |
| keyset.first | +0 | 2.5 | 2.4 | 0.04 | 0.2 | 0.0 |
| keyset.first | +100 | 105.4 | 105.3 | 0.05 | 0.5 | 100.8 |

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
