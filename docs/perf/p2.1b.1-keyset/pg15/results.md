# Keyset against OFFSET at depth · PostgreSQL 15.15 (Homebrew)

1,000,000 rows per table, pages of 100, shared_buffers 128MB. n = 5 timed runs per read after one unmeasured run; one EXPLAIN (ANALYZE, BUFFERS). Provisioning 8.0 s (apart), benchmark 13.0 s. Keyset rows equal OFFSET rows at every position: 0 mismatches.

Wall = median of the bare statement's round trip on the local socket (ms). Exec = EXPLAIN ANALYZE execution time (ms). Scanned = rows produced by scan nodes; filtered = rows removed by a filter; buffers = shared hit + read.


## single key · ORDER BY id

| Position | Read | Wall p50 (min–max) | Exec | Scanned | Filtered | Buffers (hit + read) | Plan |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 0 | offset | 0.42 (0.38–0.47) | 0.08 | 202 | 0 | 4 + 0 | Index Scan on big_pkey |
| 0 | keyset.forward | 0.40 (0.37–0.45) | 0.07 | 202 | 0 | 4 + 0 | Index Scan on big_pkey |
| 0 | keyset.backward | 0.40 (0.38–0.44) | 0.08 | 200 | 0 | 5 + 0 | Index Scan on big_pkey |
| 10,000 | offset | 1.37 (1.32–1.39) | 1.58 | 10,202 | 0 | 104 + 0 | Index Scan on big_pkey |
| 10,000 | keyset.forward | 0.35 (0.33–0.39) | 0.07 | 202 | 0 | 5 + 0 | Index Scan on big_pkey |
| 10,000 | keyset.backward | 0.37 (0.33–0.37) | 0.07 | 202 | 0 | 5 + 0 | Index Scan on big_pkey |
| 100,000 | offset | 9.70 (9.33–10.08) | 13.94 | 100,202 | 0 | 1,012 + 0 | Index Scan on big_pkey |
| 100,000 | keyset.forward | 0.38 (0.36–0.39) | 0.07 | 202 | 0 | 5 + 0 | Index Scan on big_pkey |
| 100,000 | keyset.backward | 0.36 (0.34–0.37) | 0.07 | 202 | 0 | 5 + 0 | Index Scan on big_pkey |
| 500,000 | offset | 49.03 (47.45–51.49) | 101.47 | 500,202 | 0 | 3,949 + 1,097 | Index Scan on big_pkey |
| 500,000 | keyset.forward | 0.31 (0.30–0.33) | 0.08 | 202 | 0 | 5 + 0 | Index Scan on big_pkey |
| 500,000 | keyset.backward | 0.31 (0.30–0.42) | 0.07 | 202 | 0 | 5 + 0 | Index Scan on big_pkey |
| 999,900 | offset | 94.24 (92.11–95.42) | 143.16 | 1,000,100 | 0 | 10,087 + 0 | Index Scan on big_pkey |
| 999,900 | keyset.forward | 0.39 (0.38–0.39) | 0.07 | 200 | 0 | 5 + 0 | Index Scan on big_pkey |
| 999,900 | keyset.backward | 0.36 (0.35–0.41) | 0.07 | 202 | 0 | 6 + 0 | Index Scan on big_pkey |

## composite key · ORDER BY a, b

