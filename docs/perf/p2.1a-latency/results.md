# PostgreSQL latency baseline

- Commit `014520a7cc69970d4c3992798fc7d3b818329ff7`; test binary sha256 `6c942aa0549675b1…`
- Machine: Mac16,12 · Apple M4 · 16 GiB; macOS 15.5; power: Battery Power; Low Power Mode: on
- PostgreSQL 15.15 (Homebrew) (local fixture, realistic workloads); TLS end to end through the relay
- Added RTTs [0, 20, 50, 100, 200] ms; 5 rounds; seed 42; network jitter 0.0 ms
- Benchmark time 78.0 s; skipped blocks: 0; errors: 0
- Every percentile here comes from fewer than 100 samples and is indicative only.

## Checks

| Check | Result | Detail |
| --- | --- | --- |
| unreachable server through the relay fails fast | pass | Some("Could not reach PostgreSQL. Check the address and your network.") in 1.2 ms; upstream failures 1, open 0 |
| hostname verification holds through the relay | pass | wrong name: Some("Could not connect over verified TLS. Check the address, certificate and hostname."); right name: Ok(318) |

## Relay calibration (added time per known round trip, p50)

| Operation | Round trips | 20 ms | 50 ms | 100 ms | 200 ms |
| --- | --- | --- | --- | --- | --- |
| calibrate.query | 1 | 20.7 | 51.0 | 100.9 | 201.3 |
| calibrate.sequential5 | 5 | 20.6 | 50.9 | 100.9 | 200.9 |
| calibrate.pipelined5 | 1 | 20.4 | 50.4 | 100.5 | 200.5 |
| calibrate.large | 1 | 16.9 | 48.3 | 98.2 | 198.7 |

Relay at 0 ms minus direct, p50 (ms): calibrate.connect 2.87, calibrate.large 7.80, calibrate.pipelined5 0.34, calibrate.query 0.22, calibrate.sequential5 0.89, connect 0.63, page.first -0.07, page.next 0.24, page.previous 0.00, page.refresh 0.03, page.reopen -0.02, page.switch -0.12

## Sequential round trips

Measured = slope of latency against added RTT (least squares over every sample). Observed = relay exchanges at 0 ms (server bursts after client bytes; not round trips for pipelined traffic). Theoretical = counted from source.

| Operation | Measured | r² | Observed | Theoretical |
| --- | --- | --- | --- | --- |
| calibrate.connect | 7.02 | 0.9999 | 6 | 7 |
| calibrate.query | 1.00 | 1.0000 | 1 | 1 |
| calibrate.sequential5 | 5.02 | 1.0000 | 5 | 5 |
| calibrate.pipelined5 | 1.00 | 1.0000 | 1 | 1 |
| calibrate.large | 1.00 | 0.9978 | 1 | 1 |
| connect | 14.09 | 0.9999 | 13 | 14 |
| page.first | 2.02 | 0.9997 | 2 | 2 |
| page.next | 1.01 | 0.9996 | 1 | 1 |
| page.previous | 1.01 | 0.9996 | 1 | 1 |
| page.refresh | 1.01 | 0.9998 | 1 | 1 |
| page.switch | 2.01 | 0.9998 | 2 | 2 |
| page.reopen | 1.01 | 0.9998 | 1 | 1 |
| connect:catalog | 7.04 | 0.9999 | – | – |
| connect:handshake | 7.05 | 0.9998 | – | – |

## Latency p50 (ms), n per cell in brackets

| Operation | direct | +0 ms | +20 ms | +50 ms | +100 ms | +200 ms |
| --- | --- | --- | --- | --- | --- | --- |
| calibrate.connect | 11.7 (5) | 14.6 (5) | 156.0 (5) | 374.5 (5) | 719.3 (5) | 1419.4 (5) |
| calibrate.query | 0.9 (5) | 1.1 (5) | 21.8 (5) | 52.1 (5) | 102.0 (5) | 202.4 (5) |
| calibrate.sequential5 | 1.7 (5) | 2.5 (5) | 105.3 (5) | 256.8 (5) | 506.9 (5) | 1007.1 (5) |
| calibrate.pipelined5 | 0.8 (5) | 1.1 (5) | 21.5 (5) | 51.5 (5) | 101.7 (5) | 201.6 (5) |
| calibrate.large | 32.7 (5) | 40.5 (5) | 57.4 (5) | 88.8 (5) | 138.6 (5) | 239.2 (5) |
| connect | 15.3 (5) | 15.9 (5) | 307.6 (5) | 738.1 (5) | 1436.5 (5) | 2839.3 (5) |
| page.first | 4.5 (5) | 4.4 (5) | 48.2 (5) | 110.8 (5) | 210.2 (5) | 411.0 (5) |
| page.next | 1.5 (5) | 1.7 (5) | 24.4 (5) | 54.0 (5) | 104.2 (5) | 203.9 (5) |
| page.previous | 1.7 (5) | 1.7 (5) | 24.4 (5) | 53.6 (5) | 103.5 (5) | 204.1 (5) |
| page.refresh | 1.8 (5) | 1.8 (5) | 22.9 (5) | 54.2 (5) | 103.6 (5) | 203.9 (5) |
| page.switch | 3.2 (5) | 3.1 (5) | 46.7 (5) | 107.2 (5) | 207.5 (5) | 406.9 (5) |
| page.reopen | 1.8 (5) | 1.7 (5) | 23.2 (5) | 53.6 (5) | 103.7 (5) | 203.8 (5) |

