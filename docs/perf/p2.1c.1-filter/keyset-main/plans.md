### single key · offset · position 0

```
Subquery Scan on source (actual time=0.005..0.055 rows=101 loops=1)
  Buffers: shared hit=4
  ->  Limit (actual time=0.004..0.019 rows=101 loops=1)
        Buffers: shared hit=4
        ->  Index Scan using big_pkey on big source_1 (actual time=0.003..0.013 rows=101 loops=1)
              Buffers: shared hit=4
Planning Time: 0.028 ms
Execution Time: 0.066 ms
```

### single key · keyset.forward · position 0

```
Subquery Scan on source (actual time=0.005..0.055 rows=101 loops=1)
  Buffers: shared hit=4
  ->  Limit (actual time=0.003..0.019 rows=101 loops=1)
        Buffers: shared hit=4
        ->  Index Scan using big_pkey on big source_1 (actual time=0.003..0.013 rows=101 loops=1)
              Buffers: shared hit=4
Planning Time: 0.023 ms
Execution Time: 0.070 ms
```

### single key · keyset.backward · position 0

```
Subquery Scan on source (actual time=0.005..0.055 rows=100 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.003..0.020 rows=100 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using big_pkey on big source_1 (actual time=0.003..0.013 rows=100 loops=1)
              Index Cond: (id < '101'::bigint)
              Buffers: shared hit=5
Planning:
  Buffers: shared hit=4
Planning Time: 0.042 ms
Execution Time: 0.066 ms
```

### single key · offset · position 10000

```
Subquery Scan on source (actual time=1.338..1.392 rows=101 loops=1)
  Buffers: shared hit=104
  ->  Limit (actual time=1.337..1.352 rows=101 loops=1)
        Buffers: shared hit=104
        ->  Index Scan using big_pkey on big source_1 (actual time=0.003..1.013 rows=10101 loops=1)
              Buffers: shared hit=104
Planning Time: 0.024 ms
Execution Time: 1.401 ms
```

### single key · keyset.forward · position 10000

```
Subquery Scan on source (actual time=0.007..0.061 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.006..0.022 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan using big_pkey on big source_1 (actual time=0.006..0.016 rows=101 loops=1)
              Index Cond: (id > '10000'::bigint)
              Buffers: shared hit=5
Planning Time: 0.028 ms
Execution Time: 0.071 ms
```

### single key · keyset.backward · position 10000

```
Subquery Scan on source (actual time=0.006..0.061 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.004..0.021 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using big_pkey on big source_1 (actual time=0.004..0.015 rows=101 loops=1)
              Index Cond: (id < '10101'::bigint)
              Buffers: shared hit=5
Planning Time: 0.026 ms
Execution Time: 0.071 ms
```

### single key · offset · position 100000

```
Subquery Scan on source (actual time=15.192..15.249 rows=101 loops=1)
  Buffers: shared hit=1012
  ->  Limit (actual time=15.188..15.206 rows=101 loops=1)
        Buffers: shared hit=1012
        ->  Index Scan using big_pkey on big source_1 (actual time=0.006..11.863 rows=100101 loops=1)
              Buffers: shared hit=1012
Planning Time: 0.053 ms
Execution Time: 15.265 ms
```

### single key · keyset.forward · position 100000

```
Subquery Scan on source (actual time=0.007..0.061 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.006..0.022 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan using big_pkey on big source_1 (actual time=0.006..0.016 rows=101 loops=1)
              Index Cond: (id > '100000'::bigint)
              Buffers: shared hit=5
Planning Time: 0.028 ms
Execution Time: 0.071 ms
```

### single key · keyset.backward · position 100000

```
Subquery Scan on source (actual time=0.005..0.059 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.004..0.020 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using big_pkey on big source_1 (actual time=0.004..0.014 rows=101 loops=1)
              Index Cond: (id < '100101'::bigint)
              Buffers: shared hit=5
Planning Time: 0.027 ms
Execution Time: 0.069 ms
```

### single key · offset · position 500000