| Position | Read | Wall p50 (min–max) | Exec | Scanned | Filtered | Buffers (hit + read) | Plan |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 0 | offset | 0.40 (0.39–0.42) | 0.09 | 202 | 0 | 4 + 0 | Index Scan on pair_pkey |
| 0 | keyset.forward | 0.36 (0.35–0.37) | 0.09 | 202 | 0 | 4 + 0 | Index Scan on pair_pkey |
| 0 | keyset.backward | 0.42 (0.39–0.43) | 0.08 | 200 | 0 | 5 + 0 | Index Scan on pair_pkey |
| 10,000 | offset | 1.27 (1.24–1.29) | 1.42 | 10,202 | 0 | 95 + 0 | Index Scan on pair_pkey |
| 10,000 | keyset.forward | 0.38 (0.38–0.39) | 0.09 | 202 | 0 | 5 + 0 | Index Scan on pair_pkey |
| 10,000 | keyset.backward | 0.42 (0.41–0.45) | 0.09 | 202 | 0 | 5 + 0 | Index Scan on pair_pkey |
| 100,000 | offset | 9.30 (9.08–9.41) | 13.85 | 100,202 | 0 | 914 + 0 | Index Scan on pair_pkey |
| 100,000 | keyset.forward | 0.40 (0.39–0.43) | 0.10 | 202 | 0 | 6 + 0 | Index Scan on pair_pkey |
| 100,000 | keyset.backward | 0.38 (0.38–0.50) | 0.10 | 202 | 0 | 6 + 0 | Index Scan on pair_pkey |
| 500,000 | offset | 46.82 (45.91–47.36) | 70.19 | 500,202 | 0 | 4,552 + 0 | Index Scan on pair_pkey |
| 500,000 | keyset.forward | 0.42 (0.41–0.49) | 0.09 | 202 | 0 | 5 + 0 | Index Scan on pair_pkey |
| 500,000 | keyset.backward | 0.40 (0.38–0.41) | 0.08 | 202 | 0 | 5 + 0 | Index Scan on pair_pkey |
| 999,900 | offset | 93.36 (92.00–94.48) | 156.42 | 1,000,100 | 0 | 8,040 + 1,060 | Index Scan on pair_pkey |
| 999,900 | keyset.forward | 0.45 (0.44–0.71) | 0.09 | 200 | 0 | 6 + 0 | Index Scan on pair_pkey |
| 999,900 | keyset.backward | 0.41 (0.39–0.44) | 0.09 | 202 | 0 | 7 + 0 | Index Scan on pair_pkey |

## duplicates, grp ASC · ORDER BY grp, id

| Position | Read | Wall p50 (min–max) | Exec | Scanned | Filtered | Buffers (hit + read) | Plan |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 0 | offset | 0.43 (0.40–0.44) | 0.10 | 202 | 0 | 16 + 0 | Index Scan on dups_grp_id |
| 0 | keyset.forward | 0.40 (0.38–0.45) | 0.09 | 202 | 0 | 16 + 0 | Index Scan on dups_grp_id |
| 0 | keyset.backward | 0.43 (0.43–0.45) | 0.09 | 200 | 0 | 17 + 0 | Index Scan on dups_grp_id |
| 10,000 | offset | 1.55 (1.50–1.61) | 3.15 | 10,202 | 0 | 1,328 + 0 | Index Scan on dups_grp_id |
| 10,000 | keyset.forward | 0.44 (0.43–0.46) | 0.09 | 202 | 0 | 16 + 0 | Index Scan on dups_grp_id |
| 10,000 | keyset.backward | 0.44 (0.42–0.48) | 0.09 | 202 | 0 | 17 + 0 | Index Scan on dups_grp_id |
| 100,000 | offset | 22.52 (18.39–35.87) | 27.94 | 100,202 | 0 | 13,139 + 0 | Index Scan on dups_grp_id |
| 100,000 | keyset.forward | 0.44 (0.41–0.47) | 0.12 | 202 | 0 | 16 + 0 | Index Scan on dups_grp_id |
| 100,000 | keyset.backward | 0.41 (0.41–0.46) | 0.09 | 202 | 0 | 17 + 0 | Index Scan on dups_grp_id |
| 500,000 | offset | 127.93 (126.93–133.54) | 171.01 | 500,202 | 0 | 65,632 + 0 | Index Scan on dups_grp_id |
| 500,000 | keyset.forward | 0.47 (0.45–0.50) | 0.10 | 202 | 0 | 17 + 0 | Index Scan on dups_grp_id |
| 500,000 | keyset.backward | 0.47 (0.44–0.55) | 0.09 | 202 | 0 | 19 + 0 | Index Scan on dups_grp_id |
| 999,900 | offset | 249.62 (234.97–255.02) | 293.92 | 1,000,100 | 0 | 131,234 + 0 | Index Scan on dups_grp_id |
| 999,900 | keyset.forward | 0.49 (0.45–0.60) | 0.10 | 200 | 0 | 17 + 0 | Index Scan on dups_grp_id |
| 999,900 | keyset.backward | 0.44 (0.43–0.54) | 0.09 | 202 | 0 | 17 + 0 | Index Scan on dups_grp_id |

