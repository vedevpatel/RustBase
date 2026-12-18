### single key · offset · position 0

```
Subquery Scan on source (actual time=0.005..0.059 rows=101 loops=1)
  Buffers: shared hit=4
  ->  Limit (actual time=0.004..0.020 rows=101 loops=1)
        Buffers: shared hit=4
        ->  Index Scan using big_pkey on big source_1 (actual time=0.003..0.014 rows=101 loops=1)
              Buffers: shared hit=4
Planning Time: 0.026 ms
Execution Time: 0.068 ms
```

### single key · keyset.forward · position 0

```
Subquery Scan on source (actual time=0.005..0.055 rows=101 loops=1)
  Buffers: shared hit=4
  ->  Limit (actual time=0.004..0.019 rows=101 loops=1)
        Buffers: shared hit=4
        ->  Index Scan using big_pkey on big source_1 (actual time=0.003..0.013 rows=101 loops=1)
              Buffers: shared hit=4
Planning Time: 0.025 ms
Execution Time: 0.064 ms
```

### single key · keyset.backward · position 0

```
Subquery Scan on source (actual time=0.005..0.056 rows=100 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.003..0.020 rows=100 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using big_pkey on big source_1 (actual time=0.003..0.014 rows=100 loops=1)
              Index Cond: (id < '101'::bigint)
              Buffers: shared hit=5
Planning:
  Buffers: shared hit=4
Planning Time: 0.040 ms
Execution Time: 0.066 ms
```

### single key · offset · position 10000

```
Subquery Scan on source (actual time=1.492..1.550 rows=101 loops=1)
  Buffers: shared hit=104
  ->  Limit (actual time=1.491..1.509 rows=101 loops=1)
        Buffers: shared hit=104
        ->  Index Scan using big_pkey on big source_1 (actual time=0.004..1.184 rows=10101 loops=1)
              Buffers: shared hit=104
Planning Time: 0.024 ms
Execution Time: 1.559 ms
```

### single key · keyset.forward · position 10000

```
Subquery Scan on source (actual time=0.009..0.065 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.008..0.024 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan using big_pkey on big source_1 (actual time=0.008..0.018 rows=101 loops=1)
              Index Cond: (id > '10000'::bigint)
              Buffers: shared hit=5
Planning Time: 0.027 ms
Execution Time: 0.074 ms
```

### single key · keyset.backward · position 10000

```
Subquery Scan on source (actual time=0.006..0.062 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.005..0.021 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using big_pkey on big source_1 (actual time=0.005..0.015 rows=101 loops=1)
              Index Cond: (id < '10101'::bigint)
              Buffers: shared hit=5
Planning Time: 0.026 ms
Execution Time: 0.072 ms
```

### single key · offset · position 100000

```
Subquery Scan on source (actual time=13.603..13.658 rows=101 loops=1)
  Buffers: shared hit=1012
  ->  Limit (actual time=13.599..13.615 rows=101 loops=1)
        Buffers: shared hit=1012
        ->  Index Scan using big_pkey on big source_1 (actual time=0.008..10.281 rows=100101 loops=1)
              Buffers: shared hit=1012
Planning Time: 0.055 ms
Execution Time: 13.672 ms
```

### single key · keyset.forward · position 100000

```
Subquery Scan on source (actual time=0.007..0.062 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.006..0.022 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan using big_pkey on big source_1 (actual time=0.005..0.015 rows=101 loops=1)
              Index Cond: (id > '100000'::bigint)
              Buffers: shared hit=5
Planning Time: 0.028 ms
Execution Time: 0.071 ms
```

### single key · keyset.backward · position 100000

```
Subquery Scan on source (actual time=0.006..0.059 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.004..0.020 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using big_pkey on big source_1 (actual time=0.004..0.014 rows=101 loops=1)
              Index Cond: (id < '100101'::bigint)
              Buffers: shared hit=5
Planning Time: 0.028 ms
Execution Time: 0.069 ms
```

