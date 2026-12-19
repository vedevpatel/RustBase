### single key · offset · position 0

```
Subquery Scan on source (actual time=0.005..0.058 rows=101 loops=1)
  Buffers: shared hit=4
  ->  Limit (actual time=0.004..0.021 rows=101 loops=1)
        Buffers: shared hit=4
        ->  Index Scan using big_pkey on big source_1 (actual time=0.004..0.015 rows=101 loops=1)
              Buffers: shared hit=4
Planning Time: 0.034 ms
Execution Time: 0.068 ms
```

### single key · keyset.forward · position 0

```
Subquery Scan on source (actual time=0.005..0.056 rows=101 loops=1)
  Buffers: shared hit=4
  ->  Limit (actual time=0.003..0.020 rows=101 loops=1)
        Buffers: shared hit=4
        ->  Index Scan using big_pkey on big source_1 (actual time=0.003..0.014 rows=101 loops=1)
              Buffers: shared hit=4
Planning Time: 0.024 ms
Execution Time: 0.065 ms
```

### single key · keyset.backward · position 0

```
Subquery Scan on source (actual time=0.005..0.054 rows=100 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.003..0.019 rows=100 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using big_pkey on big source_1 (actual time=0.003..0.013 rows=100 loops=1)
              Index Cond: (id < '101'::bigint)
              Buffers: shared hit=5
Planning:
  Buffers: shared hit=4
Planning Time: 0.036 ms
Execution Time: 0.064 ms
```

### single key · offset · position 10000

```
Subquery Scan on source (actual time=1.339..1.394 rows=101 loops=1)
  Buffers: shared hit=104
  ->  Limit (actual time=1.338..1.354 rows=101 loops=1)
        Buffers: shared hit=104
        ->  Index Scan using big_pkey on big source_1 (actual time=0.003..1.025 rows=10101 loops=1)
              Buffers: shared hit=104
Planning Time: 0.024 ms
Execution Time: 1.404 ms
```

### single key · keyset.forward · position 10000

```
Subquery Scan on source (actual time=0.008..0.061 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.006..0.022 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan using big_pkey on big source_1 (actual time=0.006..0.016 rows=101 loops=1)
              Index Cond: (id > '10000'::bigint)
              Buffers: shared hit=5
Planning:
  Buffers: shared hit=4
Planning Time: 0.040 ms
Execution Time: 0.072 ms
```

### single key · keyset.backward · position 10000

```
Subquery Scan on source (actual time=0.006..0.059 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.004..0.020 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using big_pkey on big source_1 (actual time=0.004..0.014 rows=101 loops=1)
              Index Cond: (id < '10101'::bigint)
              Buffers: shared hit=5
Planning:
  Buffers: shared hit=4
Planning Time: 0.032 ms
Execution Time: 0.069 ms
```

### single key · offset · position 100000

```
Subquery Scan on source (actual time=14.139..14.194 rows=101 loops=1)
  Buffers: shared hit=1012
  ->  Limit (actual time=14.136..14.152 rows=101 loops=1)
        Buffers: shared hit=1012
        ->  Index Scan using big_pkey on big source_1 (actual time=0.010..10.799 rows=100101 loops=1)
              Buffers: shared hit=1012
Planning Time: 0.077 ms
Execution Time: 14.211 ms
```

### single key · keyset.forward · position 100000

```
Subquery Scan on source (actual time=0.007..0.062 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.006..0.022 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan using big_pkey on big source_1 (actual time=0.006..0.016 rows=101 loops=1)
              Index Cond: (id > '100000'::bigint)
              Buffers: shared hit=5
Planning Time: 0.030 ms
Execution Time: 0.072 ms
```

### single key · keyset.backward · position 100000

```
Subquery Scan on source (actual time=0.005..0.058 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.004..0.020 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using big_pkey on big source_1 (actual time=0.004..0.014 rows=101 loops=1)
              Index Cond: (id < '100101'::bigint)
              Buffers: shared hit=5
Planning Time: 0.027 ms
Execution Time: 0.067 ms
```

### single key · offset · position 500000

```
Subquery Scan on source (actual time=71.743..71.800 rows=101 loops=1)
  Buffers: shared hit=5046
  ->  Limit (actual time=71.737..71.755 rows=101 loops=1)
        Buffers: shared hit=5046
        ->  Index Scan using big_pkey on big source_1 (actual time=0.009..55.245 rows=500101 loops=1)
              Buffers: shared hit=5046
Planning Time: 0.080 ms
Execution Time: 71.822 ms
```

