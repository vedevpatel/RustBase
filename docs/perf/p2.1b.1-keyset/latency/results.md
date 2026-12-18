# PostgreSQL latency baseline

- Commit `fc4030ad061b8342a62e4809bc1663e72a40e3f5` (dirty); test binary sha256 `22186babed24d742…`
- Machine: Mac16,12 · Apple M4 · 16 GiB; macOS 15.5; power: Battery Power; Low Power Mode: on
- PostgreSQL 15.15 (Homebrew) (local fixture, realistic workloads); TLS end to end through the relay
- Added RTTs [0, 20, 50, 100, 200] ms; 5 rounds; seed 42; network jitter 0.0 ms
- Benchmark time 65.4 s; skipped blocks: 0; errors: 0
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

Relay at 0 ms minus direct, p50 (ms): connect 4.06, keyset.first -0.20, keyset.last -0.06, keyset.next 0.42, keyset.open 0.32, keyset.previous -0.11, keyset.refresh 0.34, page.first 0.28, page.next 0.24, page.previous 0.36, page.refresh 0.60, page.reopen 0.72, page.switch 0.82, value.orders 0.15, value.users 0.49

## Sequential round trips

Measured = slope of latency against added RTT (least squares over every sample). Observed = relay exchanges at 0 ms (server bursts after client bytes; not round trips for pipelined traffic). Theoretical = counted from source.

| Operation | Measured | r² | Observed | Theoretical |
| --- | --- | --- | --- | --- |
| connect | 14.05 | 1.0000 | 13 | 14 |
| page.first | 2.02 | 0.9999 | 2 | 2 |
| page.next | 1.01 | 0.9999 | 1 | 1 |
| page.previous | 1.01 | 0.9999 | 1 | 1 |
| page.refresh | 1.01 | 1.0000 | 1 | 1 |
| page.switch | 2.02 | 0.9999 | 2 | 2 |
| page.reopen | 1.01 | 0.9999 | 1 | 1 |
| value.orders | 1.01 | 0.9999 | 1 | 1 |
| value.users | 1.01 | 0.9999 | 1 | 1 |
| keyset.open | 2.02 | 1.0000 | 2 | 2 |
| keyset.next | 1.01 | 0.9999 | 1 | 1 |
| keyset.previous | 1.01 | 0.9999 | 1 | 1 |
| keyset.refresh | 1.01 | 0.9999 | 1 | 1 |
| keyset.last | 1.01 | 0.9999 | 1 | 1 |
| keyset.first | 1.01 | 0.9999 | 1 | 1 |
| connect:catalog | 7.03 | 1.0000 | – | – |
| connect:handshake | 7.03 | 1.0000 | – | – |

## Latency p50 (ms), n per cell in brackets

| Operation | direct | +0 ms | +20 ms | +50 ms | +100 ms | +200 ms |
| --- | --- | --- | --- | --- | --- | --- |
| connect | 17.0 (5) | 21.0 (5) | 306.0 (5) | 730.7 (5) | 1433.5 (5) | 2833.7 (5) |
| page.first | 8.0 (5) | 8.3 (5) | 50.4 (5) | 111.8 (5) | 211.6 (5) | 412.8 (5) |
| page.next | 2.5 (5) | 2.8 (5) | 23.9 (5) | 54.6 (5) | 104.7 (5) | 204.8 (5) |
| page.previous | 2.5 (5) | 2.8 (5) | 23.4 (5) | 54.3 (5) | 104.7 (5) | 204.8 (5) |
| page.refresh | 2.6 (5) | 3.2 (5) | 23.5 (5) | 54.3 (5) | 104.6 (5) | 205.0 (5) |
| page.switch | 4.6 (5) | 5.4 (5) | 47.0 (5) | 108.8 (5) | 208.8 (5) | 409.7 (5) |
| page.reopen | 2.4 (5) | 3.1 (5) | 23.4 (5) | 54.2 (5) | 104.7 (5) | 204.5 (5) |
| value.orders | 2.2 (5) | 2.4 (5) | 23.0 (5) | 54.0 (5) | 104.0 (5) | 204.0 (5) |
| value.users | 2.0 (5) | 2.5 (5) | 23.2 (5) | 53.9 (5) | 103.8 (5) | 203.9 (5) |
| keyset.open | 4.5 (5) | 4.8 (5) | 46.1 (5) | 108.1 (5) | 208.1 (5) | 409.0 (5) |
| keyset.next | 2.2 (5) | 2.6 (5) | 23.8 (5) | 54.2 (5) | 104.3 (5) | 204.5 (5) |
| keyset.previous | 2.6 (5) | 2.5 (5) | 23.1 (5) | 54.3 (5) | 104.4 (5) | 204.8 (5) |
| keyset.refresh | 2.2 (5) | 2.6 (5) | 23.3 (5) | 53.9 (5) | 104.1 (5) | 205.3 (5) |
| keyset.last | 2.5 (5) | 2.4 (5) | 23.0 (5) | 53.8 (5) | 104.0 (5) | 204.5 (5) |
| keyset.first | 2.6 (5) | 2.4 (5) | 23.0 (5) | 53.7 (5) | 104.7 (5) | 205.1 (5) |