```
Subquery Scan on source (actual time=71.252..71.307 rows=101 loops=1)
  Buffers: shared hit=5046
  ->  Limit (actual time=71.244..71.260 rows=101 loops=1)
        Buffers: shared hit=5046
        ->  Index Scan using big_pkey on big source_1 (actual time=0.009..54.493 rows=500101 loops=1)
              Buffers: shared hit=5046
Planning Time: 0.069 ms
Execution Time: 71.328 ms
```

### single key · keyset.forward · position 500000

```
Subquery Scan on source (actual time=0.007..0.060 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.006..0.023 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan using big_pkey on big source_1 (actual time=0.006..0.016 rows=101 loops=1)
              Index Cond: (id > '500000'::bigint)
              Buffers: shared hit=5
Planning Time: 0.031 ms
Execution Time: 0.071 ms
```

### single key · keyset.backward · position 500000

```
Subquery Scan on source (actual time=0.005..0.058 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.004..0.019 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using big_pkey on big source_1 (actual time=0.004..0.014 rows=101 loops=1)
              Index Cond: (id < '500101'::bigint)
              Buffers: shared hit=5
Planning Time: 0.027 ms
Execution Time: 0.067 ms
```

### single key · offset · position 999900

```
Subquery Scan on source (actual time=138.427..138.485 rows=100 loops=1)
  Buffers: shared hit=10087
  ->  Limit (actual time=138.418..138.437 rows=100 loops=1)
        Buffers: shared hit=10087
        ->  Index Scan using big_pkey on big source_1 (actual time=0.007..105.075 rows=1000000 loops=1)
              Buffers: shared hit=10087
Planning Time: 0.069 ms
Execution Time: 138.506 ms
```

### single key · keyset.forward · position 999900

```
Subquery Scan on source (actual time=0.004..0.059 rows=100 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.002..0.019 rows=100 loops=1)
        Buffers: shared hit=5
        ->  Index Scan using big_pkey on big source_1 (actual time=0.002..0.013 rows=100 loops=1)
              Index Cond: (id > '999900'::bigint)
              Buffers: shared hit=5
Planning:
  Buffers: shared hit=4
Planning Time: 0.039 ms
Execution Time: 0.069 ms
```

### single key · keyset.backward · position 999900

```
Subquery Scan on source (actual time=0.003..0.060 rows=101 loops=1)
  Buffers: shared hit=6
  ->  Limit (actual time=0.002..0.021 rows=101 loops=1)
        Buffers: shared hit=6
        ->  Index Scan Backward using big_pkey on big source_1 (actual time=0.002..0.016 rows=101 loops=1)
              Buffers: shared hit=6
Planning Time: 0.024 ms
Execution Time: 0.070 ms
```

### composite key · offset · position 0

```
Subquery Scan on source (actual time=0.005..0.067 rows=101 loops=1)
  Buffers: shared hit=4
  ->  Limit (actual time=0.004..0.019 rows=101 loops=1)
        Buffers: shared hit=4
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.003..0.014 rows=101 loops=1)
              Buffers: shared hit=4
Planning Time: 0.036 ms
Execution Time: 0.078 ms
```

### composite key · keyset.forward · position 0

```
Subquery Scan on source (actual time=0.005..0.067 rows=101 loops=1)
  Buffers: shared hit=4
  ->  Limit (actual time=0.003..0.020 rows=101 loops=1)
        Buffers: shared hit=4
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.003..0.013 rows=101 loops=1)
              Buffers: shared hit=4
Planning Time: 0.031 ms
Execution Time: 0.091 ms
```

### composite key · keyset.backward · position 0

```
Subquery Scan on source (actual time=0.005..0.065 rows=100 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.003..0.019 rows=100 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using pair_pkey on pair source_1 (actual time=0.003..0.013 rows=100 loops=1)
              Index Cond: (ROW(a, b) < ROW(1, 0))
              Buffers: shared hit=5
Planning:
  Buffers: shared hit=4
Planning Time: 0.044 ms
Execution Time: 0.077 ms
```

### composite key · offset · position 10000