### single key · keyset.forward · position 500000

```
Subquery Scan on source (actual time=0.008..0.061 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.006..0.022 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan using big_pkey on big source_1 (actual time=0.006..0.017 rows=101 loops=1)
              Index Cond: (id > '500000'::bigint)
              Buffers: shared hit=5
Planning Time: 0.031 ms
Execution Time: 0.072 ms
```

### single key · keyset.backward · position 500000

```
Subquery Scan on source (actual time=0.005..0.060 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.004..0.020 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using big_pkey on big source_1 (actual time=0.004..0.014 rows=101 loops=1)
              Index Cond: (id < '500101'::bigint)
              Buffers: shared hit=5
Planning Time: 0.028 ms
Execution Time: 0.070 ms
```

### single key · offset · position 999900

```
Subquery Scan on source (actual time=156.449..156.507 rows=100 loops=1)
  Buffers: shared hit=10087
  ->  Limit (actual time=156.438..156.457 rows=100 loops=1)
        Buffers: shared hit=10087
        ->  Index Scan using big_pkey on big source_1 (actual time=0.019..123.783 rows=1000000 loops=1)
              Buffers: shared hit=10087
Planning Time: 0.079 ms
Execution Time: 156.530 ms
```

### single key · keyset.forward · position 999900

```
Subquery Scan on source (actual time=0.004..0.061 rows=100 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.002..0.019 rows=100 loops=1)
        Buffers: shared hit=5
        ->  Index Scan using big_pkey on big source_1 (actual time=0.002..0.013 rows=100 loops=1)
              Index Cond: (id > '999900'::bigint)
              Buffers: shared hit=5
Planning:
  Buffers: shared hit=4
Planning Time: 0.036 ms
Execution Time: 0.071 ms
```

### single key · keyset.backward · position 999900

```
Subquery Scan on source (actual time=0.004..0.061 rows=101 loops=1)
  Buffers: shared hit=6
  ->  Limit (actual time=0.002..0.020 rows=101 loops=1)
        Buffers: shared hit=6
        ->  Index Scan Backward using big_pkey on big source_1 (actual time=0.002..0.015 rows=101 loops=1)
              Buffers: shared hit=6
Planning Time: 0.031 ms
Execution Time: 0.072 ms
```

### composite key · offset · position 0

```
Subquery Scan on source (actual time=0.005..0.065 rows=101 loops=1)
  Buffers: shared hit=4
  ->  Limit (actual time=0.003..0.019 rows=101 loops=1)
        Buffers: shared hit=4
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.003..0.013 rows=101 loops=1)
              Buffers: shared hit=4
Planning Time: 0.034 ms
Execution Time: 0.076 ms
```

### composite key · keyset.forward · position 0

```
Subquery Scan on source (actual time=0.005..0.066 rows=101 loops=1)
  Buffers: shared hit=4
  ->  Limit (actual time=0.003..0.020 rows=101 loops=1)
        Buffers: shared hit=4
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.003..0.014 rows=101 loops=1)
              Buffers: shared hit=4
Planning Time: 0.031 ms
Execution Time: 0.077 ms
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
Planning Time: 0.046 ms
Execution Time: 0.077 ms
```

### composite key · offset · position 10000

```
Subquery Scan on source (actual time=1.377..1.445 rows=101 loops=1)
  Buffers: shared hit=95
  ->  Limit (actual time=1.374..1.394 rows=101 loops=1)
        Buffers: shared hit=95
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.004..1.068 rows=10101 loops=1)
              Buffers: shared hit=95
Planning Time: 0.035 ms
Execution Time: 1.461 ms
```

### composite key · keyset.forward · position 10000

```
Subquery Scan on source (actual time=0.008..0.072 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.006..0.022 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.006..0.016 rows=101 loops=1)
              Index Cond: (ROW(a, b) > ROW(99, 99))
              Buffers: shared hit=5
Planning Time: 0.038 ms
Execution Time: 0.084 ms
```

### composite key · keyset.backward · position 10000

```
Subquery Scan on source (actual time=0.006..0.068 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.005..0.021 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using pair_pkey on pair source_1 (actual time=0.004..0.015 rows=101 loops=1)
              Index Cond: (ROW(a, b) < ROW(101, 0))
              Buffers: shared hit=5
Planning Time: 0.038 ms
Execution Time: 0.080 ms
```

