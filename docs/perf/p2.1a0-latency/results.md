# PostgreSQL latency baseline

- Commit `58c243f80d05e93b9b5f2cf0c89b02572e411ebf`; test binary sha256 `e010ed3f4e2dac0b…`
- Machine: Mac16,12 · Apple M4 · 16 GiB; macOS 15.5; power: Battery Power; Low Power Mode: on
- PostgreSQL 15.15 (Homebrew) (local fixture, realistic workloads); TLS end to end through the relay
- Added RTTs [0, 20, 50, 100, 200] ms; 5 rounds; seed 42; network jitter 0.0 ms
- Benchmark time 131.7 s; skipped blocks: 0; errors: 0
- Every percentile here comes from fewer than 100 samples and is indicative only.

## Checks

| Check | Result | Detail |
| --- | --- | --- |
| unreachable server through the relay fails fast | pass | Some("Could not reach PostgreSQL. Check the address and your network.") in 1.5 ms; upstream failures 1, open 0 |
| hostname verification holds through the relay | pass | wrong name: Some("Could not connect over verified TLS. Check the address, certificate and hostname."); right name: Ok(318) |

## Relay calibration (added time per known round trip, p50)

| Operation | Round trips | 20 ms | 50 ms | 100 ms | 200 ms |
| --- | --- | --- | --- | --- | --- |
| calibrate.query | 1 | 20.4 | 51.2 | 101.2 | 201.2 |
| calibrate.sequential5 | 5 | 20.6 | 51.2 | 101.3 | 201.4 |
| calibrate.pipelined5 | 1 | 20.4 | 51.4 | 101.1 | 200.9 |
| calibrate.large | 1 | 19.8 | 51.6 | 104.5 | 203.6 |

Relay at 0 ms minus direct, p50 (ms): calibrate.connect 7.78, calibrate.large 1.05, calibrate.pipelined5 0.22, calibrate.query 0.52, calibrate.sequential5 0.91, connect 0.73, page.first 1.20, page.next 1.24, page.previous 1.30, page.refresh 0.85, page.reopen 0.76, page.switch 1.34

## Sequential round trips

Measured = slope of latency against added RTT (least squares over every sample). Observed = relay exchanges at 0 ms (server bursts after client bytes; not round trips for pipelined traffic). Theoretical = counted from source.

| Operation | Measured | r² | Observed | Theoretical |
| --- | --- | --- | --- | --- |
| calibrate.connect | 7.05 | 1.0000 | 6 | 7 |
| calibrate.query | 1.01 | 1.0000 | 1 | 1 |
| calibrate.sequential5 | 5.03 | 1.0000 | 5 | 5 |
| calibrate.pipelined5 | 1.00 | 0.9999 | 1 | 1 |
| calibrate.large | 1.01 | 0.9983 | 1 | 1 |
| connect | 14.09 | 0.9999 | 13 | 14 |
| page.first | 6.05 | 0.9999 | 6 | 6 |
| page.next | 6.04 | 1.0000 | 6 | 6 |
| page.previous | 6.04 | 1.0000 | 6 | 6 |
| page.refresh | 6.04 | 0.9999 | 6 | 6 |
| page.switch | 6.04 | 1.0000 | 6 | 6 |
| page.reopen | 6.03 | 0.9999 | 6 | 6 |
| connect:catalog | 7.04 | 0.9999 | – | – |
| connect:handshake | 7.05 | 0.9999 | – | – |

## Latency p50 (ms), n per cell in brackets

