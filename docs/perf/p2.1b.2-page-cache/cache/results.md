| Workload | RTT | Mode | n | p50 ms | p95 ms | cache / joined / server | DB reads | prefetch sent / used / unused | KiB down | waits (max ms) |
| --- | ---: | --- | ---: | ---: | ---: | --- | ---: | --- | ---: | --- |
| cold_open | 0 | off | 3 | 4.4 | 7.5 | 0 / 0 / 3 | 3 | 0 / 0 / 0 | 22 | 3 (0.0) |
| cold_open | 0 | on | 3 | 4.7 | 7.1 | 0 / 0 / 3 | 3 | 0 / 0 / 0 | 17 | 3 (0.0) |
| cold_open | 20 | off | 3 | 47.8 | 53.6 | 0 / 0 / 3 | 3 | 0 / 0 / 0 | 17 | 3 (0.0) |
| cold_open | 20 | on | 3 | 48.6 | 51.2 | 0 / 0 / 3 | 3 | 0 / 0 / 0 | 17 | 3 (0.0) |
| cold_open | 50 | off | 3 | 111.1 | 112.8 | 0 / 0 / 3 | 3 | 0 / 0 / 0 | 17 | 3 (0.0) |
| cold_open | 50 | on | 3 | 111.7 | 111.8 | 0 / 0 / 3 | 3 | 0 / 0 / 0 | 17 | 3 (0.0) |
| cold_open | 100 | off | 3 | 210.1 | 210.6 | 0 / 0 / 3 | 3 | 0 / 0 / 0 | 17 | 3 (0.0) |
| cold_open | 100 | on | 3 | 211.2 | 211.8 | 0 / 0 / 3 | 3 | 0 / 0 / 0 | 17 | 3 (0.0) |
| cold_open | 200 | off | 3 | 411.1 | 415.3 | 0 / 0 / 3 | 3 | 0 / 0 / 0 | 17 | 3 (0.0) |
| cold_open | 200 | on | 3 | 412.0 | 414.1 | 0 / 0 / 3 | 3 | 0 / 0 / 0 | 17 | 3 (0.0) |
| idle | 50 | off | 3 | 55.6 | 56.2 | 0 / 0 / 3 | 4 | 0 / 0 / 0 | 34 | 4 (0.0) |
| idle | 50 | on | 3 | 15.3 | 24.2 | 0 / 3 / 0 | 5 | 4 / 3 / 0 | 43 | 1 (0.0) |
| idle | 200 | off | 3 | 205.6 | 206.0 | 0 / 0 / 3 | 4 | 0 / 0 / 0 | 34 | 4 (0.0) |
| idle | 200 | on | 3 | 176.9 | 177.3 | 0 / 3 / 0 | 5 | 4 / 3 / 0 | 43 | 1 (0.0) |
| long_session | 0 | off | 200 | 8.7 | 9.6 | 0 / 0 / 200 | 201 | 0 / 0 / 0 | 93496 | 201 (0.0) |
| long_session | 0 | on | 200 | 8.7 | 9.2 | 40 / 47 / 113 | 161 | 47 / 47 / 0 | 74889 | 114 (0.0) |
| matching_in_flight | 0 | off | 8 | 3.4 | 3.9 | 0 / 0 / 8 | 9 | 0 / 0 / 0 | 77 | 9 (0.0) |
| matching_in_flight | 0 | on | 8 | 0.4 | 4.2 | 2 / 6 / 0 | 9 | 8 / 8 / 0 | 77 | 1 (0.0) |
| matching_in_flight | 20 | off | 8 | 25.0 | 25.1 | 0 / 0 / 8 | 9 | 0 / 0 / 0 | 77 | 9 (0.0) |
| matching_in_flight | 20 | on | 8 | 23.8 | 25.2 | 0 / 8 / 0 | 9 | 8 / 8 / 0 | 77 | 1 (0.0) |
| matching_in_flight | 50 | off | 8 | 55.3 | 56.4 | 0 / 0 / 8 | 9 | 0 / 0 / 0 | 86 | 9 (0.0) |
| matching_in_flight | 50 | on | 8 | 54.5 | 56.5 | 0 / 8 / 0 | 9 | 8 / 8 / 0 | 77 | 1 (0.0) |
| matching_in_flight | 100 | off | 8 | 106.1 | 106.8 | 0 / 0 / 8 | 9 | 0 / 0 / 0 | 86 | 9 (0.0) |
| matching_in_flight | 100 | on | 8 | 105.5 | 108.1 | 0 / 8 / 0 | 9 | 8 / 8 / 0 | 77 | 1 (0.0) |
| matching_in_flight | 200 | off | 8 | 206.2 | 206.5 | 0 / 0 / 8 | 9 | 0 / 0 / 0 | 86 | 9 (0.0) |
| matching_in_flight | 200 | on | 8 | 203.2 | 205.8 | 0 / 8 / 0 | 9 | 8 / 8 / 0 | 77 | 1 (0.0) |
| rapid | 0 | off | 24 | 4.0 | 4.8 | 0 / 0 / 24 | 25 | 0 / 0 / 0 | 217 | 25 (0.0) |
| rapid | 0 | on | 24 | 0.0 | 0.0 | 24 / 0 / 0 | 13 | 12 / 11 / 0 | 112 | 1 (0.0) |
| rapid | 20 | off | 24 | 25.0 | 26.0 | 0 / 0 / 24 | 25 | 0 / 0 / 0 | 226 | 25 (0.0) |
| rapid | 20 | on | 24 | 0.0 | 1.5 | 22 / 2 / 0 | 10 | 8 / 8 / 0 | 86 | 1 (0.0) |
| rapid | 50 | off | 24 | 55.6 | 56.2 | 0 / 0 / 24 | 25 | 0 / 0 / 0 | 223 | 25 (0.0) |
| rapid | 50 | on | 24 | 0.0 | 37.1 | 19 / 5 / 0 | 11 | 10 / 9 / 0 | 95 | 1 (0.0) |
| rapid | 100 | off | 24 | 105.8 | 106.7 | 0 / 0 / 24 | 25 | 0 / 0 / 0 | 215 | 25 (0.0) |
| rapid | 100 | on | 24 | 0.0 | 70.8 | 14 / 10 / 0 | 13 | 12 / 11 / 0 | 112 | 1 (0.0) |
| rapid | 200 | off | 24 | 205.8 | 206.7 | 0 / 0 / 24 | 25 | 0 / 0 / 0 | 221 | 25 (0.0) |
| rapid | 200 | on | 24 | 0.0 | 185.6 | 17 / 7 / 0 | 10 | 9 / 8 / 0 | 86 | 1 (0.0) |
| repeated_refresh | 0 | off | 5 | 5.1 | 5.2 | 0 / 0 / 5 | 7 | 0 / 0 / 0 | 60 | 7 (0.0) |
| repeated_refresh | 0 | on | 5 | 4.7 | 5.6 | 0 / 0 / 5 | 9 | 1 / 0 / 1 | 77 | 7 (0.0) |
| repeated_refresh | 20 | off | 5 | 25.5 | 26.1 | 0 / 0 / 5 | 7 | 0 / 0 / 0 | 60 | 7 (0.0) |
| repeated_refresh | 20 | on | 5 | 25.4 | 26.0 | 0 / 0 / 5 | 9 | 1 / 0 / 1 | 77 | 7 (24.3) |
| repeated_refresh | 50 | off | 5 | 55.8 | 56.4 | 0 / 0 / 5 | 7 | 0 / 0 / 0 | 60 | 7 (0.0) |
| repeated_refresh | 50 | on | 5 | 55.8 | 57.1 | 0 / 0 / 5 | 8 | 1 / 0 / 1 | 68 | 7 (0.0) |
| repeated_refresh | 100 | off | 5 | 105.7 | 107.2 | 0 / 0 / 5 | 7 | 0 / 0 / 0 | 60 | 7 (0.0) |
| repeated_refresh | 100 | on | 5 | 105.8 | 106.1 | 0 / 0 / 5 | 8 | 1 / 0 / 1 | 68 | 7 (0.0) |
| repeated_refresh | 200 | off | 5 | 205.4 | 206.4 | 0 / 0 / 5 | 7 | 0 / 0 / 0 | 60 | 7 (0.0) |
| repeated_refresh | 200 | on | 5 | 206.8 | 217.9 | 0 / 0 / 5 | 8 | 1 / 0 / 0 | 68 | 7 (13.3) |
| sequential_100 | 0 | off | 12 | 4.6 | 4.9 | 0 / 0 / 12 | 13 | 0 / 0 / 0 | 121 | 13 (0.0) |
| sequential_100 | 0 | on | 12 | 0.0 | 0.0 | 12 / 0 / 0 | 13 | 12 / 12 / 0 | 112 | 1 (0.0) |
| sequential_100 | 20 | off | 12 | 25.6 | 26.2 | 0 / 0 / 12 | 13 | 0 / 0 / 0 | 121 | 13 (0.0) |
| sequential_100 | 20 | on | 12 | 0.0 | 0.0 | 12 / 0 / 0 | 13 | 12 / 12 / 0 | 112 | 1 (0.0) |
| sequential_100 | 50 | off | 12 | 55.5 | 55.8 | 0 / 0 / 12 | 13 | 0 / 0 / 0 | 112 | 13 (0.0) |
| sequential_100 | 50 | on | 12 | 0.0 | 0.0 | 12 / 0 / 0 | 13 | 12 / 12 / 0 | 112 | 1 (0.0) |
| sequential_100 | 100 | off | 12 | 105.2 | 106.0 | 0 / 0 / 12 | 13 | 0 / 0 / 0 | 121 | 13 (0.0) |
| sequential_100 | 100 | on | 12 | 23.1 | 30.3 | 0 / 12 / 0 | 13 | 12 / 12 / 0 | 112 | 1 (0.0) |
| sequential_100 | 200 | off | 12 | 205.6 | 206.0 | 0 / 0 / 12 | 13 | 0 / 0 / 0 | 112 | 13 (0.0) |
| sequential_100 | 200 | on | 12 | 119.8 | 134.1 | 0 / 12 / 0 | 13 | 12 / 12 / 0 | 112 | 1 (0.0) |
| sequential_500 | 0 | off | 8 | 5.0 | 5.6 | 0 / 0 / 8 | 9 | 0 / 0 / 0 | 86 | 9 (0.0) |
| sequential_500 | 0 | on | 8 | 0.0 | 0.0 | 8 / 0 / 0 | 9 | 8 / 8 / 0 | 78 | 1 (0.0) |
| sequential_500 | 20 | off | 8 | 25.6 | 27.0 | 0 / 0 / 8 | 9 | 0 / 0 / 0 | 83 | 9 (0.0) |
| sequential_500 | 20 | on | 8 | 0.0 | 0.1 | 8 / 0 / 0 | 9 | 8 / 8 / 0 | 78 | 1 (0.0) |
| sequential_500 | 50 | off | 8 | 56.4 | 56.7 | 0 / 0 / 8 | 9 | 0 / 0 / 0 | 86 | 9 (0.0) |
| sequential_500 | 50 | on | 8 | 0.0 | 0.0 | 8 / 0 / 0 | 10 | 8 / 8 / 0 | 83 | 1 (0.0) |
| sequential_500 | 100 | off | 8 | 105.3 | 107.1 | 0 / 0 / 8 | 9 | 0 / 0 / 0 | 86 | 9 (0.0) |
| sequential_500 | 100 | on | 8 | 0.0 | 0.0 | 8 / 0 / 0 | 10 | 8 / 8 / 0 | 83 | 1 (0.0) |
| sequential_500 | 200 | off | 8 | 205.9 | 206.5 | 0 / 0 / 8 | 9 | 0 / 0 / 0 | 86 | 9 (0.0) |
| sequential_500 | 200 | on | 8 | 0.0 | 0.0 | 8 / 0 / 0 | 9 | 8 / 8 / 0 | 78 | 1 (0.0) |
| unrelated_during_prefetch | 50 | off | 5 | 54.9 | 55.3 | 0 / 0 / 5 | 17 | 0 / 0 / 0 | 103 | 17 (0.0) |
| unrelated_during_prefetch | 50 | on | 5 | 54.5 | 110.9 | 0 / 0 / 5 | 18 | 6 / 5 / 0 | 112 | 12 (56.0) |
| unrelated_during_prefetch | 200 | off | 5 | 205.6 | 206.2 | 0 / 0 / 5 | 17 | 0 / 0 / 0 | 103 | 17 (0.0) |
| unrelated_during_prefetch | 200 | on | 5 | 409.2 | 409.9 | 0 / 0 / 5 | 18 | 6 / 5 / 0 | 112 | 12 (205.6) |