```
Subquery Scan on source (actual time=1.486..1.551 rows=101 loops=1)
  Buffers: shared hit=95
  ->  Limit (actual time=1.483..1.501 rows=101 loops=1)
        Buffers: shared hit=95
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.003..1.166 rows=10101 loops=1)
              Buffers: shared hit=95
Planning Time: 0.035 ms
Execution Time: 1.562 ms
```

### composite key · keyset.forward · position 10000

```
Subquery Scan on source (actual time=0.008..0.070 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.006..0.021 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.006..0.015 rows=101 loops=1)
              Index Cond: (ROW(a, b) > ROW(99, 99))
              Buffers: shared hit=5
Planning Time: 0.038 ms
Execution Time: 0.083 ms
```

### composite key · keyset.backward · position 10000

```
Subquery Scan on source (actual time=0.007..0.070 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.005..0.021 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using pair_pkey on pair source_1 (actual time=0.005..0.014 rows=101 loops=1)
              Index Cond: (ROW(a, b) < ROW(101, 0))
              Buffers: shared hit=5
Planning Time: 0.037 ms
Execution Time: 0.082 ms
```

### composite key · offset · position 100000

```
Subquery Scan on source (actual time=13.343..13.410 rows=101 loops=1)
  Buffers: shared hit=914
  ->  Limit (actual time=13.340..13.357 rows=101 loops=1)
        Buffers: shared hit=914
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.005..10.032 rows=100101 loops=1)
              Buffers: shared hit=914
Planning Time: 0.048 ms
Execution Time: 13.423 ms
```

### composite key · keyset.forward · position 100000

```
Subquery Scan on source (actual time=0.015..0.084 rows=101 loops=1)
  Buffers: shared hit=6
  ->  Limit (actual time=0.013..0.034 rows=101 loops=1)
        Buffers: shared hit=6
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.013..0.028 rows=101 loops=1)
              Index Cond: (ROW(a, b) > ROW(999, 99))
              Buffers: shared hit=6
Planning Time: 0.043 ms
Execution Time: 0.098 ms
```

### composite key · keyset.backward · position 100000

```
Subquery Scan on source (actual time=0.010..0.073 rows=101 loops=1)
  Buffers: shared hit=6
  ->  Limit (actual time=0.008..0.023 rows=101 loops=1)
        Buffers: shared hit=6
        ->  Index Scan Backward using pair_pkey on pair source_1 (actual time=0.008..0.018 rows=101 loops=1)
              Index Cond: (ROW(a, b) < ROW(1001, 0))
              Buffers: shared hit=6
Planning Time: 0.039 ms
Execution Time: 0.084 ms
```

### composite key · offset · position 500000

```
Subquery Scan on source (actual time=67.976..68.042 rows=101 loops=1)
  Buffers: shared hit=4552
  ->  Limit (actual time=67.969..67.986 rows=101 loops=1)
        Buffers: shared hit=4552
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.007..51.379 rows=500101 loops=1)
              Buffers: shared hit=4552
Planning Time: 0.070 ms
Execution Time: 68.062 ms
```

### composite key · keyset.forward · position 500000

```
Subquery Scan on source (actual time=0.007..0.070 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.005..0.021 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.005..0.015 rows=101 loops=1)
              Index Cond: (ROW(a, b) > ROW(4999, 99))
              Buffers: shared hit=5
Planning Time: 0.042 ms
Execution Time: 0.082 ms
```

### composite key · keyset.backward · position 500000

```
Subquery Scan on source (actual time=0.009..0.073 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.007..0.023 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using pair_pkey on pair source_1 (actual time=0.007..0.017 rows=101 loops=1)
              Index Cond: (ROW(a, b) < ROW(5001, 0))
              Buffers: shared hit=5
Planning Time: 0.040 ms
Execution Time: 0.086 ms
```

### composite key · offset · position 999900

```
Subquery Scan on source (actual time=136.913..136.978 rows=100 loops=1)
  Buffers: shared hit=9100
  ->  Limit (actual time=136.905..136.922 rows=100 loops=1)
        Buffers: shared hit=9100
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.007..103.423 rows=1000000 loops=1)
              Buffers: shared hit=9100
Planning Time: 0.086 ms
Execution Time: 137.005 ms
```