### single key · offset · position 500000

```
Subquery Scan on source (actual time=71.250..71.306 rows=101 loops=1)
  Buffers: shared hit=5046
  ->  Limit (actual time=71.242..71.261 rows=101 loops=1)
        Buffers: shared hit=5046
        ->  Index Scan using big_pkey on big source_1 (actual time=0.010..55.043 rows=500101 loops=1)
              Buffers: shared hit=5046
Planning Time: 0.084 ms
Execution Time: 71.328 ms
```

### single key · keyset.forward · position 500000

```
Subquery Scan on source (actual time=0.010..0.065 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.009..0.026 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan using big_pkey on big source_1 (actual time=0.009..0.019 rows=101 loops=1)
              Index Cond: (id > '500000'::bigint)
              Buffers: shared hit=5
Planning Time: 0.031 ms
Execution Time: 0.076 ms
```

### single key · keyset.backward · position 500000

```
Subquery Scan on source (actual time=0.006..0.061 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.005..0.021 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using big_pkey on big source_1 (actual time=0.004..0.015 rows=101 loops=1)
              Index Cond: (id < '500101'::bigint)
              Buffers: shared hit=5
Planning Time: 0.027 ms
Execution Time: 0.070 ms
```

### single key · offset · position 999900

```
Subquery Scan on source (actual time=142.279..142.337 rows=100 loops=1)
  Buffers: shared hit=10087
  ->  Limit (actual time=142.269..142.288 rows=100 loops=1)
        Buffers: shared hit=10087
        ->  Index Scan using big_pkey on big source_1 (actual time=0.010..109.197 rows=1000000 loops=1)
              Buffers: shared hit=10087
Planning Time: 0.100 ms
Execution Time: 142.362 ms
```

### single key · keyset.forward · position 999900

```
Subquery Scan on source (actual time=0.003..0.059 rows=100 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.002..0.019 rows=100 loops=1)
        Buffers: shared hit=5
        ->  Index Scan using big_pkey on big source_1 (actual time=0.002..0.013 rows=100 loops=1)
              Index Cond: (id > '999900'::bigint)
              Buffers: shared hit=5
Planning:
  Buffers: shared hit=4
Planning Time: 0.033 ms
Execution Time: 0.069 ms
```

### single key · keyset.backward · position 999900

```
Subquery Scan on source (actual time=0.003..0.062 rows=101 loops=1)
  Buffers: shared hit=6
  ->  Limit (actual time=0.002..0.020 rows=101 loops=1)
        Buffers: shared hit=6
        ->  Index Scan Backward using big_pkey on big source_1 (actual time=0.002..0.015 rows=101 loops=1)
              Buffers: shared hit=6
Planning Time: 0.024 ms
Execution Time: 0.071 ms
```

### composite key · offset · position 0

```
Subquery Scan on source (actual time=0.006..0.068 rows=101 loops=1)
  Buffers: shared hit=4
  ->  Limit (actual time=0.004..0.021 rows=101 loops=1)
        Buffers: shared hit=4
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.004..0.015 rows=101 loops=1)
              Buffers: shared hit=4
Planning Time: 0.034 ms
Execution Time: 0.079 ms
```

### composite key · keyset.forward · position 0

```
Subquery Scan on source (actual time=0.005..0.067 rows=101 loops=1)
  Buffers: shared hit=4
  ->  Limit (actual time=0.003..0.019 rows=101 loops=1)
        Buffers: shared hit=4
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.003..0.013 rows=101 loops=1)
              Buffers: shared hit=4
Planning Time: 0.033 ms
Execution Time: 0.078 ms
```

### composite key · keyset.backward · position 0