- rapid 20 ms on: {"cache_peak_bytes": 230956, "evicted": 0, "path": "NNNNPPNNNPNNNPPPPNNNNPNN"}
- rapid 20 ms off: {"cache_peak_bytes": 0, "evicted": 0, "path": "NNNNNNPNNNNNPNNNNNPPPNPP"}
- rapid 50 ms off: {"cache_peak_bytes": 0, "evicted": 0, "path": "NPNNNPNNNNPPNPPNNNNPPNNP"}
- rapid 50 ms on: {"cache_peak_bytes": 280805, "evicted": 0, "path": "NPNPNPNPNNNPNNPNNNPNNNNP"}
- idle 50 ms on: {"idle_reads_first_2s": 1, "idle_reads_next_1s": 0, "cache_peak_bytes": 128281, "evicted": 0}
- idle 50 ms off: {"idle_reads_first_2s": 0, "idle_reads_next_1s": 0, "cache_peak_bytes": 0, "evicted": 0}
- unrelated_during_prefetch 50 ms on: {"alone_ms": [53.317457999999995, 53.885957999999995, 53.902291999999996, 54.973833, 89.323417], "cache_peak_bytes": 177900, "evicted": 0}
- unrelated_during_prefetch 50 ms off: {"alone_ms": [53.696958, 54.851417, 54.885957999999995, 55.064417, 55.785791], "cache_peak_bytes": 0, "evicted": 0}
- rapid 0 ms on: {"cache_peak_bytes": 331404, "evicted": 0, "path": "NNNNNPNNPNPNPNNNNNPNPNNP"}
- rapid 0 ms off: {"cache_peak_bytes": 0, "evicted": 0, "path": "NNNPNNPNNNNNNNNPPNNNPNNN"}
- long_session 0 ms on: {"app_peak_bytes": 33480132, "cache_peak_bytes": 33473796, "evicted": 189, "page_bytes": 498294, "page_cells": 1000}
- long_session 0 ms off: {"app_peak_bytes": 0, "cache_peak_bytes": 0, "evicted": 0, "page_bytes": 498294, "page_cells": 1000}
- rapid 200 ms off: {"cache_peak_bytes": 0, "evicted": 0, "path": "NPNNPPNPNPNPNNNPPPNNNPNP"}
- rapid 200 ms on: {"cache_peak_bytes": 255681, "evicted": 0, "path": "NPNNNNNPNNPNNPNPNNPPPNPP"}
- idle 200 ms on: {"idle_reads_first_2s": 1, "idle_reads_next_1s": 0, "cache_peak_bytes": 128281, "evicted": 0}
- idle 200 ms off: {"idle_reads_first_2s": 0, "idle_reads_next_1s": 0, "cache_peak_bytes": 0, "evicted": 0}
- unrelated_during_prefetch 200 ms on: {"alone_ms": [204.377625, 204.513916, 204.91424999999998, 205.377084, 394.28075], "cache_peak_bytes": 177900, "evicted": 0}
- unrelated_during_prefetch 200 ms off: {"alone_ms": [203.696666, 204.29316599999999, 204.3735, 205.48025, 205.55895900000002], "cache_peak_bytes": 0, "evicted": 0}
- rapid 100 ms on: {"cache_peak_bytes": 331404, "evicted": 0, "path": "NNNNNNNNPNPNNNNPPPNNNPNP"}
- rapid 100 ms off: {"cache_peak_bytes": 0, "evicted": 0, "path": "NPNNNPNNNNPNPNNNNNNPPPNN"}