### composite key · keyset.forward · position 999900

```
Subquery Scan on source (actual time=0.006..0.069 rows=100 loops=1)
  Buffers: shared hit=6
  ->  Limit (actual time=0.004..0.020 rows=100 loops=1)
        Buffers: shared hit=6
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.003..0.014 rows=100 loops=1)
              Index Cond: (ROW(a, b) > ROW(9998, 99))
              Buffers: shared hit=6
Planning:
  Buffers: shared hit=4
Planning Time: 0.115 ms
Execution Time: 0.083 ms
```

### composite key · keyset.backward · position 999900

```
Subquery Scan on source (actual time=0.004..0.070 rows=101 loops=1)
  Buffers: shared hit=7
  ->  Limit (actual time=0.002..0.021 rows=101 loops=1)
        Buffers: shared hit=7
        ->  Index Scan Backward using pair_pkey on pair source_1 (actual time=0.002..0.014 rows=101 loops=1)
              Buffers: shared hit=7
Planning Time: 0.034 ms
Execution Time: 0.082 ms
```

### duplicates, grp ASC · offset · position 0

```
Subquery Scan on source (actual time=0.005..0.072 rows=101 loops=1)
  Buffers: shared hit=16
  ->  Limit (actual time=0.003..0.021 rows=101 loops=1)
        Buffers: shared hit=16
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.003..0.015 rows=101 loops=1)
              Buffers: shared hit=16
Planning Time: 0.047 ms
Execution Time: 0.084 ms
```

### duplicates, grp ASC · keyset.forward · position 0

```
Subquery Scan on source (actual time=0.005..0.071 rows=101 loops=1)
  Buffers: shared hit=16
  ->  Limit (actual time=0.003..0.021 rows=101 loops=1)
        Buffers: shared hit=16
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.003..0.015 rows=101 loops=1)
              Buffers: shared hit=16
Planning Time: 0.048 ms
Execution Time: 0.083 ms
```

### duplicates, grp ASC · keyset.backward · position 0

```
Subquery Scan on source (actual time=0.006..0.072 rows=100 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.004..0.022 rows=100 loops=1)
        Buffers: shared hit=17
        ->  Index Scan Backward using dups_grp_id on dups source_1 (actual time=0.004..0.017 rows=100 loops=1)
              Index Cond: (ROW(grp, id) < ROW(0, '2020'::bigint))
              Buffers: shared hit=17
Planning Time: 0.061 ms
Execution Time: 0.086 ms
```

### duplicates, grp ASC · offset · position 10000

```
Subquery Scan on source (actual time=1.793..1.867 rows=101 loops=1)
  Buffers: shared hit=1328
  ->  Limit (actual time=1.786..1.809 rows=101 loops=1)
        Buffers: shared hit=1328
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.004..1.437 rows=10101 loops=1)
              Buffers: shared hit=1328
Planning Time: 0.066 ms
Execution Time: 1.884 ms
```

### duplicates, grp ASC · keyset.forward · position 10000

```
Subquery Scan on source (actual time=0.007..0.076 rows=101 loops=1)
  Buffers: shared hit=16
  ->  Limit (actual time=0.005..0.023 rows=101 loops=1)
        Buffers: shared hit=16
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.005..0.017 rows=101 loops=1)
              Index Cond: (ROW(grp, id) > ROW(0, '200000'::bigint))
              Buffers: shared hit=16
Planning Time: 0.052 ms
Execution Time: 0.088 ms
```

### duplicates, grp ASC · keyset.backward · position 10000

```
Subquery Scan on source (actual time=0.008..0.077 rows=101 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.006..0.024 rows=101 loops=1)
        Buffers: shared hit=17
        ->  Index Scan Backward using dups_grp_id on dups source_1 (actual time=0.005..0.018 rows=101 loops=1)
              Index Cond: (ROW(grp, id) < ROW(0, '202020'::bigint))
              Buffers: shared hit=17
Planning Time: 0.053 ms
Execution Time: 0.090 ms
```