## Where the time goes (p50 ms)

Database request = total minus client decode. Server turnaround is what the relay saw between the last client bytes and the first answer on the server side: it includes PostgreSQL's execution, protocol and TLS work and loopback, so it is not pure execution time. Network = measured slope × added RTT. Model update and presentation are not measured headless (see Performance lab for the window-based 0 ms numbers).

| Operation | RTT | Total | Database request | Client decode | Server turnaround | Network (est.) |
| --- | --- | --- | --- | --- | --- | --- |
| connect | +0 | 21.0 | – | – | 11.2 | 0.0 |
| connect | +100 | 1433.5 | – | – | 16.0 | 1405.3 |
| page.first | +0 | 8.3 | 8.2 | 0.10 | 5.7 | 0.0 |
| page.first | +100 | 211.6 | 211.5 | 0.10 | 8.1 | 202.0 |
| page.next | +0 | 2.8 | 2.7 | 0.09 | 0.5 | 0.0 |
| page.next | +100 | 104.7 | 104.6 | 0.11 | 1.0 | 100.8 |
| page.previous | +0 | 2.8 | 2.7 | 0.09 | 0.5 | 0.0 |
| page.previous | +100 | 104.7 | 104.5 | 0.11 | 1.0 | 100.9 |
| page.refresh | +0 | 3.2 | 3.1 | 0.08 | 0.6 | 0.0 |
| page.refresh | +100 | 104.6 | 104.5 | 0.09 | 0.9 | 100.9 |
| page.switch | +0 | 5.4 | 5.3 | 0.09 | 2.5 | 0.0 |
| page.switch | +100 | 208.8 | 208.7 | 0.10 | 4.5 | 202.0 |
| page.reopen | +0 | 3.1 | 3.0 | 0.08 | 0.7 | 0.0 |
| page.reopen | +100 | 104.7 | 104.6 | 0.09 | 1.0 | 100.8 |
| value.orders | +0 | 2.4 | – | – | 0.2 | 0.0 |
| value.orders | +100 | 104.0 | – | – | 0.5 | 100.7 |
| value.users | +0 | 2.5 | – | – | 0.2 | 0.0 |
| value.users | +100 | 103.8 | – | – | 0.4 | 100.7 |
| keyset.open | +0 | 4.8 | 4.7 | 0.04 | 1.8 | 0.0 |
| keyset.open | +100 | 208.1 | 208.0 | 0.05 | 3.1 | 201.9 |
| keyset.next | +0 | 2.6 | 2.6 | 0.05 | 0.3 | 0.0 |
| keyset.next | +100 | 104.3 | 104.3 | 0.07 | 0.5 | 100.8 |
| keyset.previous | +0 | 2.5 | 2.5 | 0.05 | 0.2 | 0.0 |
| keyset.previous | +100 | 104.4 | 104.4 | 0.06 | 0.5 | 100.9 |
| keyset.refresh | +0 | 2.6 | 2.5 | 0.04 | 0.2 | 0.0 |
| keyset.refresh | +100 | 104.1 | 104.0 | 0.06 | 0.5 | 101.2 |
| keyset.last | +0 | 2.4 | 2.4 | 0.04 | 0.2 | 0.0 |
| keyset.last | +100 | 104.0 | 103.9 | 0.05 | 0.4 | 100.9 |
| keyset.first | +0 | 2.4 | 2.4 | 0.04 | 0.2 | 0.0 |
| keyset.first | +100 | 104.7 | 104.6 | 0.06 | 0.5 | 101.0 |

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
