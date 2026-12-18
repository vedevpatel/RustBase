# PostgreSQL latency baseline

- Commit `86b47e539392da41e3a0f84b556317bee2df1a94` (working tree identical to it in code; records added after); test binary sha256 `62c496a23dfc72e2…`
- Machine: Mac16,12 · Apple M4 · 16 GiB; macOS 15.5; power: Battery Power; Low Power Mode: on
- PostgreSQL 15.15 (Homebrew) (local fixture, realistic workloads); TLS end to end through the relay
- Added RTTs [0, 20, 50, 100, 200] ms; 2 rounds; seed 42; network jitter 0.0 ms
- Benchmark time 26.3 s; skipped blocks: 0; errors: 0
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

Relay at 0 ms minus direct, p50 (ms): connect 4.00, keyset.first -0.16, keyset.last 0.16, keyset.next 0.05, keyset.open 0.37, keyset.previous 0.03, keyset.refresh -0.03, page.first -0.15, page.next 0.16, page.previous 0.16, page.refresh 0.53, page.reopen 0.22, page.switch -0.37, value.orders 0.30, value.users 0.33

## Sequential round trips

Measured = slope of latency against added RTT (least squares over every sample). Observed = relay exchanges at 0 ms (server bursts after client bytes; not round trips for pipelined traffic). Theoretical = counted from source.

| Operation | Measured | r² | Observed | Theoretical |
| --- | --- | --- | --- | --- |
| connect | 14.05 | 1.0000 | 13 | 14 |
| page.first | 2.02 | 1.0000 | 2 | 2 |
| page.next | 1.01 | 0.9999 | 1 | 1 |
| page.previous | 1.01 | 0.9999 | 1 | 1 |
| page.refresh | 1.01 | 0.9999 | 1 | 1 |
| page.switch | 2.02 | 0.9999 | 2 | 2 |
| page.reopen | 1.01 | 0.9999 | 1 | 1 |
| value.orders | 1.01 | 1.0000 | 1 | 1 |
| value.users | 1.01 | 0.9999 | 1 | 1 |
| keyset.open | 2.02 | 0.9999 | 2 | 2 |
| keyset.next | 1.01 | 0.9999 | 1 | 1 |
| keyset.previous | 1.01 | 1.0000 | 1 | 1 |
| keyset.refresh | 1.01 | 0.9999 | 1 | 1 |
| keyset.last | 1.01 | 0.9999 | 1 | 1 |
| keyset.first | 1.01 | 0.9999 | 1 | 1 |
| connect:catalog | 7.03 | 1.0000 | – | – |
| connect:handshake | 7.02 | 1.0000 | – | – |

## Latency p50 (ms), n per cell in brackets

| Operation | direct | +0 ms | +20 ms | +50 ms | +100 ms | +200 ms |
| --- | --- | --- | --- | --- | --- | --- |
| connect | 17.3 (2) | 21.3 (2) | 306.8 (2) | 732.4 (2) | 1433.4 (2) | 2834.1 (2) |
| page.first | 8.8 (2) | 8.7 (2) | 50.0 (2) | 111.4 (2) | 212.8 (2) | 413.6 (2) |
| page.next | 2.6 (2) | 2.8 (2) | 24.0 (2) | 54.2 (2) | 105.1 (2) | 205.1 (2) |
| page.previous | 2.5 (2) | 2.7 (2) | 23.7 (2) | 53.8 (2) | 105.2 (2) | 205.2 (2) |
| page.refresh | 2.4 (2) | 2.9 (2) | 23.7 (2) | 54.2 (2) | 104.9 (2) | 204.9 (2) |
| page.switch | 5.6 (2) | 5.3 (2) | 46.6 (2) | 108.6 (2) | 210.1 (2) | 409.6 (2) |
| page.reopen | 2.8 (2) | 3.0 (2) | 23.3 (2) | 54.9 (2) | 105.0 (2) | 205.5 (2) |
| value.orders | 2.2 (2) | 2.6 (2) | 23.0 (2) | 53.7 (2) | 104.3 (2) | 204.6 (2) |
| value.users | 2.2 (2) | 2.5 (2) | 23.0 (2) | 54.2 (2) | 104.0 (2) | 204.7 (2) |
| keyset.open | 4.2 (2) | 4.5 (2) | 47.1 (2) | 108.4 (2) | 209.4 (2) | 410.0 (2) |
| keyset.next | 2.4 (2) | 2.5 (2) | 23.4 (2) | 54.2 (2) | 104.6 (2) | 204.7 (2) |
| keyset.previous | 2.4 (2) | 2.4 (2) | 23.4 (2) | 54.2 (2) | 104.0 (2) | 204.9 (2) |
| keyset.refresh | 2.5 (2) | 2.5 (2) | 23.2 (2) | 54.4 (2) | 104.8 (2) | 205.0 (2) |
| keyset.last | 2.2 (2) | 2.3 (2) | 23.4 (2) | 54.1 (2) | 104.5 (2) | 204.9 (2) |
| keyset.first | 2.7 (2) | 2.5 (2) | 23.1 (2) | 54.3 (2) | 104.7 (2) | 204.5 (2) |