## duplicates, grp DESC (mixed) · ORDER BY grp DESC, id

| Position | Read | Wall p50 (min–max) | Exec | Scanned | Filtered | Buffers (hit + read) | Plan |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 0 | offset | 0.45 (0.43–0.46) | 0.09 | 202 | 0 | 16 + 0 | Index Scan on dups_grp_desc_id |
| 0 | keyset.forward | 0.44 (0.44–0.51) | 0.08 | 202 | 0 | 16 + 0 | Index Scan on dups_grp_desc_id |
| 0 | keyset.backward | 0.54 (0.52–0.65) | 0.14 | 300 | 0 | 19 + 0 | Bitmap Heap Scan, Bitmap Index Scan on dups_grp_desc_id, Bitmap Index Scan on dups_grp_desc_id |
| 10,000 | offset | 1.62 (1.56–1.78) | 1.77 | 10,202 | 0 | 1,328 + 0 | Index Scan on dups_grp_desc_id |
| 10,000 | keyset.forward | 1.67 (1.67–1.85) | 1.26 | 202 | 10,000 | 1,328 + 0 | Index Scan on dups_grp_desc_id |
| 10,000 | keyset.backward | 4.25 (4.19–4.56) | 4.38 | 20,301 | 0 | 1,331 + 0 | Bitmap Heap Scan, Bitmap Index Scan on dups_grp_desc_id, Bitmap Index Scan on dups_grp_desc_id |
| 100,000 | offset | 19.87 (15.37–25.05) | 24.91 | 100,202 | 0 | 13,139 + 0 | Index Scan on dups_grp_desc_id |
| 100,000 | keyset.forward | 11.93 (8.66–16.08) | 6.39 | 202 | 50,000 | 6,578 + 0 | Index Scan on dups_grp_desc_id |
| 100,000 | keyset.backward | 10.30 (8.04–16.34) | 16.53 | 202 | 49,900 | 6,756 + 0 | Index Scan on dups_grp_desc_id |
| 500,000 | offset | 125.78 (120.86–130.99) | 151.19 | 500,202 | 0 | 65,632 + 0 | Index Scan on dups_grp_desc_id |
| 500,000 | keyset.forward | 11.67 (7.38–17.34) | 8.66 | 202 | 50,000 | 6,578 + 0 | Index Scan on dups_grp_desc_id |
| 500,000 | keyset.backward | 9.72 (8.29–14.23) | 11.38 | 202 | 49,900 | 6,758 + 0 | Index Scan on dups_grp_desc_id |
| 999,900 | offset | 236.34 (232.58–240.38) | 280.63 | 1,000,100 | 0 | 131,234 + 0 | Index Scan on dups_grp_desc_id |
| 999,900 | keyset.forward | 0.55 (0.51–0.61) | 0.15 | 300 | 0 | 20 + 0 | Bitmap Heap Scan, Bitmap Index Scan on dups_grp_desc_id, Bitmap Index Scan on dups_grp_desc_id |
| 999,900 | keyset.backward | 0.44 (0.43–0.44) | 0.09 | 202 | 0 | 17 + 0 | Index Scan on dups_grp_desc_id |

## The app's whole read (local, no added RTT)

| Read | Position | n | Wall p50 (ms) | Decode p50 (ms) |
| --- | --- | --- | --- | --- |
| app keyset next | 10,000 | 5 | 1.98 | 0.035 |
| app keyset next | 999,900 | 5 | 1.90 | 0.036 |
| app OFFSET preview, deepest page | 9,900 | 5 | 2.66 | – |

## Client costs

- Making a two-part cursor from a server row's text, checked against the server's size: 0.27 µs (100,000 iterations); 53 heap bytes.
- Building a keyset statement (predicate, order and the DECLARE text) and its parameters, composite key: 6.11 µs (10,000 iterations); 754 bytes of SQL.