```
Subquery Scan on source (actual time=0.005..0.066 rows=100 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.003..0.020 rows=100 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using pair_pkey on pair source_1 (actual time=0.003..0.013 rows=100 loops=1)
              Index Cond: (ROW(a, b) < ROW(1, 0))
              Buffers: shared hit=5
Planning:
  Buffers: shared hit=4
Planning Time: 0.044 ms
Execution Time: 0.078 ms
```

### composite key · offset · position 10000

```
Subquery Scan on source (actual time=1.326..1.388 rows=101 loops=1)
  Buffers: shared hit=95
  ->  Limit (actual time=1.324..1.340 rows=101 loops=1)
        Buffers: shared hit=95
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.003..0.998 rows=10101 loops=1)
              Buffers: shared hit=95
Planning Time: 0.038 ms
Execution Time: 1.401 ms
```

### composite key · keyset.forward · position 10000

```
Subquery Scan on source (actual time=0.007..0.072 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.005..0.022 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.005..0.016 rows=101 loops=1)
              Index Cond: (ROW(a, b) > ROW(99, 99))
              Buffers: shared hit=5
Planning:
  Buffers: shared hit=4
Planning Time: 0.045 ms
Execution Time: 0.083 ms
```

### composite key · keyset.backward · position 10000

```
Subquery Scan on source (actual time=0.014..0.077 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.012..0.029 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using pair_pkey on pair source_1 (actual time=0.012..0.022 rows=101 loops=1)
              Index Cond: (ROW(a, b) < ROW(101, 0))
              Buffers: shared hit=5
Planning:
  Buffers: shared hit=4
Planning Time: 0.047 ms
Execution Time: 0.089 ms
```

### composite key · offset · position 100000

```
Subquery Scan on source (actual time=13.788..13.857 rows=101 loops=1)
  Buffers: shared hit=914
  ->  Limit (actual time=13.782..13.801 rows=101 loops=1)
        Buffers: shared hit=914
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.036..10.396 rows=100101 loops=1)
              Buffers: shared hit=914
Planning Time: 0.214 ms
Execution Time: 13.893 ms
```

### composite key · keyset.forward · position 100000

```
Subquery Scan on source (actual time=0.005..0.077 rows=101 loops=1)
  Buffers: shared hit=6
  ->  Limit (actual time=0.004..0.026 rows=101 loops=1)
        Buffers: shared hit=6
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.003..0.019 rows=101 loops=1)
              Index Cond: (ROW(a, b) > ROW(999, 99))
              Buffers: shared hit=6
Planning Time: 0.039 ms
Execution Time: 0.089 ms
```

### composite key · keyset.backward · position 100000

```
Subquery Scan on source (actual time=0.010..0.072 rows=101 loops=1)
  Buffers: shared hit=6
  ->  Limit (actual time=0.008..0.024 rows=101 loops=1)
        Buffers: shared hit=6
        ->  Index Scan Backward using pair_pkey on pair source_1 (actual time=0.008..0.018 rows=101 loops=1)
              Index Cond: (ROW(a, b) < ROW(1001, 0))
              Buffers: shared hit=6
Planning Time: 0.043 ms
Execution Time: 0.085 ms
```

### composite key · offset · position 500000

```
Subquery Scan on source (actual time=68.904..68.971 rows=101 loops=1)
  Buffers: shared hit=4552
  ->  Limit (actual time=68.897..68.915 rows=101 loops=1)
        Buffers: shared hit=4552
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.009..52.211 rows=500101 loops=1)
              Buffers: shared hit=4552
Planning Time: 0.080 ms
Execution Time: 68.991 ms
```

### composite key · keyset.forward · position 500000

```
Subquery Scan on source (actual time=0.006..0.068 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.004..0.020 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.004..0.014 rows=101 loops=1)
              Index Cond: (ROW(a, b) > ROW(4999, 99))
              Buffers: shared hit=5
Planning Time: 0.044 ms
Execution Time: 0.081 ms
```

### composite key · keyset.backward · position 500000