## Where the time goes (p50 ms)

Database request = total minus client decode. Server turnaround is what the relay saw between the last client bytes and the first answer on the server side: it includes PostgreSQL's execution, protocol and TLS work and loopback, so it is not pure execution time. Network = measured slope × added RTT. Model update and presentation are not measured headless (see Performance lab for the window-based 0 ms numbers).

| Operation | RTT | Total | Database request | Client decode | Server turnaround | Network (est.) |
| --- | --- | --- | --- | --- | --- | --- |
| connect | +0 | 21.3 | – | – | 11.7 | 0.0 |
| connect | +100 | 1433.4 | – | – | 15.2 | 1405.3 |
| page.first | +0 | 8.7 | 8.6 | 0.11 | 5.7 | 0.0 |
| page.first | +100 | 212.8 | 212.6 | 0.14 | 8.0 | 202.3 |
| page.next | +0 | 2.8 | 2.7 | 0.08 | 0.5 | 0.0 |
| page.next | +100 | 105.1 | 105.0 | 0.10 | 1.0 | 101.0 |
| page.previous | +0 | 2.7 | 2.6 | 0.08 | 0.5 | 0.0 |
| page.previous | +100 | 105.2 | 105.0 | 0.11 | 1.1 | 101.2 |
| page.refresh | +0 | 2.9 | 2.8 | 0.07 | 0.4 | 0.0 |
| page.refresh | +100 | 104.9 | 104.8 | 0.10 | 1.0 | 100.9 |
| page.switch | +0 | 5.3 | 5.2 | 0.09 | 2.6 | 0.0 |
| page.switch | +100 | 210.1 | 210.0 | 0.13 | 4.9 | 202.1 |
| page.reopen | +0 | 3.0 | 2.9 | 0.08 | 0.5 | 0.0 |
| page.reopen | +100 | 105.0 | 104.9 | 0.10 | 1.1 | 101.2 |
| value.orders | +0 | 2.6 | – | – | 0.3 | 0.0 |
| value.orders | +100 | 104.3 | – | – | 0.4 | 101.0 |
| value.users | +0 | 2.5 | – | – | 0.3 | 0.0 |
| value.users | +100 | 104.0 | – | – | 0.5 | 101.0 |
| keyset.open | +0 | 4.5 | 4.5 | 0.05 | 1.8 | 0.0 |
| keyset.open | +100 | 209.4 | 209.4 | 0.07 | 3.4 | 202.3 |
| keyset.next | +0 | 2.5 | 2.4 | 0.05 | 0.2 | 0.0 |
| keyset.next | +100 | 104.6 | 104.5 | 0.06 | 0.4 | 101.0 |
| keyset.previous | +0 | 2.4 | 2.3 | 0.05 | 0.2 | 0.0 |
| keyset.previous | +100 | 104.0 | 103.9 | 0.06 | 0.4 | 101.0 |
| keyset.refresh | +0 | 2.5 | 2.4 | 0.04 | 0.2 | 0.0 |
| keyset.refresh | +100 | 104.8 | 104.7 | 0.05 | 0.4 | 101.1 |
| keyset.last | +0 | 2.3 | 2.3 | 0.05 | 0.2 | 0.0 |
| keyset.last | +100 | 104.5 | 104.5 | 0.05 | 0.5 | 101.1 |
| keyset.first | +0 | 2.5 | 2.5 | 0.05 | 0.2 | 0.0 |
| keyset.first | +100 | 104.7 | 104.6 | 0.05 | 0.4 | 100.9 |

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