### composite key · offset · position 100000

```
Subquery Scan on source (actual time=13.524..13.592 rows=101 loops=1)
  Buffers: shared hit=914
  ->  Limit (actual time=13.520..13.540 rows=101 loops=1)
        Buffers: shared hit=914
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.005..10.259 rows=100101 loops=1)
              Buffers: shared hit=914
Planning Time: 0.061 ms
Execution Time: 13.607 ms
```

### composite key · keyset.forward · position 100000

```
Subquery Scan on source (actual time=0.006..0.074 rows=101 loops=1)
  Buffers: shared hit=6
  ->  Limit (actual time=0.004..0.025 rows=101 loops=1)
        Buffers: shared hit=6
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.004..0.019 rows=101 loops=1)
              Index Cond: (ROW(a, b) > ROW(999, 99))
              Buffers: shared hit=6
Planning Time: 0.040 ms
Execution Time: 0.086 ms
```

### composite key · keyset.backward · position 100000

```
Subquery Scan on source (actual time=0.009..0.072 rows=101 loops=1)
  Buffers: shared hit=6
  ->  Limit (actual time=0.008..0.023 rows=101 loops=1)
        Buffers: shared hit=6
        ->  Index Scan Backward using pair_pkey on pair source_1 (actual time=0.008..0.017 rows=101 loops=1)
              Index Cond: (ROW(a, b) < ROW(1001, 0))
              Buffers: shared hit=6
Planning Time: 0.037 ms
Execution Time: 0.084 ms
```

### composite key · offset · position 500000

```
Subquery Scan on source (actual time=76.532..76.601 rows=101 loops=1)
  Buffers: shared hit=4552
  ->  Limit (actual time=76.521..76.542 rows=101 loops=1)
        Buffers: shared hit=4552
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.006..60.122 rows=500101 loops=1)
              Buffers: shared hit=4552
Planning Time: 0.067 ms
Execution Time: 76.625 ms
```

### composite key · keyset.forward · position 500000

```
Subquery Scan on source (actual time=0.006..0.069 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.004..0.020 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.004..0.014 rows=101 loops=1)
              Index Cond: (ROW(a, b) > ROW(4999, 99))
              Buffers: shared hit=5
Planning Time: 0.043 ms
Execution Time: 0.082 ms
```

### composite key · keyset.backward · position 500000

```
Subquery Scan on source (actual time=0.008..0.071 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.006..0.022 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using pair_pkey on pair source_1 (actual time=0.006..0.016 rows=101 loops=1)
              Index Cond: (ROW(a, b) < ROW(5001, 0))
              Buffers: shared hit=5
Planning Time: 0.037 ms
Execution Time: 0.083 ms
```

### composite key · offset · position 999900

```
Subquery Scan on source (actual time=134.207..134.275 rows=100 loops=1)
  Buffers: shared hit=9100
  ->  Limit (actual time=134.200..134.220 rows=100 loops=1)
        Buffers: shared hit=9100
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.009..101.246 rows=1000000 loops=1)
              Buffers: shared hit=9100
Planning Time: 0.079 ms
Execution Time: 134.299 ms
```

### composite key · keyset.forward · position 999900

```
Subquery Scan on source (actual time=0.005..0.067 rows=100 loops=1)
  Buffers: shared hit=6
  ->  Limit (actual time=0.003..0.019 rows=100 loops=1)
        Buffers: shared hit=6
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.003..0.013 rows=100 loops=1)
              Index Cond: (ROW(a, b) > ROW(9998, 99))
              Buffers: shared hit=6
Planning:
  Buffers: shared hit=4
Planning Time: 0.045 ms
Execution Time: 0.079 ms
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
Execution Time: 0.081 ms
```

### duplicates, grp ASC · offset · position 0

```
Subquery Scan on source (actual time=0.005..0.072 rows=101 loops=1)
  Buffers: shared hit=16
  ->  Limit (actual time=0.003..0.021 rows=101 loops=1)
        Buffers: shared hit=16
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.003..0.015 rows=101 loops=1)
              Buffers: shared hit=16
Planning Time: 0.048 ms
Execution Time: 0.083 ms
```

### duplicates, grp ASC · keyset.forward · position 0

```
Subquery Scan on source (actual time=0.005..0.070 rows=101 loops=1)
  Buffers: shared hit=16
  ->  Limit (actual time=0.003..0.020 rows=101 loops=1)
        Buffers: shared hit=16
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.003..0.015 rows=101 loops=1)
              Buffers: shared hit=16
Planning Time: 0.046 ms
Execution Time: 0.081 ms
```