```
Subquery Scan on source (actual time=0.009..0.071 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.007..0.023 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using pair_pkey on pair source_1 (actual time=0.007..0.017 rows=101 loops=1)
              Index Cond: (ROW(a, b) < ROW(5001, 0))
              Buffers: shared hit=5
Planning Time: 0.037 ms
Execution Time: 0.083 ms
```

### composite key · offset · position 999900

```
Subquery Scan on source (actual time=153.973..154.041 rows=100 loops=1)
  Buffers: shared hit=9100
  ->  Limit (actual time=153.961..153.981 rows=100 loops=1)
        Buffers: shared hit=9100
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.010..120.495 rows=1000000 loops=1)
              Buffers: shared hit=9100
Planning Time: 0.115 ms
Execution Time: 154.073 ms
```

### composite key · keyset.forward · position 999900

```
Subquery Scan on source (actual time=0.005..0.069 rows=100 loops=1)
  Buffers: shared hit=6
  ->  Limit (actual time=0.003..0.019 rows=100 loops=1)
        Buffers: shared hit=6
        ->  Index Scan using pair_pkey on pair source_1 (actual time=0.003..0.014 rows=100 loops=1)
              Index Cond: (ROW(a, b) > ROW(9998, 99))
              Buffers: shared hit=6
Planning:
  Buffers: shared hit=4
Planning Time: 0.045 ms
Execution Time: 0.081 ms
```

### composite key · keyset.backward · position 999900

```
Subquery Scan on source (actual time=0.005..0.071 rows=101 loops=1)
  Buffers: shared hit=7
  ->  Limit (actual time=0.003..0.022 rows=101 loops=1)
        Buffers: shared hit=7
        ->  Index Scan Backward using pair_pkey on pair source_1 (actual time=0.003..0.015 rows=101 loops=1)
              Buffers: shared hit=7
Planning Time: 0.038 ms
Execution Time: 0.083 ms
```

### duplicates, grp ASC · offset · position 0

```
Subquery Scan on source (actual time=0.005..0.073 rows=101 loops=1)
  Buffers: shared hit=16
  ->  Limit (actual time=0.003..0.021 rows=101 loops=1)
        Buffers: shared hit=16
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.003..0.015 rows=101 loops=1)
              Buffers: shared hit=16
Planning Time: 0.050 ms
Execution Time: 0.088 ms
```

### duplicates, grp ASC · keyset.forward · position 0

```
Subquery Scan on source (actual time=0.005..0.073 rows=101 loops=1)
  Buffers: shared hit=16
  ->  Limit (actual time=0.003..0.021 rows=101 loops=1)
        Buffers: shared hit=16
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.003..0.015 rows=101 loops=1)
              Buffers: shared hit=16
Planning Time: 0.046 ms
Execution Time: 0.085 ms
```

### duplicates, grp ASC · keyset.backward · position 0

```
Subquery Scan on source (actual time=0.006..0.074 rows=100 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.004..0.023 rows=100 loops=1)
        Buffers: shared hit=17
        ->  Index Scan Backward using dups_grp_id on dups source_1 (actual time=0.004..0.016 rows=100 loops=1)
              Index Cond: (ROW(grp, id) < ROW(0, '2020'::bigint))
              Buffers: shared hit=17
Planning Time: 0.051 ms
Execution Time: 0.087 ms
```

### duplicates, grp ASC · offset · position 10000

```
Subquery Scan on source (actual time=1.674..1.744 rows=101 loops=1)
  Buffers: shared hit=1328
  ->  Limit (actual time=1.671..1.690 rows=101 loops=1)
        Buffers: shared hit=1328
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.003..1.365 rows=10101 loops=1)
              Buffers: shared hit=1328
Planning Time: 0.053 ms
Execution Time: 1.757 ms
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
Execution Time: 0.089 ms
```

### duplicates, grp ASC · keyset.backward · position 10000