### duplicates, grp ASC · offset · position 100000

```
Subquery Scan on source (actual time=26.381..26.461 rows=101 loops=1)
  Buffers: shared hit=13139
  ->  Limit (actual time=26.374..26.404 rows=101 loops=1)
        Buffers: shared hit=13139
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.013..23.081 rows=100101 loops=1)
              Buffers: shared hit=13139
Planning Time: 0.093 ms
Execution Time: 26.483 ms
```

### duplicates, grp ASC · keyset.forward · position 100000

```
Subquery Scan on source (actual time=0.008..0.074 rows=101 loops=1)
  Buffers: shared hit=16
  ->  Limit (actual time=0.005..0.023 rows=101 loops=1)
        Buffers: shared hit=16
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.005..0.017 rows=101 loops=1)
              Index Cond: (ROW(grp, id) > ROW(1, '999981'::bigint))
              Buffers: shared hit=16
Planning Time: 0.069 ms
Execution Time: 0.087 ms
```

### duplicates, grp ASC · keyset.backward · position 100000

```
Subquery Scan on source (actual time=0.007..0.075 rows=101 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.005..0.023 rows=101 loops=1)
        Buffers: shared hit=17
        ->  Index Scan Backward using dups_grp_id on dups source_1 (actual time=0.004..0.016 rows=101 loops=1)
              Index Cond: (ROW(grp, id) < ROW(2, '2002'::bigint))
              Buffers: shared hit=17
Planning Time: 0.053 ms
Execution Time: 0.088 ms
```

### duplicates, grp ASC · offset · position 500000

```
Subquery Scan on source (actual time=135.009..135.093 rows=101 loops=1)
  Buffers: shared hit=65632
  ->  Limit (actual time=134.998..135.031 rows=101 loops=1)
        Buffers: shared hit=65632
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.008..115.721 rows=500101 loops=1)
              Buffers: shared hit=65632
Planning Time: 0.114 ms
Execution Time: 135.119 ms
```

### duplicates, grp ASC · keyset.forward · position 500000

```
Subquery Scan on source (actual time=0.011..0.088 rows=101 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.007..0.030 rows=101 loops=1)
        Buffers: shared hit=17
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.007..0.025 rows=101 loops=1)
              Index Cond: (ROW(grp, id) > ROW(9, '999989'::bigint))
              Buffers: shared hit=17
Planning Time: 0.097 ms
Execution Time: 0.107 ms
```

### duplicates, grp ASC · keyset.backward · position 500000

```
Subquery Scan on source (actual time=0.005..0.075 rows=101 loops=1)
  Buffers: shared hit=19
  ->  Limit (actual time=0.003..0.025 rows=101 loops=1)
        Buffers: shared hit=19
        ->  Index Scan Backward using dups_grp_id on dups source_1 (actual time=0.003..0.019 rows=101 loops=1)
              Index Cond: (ROW(grp, id) < ROW(10, '2010'::bigint))
              Buffers: shared hit=19
Planning Time: 0.051 ms
Execution Time: 0.088 ms
```

### duplicates, grp ASC · offset · position 999900

```
Subquery Scan on source (actual time=281.362..281.451 rows=100 loops=1)
  Buffers: shared hit=131234
  ->  Limit (actual time=281.347..281.387 rows=100 loops=1)
        Buffers: shared hit=131234
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.013..248.108 rows=1000000 loops=1)
              Buffers: shared hit=131234
Planning Time: 0.221 ms
Execution Time: 281.488 ms
```

### duplicates, grp ASC · keyset.forward · position 999900

```
Subquery Scan on source (actual time=0.008..0.079 rows=100 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.005..0.024 rows=100 loops=1)
        Buffers: shared hit=17
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.005..0.018 rows=100 loops=1)
              Index Cond: (ROW(grp, id) > ROW(19, '997999'::bigint))
              Buffers: shared hit=17
Planning Time: 0.062 ms
Execution Time: 0.093 ms
```