### duplicates, grp ASC · keyset.backward · position 0

```
Subquery Scan on source (actual time=0.006..0.070 rows=100 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.004..0.021 rows=100 loops=1)
        Buffers: shared hit=17
        ->  Index Scan Backward using dups_grp_id on dups source_1 (actual time=0.004..0.015 rows=100 loops=1)
              Index Cond: (ROW(grp, id) < ROW(0, '2020'::bigint))
              Buffers: shared hit=17
Planning Time: 0.053 ms
Execution Time: 0.083 ms
```

### duplicates, grp ASC · offset · position 10000

```
Subquery Scan on source (actual time=1.559..1.629 rows=101 loops=1)
  Buffers: shared hit=1328
  ->  Limit (actual time=1.556..1.577 rows=101 loops=1)
        Buffers: shared hit=1328
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.003..1.243 rows=10101 loops=1)
              Buffers: shared hit=1328
Planning Time: 0.057 ms
Execution Time: 1.642 ms
```

### duplicates, grp ASC · keyset.forward · position 10000

```
Subquery Scan on source (actual time=0.008..0.077 rows=101 loops=1)
  Buffers: shared hit=16
  ->  Limit (actual time=0.005..0.024 rows=101 loops=1)
        Buffers: shared hit=16
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.005..0.017 rows=101 loops=1)
              Index Cond: (ROW(grp, id) > ROW(0, '200000'::bigint))
              Buffers: shared hit=16
Planning Time: 0.052 ms
Execution Time: 0.089 ms
```

### duplicates, grp ASC · keyset.backward · position 10000

```
Subquery Scan on source (actual time=0.007..0.075 rows=101 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.005..0.024 rows=101 loops=1)
        Buffers: shared hit=17
        ->  Index Scan Backward using dups_grp_id on dups source_1 (actual time=0.005..0.018 rows=101 loops=1)
              Index Cond: (ROW(grp, id) < ROW(0, '202020'::bigint))
              Buffers: shared hit=17
Planning Time: 0.049 ms
Execution Time: 0.088 ms
```

### duplicates, grp ASC · offset · position 100000

```
Subquery Scan on source (actual time=27.783..27.871 rows=101 loops=1)
  Buffers: shared hit=13139
  ->  Limit (actual time=27.773..27.813 rows=101 loops=1)
        Buffers: shared hit=13139
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.017..24.472 rows=100101 loops=1)
              Buffers: shared hit=13139
Planning Time: 0.100 ms
Execution Time: 27.895 ms
```

### duplicates, grp ASC · keyset.forward · position 100000

```
Subquery Scan on source (actual time=0.009..0.078 rows=101 loops=1)
  Buffers: shared hit=16
  ->  Limit (actual time=0.007..0.027 rows=101 loops=1)
        Buffers: shared hit=16
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.007..0.020 rows=101 loops=1)
              Index Cond: (ROW(grp, id) > ROW(1, '999981'::bigint))
              Buffers: shared hit=16
Planning Time: 0.059 ms
Execution Time: 0.092 ms
```

### duplicates, grp ASC · keyset.backward · position 100000

```
Subquery Scan on source (actual time=0.008..0.076 rows=101 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.006..0.024 rows=101 loops=1)
        Buffers: shared hit=17
        ->  Index Scan Backward using dups_grp_id on dups source_1 (actual time=0.005..0.018 rows=101 loops=1)
              Index Cond: (ROW(grp, id) < ROW(2, '2002'::bigint))
              Buffers: shared hit=17
Planning Time: 0.061 ms
Execution Time: 0.090 ms
```

### duplicates, grp ASC · offset · position 500000

```
Subquery Scan on source (actual time=142.629..142.716 rows=101 loops=1)
  Buffers: shared hit=65632
  ->  Limit (actual time=142.616..142.656 rows=101 loops=1)
        Buffers: shared hit=65632
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.012..126.014 rows=500101 loops=1)
              Buffers: shared hit=65632
Planning Time: 0.137 ms
Execution Time: 142.755 ms
```

### duplicates, grp ASC · keyset.forward · position 500000

