| Workload | RTT | Mode | n | p50 ms | p95 ms | cache / joined / server | DB reads | prefetch sent / used / unused | KiB down | waits (max ms) |
| --- | ---: | --- | ---: | ---: | ---: | --- | ---: | --- | ---: | --- |
| blocked_prefetch | 100 | on | 5 | 479.3 | 491.8 | 0 / 0 / 5 | 33 | 0 / 0 / 0 | 107 | 17 (387.1) |
| blocked_prefetch | 200 | on | 5 | 725.0 | 738.6 | 0 / 0 / 5 | 32 | 0 / 0 / 0 | 98 | 17 (534.7) |
| matching_in_flight | 100 | off | 8 | 105.1 | 106.1 | 0 / 0 / 8 | 9 | 0 / 0 / 0 | 86 | 9 (0.0) |
| matching_in_flight | 100 | on | 8 | 102.6 | 104.6 | 0 / 8 / 0 | 9 | 8 / 8 / 0 | 77 | 1 (0.0) |
| matching_in_flight | 200 | off | 8 | 204.6 | 205.4 | 0 / 0 / 8 | 9 | 0 / 0 / 0 | 86 | 9 (0.0) |
| matching_in_flight | 200 | on | 8 | 201.9 | 388.9 | 0 / 8 / 0 | 10 | 8 / 8 / 0 | 86 | 1 (0.0) |
| sequential_100 | 100 | off | 12 | 105.2 | 105.8 | 0 / 0 / 12 | 13 | 0 / 0 / 0 | 121 | 13 (0.0) |
| sequential_100 | 100 | on | 12 | 22.8 | 37.2 | 0 / 12 / 0 | 13 | 12 / 12 / 0 | 112 | 1 (0.0) |
| sequential_100 | 200 | off | 12 | 204.7 | 205.3 | 0 / 0 / 12 | 13 | 0 / 0 / 0 | 112 | 13 (0.0) |
| sequential_100 | 200 | on | 12 | 117.7 | 130.1 | 0 / 12 / 0 | 13 | 12 / 12 / 0 | 112 | 1 (0.0) |
| sequential_500 | 100 | off | 8 | 104.4 | 105.0 | 0 / 0 / 8 | 9 | 0 / 0 / 0 | 78 | 9 (0.0) |
| sequential_500 | 100 | on | 8 | 0.0 | 0.1 | 8 / 0 / 0 | 9 | 8 / 8 / 0 | 78 | 1 (0.0) |
| sequential_500 | 200 | off | 8 | 204.5 | 205.1 | 0 / 0 / 8 | 9 | 0 / 0 / 0 | 78 | 9 (0.0) |
| sequential_500 | 200 | on | 8 | 0.0 | 0.0 | 8 / 0 / 0 | 9 | 8 / 8 / 0 | 78 | 1 (0.0) |

- blocked_prefetch 100 ms on: {"cache_peak_bytes": 0, "evicted": 0, "stop_ack_ms": [0.035250000000000004, 0.034, 0.034415999999999995, 0.029124999999999998, 0.024292], "prefetch_end_ms": [464.452916, 460.43600000000004, 565.578417, 459.95333300000004, 563.9630410000001, 462.349667, 565.76425, 460.69175, 565.858458, 462.062625], "speculative_timeouts": 10, "foreground_failures": 0, "unexpected_prefetch_outcomes": []}
- blocked_prefetch 200 ms on: {"cache_peak_bytes": 0, "evicted": 0, "stop_ack_ms": [0.037542, 0.031958, 0.023625, 0.026167, 0.03625], "prefetch_end_ms": [658.827084, 657.329292, 861.38525, 658.665292, 862.440708, 658.092625, 862.904625, 659.198458, 860.643917, 659.019625], "speculative_timeouts": 10, "foreground_failures": 0, "unexpected_prefetch_outcomes": []}