### duplicates, grp ASC · keyset.backward · position 999900

```
Subquery Scan on source (actual time=0.005..0.073 rows=101 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.003..0.021 rows=101 loops=1)
        Buffers: shared hit=17
        ->  Index Scan Backward using dups_grp_id on dups source_1 (actual time=0.003..0.015 rows=101 loops=1)
              Buffers: shared hit=17
Planning Time: 0.051 ms
Execution Time: 0.086 ms
```

### duplicates, grp DESC (mixed) · offset · position 0

```
Subquery Scan on source (actual time=0.005..0.073 rows=101 loops=1)
  Buffers: shared hit=16
  ->  Limit (actual time=0.003..0.021 rows=101 loops=1)
        Buffers: shared hit=16
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=0.003..0.015 rows=101 loops=1)
              Buffers: shared hit=16
Planning Time: 0.049 ms
Execution Time: 0.086 ms
```

### duplicates, grp DESC (mixed) · keyset.forward · position 0

```
Subquery Scan on source (actual time=0.005..0.072 rows=101 loops=1)
  Buffers: shared hit=16
  ->  Limit (actual time=0.003..0.021 rows=101 loops=1)
        Buffers: shared hit=16
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=0.003..0.015 rows=101 loops=1)
              Buffers: shared hit=16
Planning Time: 0.045 ms
Execution Time: 0.084 ms
```

### duplicates, grp DESC (mixed) · keyset.backward · position 0

```
Subquery Scan on source (actual time=0.047..0.105 rows=100 loops=1)
  Buffers: shared hit=19
  ->  Limit (actual time=0.044..0.053 rows=100 loops=1)
        Buffers: shared hit=19
        ->  Sort (actual time=0.044..0.047 rows=100 loops=1)
              Sort Key: source_1.grp, source_1.id DESC
              Sort Method: quicksort  Memory: 32kB
              Buffers: shared hit=19
              ->  Bitmap Heap Scan on dups source_1 (actual time=0.008..0.021 rows=100 loops=1)
                    Recheck Cond: (((grp > 19) AND (grp >= 19)) OR ((grp = 19) AND (grp >= 19) AND (id < '2019'::bigint)))
                    Heap Blocks: exact=13
                    Buffers: shared hit=19
                    ->  BitmapOr (actual time=0.006..0.006 rows=0 loops=1)
                          Buffers: shared hit=6
                          ->  Bitmap Index Scan on dups_grp_desc_id (actual time=0.001..0.001 rows=0 loops=1)
                                Index Cond: ((grp > 19) AND (grp >= 19))
                                Buffers: shared hit=3
                          ->  Bitmap Index Scan on dups_grp_desc_id (actual time=0.004..0.004 rows=100 loops=1)
                                Index Cond: ((grp = 19) AND (grp >= 19) AND (id < '2019'::bigint))
                                Buffers: shared hit=3
Planning:
  Buffers: shared hit=4
Planning Time: 0.079 ms
Execution Time: 0.128 ms
```

### duplicates, grp DESC (mixed) · offset · position 10000

```
Subquery Scan on source (actual time=1.588..1.659 rows=101 loops=1)
  Buffers: shared hit=1328
  ->  Limit (actual time=1.585..1.603 rows=101 loops=1)
        Buffers: shared hit=1328
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=0.003..1.281 rows=10101 loops=1)
              Buffers: shared hit=1328
Planning Time: 0.051 ms
Execution Time: 1.671 ms
```

### duplicates, grp DESC (mixed) · keyset.forward · position 10000

```
Subquery Scan on source (actual time=1.242..1.318 rows=101 loops=1)
  Buffers: shared hit=1328
  ->  Limit (actual time=1.238..1.261 rows=101 loops=1)
        Buffers: shared hit=1328
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=1.238..1.254 rows=101 loops=1)
              Index Cond: (grp <= 19)
              Filter: ((grp < 19) OR ((grp = 19) AND (id > '199999'::bigint)))
              Rows Removed by Filter: 10000
              Buffers: shared hit=1328
Planning Time: 0.062 ms
Execution Time: 1.333 ms
```