```
Subquery Scan on source (actual time=0.009..0.078 rows=101 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.006..0.025 rows=101 loops=1)
        Buffers: shared hit=17
        ->  Index Scan Backward using dups_grp_id on dups source_1 (actual time=0.006..0.018 rows=101 loops=1)
              Index Cond: (ROW(grp, id) < ROW(0, '202020'::bigint))
              Buffers: shared hit=17
Planning Time: 0.050 ms
Execution Time: 0.090 ms
```

### duplicates, grp ASC · offset · position 100000

```
Subquery Scan on source (actual time=23.435..23.519 rows=101 loops=1)
  Buffers: shared hit=13139
  ->  Limit (actual time=23.425..23.458 rows=101 loops=1)
        Buffers: shared hit=13139
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.007..20.140 rows=100101 loops=1)
              Buffers: shared hit=13139
Planning Time: 0.098 ms
Execution Time: 23.541 ms
```

### duplicates, grp ASC · keyset.forward · position 100000

```
Subquery Scan on source (actual time=0.008..0.075 rows=101 loops=1)
  Buffers: shared hit=16
  ->  Limit (actual time=0.005..0.023 rows=101 loops=1)
        Buffers: shared hit=16
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.005..0.018 rows=101 loops=1)
              Index Cond: (ROW(grp, id) > ROW(1, '999981'::bigint))
              Buffers: shared hit=16
Planning Time: 0.057 ms
Execution Time: 0.089 ms
```

### duplicates, grp ASC · keyset.backward · position 100000

```
Subquery Scan on source (actual time=0.007..0.073 rows=101 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.004..0.022 rows=101 loops=1)
        Buffers: shared hit=17
        ->  Index Scan Backward using dups_grp_id on dups source_1 (actual time=0.004..0.016 rows=101 loops=1)
              Index Cond: (ROW(grp, id) < ROW(2, '2002'::bigint))
              Buffers: shared hit=17
Planning Time: 0.051 ms
Execution Time: 0.085 ms
```

### duplicates, grp ASC · offset · position 500000

```
Subquery Scan on source (actual time=151.738..151.835 rows=101 loops=1)
  Buffers: shared hit=65632
  ->  Limit (actual time=151.726..151.774 rows=101 loops=1)
        Buffers: shared hit=65632
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.022..135.195 rows=500101 loops=1)
              Buffers: shared hit=65632
Planning Time: 0.136 ms
Execution Time: 151.866 ms
```

### duplicates, grp ASC · keyset.forward · position 500000

```
Subquery Scan on source (actual time=0.006..0.079 rows=101 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.004..0.028 rows=101 loops=1)
        Buffers: shared hit=17
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.004..0.022 rows=101 loops=1)
              Index Cond: (ROW(grp, id) > ROW(9, '999989'::bigint))
              Buffers: shared hit=17
Planning Time: 0.062 ms
Execution Time: 0.093 ms
```

### duplicates, grp ASC · keyset.backward · position 500000

```
Subquery Scan on source (actual time=0.005..0.077 rows=101 loops=1)
  Buffers: shared hit=19
  ->  Limit (actual time=0.003..0.025 rows=101 loops=1)
        Buffers: shared hit=19
        ->  Index Scan Backward using dups_grp_id on dups source_1 (actual time=0.003..0.019 rows=101 loops=1)
              Index Cond: (ROW(grp, id) < ROW(10, '2010'::bigint))
              Buffers: shared hit=19
Planning Time: 0.051 ms
Execution Time: 0.089 ms
```

### duplicates, grp ASC · offset · position 999900

```
Subquery Scan on source (actual time=295.581..295.666 rows=100 loops=1)
  Buffers: shared hit=131234
  ->  Limit (actual time=295.565..295.599 rows=100 loops=1)
        Buffers: shared hit=131234
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.011..262.450 rows=1000000 loops=1)
              Buffers: shared hit=131234
Planning Time: 0.148 ms
Execution Time: 295.712 ms
```