| Operation | direct | +0 ms | +20 ms | +50 ms | +100 ms | +200 ms |
| --- | --- | --- | --- | --- | --- | --- |
| calibrate.connect | 9.6 (5) | 17.4 (5) | 157.3 (5) | 373.4 (5) | 726.1 (5) | 1427.0 (5) |
| calibrate.query | 0.6 (5) | 1.2 (5) | 21.5 (5) | 52.3 (5) | 102.4 (5) | 202.4 (5) |
| calibrate.sequential5 | 1.4 (5) | 2.3 (5) | 105.1 (5) | 258.2 (5) | 508.6 (5) | 1009.1 (5) |
| calibrate.pipelined5 | 0.8 (5) | 1.0 (5) | 21.4 (5) | 52.4 (5) | 102.1 (5) | 202.0 (5) |
| calibrate.large | 36.0 (5) | 37.1 (5) | 56.8 (5) | 88.7 (5) | 141.6 (5) | 240.7 (5) |
| connect | 15.8 (5) | 16.5 (5) | 307.6 (5) | 744.0 (5) | 1448.5 (5) | 2838.5 (5) |
| page.first | 4.3 (5) | 5.5 (5) | 132.3 (5) | 318.3 (5) | 618.0 (5) | 1219.3 (5) |
| page.next | 2.7 (5) | 3.9 (5) | 128.6 (5) | 312.9 (5) | 613.2 (5) | 1213.7 (5) |
| page.previous | 2.7 (5) | 4.0 (5) | 127.8 (5) | 313.5 (5) | 613.7 (5) | 1213.4 (5) |
| page.refresh | 2.7 (5) | 3.5 (5) | 128.5 (5) | 311.2 (5) | 614.6 (5) | 1213.1 (5) |
| page.switch | 3.1 (5) | 4.5 (5) | 129.5 (5) | 313.3 (5) | 614.2 (5) | 1214.7 (5) |
| page.reopen | 2.6 (5) | 3.4 (5) | 132.3 (5) | 312.7 (5) | 614.1 (5) | 1213.6 (5) |

## Where the time goes (p50 ms)

Database request = total minus client decode. Server turnaround is what the relay saw between the last client bytes and the first answer on the server side: it includes PostgreSQL's execution, protocol and TLS work and loopback, so it is not pure execution time. Network = measured slope × added RTT. Model update and presentation are not measured headless (see Performance lab for the window-based 0 ms numbers).

| Operation | RTT | Total | Database request | Client decode | Server turnaround | Network (est.) |
| --- | --- | --- | --- | --- | --- | --- |
| calibrate.connect | +0 | 17.4 | – | – | 8.8 | 0.0 |
| calibrate.connect | +100 | 726.1 | – | – | 11.1 | 705.2 |
| calibrate.query | +0 | 1.2 | – | – | 0.7 | 0.0 |
| calibrate.query | +100 | 102.4 | – | – | 1.2 | 100.6 |
| calibrate.sequential5 | +0 | 2.3 | – | – | 1.0 | 0.0 |
| calibrate.sequential5 | +100 | 508.6 | – | – | 2.8 | 502.5 |
| calibrate.pipelined5 | +0 | 1.0 | – | – | 0.2 | 0.0 |
| calibrate.pipelined5 | +100 | 102.1 | – | – | 0.6 | 100.4 |
| calibrate.large | +0 | 37.1 | – | – | 12.6 | 0.0 |
| calibrate.large | +100 | 141.6 | – | – | 16.0 | 101.5 |
| connect | +0 | 16.5 | – | – | 8.7 | 0.0 |
| connect | +100 | 1448.5 | – | – | 21.6 | 1409.4 |
| page.first | +0 | 5.5 | 5.4 | 0.07 | 3.6 | 0.0 |
| page.first | +100 | 618.0 | 617.8 | 0.12 | 11.0 | 605.2 |
| page.next | +0 | 3.9 | 3.8 | 0.10 | 2.1 | 0.0 |
| page.next | +100 | 613.2 | 613.1 | 0.18 | 6.8 | 604.3 |
| page.previous | +0 | 4.0 | 3.9 | 0.07 | 2.1 | 0.0 |
| page.previous | +100 | 613.7 | 613.5 | 0.18 | 6.7 | 603.6 |
| page.refresh | +0 | 3.5 | 3.4 | 0.07 | 1.9 | 0.0 |
| page.refresh | +100 | 614.6 | 614.4 | 0.19 | 6.5 | 603.8 |
| page.switch | +0 | 4.5 | 4.4 | 0.07 | 2.4 | 0.0 |
| page.switch | +100 | 614.2 | 614.0 | 0.19 | 7.7 | 604.2 |
| page.reopen | +0 | 3.4 | 3.3 | 0.07 | 1.7 | 0.0 |
| page.reopen | +100 | 614.1 | 613.9 | 0.19 | 7.0 | 603.4 |