```
Subquery Scan on source (actual time=0.006..0.077 rows=101 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.004..0.026 rows=101 loops=1)
        Buffers: shared hit=17
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.003..0.020 rows=101 loops=1)
              Index Cond: (ROW(grp, id) > ROW(9, '999989'::bigint))
              Buffers: shared hit=17
Planning Time: 0.057 ms
Execution Time: 0.090 ms
```

### duplicates, grp ASC · keyset.backward · position 500000

```
Subquery Scan on source (actual time=0.009..0.081 rows=101 loops=1)
  Buffers: shared hit=19
  ->  Limit (actual time=0.005..0.029 rows=101 loops=1)
        Buffers: shared hit=19
        ->  Index Scan Backward using dups_grp_id on dups source_1 (actual time=0.005..0.022 rows=101 loops=1)
              Index Cond: (ROW(grp, id) < ROW(10, '2010'::bigint))
              Buffers: shared hit=19
Planning Time: 0.089 ms
Execution Time: 0.099 ms
```

### duplicates, grp ASC · offset · position 999900

```
Subquery Scan on source (actual time=284.868..284.953 rows=100 loops=1)
  Buffers: shared hit=131234
  ->  Limit (actual time=284.852..284.886 rows=100 loops=1)
        Buffers: shared hit=131234
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.011..251.639 rows=1000000 loops=1)
              Buffers: shared hit=131234
Planning Time: 0.140 ms
Execution Time: 284.983 ms
```

### duplicates, grp ASC · keyset.forward · position 999900

```
Subquery Scan on source (actual time=0.008..0.077 rows=100 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.005..0.024 rows=100 loops=1)
        Buffers: shared hit=17
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.005..0.018 rows=100 loops=1)
              Index Cond: (ROW(grp, id) > ROW(19, '997999'::bigint))
              Buffers: shared hit=17
Planning Time: 0.072 ms
Execution Time: 0.092 ms
```

### duplicates, grp ASC · keyset.backward · position 999900

```
Subquery Scan on source (actual time=0.004..0.071 rows=101 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.002..0.021 rows=101 loops=1)
        Buffers: shared hit=17
        ->  Index Scan Backward using dups_grp_id on dups source_1 (actual time=0.002..0.015 rows=101 loops=1)
              Buffers: shared hit=17
Planning Time: 0.046 ms
Execution Time: 0.083 ms
```

### duplicates, grp DESC (mixed) · offset · position 0

```
Subquery Scan on source (actual time=0.006..0.072 rows=101 loops=1)
  Buffers: shared hit=16
  ->  Limit (actual time=0.004..0.021 rows=101 loops=1)
        Buffers: shared hit=16
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=0.003..0.015 rows=101 loops=1)
              Buffers: shared hit=16
Planning Time: 0.051 ms
Execution Time: 0.084 ms
```

### duplicates, grp DESC (mixed) · keyset.forward · position 0

```
Subquery Scan on source (actual time=0.008..0.075 rows=101 loops=1)
  Buffers: shared hit=16
  ->  Limit (actual time=0.005..0.023 rows=101 loops=1)
        Buffers: shared hit=16
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=0.004..0.017 rows=101 loops=1)
              Buffers: shared hit=16
Planning Time: 0.066 ms
Execution Time: 0.091 ms
```

### duplicates, grp DESC (mixed) · keyset.backward · position 0

```
Subquery Scan on source (actual time=0.209..0.272 rows=100 loops=1)
  Buffers: shared hit=30
  ->  Limit (actual time=0.205..0.220 rows=100 loops=1)
        Buffers: shared hit=30
        ->  Merge Append (actual time=0.204..0.214 rows=100 loops=1)
              Sort Key: source_2.grp, source_2.id DESC
              Buffers: shared hit=30
              ->  Limit (actual time=0.002..0.002 rows=0 loops=1)
                    Buffers: shared hit=3
                    ->  Index Scan Backward using dups_grp_desc_id on dups source_2 (actual time=0.002..0.002 rows=0 loops=1)
                          Index Cond: (grp > 19)
                          Buffers: shared hit=3
              ->  Sort (actual time=0.202..0.205 rows=100 loops=1)
                    Sort Key: source_3.grp, source_3.id DESC
                    Sort Method: quicksort  Memory: 32kB
                    Buffers: shared hit=27
                    ->  Limit (actual time=0.006..0.189 rows=100 loops=1)
                          Buffers: shared hit=27
                          ->  Index Scan Backward using dups_pkey on dups source_3 (actual time=0.006..0.183 rows=100 loops=1)
                                Index Cond: (id < '2019'::bigint)
                                Filter: (grp = 19)
                                Rows Removed by Filter: 1918
                                Buffers: shared hit=27
Planning:
  Buffers: shared hit=4
Planning Time: 0.116 ms
Execution Time: 0.295 ms
```