### duplicates, grp ASC · keyset.forward · position 999900

```
Subquery Scan on source (actual time=0.007..0.075 rows=100 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.005..0.023 rows=100 loops=1)
        Buffers: shared hit=17
        ->  Index Scan using dups_grp_id on dups source_1 (actual time=0.005..0.017 rows=100 loops=1)
              Index Cond: (ROW(grp, id) > ROW(19, '997999'::bigint))
              Buffers: shared hit=17
Planning Time: 0.060 ms
Execution Time: 0.088 ms
```

### duplicates, grp ASC · keyset.backward · position 999900

```
Subquery Scan on source (actual time=0.005..0.073 rows=101 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.003..0.021 rows=101 loops=1)
        Buffers: shared hit=17
        ->  Index Scan Backward using dups_grp_id on dups source_1 (actual time=0.002..0.015 rows=101 loops=1)
              Buffers: shared hit=17
Planning Time: 0.046 ms
Execution Time: 0.085 ms
```

### duplicates, grp DESC (mixed) · offset · position 0

```
Subquery Scan on source (actual time=0.007..0.073 rows=101 loops=1)
  Buffers: shared hit=16
  ->  Limit (actual time=0.005..0.023 rows=101 loops=1)
        Buffers: shared hit=16
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=0.005..0.017 rows=101 loops=1)
              Buffers: shared hit=16
Planning Time: 0.048 ms
Execution Time: 0.085 ms
```

### duplicates, grp DESC (mixed) · keyset.forward · position 0

```
Subquery Scan on source (actual time=0.005..0.071 rows=101 loops=1)
  Buffers: shared hit=16
  ->  Limit (actual time=0.003..0.021 rows=101 loops=1)
        Buffers: shared hit=16
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=0.003..0.014 rows=101 loops=1)
              Buffers: shared hit=16
Planning Time: 0.044 ms
Execution Time: 0.082 ms
```

### duplicates, grp DESC (mixed) · keyset.backward · position 0

```
Subquery Scan on source (actual time=0.048..0.107 rows=100 loops=1)
  Buffers: shared hit=19
  ->  Limit (actual time=0.045..0.054 rows=100 loops=1)
        Buffers: shared hit=19
        ->  Sort (actual time=0.045..0.049 rows=100 loops=1)
              Sort Key: source_1.grp, source_1.id DESC
              Sort Method: quicksort  Memory: 32kB
              Buffers: shared hit=19
              ->  Bitmap Heap Scan on dups source_1 (actual time=0.008..0.021 rows=100 loops=1)
                    Recheck Cond: (((grp > 19) AND (grp >= 19)) OR ((grp = 19) AND (grp >= 19) AND (id < '2019'::bigint)))
                    Heap Blocks: exact=13
                    Buffers: shared hit=19
                    ->  BitmapOr (actual time=0.006..0.007 rows=0 loops=1)
                          Buffers: shared hit=6
                          ->  Bitmap Index Scan on dups_grp_desc_id (actual time=0.001..0.001 rows=0 loops=1)
                                Index Cond: ((grp > 19) AND (grp >= 19))
                                Buffers: shared hit=3
                          ->  Bitmap Index Scan on dups_grp_desc_id (actual time=0.005..0.005 rows=100 loops=1)
                                Index Cond: ((grp = 19) AND (grp >= 19) AND (id < '2019'::bigint))
                                Buffers: shared hit=3
Planning:
  Buffers: shared hit=4
Planning Time: 0.089 ms
Execution Time: 0.125 ms
```

### duplicates, grp DESC (mixed) · offset · position 10000

```
Subquery Scan on source (actual time=1.915..1.984 rows=101 loops=1)
  Buffers: shared hit=1328
  ->  Limit (actual time=1.912..1.930 rows=101 loops=1)
        Buffers: shared hit=1328
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=0.003..1.589 rows=10101 loops=1)
              Buffers: shared hit=1328
Planning Time: 0.048 ms
Execution Time: 1.996 ms
```