### duplicates, grp DESC (mixed) · keyset.backward · position 10000

```
Subquery Scan on source (actual time=4.666..4.725 rows=101 loops=1)
  Buffers: shared hit=1331
  ->  Limit (actual time=4.663..4.672 rows=101 loops=1)
        Buffers: shared hit=1331
        ->  Sort (actual time=4.663..4.666 rows=101 loops=1)
              Sort Key: source_1.grp, source_1.id DESC
              Sort Method: top-N heapsort  Memory: 40kB
              Buffers: shared hit=1331
              ->  Bitmap Heap Scan on dups source_1 (actual time=0.465..1.821 rows=10100 loops=1)
                    Recheck Cond: (((grp > 19) AND (grp >= 19)) OR ((grp = 19) AND (grp >= 19) AND (id < '202019'::bigint)))
                    Heap Blocks: exact=1287
                    Buffers: shared hit=1331
                    ->  BitmapOr (actual time=0.380..0.380 rows=0 loops=1)
                          Buffers: shared hit=44
                          ->  Bitmap Index Scan on dups_grp_desc_id (actual time=0.001..0.001 rows=0 loops=1)
                                Index Cond: ((grp > 19) AND (grp >= 19))
                                Buffers: shared hit=3
                          ->  Bitmap Index Scan on dups_grp_desc_id (actual time=0.379..0.379 rows=10100 loops=1)
                                Index Cond: ((grp = 19) AND (grp >= 19) AND (id < '202019'::bigint))
                                Buffers: shared hit=41
Planning Time: 0.068 ms
Execution Time: 4.742 ms
```

### duplicates, grp DESC (mixed) · offset · position 100000

```
Subquery Scan on source (actual time=26.162..26.239 rows=101 loops=1)
  Buffers: shared hit=13139
  ->  Limit (actual time=26.154..26.182 rows=101 loops=1)
        Buffers: shared hit=13139
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=0.005..22.831 rows=100101 loops=1)
              Buffers: shared hit=13139
Planning Time: 0.080 ms
Execution Time: 26.259 ms
```

### duplicates, grp DESC (mixed) · keyset.forward · position 100000

```
Subquery Scan on source (actual time=8.116..8.191 rows=101 loops=1)
  Buffers: shared hit=6578
  ->  Limit (actual time=8.111..8.134 rows=101 loops=1)
        Buffers: shared hit=6578
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=8.110..8.127 rows=101 loops=1)
              Index Cond: (grp <= 18)
              Filter: ((grp < 18) OR ((grp = 18) AND (id > '999998'::bigint)))
              Rows Removed by Filter: 50000
              Buffers: shared hit=6578
Planning:
  Buffers: shared hit=4
Planning Time: 0.118 ms
Execution Time: 8.210 ms
```

### duplicates, grp DESC (mixed) · keyset.backward · position 100000

```
Subquery Scan on source (actual time=7.249..7.328 rows=101 loops=1)
  Buffers: shared hit=6756
  ->  Limit (actual time=7.240..7.269 rows=101 loops=1)
        Buffers: shared hit=6756
        ->  Index Scan Backward using dups_grp_desc_id on dups source_1 (actual time=7.239..7.263 rows=101 loops=1)
              Index Cond: (grp >= 17)
              Filter: ((grp > 17) OR ((grp = 17) AND (id < '2017'::bigint)))
              Rows Removed by Filter: 49900
              Buffers: shared hit=6756
Planning:
  Buffers: shared hit=4
Planning Time: 0.094 ms
Execution Time: 7.346 ms
```

### duplicates, grp DESC (mixed) · offset · position 500000

```
Subquery Scan on source (actual time=161.668..161.751 rows=101 loops=1)
  Buffers: shared hit=65632
  ->  Limit (actual time=161.659..161.692 rows=101 loops=1)
        Buffers: shared hit=65632
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=0.008..145.080 rows=500101 loops=1)
              Buffers: shared hit=65632
Planning Time: 0.101 ms
Execution Time: 161.775 ms
```