### duplicates, grp DESC (mixed) · offset · position 10000

```
Subquery Scan on source (actual time=1.575..1.643 rows=101 loops=1)
  Buffers: shared hit=1328
  ->  Limit (actual time=1.572..1.591 rows=101 loops=1)
        Buffers: shared hit=1328
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=0.003..1.259 rows=10101 loops=1)
              Buffers: shared hit=1328
Planning Time: 0.056 ms
Execution Time: 1.656 ms
```

### duplicates, grp DESC (mixed) · keyset.forward · position 10000

```
Subquery Scan on source (actual time=0.040..0.105 rows=101 loops=1)
  Buffers: shared hit=20
  ->  Limit (actual time=0.037..0.053 rows=101 loops=1)
        Buffers: shared hit=20
        ->  Merge Append (actual time=0.037..0.047 rows=101 loops=1)
              Sort Key: source_2.grp DESC, source_2.id
              Buffers: shared hit=20
              ->  Limit (actual time=0.004..0.005 rows=1 loops=1)
                    Buffers: shared hit=4
                    ->  Index Scan using dups_grp_desc_id on dups source_2 (actual time=0.004..0.004 rows=1 loops=1)
                          Index Cond: (grp < 19)
                          Buffers: shared hit=4
              ->  Sort (actual time=0.032..0.036 rows=101 loops=1)
                    Sort Key: source_3.grp DESC, source_3.id
                    Sort Method: quicksort  Memory: 32kB
                    Buffers: shared hit=16
                    ->  Limit (actual time=0.005..0.023 rows=101 loops=1)
                          Buffers: shared hit=16
                          ->  Index Scan using dups_grp_desc_id on dups source_3 (actual time=0.005..0.017 rows=101 loops=1)
                                Index Cond: ((grp = 19) AND (id > '199999'::bigint))
                                Buffers: shared hit=16
Planning Time: 0.096 ms
Execution Time: 0.122 ms
```

### duplicates, grp DESC (mixed) · keyset.backward · position 10000

```
Subquery Scan on source (actual time=0.190..0.254 rows=101 loops=1)
  Buffers: shared hit=30
  ->  Limit (actual time=0.187..0.202 rows=101 loops=1)
        Buffers: shared hit=30
        ->  Merge Append (actual time=0.187..0.196 rows=101 loops=1)
              Sort Key: source_2.grp, source_2.id DESC
              Buffers: shared hit=30
              ->  Limit (actual time=0.002..0.002 rows=0 loops=1)
                    Buffers: shared hit=3
                    ->  Index Scan Backward using dups_grp_desc_id on dups source_2 (actual time=0.002..0.002 rows=0 loops=1)
                          Index Cond: (grp > 19)
                          Buffers: shared hit=3
              ->  Sort (actual time=0.185..0.189 rows=101 loops=1)
                    Sort Key: source_3.grp, source_3.id DESC
                    Sort Method: quicksort  Memory: 32kB
                    Buffers: shared hit=27
                    ->  Limit (actual time=0.008..0.176 rows=101 loops=1)
                          Buffers: shared hit=27
                          ->  Index Scan Backward using dups_pkey on dups source_3 (actual time=0.008..0.170 rows=101 loops=1)
                                Index Cond: (id < '202019'::bigint)
                                Filter: (grp = 19)
                                Rows Removed by Filter: 1919
                                Buffers: shared hit=27
Planning Time: 0.086 ms
Execution Time: 0.269 ms
```

### duplicates, grp DESC (mixed) · offset · position 100000

```
Subquery Scan on source (actual time=23.263..23.333 rows=101 loops=1)
  Buffers: shared hit=13139
  ->  Limit (actual time=23.254..23.276 rows=101 loops=1)
        Buffers: shared hit=13139
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=0.009..19.964 rows=100101 loops=1)
              Buffers: shared hit=13139
Planning Time: 0.109 ms
Execution Time: 23.357 ms
```

### duplicates, grp DESC (mixed) · keyset.forward · position 100000

