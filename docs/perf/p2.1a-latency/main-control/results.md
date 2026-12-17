# PostgreSQL latency baseline

- Commit `c7233f766e8ea7ae85bf3ffd769bbc367f08f3d0`; test binary sha256 `e010ed3f4e2dac0b…`
- Machine: Mac16,12 · Apple M4 · 16 GiB; macOS 15.5; power: Battery Power; Low Power Mode: on
- PostgreSQL 15.15 (Homebrew) (local fixture, realistic workloads); TLS end to end through the relay
- Added RTTs [0, 20, 50, 100, 200] ms; 3 rounds; seed 42; network jitter 0.0 ms
- Benchmark time 59.7 s; skipped blocks: 0; errors: 0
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

Relay at 0 ms minus direct, p50 (ms): connect 5.22, page.first 0.64, page.next 1.55, page.previous 1.61, page.refresh 2.10, page.reopen 1.41, page.switch 1.45

## Sequential round trips

Measured = slope of latency against added RTT (least squares over every sample). Observed = relay exchanges at 0 ms (server bursts after client bytes; not round trips for pipelined traffic). Theoretical = counted from source.

| Operation | Measured | r² | Observed | Theoretical |
| --- | --- | --- | --- | --- |
| connect | 14.07 | 1.0000 | 13 | 14 |
| page.first | 6.03 | 0.9999 | 6 | 6 |
| page.next | 6.03 | 1.0000 | 6 | 6 |
| page.previous | 6.02 | 1.0000 | 6 | 6 |
| page.refresh | 6.02 | 1.0000 | 6 | 6 |
| page.switch | 6.04 | 1.0000 | 6 | 6 |
| page.reopen | 6.03 | 1.0000 | 6 | 6 |
| connect:catalog | 7.03 | 1.0000 | – | – |
| connect:handshake | 7.03 | 0.9999 | – | – |

## Latency p50 (ms), n per cell in brackets

| Operation | direct | +0 ms | +20 ms | +50 ms | +100 ms | +200 ms |
| --- | --- | --- | --- | --- | --- | --- |
| connect | 22.1 (3) | 27.3 (3) | 308.2 (3) | 735.5 (3) | 1438.5 (3) | 2838.8 (3) |
| page.first | 6.0 (3) | 6.7 (3) | 132.7 (3) | 316.7 (3) | 613.9 (3) | 1214.6 (3) |
| page.next | 2.9 (3) | 4.5 (3) | 130.9 (3) | 314.0 (3) | 611.7 (3) | 1213.0 (3) |
| page.previous | 2.9 (3) | 4.5 (3) | 130.6 (3) | 310.3 (3) | 611.0 (3) | 1210.7 (3) |
| page.refresh | 2.4 (3) | 4.5 (3) | 129.9 (3) | 311.7 (3) | 611.0 (3) | 1211.6 (3) |
| page.switch | 3.1 (3) | 4.5 (3) | 130.4 (3) | 313.1 (3) | 612.2 (3) | 1214.4 (3) |
| page.reopen | 2.3 (3) | 3.7 (3) | 128.9 (3) | 313.1 (3) | 611.9 (3) | 1211.6 (3) |

## Where the time goes (p50 ms)

Database request = total minus client decode. Server turnaround is what the relay saw between the last client bytes and the first answer on the server side: it includes PostgreSQL's execution, protocol and TLS work and loopback, so it is not pure execution time. Network = measured slope × added RTT. Model update and presentation are not measured headless (see Performance lab for the window-based 0 ms numbers).

| Operation | RTT | Total | Database request | Client decode | Server turnaround | Network (est.) |
| --- | --- | --- | --- | --- | --- | --- |
| connect | +0 | 27.3 | – | – | 15.3 | 0.0 |
| connect | +100 | 1438.5 | – | – | 18.1 | 1406.6 |
| page.first | +0 | 6.7 | 6.6 | 0.09 | 4.5 | 0.0 |
| page.first | +100 | 613.9 | 613.8 | 0.08 | 8.7 | 603.0 |
| page.next | +0 | 4.5 | 4.4 | 0.08 | 2.4 | 0.0 |
| page.next | +100 | 611.7 | 611.6 | 0.10 | 4.9 | 602.6 |
| page.previous | +0 | 4.5 | 4.4 | 0.10 | 2.3 | 0.0 |
| page.previous | +100 | 611.0 | 610.9 | 0.09 | 5.4 | 601.8 |
| page.refresh | +0 | 4.5 | 4.4 | 0.09 | 2.3 | 0.0 |
| page.refresh | +100 | 611.0 | 611.0 | 0.08 | 5.3 | 602.4 |
| page.switch | +0 | 4.5 | 4.4 | 0.09 | 2.5 | 0.0 |
| page.switch | +100 | 612.2 | 612.2 | 0.11 | 5.7 | 603.9 |
| page.reopen | +0 | 3.7 | 3.7 | 0.07 | 1.9 | 0.0 |
| page.reopen | +100 | 611.9 | 611.8 | 0.09 | 5.4 | 602.5 |