### duplicates, grp DESC (mixed) · keyset.forward · position 500000

```
Subquery Scan on source (actual time=7.535..7.609 rows=101 loops=1)
  Buffers: shared hit=6578
  ->  Limit (actual time=7.529..7.554 rows=101 loops=1)
        Buffers: shared hit=6578
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=7.528..7.548 rows=101 loops=1)
              Index Cond: (grp <= 10)
              Filter: ((grp < 10) OR ((grp = 10) AND (id > '999990'::bigint)))
              Rows Removed by Filter: 50000
              Buffers: shared hit=6578
Planning:
  Buffers: shared hit=4
Planning Time: 0.113 ms
Execution Time: 7.631 ms
```

### duplicates, grp DESC (mixed) · keyset.backward · position 500000

```
Subquery Scan on source (actual time=7.085..7.166 rows=101 loops=1)
  Buffers: shared hit=6758
  ->  Limit (actual time=7.081..7.110 rows=101 loops=1)
        Buffers: shared hit=6758
        ->  Index Scan Backward using dups_grp_desc_id on dups source_1 (actual time=7.081..7.104 rows=101 loops=1)
              Index Cond: (grp >= 9)
              Filter: ((grp > 9) OR ((grp = 9) AND (id < '2009'::bigint)))
              Rows Removed by Filter: 49900
              Buffers: shared hit=6758
Planning:
  Buffers: shared hit=4
Planning Time: 0.101 ms
Execution Time: 7.182 ms
```

### duplicates, grp DESC (mixed) · offset · position 999900

```
Subquery Scan on source (actual time=268.537..268.617 rows=100 loops=1)
  Buffers: shared hit=131234
  ->  Limit (actual time=268.527..268.556 rows=100 loops=1)
        Buffers: shared hit=131234
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=0.006..235.296 rows=1000000 loops=1)
              Buffers: shared hit=131234
Planning Time: 0.105 ms
Execution Time: 268.641 ms
```

### duplicates, grp DESC (mixed) · keyset.forward · position 999900

```
Subquery Scan on source (actual time=0.036..0.096 rows=100 loops=1)
  Buffers: shared hit=20
  ->  Limit (actual time=0.033..0.042 rows=100 loops=1)
        Buffers: shared hit=20
        ->  Sort (actual time=0.033..0.036 rows=100 loops=1)
              Sort Key: source_1.grp DESC, source_1.id
              Sort Method: quicksort  Memory: 32kB
              Buffers: shared hit=20
              ->  Bitmap Heap Scan on dups source_1 (actual time=0.009..0.022 rows=100 loops=1)
                    Recheck Cond: (((grp < 0) AND (grp <= 0)) OR ((grp = 0) AND (grp <= 0) AND (id > '998000'::bigint)))
                    Heap Blocks: exact=14
                    Buffers: shared hit=20
                    ->  BitmapOr (actual time=0.007..0.007 rows=0 loops=1)
                          Buffers: shared hit=6
                          ->  Bitmap Index Scan on dups_grp_desc_id (actual time=0.001..0.001 rows=0 loops=1)
                                Index Cond: ((grp < 0) AND (grp <= 0))
                                Buffers: shared hit=3
                          ->  Bitmap Index Scan on dups_grp_desc_id (actual time=0.005..0.005 rows=100 loops=1)
                                Index Cond: ((grp = 0) AND (grp <= 0) AND (id > '998000'::bigint))
                                Buffers: shared hit=3
Planning:
  Buffers: shared hit=4
Planning Time: 0.078 ms
Execution Time: 0.114 ms
```

### duplicates, grp DESC (mixed) · keyset.backward · position 999900

```
Subquery Scan on source (actual time=0.005..0.073 rows=101 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.002..0.022 rows=101 loops=1)
        Buffers: shared hit=17
        ->  Index Scan Backward using dups_grp_desc_id on dups source_1 (actual time=0.002..0.015 rows=101 loops=1)
              Buffers: shared hit=17
Planning Time: 0.046 ms
Execution Time: 0.085 ms
```