```
Subquery Scan on source (actual time=0.010..0.087 rows=101 loops=1)
  Buffers: shared hit=19
  ->  Limit (actual time=0.008..0.038 rows=101 loops=1)
        Buffers: shared hit=19
        ->  Merge Append (actual time=0.008..0.032 rows=101 loops=1)
              Sort Key: source_2.grp DESC, source_2.id
              Buffers: shared hit=19
              ->  Limit (actual time=0.005..0.023 rows=101 loops=1)
                    Buffers: shared hit=16
                    ->  Index Scan using dups_grp_desc_id on dups source_2 (actual time=0.005..0.017 rows=101 loops=1)
                          Index Cond: (grp < 18)
                          Buffers: shared hit=16
              ->  Sort (actual time=0.002..0.002 rows=0 loops=1)
                    Sort Key: source_3.grp DESC, source_3.id
                    Sort Method: quicksort  Memory: 25kB
                    Buffers: shared hit=3
                    ->  Limit (actual time=0.002..0.002 rows=0 loops=1)
                          Buffers: shared hit=3
                          ->  Index Scan using dups_grp_desc_id on dups source_3 (actual time=0.001..0.001 rows=0 loops=1)
                                Index Cond: ((grp = 18) AND (id > '999998'::bigint))
                                Buffers: shared hit=3
Planning:
  Buffers: shared hit=4
Planning Time: 0.101 ms
Execution Time: 0.105 ms
```

### duplicates, grp DESC (mixed) · keyset.backward · position 100000

```
Subquery Scan on source (actual time=0.203..0.268 rows=101 loops=1)
  Buffers: shared hit=31
  ->  Limit (actual time=0.200..0.218 rows=101 loops=1)
        Buffers: shared hit=31
        ->  Merge Append (actual time=0.200..0.211 rows=101 loops=1)
              Sort Key: source_2.grp, source_2.id DESC
              Buffers: shared hit=31
              ->  Limit (actual time=0.003..0.003 rows=1 loops=1)
                    Buffers: shared hit=4
                    ->  Index Scan Backward using dups_grp_desc_id on dups source_2 (actual time=0.003..0.003 rows=1 loops=1)
                          Index Cond: (grp > 17)
                          Buffers: shared hit=4
              ->  Sort (actual time=0.196..0.199 rows=100 loops=1)
                    Sort Key: source_3.grp, source_3.id DESC
                    Sort Method: quicksort  Memory: 32kB
                    Buffers: shared hit=27
                    ->  Limit (actual time=0.007..0.186 rows=100 loops=1)
                          Buffers: shared hit=27
                          ->  Index Scan Backward using dups_pkey on dups source_3 (actual time=0.007..0.180 rows=100 loops=1)
                                Index Cond: (id < '2017'::bigint)
                                Filter: (grp = 17)
                                Rows Removed by Filter: 1916
                                Buffers: shared hit=27
Planning:
  Buffers: shared hit=4
Planning Time: 0.103 ms
Execution Time: 0.285 ms
```

### duplicates, grp DESC (mixed) · offset · position 500000

```
Subquery Scan on source (actual time=128.120..128.200 rows=101 loops=1)
  Buffers: shared hit=65632
  ->  Limit (actual time=128.109..128.141 rows=101 loops=1)
        Buffers: shared hit=65632
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=0.007..111.530 rows=500101 loops=1)
              Buffers: shared hit=65632
Planning Time: 0.099 ms
Execution Time: 128.229 ms
```

### duplicates, grp DESC (mixed) · keyset.forward · position 500000

```
Subquery Scan on source (actual time=0.009..0.089 rows=101 loops=1)
  Buffers: shared hit=20
  ->  Limit (actual time=0.006..0.039 rows=101 loops=1)
        Buffers: shared hit=20
        ->  Merge Append (actual time=0.006..0.032 rows=101 loops=1)
              Sort Key: source_2.grp DESC, source_2.id
              Buffers: shared hit=20
              ->  Limit (actual time=0.003..0.024 rows=101 loops=1)
                    Buffers: shared hit=17
                    ->  Index Scan using dups_grp_desc_id on dups source_2 (actual time=0.003..0.018 rows=101 loops=1)
                          Index Cond: (grp < 10)
                          Buffers: shared hit=17
              ->  Sort (actual time=0.002..0.003 rows=0 loops=1)
                    Sort Key: source_3.grp DESC, source_3.id
                    Sort Method: quicksort  Memory: 25kB
                    Buffers: shared hit=3
                    ->  Limit (actual time=0.002..0.002 rows=0 loops=1)
                          Buffers: shared hit=3
                          ->  Index Scan using dups_grp_desc_id on dups source_3 (actual time=0.002..0.002 rows=0 loops=1)
                                Index Cond: ((grp = 10) AND (id > '999990'::bigint))
                                Buffers: shared hit=3
Planning:
  Buffers: shared hit=4
Planning Time: 0.100 ms
Execution Time: 0.107 ms
```