### duplicates, grp DESC (mixed) · keyset.forward · position 10000

```
Subquery Scan on source (actual time=1.151..1.228 rows=101 loops=1)
  Buffers: shared hit=1328
  ->  Limit (actual time=1.147..1.170 rows=101 loops=1)
        Buffers: shared hit=1328
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=1.147..1.164 rows=101 loops=1)
              Index Cond: (grp <= 19)
              Filter: ((grp < 19) OR ((grp = 19) AND (id > '199999'::bigint)))
              Rows Removed by Filter: 10000
              Buffers: shared hit=1328
Planning Time: 0.066 ms
Execution Time: 1.243 ms
```

### duplicates, grp DESC (mixed) · keyset.backward · position 10000

```
Subquery Scan on source (actual time=4.393..4.453 rows=101 loops=1)
  Buffers: shared hit=1331
  ->  Limit (actual time=4.390..4.400 rows=101 loops=1)
        Buffers: shared hit=1331
        ->  Sort (actual time=4.390..4.393 rows=101 loops=1)
              Sort Key: source_1.grp, source_1.id DESC
              Sort Method: top-N heapsort  Memory: 40kB
              Buffers: shared hit=1331
              ->  Bitmap Heap Scan on dups source_1 (actual time=0.472..2.073 rows=10100 loops=1)
                    Recheck Cond: (((grp > 19) AND (grp >= 19)) OR ((grp = 19) AND (grp >= 19) AND (id < '202019'::bigint)))
                    Heap Blocks: exact=1287
                    Buffers: shared hit=1331
                    ->  BitmapOr (actual time=0.389..0.389 rows=0 loops=1)
                          Buffers: shared hit=44
                          ->  Bitmap Index Scan on dups_grp_desc_id (actual time=0.002..0.002 rows=0 loops=1)
                                Index Cond: ((grp > 19) AND (grp >= 19))
                                Buffers: shared hit=3
                          ->  Bitmap Index Scan on dups_grp_desc_id (actual time=0.388..0.388 rows=10100 loops=1)
                                Index Cond: ((grp = 19) AND (grp >= 19) AND (id < '202019'::bigint))
                                Buffers: shared hit=41
Planning Time: 0.079 ms
Execution Time: 4.474 ms
```

### duplicates, grp DESC (mixed) · offset · position 100000

```
Subquery Scan on source (actual time=26.852..26.949 rows=101 loops=1)
  Buffers: shared hit=13139
  ->  Limit (actual time=26.829..26.877 rows=101 loops=1)
        Buffers: shared hit=13139
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=0.010..23.560 rows=100101 loops=1)
              Buffers: shared hit=13139
Planning Time: 0.114 ms
Execution Time: 26.988 ms
```

### duplicates, grp DESC (mixed) · keyset.forward · position 100000

```
Subquery Scan on source (actual time=6.831..6.905 rows=101 loops=1)
  Buffers: shared hit=6578
  ->  Limit (actual time=6.826..6.849 rows=101 loops=1)
        Buffers: shared hit=6578
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=6.825..6.843 rows=101 loops=1)
              Index Cond: (grp <= 18)
              Filter: ((grp < 18) OR ((grp = 18) AND (id > '999998'::bigint)))
              Rows Removed by Filter: 50000
              Buffers: shared hit=6578
Planning:
  Buffers: shared hit=4
Planning Time: 0.100 ms
Execution Time: 6.923 ms
```

### duplicates, grp DESC (mixed) · keyset.backward · position 100000