## Where the time goes (p50 ms)

Database request = total minus client decode. Server turnaround is what the relay saw between the last client bytes and the first answer on the server side: it includes PostgreSQL's execution, protocol and TLS work and loopback, so it is not pure execution time. Network = measured slope × added RTT. Model update and presentation are not measured headless (see Performance lab for the window-based 0 ms numbers).

| Operation | RTT | Total | Database request | Client decode | Server turnaround | Network (est.) |
| --- | --- | --- | --- | --- | --- | --- |
| calibrate.connect | +0 | 14.6 | – | – | 8.0 | 0.0 |
| calibrate.connect | +100 | 719.3 | – | – | 7.6 | 701.8 |
| calibrate.query | +0 | 1.1 | – | – | 0.7 | 0.0 |
| calibrate.query | +100 | 102.0 | – | – | 0.8 | 100.4 |
| calibrate.sequential5 | +0 | 2.5 | – | – | 1.2 | 0.0 |
| calibrate.sequential5 | +100 | 506.9 | – | – | 2.1 | 501.6 |
| calibrate.pipelined5 | +0 | 1.1 | – | – | 0.3 | 0.0 |
| calibrate.pipelined5 | +100 | 101.7 | – | – | 0.4 | 100.1 |
| calibrate.large | +0 | 40.5 | – | – | 14.6 | 0.0 |
| calibrate.large | +100 | 138.6 | – | – | 12.6 | 99.8 |
| connect | +0 | 15.9 | – | – | 8.7 | 0.0 |
| connect | +100 | 1436.5 | – | – | 18.2 | 1408.9 |
| page.first | +0 | 4.4 | 4.3 | 0.07 | 2.3 | 0.0 |
| page.first | +100 | 210.2 | 210.1 | 0.08 | 5.2 | 202.4 |
| page.next | +0 | 1.7 | 1.6 | 0.07 | 0.2 | 0.0 |
| page.next | +100 | 104.2 | 104.1 | 0.08 | 0.4 | 100.6 |
| page.previous | +0 | 1.7 | 1.6 | 0.07 | 0.2 | 0.0 |
| page.previous | +100 | 103.5 | 103.5 | 0.08 | 0.4 | 100.6 |
| page.refresh | +0 | 1.8 | 1.7 | 0.07 | 0.1 | 0.0 |
| page.refresh | +100 | 103.6 | 103.5 | 0.08 | 0.4 | 100.9 |
| page.switch | +0 | 3.1 | 3.0 | 0.07 | 1.1 | 0.0 |
| page.switch | +100 | 207.5 | 207.4 | 0.08 | 2.3 | 201.4 |
| page.reopen | +0 | 1.7 | 1.7 | 0.07 | 0.2 | 0.0 |
| page.reopen | +100 | 103.7 | 103.6 | 0.07 | 0.3 | 100.8 |

## Metadata cache

Summed over every read of each operation, direct and relayed. Flights = groups of requests sent together, each waiting one round trip (p50).

| Operation | Reads | Hits | Misses | Invalidations | Evictions | Flights | Entries (max) | Bytes (max) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| page.first | 30 | 0 | 30 | 0 | 0 | 2 | 1 | 1470 |
| page.next | 30 | 30 | 0 | 0 | 0 | 1 | 1 | 1470 |
| page.previous | 30 | 30 | 0 | 0 | 0 | 1 | 1 | 1470 |
| page.refresh | 30 | 30 | 0 | 0 | 0 | 1 | 1 | 1470 |
| page.switch | 30 | 0 | 30 | 0 | 0 | 2 | 2 | 2880 |
| page.reopen | 30 | 30 | 0 | 0 | 0 | 1 | 2 | 2880 |