### duplicates, grp DESC (mixed) · keyset.backward · position 500000

```
Subquery Scan on source (actual time=0.206..0.271 rows=101 loops=1)
  Buffers: shared hit=31
  ->  Limit (actual time=0.204..0.219 rows=101 loops=1)
        Buffers: shared hit=31
        ->  Merge Append (actual time=0.203..0.213 rows=101 loops=1)
              Sort Key: source_2.grp, source_2.id DESC
              Buffers: shared hit=31
              ->  Limit (actual time=0.005..0.005 rows=1 loops=1)
                    Buffers: shared hit=4
                    ->  Index Scan Backward using dups_grp_desc_id on dups source_2 (actual time=0.005..0.005 rows=1 loops=1)
                          Index Cond: (grp > 9)
                          Buffers: shared hit=4
              ->  Sort (actual time=0.198..0.202 rows=100 loops=1)
                    Sort Key: source_3.grp, source_3.id DESC
                    Sort Method: quicksort  Memory: 32kB
                    Buffers: shared hit=27
                    ->  Limit (actual time=0.011..0.188 rows=100 loops=1)
                          Buffers: shared hit=27
                          ->  Index Scan Backward using dups_pkey on dups source_3 (actual time=0.011..0.182 rows=100 loops=1)
                                Index Cond: (id < '2009'::bigint)
                                Filter: (grp = 9)
                                Rows Removed by Filter: 1908
                                Buffers: shared hit=27
Planning:
  Buffers: shared hit=4
Planning Time: 0.099 ms
Execution Time: 0.287 ms
```

### duplicates, grp DESC (mixed) · offset · position 999900

```
Subquery Scan on source (actual time=282.133..282.219 rows=100 loops=1)
  Buffers: shared hit=131234
  ->  Limit (actual time=282.123..282.159 rows=100 loops=1)
        Buffers: shared hit=131234
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=0.007..249.024 rows=1000000 loops=1)
              Buffers: shared hit=131234
Planning Time: 0.111 ms
Execution Time: 282.245 ms
```

### duplicates, grp DESC (mixed) · keyset.forward · position 999900

```
Subquery Scan on source (actual time=0.198..0.263 rows=100 loops=1)
  Buffers: shared hit=26
  ->  Limit (actual time=0.195..0.210 rows=100 loops=1)
        Buffers: shared hit=26
        ->  Merge Append (actual time=0.194..0.204 rows=100 loops=1)
              Sort Key: source_2.grp DESC, source_2.id
              Buffers: shared hit=26
              ->  Limit (actual time=0.002..0.002 rows=0 loops=1)
                    Buffers: shared hit=3
                    ->  Index Scan using dups_grp_desc_id on dups source_2 (actual time=0.002..0.002 rows=0 loops=1)
                          Index Cond: (grp < 0)
                          Buffers: shared hit=3
              ->  Sort (actual time=0.192..0.196 rows=100 loops=1)
                    Sort Key: source_3.grp DESC, source_3.id
                    Sort Method: quicksort  Memory: 32kB
                    Buffers: shared hit=23
                    ->  Limit (actual time=0.005..0.181 rows=100 loops=1)
                          Buffers: shared hit=23
                          ->  Index Scan using dups_pkey on dups source_3 (actual time=0.005..0.176 rows=100 loops=1)
                                Index Cond: (id > '998000'::bigint)
                                Filter: (grp = 0)
                                Rows Removed by Filter: 1900
                                Buffers: shared hit=23
Planning:
  Buffers: shared hit=4
Planning Time: 0.101 ms
Execution Time: 0.280 ms
```

### duplicates, grp DESC (mixed) · keyset.backward · position 999900

```
Subquery Scan on source (actual time=0.005..0.073 rows=101 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.002..0.021 rows=101 loops=1)
        Buffers: shared hit=17
        ->  Index Scan Backward using dups_grp_desc_id on dups source_1 (actual time=0.002..0.014 rows=101 loops=1)
              Buffers: shared hit=17
Planning Time: 0.046 ms
Execution Time: 0.085 ms
```