```
Subquery Scan on source (actual time=14.424..14.511 rows=101 loops=1)
  Buffers: shared hit=6756
  ->  Limit (actual time=14.416..14.454 rows=101 loops=1)
        Buffers: shared hit=6756
        ->  Index Scan Backward using dups_grp_desc_id on dups source_1 (actual time=14.415..14.447 rows=101 loops=1)
              Index Cond: (grp >= 17)
              Filter: ((grp > 17) OR ((grp = 17) AND (id < '2017'::bigint)))
              Rows Removed by Filter: 49900
              Buffers: shared hit=6756
Planning:
  Buffers: shared hit=4
Planning Time: 0.129 ms
Execution Time: 14.534 ms
```

### duplicates, grp DESC (mixed) · offset · position 500000

```
Subquery Scan on source (actual time=148.491..148.572 rows=101 loops=1)
  Buffers: shared hit=65632
  ->  Limit (actual time=148.480..148.511 rows=101 loops=1)
        Buffers: shared hit=65632
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=0.009..131.913 rows=500101 loops=1)
              Buffers: shared hit=65632
Planning Time: 0.094 ms
Execution Time: 148.606 ms
```

### duplicates, grp DESC (mixed) · keyset.forward · position 500000

```
Subquery Scan on source (actual time=7.035..7.113 rows=101 loops=1)
  Buffers: shared hit=6578
  ->  Limit (actual time=7.031..7.058 rows=101 loops=1)
        Buffers: shared hit=6578
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=7.031..7.051 rows=101 loops=1)
              Index Cond: (grp <= 10)
              Filter: ((grp < 10) OR ((grp = 10) AND (id > '999990'::bigint)))
              Rows Removed by Filter: 50000
              Buffers: shared hit=6578
Planning:
  Buffers: shared hit=4
Planning Time: 0.104 ms
Execution Time: 7.130 ms
```

### duplicates, grp DESC (mixed) · keyset.backward · position 500000

```
Subquery Scan on source (actual time=8.218..8.300 rows=101 loops=1)
  Buffers: shared hit=6758
  ->  Limit (actual time=8.214..8.245 rows=101 loops=1)
        Buffers: shared hit=6758
        ->  Index Scan Backward using dups_grp_desc_id on dups source_1 (actual time=8.214..8.239 rows=101 loops=1)
              Index Cond: (grp >= 9)
              Filter: ((grp > 9) OR ((grp = 9) AND (id < '2009'::bigint)))
              Rows Removed by Filter: 49900
              Buffers: shared hit=6758
Planning:
  Buffers: shared hit=4
Planning Time: 0.115 ms
Execution Time: 8.318 ms
```

### duplicates, grp DESC (mixed) · offset · position 999900

```
Subquery Scan on source (actual time=296.317..296.398 rows=100 loops=1)
  Buffers: shared hit=131234
  ->  Limit (actual time=296.302..296.330 rows=100 loops=1)
        Buffers: shared hit=131234
        ->  Index Scan using dups_grp_desc_id on dups source_1 (actual time=0.017..263.193 rows=1000000 loops=1)
              Buffers: shared hit=131234
Planning Time: 0.153 ms
Execution Time: 296.432 ms
```

### duplicates, grp DESC (mixed) · keyset.forward · position 999900

```
Subquery Scan on source (actual time=0.035..0.096 rows=100 loops=1)
  Buffers: shared hit=20
  ->  Limit (actual time=0.032..0.041 rows=100 loops=1)
        Buffers: shared hit=20
        ->  Sort (actual time=0.032..0.036 rows=100 loops=1)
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
Planning Time: 0.080 ms
Execution Time: 0.113 ms
```

### duplicates, grp DESC (mixed) · keyset.backward · position 999900

```
Subquery Scan on source (actual time=0.005..0.076 rows=101 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.002..0.021 rows=101 loops=1)
        Buffers: shared hit=17
        ->  Index Scan Backward using dups_grp_desc_id on dups source_1 (actual time=0.002..0.015 rows=101 loops=1)
              Buffers: shared hit=17
Planning Time: 0.046 ms
Execution Time: 0.088 ms
```

