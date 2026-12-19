### id (default view) · forward · row 1000 · Single

```
Subquery Scan on source (actual time=0.005..0.086 rows=101 loops=1)
  Buffers: shared hit=6
  ->  Limit (actual time=0.003..0.027 rows=101 loops=1)
        Buffers: shared hit=6
        ->  Index Scan using t_pkey on t source_1 (actual time=0.003..0.021 rows=101 loops=1)
              Index Cond: (id > '1000'::bigint)
              Buffers: shared hit=6
Planning:
  Buffers: shared hit=4
Planning Time: 0.053 ms
Execution Time: 0.099 ms
```

### id (default view) · backward · row 1000 · Single

```
Subquery Scan on source (actual time=0.004..0.085 rows=101 loops=1)
  Buffers: shared hit=7
  ->  Limit (actual time=0.002..0.026 rows=101 loops=1)
        Buffers: shared hit=7
        ->  Index Scan Backward using t_pkey on t source_1 (actual time=0.002..0.020 rows=101 loops=1)
              Index Cond: (id < '1101'::bigint)
              Buffers: shared hit=7
Planning:
  Buffers: shared hit=4
Planning Time: 0.048 ms
Execution Time: 0.096 ms
```

### id (default view) · forward · row 500000 · Single

```
Subquery Scan on source (actual time=0.009..0.087 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.006..0.025 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan using t_pkey on t source_1 (actual time=0.006..0.019 rows=101 loops=1)
              Index Cond: (id > '500000'::bigint)
              Buffers: shared hit=5
Planning Time: 0.053 ms
Execution Time: 0.101 ms
```

### id (default view) · backward · row 500000 · Single

```
Subquery Scan on source (actual time=0.006..0.085 rows=101 loops=1)
  Buffers: shared hit=5
  ->  Limit (actual time=0.004..0.023 rows=101 loops=1)
        Buffers: shared hit=5
        ->  Index Scan Backward using t_pkey on t source_1 (actual time=0.004..0.017 rows=101 loops=1)
              Index Cond: (id < '500101'::bigint)
              Buffers: shared hit=5
Planning Time: 0.044 ms
Execution Time: 0.097 ms
```

### id (default view) · forward · row 998000 · Single

```
Subquery Scan on source (actual time=0.005..0.087 rows=101 loops=1)
  Buffers: shared hit=6
  ->  Limit (actual time=0.003..0.027 rows=101 loops=1)
        Buffers: shared hit=6
        ->  Index Scan using t_pkey on t source_1 (actual time=0.003..0.021 rows=101 loops=1)
              Index Cond: (id > '998000'::bigint)
              Buffers: shared hit=6
Planning:
  Buffers: shared hit=4
Planning Time: 0.052 ms
Execution Time: 0.100 ms
```

### id (default view) · backward · row 998000 · Single

```
Subquery Scan on source (actual time=0.004..0.088 rows=101 loops=1)
  Buffers: shared hit=7
  ->  Limit (actual time=0.002..0.027 rows=101 loops=1)
        Buffers: shared hit=7
        ->  Index Scan Backward using t_pkey on t source_1 (actual time=0.002..0.021 rows=101 loops=1)
              Index Cond: (id < '998101'::bigint)
              Buffers: shared hit=7
Planning:
  Buffers: shared hit=4
Planning Time: 0.047 ms
Execution Time: 0.100 ms
```

### grp DESC, id (mixed; index grp DESC, id) · forward · row 1000 · Single

```
Subquery Scan on source (actual time=0.126..0.234 rows=101 loops=1)
  Buffers: shared hit=213
  ->  Limit (actual time=0.123..0.155 rows=101 loops=1)
        Buffers: shared hit=213
        ->  Index Scan using t_grp_desc_id on t source_1 (actual time=0.123..0.149 rows=101 loops=1)
              Index Cond: (grp <= 19)
              Filter: ((grp < 19) OR ((grp = 19) AND (id > '19999'::bigint)))
              Rows Removed by Filter: 1000
              Buffers: shared hit=213
Planning Time: 0.076 ms
Execution Time: 0.251 ms
```

### grp DESC, id (mixed; index grp DESC, id) · forward · row 1000 · Union

```
Subquery Scan on source (actual time=0.243..0.336 rows=101 loops=1)
  Buffers: shared hit=33
  ->  Limit (actual time=0.239..0.255 rows=101 loops=1)
        Buffers: shared hit=33
        ->  Merge Append (actual time=0.239..0.249 rows=101 loops=1)
              Sort Key: source_2.grp DESC, source_2.id
              Buffers: shared hit=33
              ->  Limit (actual time=0.006..0.006 rows=1 loops=1)
                    Buffers: shared hit=4
                    ->  Index Scan using t_grp_desc_id on t source_2 (actual time=0.006..0.006 rows=1 loops=1)
                          Index Cond: (grp < 19)
                          Buffers: shared hit=4
              ->  Sort (actual time=0.233..0.236 rows=101 loops=1)
                    Sort Key: source_3.grp DESC, source_3.id
                    Sort Method: quicksort  Memory: 38kB
                    Buffers: shared hit=29
                    ->  Limit (actual time=0.007..0.218 rows=101 loops=1)
                          Buffers: shared hit=29
                          ->  Index Scan using t_pkey on t source_3 (actual time=0.007..0.211 rows=101 loops=1)
                                Index Cond: (id > '19999'::bigint)
                                Filter: (grp = 19)
                                Rows Removed by Filter: 1919
                                Buffers: shared hit=29
Planning Time: 0.206 ms
Execution Time: 0.359 ms
```

### grp DESC, id (mixed; index grp DESC, id) · backward · row 1000 · Single

```
Subquery Scan on source (actual time=0.553..0.638 rows=101 loops=1)
  Buffers: shared hit=216
  ->  Limit (actual time=0.550..0.559 rows=101 loops=1)
        Buffers: shared hit=216
        ->  Sort (actual time=0.550..0.553 rows=101 loops=1)
              Sort Key: source_1.grp, source_1.id DESC
              Sort Method: top-N heapsort  Memory: 52kB
              Buffers: shared hit=216
              ->  Bitmap Heap Scan on t source_1 (actual time=0.055..0.233 rows=1100 loops=1)
                    Recheck Cond: (((grp > 19) AND (grp >= 19)) OR ((grp = 19) AND (grp >= 19) AND (id < '22019'::bigint)))
                    Heap Blocks: exact=206
                    Buffers: shared hit=216
                    ->  BitmapOr (actual time=0.044..0.044 rows=0 loops=1)
                          Buffers: shared hit=10
                          ->  Bitmap Index Scan on t_grp_desc_id (actual time=0.001..0.001 rows=0 loops=1)
                                Index Cond: ((grp > 19) AND (grp >= 19))
                                Buffers: shared hit=3
                          ->  Bitmap Index Scan on t_grp_desc_id (actual time=0.043..0.043 rows=1100 loops=1)
                                Index Cond: ((grp = 19) AND (grp >= 19) AND (id < '22019'::bigint))
                                Buffers: shared hit=7
Planning Time: 0.081 ms
Execution Time: 0.657 ms
```

### grp DESC, id (mixed; index grp DESC, id) · backward · row 1000 · Union

```
Subquery Scan on source (actual time=0.213..0.304 rows=101 loops=1)
  Buffers: shared hit=38
  ->  Limit (actual time=0.209..0.224 rows=101 loops=1)
        Buffers: shared hit=38
        ->  Merge Append (actual time=0.209..0.218 rows=101 loops=1)
              Sort Key: source_2.grp, source_2.id DESC
              Buffers: shared hit=38
              ->  Limit (actual time=0.002..0.002 rows=0 loops=1)
                    Buffers: shared hit=3
                    ->  Index Scan Backward using t_grp_desc_id on t source_2 (actual time=0.002..0.002 rows=0 loops=1)
                          Index Cond: (grp > 19)
                          Buffers: shared hit=3
              ->  Sort (actual time=0.207..0.210 rows=101 loops=1)
                    Sort Key: source_3.grp, source_3.id DESC
                    Sort Method: quicksort  Memory: 38kB
                    Buffers: shared hit=35
                    ->  Limit (actual time=0.005..0.187 rows=101 loops=1)
                          Buffers: shared hit=35
                          ->  Index Scan Backward using t_pkey on t source_3 (actual time=0.005..0.181 rows=101 loops=1)
                                Index Cond: (id < '22019'::bigint)
                                Filter: (grp = 19)
                                Rows Removed by Filter: 1919
                                Buffers: shared hit=35
Planning Time: 0.116 ms
Execution Time: 0.324 ms
```

### grp DESC, id (mixed; index grp DESC, id) · forward · row 500000 · Single

```
Subquery Scan on source (actual time=13.937..14.061 rows=101 loops=1)
  Buffers: shared hit=10380
  ->  Limit (actual time=13.930..13.980 rows=101 loops=1)
        Buffers: shared hit=10380
        ->  Index Scan using t_grp_desc_id on t source_1 (actual time=13.929..13.973 rows=101 loops=1)
              Index Cond: (grp <= 10)
              Filter: ((grp < 10) OR ((grp = 10) AND (id > '999990'::bigint)))
              Rows Removed by Filter: 50000
              Buffers: shared hit=10380
Planning:
  Buffers: shared hit=4
Planning Time: 0.158 ms
Execution Time: 14.092 ms
```

### grp DESC, id (mixed; index grp DESC, id) · forward · row 500000 · Union

```
Subquery Scan on source (actual time=0.019..0.128 rows=101 loops=1)
  Buffers: shared hit=26
  ->  Limit (actual time=0.016..0.053 rows=101 loops=1)
        Buffers: shared hit=26
        ->  Merge Append (actual time=0.015..0.047 rows=101 loops=1)
              Sort Key: source_2.grp DESC, source_2.id
              Buffers: shared hit=26
              ->  Limit (actual time=0.004..0.029 rows=101 loops=1)
                    Buffers: shared hit=23
                    ->  Index Scan using t_grp_desc_id on t source_2 (actual time=0.004..0.023 rows=101 loops=1)
                          Index Cond: (grp < 10)
                          Buffers: shared hit=23
              ->  Sort (actual time=0.011..0.011 rows=0 loops=1)
                    Sort Key: source_3.grp DESC, source_3.id
                    Sort Method: quicksort  Memory: 25kB
                    Buffers: shared hit=3
                    ->  Limit (actual time=0.010..0.010 rows=0 loops=1)
                          Buffers: shared hit=3
                          ->  Index Scan using t_grp_desc_id on t source_3 (actual time=0.010..0.010 rows=0 loops=1)
                                Index Cond: ((grp = 10) AND (id > '999990'::bigint))
                                Buffers: shared hit=3
Planning:
  Buffers: shared hit=4
Planning Time: 0.122 ms
Execution Time: 0.152 ms
```

### grp DESC, id (mixed; index grp DESC, id) · backward · row 500000 · Single

```
Subquery Scan on source (actual time=11.932..12.053 rows=101 loops=1)
  Buffers: shared hit=10554
  ->  Limit (actual time=11.926..11.971 rows=101 loops=1)
        Buffers: shared hit=10554
        ->  Index Scan Backward using t_grp_desc_id on t source_1 (actual time=11.925..11.964 rows=101 loops=1)
              Index Cond: (grp >= 9)
              Filter: ((grp > 9) OR ((grp = 9) AND (id < '2009'::bigint)))
              Rows Removed by Filter: 49900
              Buffers: shared hit=10554
Planning:
  Buffers: shared hit=4
Planning Time: 0.134 ms
Execution Time: 12.078 ms
```

### grp DESC, id (mixed; index grp DESC, id) · backward · row 500000 · Union

```
Subquery Scan on source (actual time=0.209..0.299 rows=101 loops=1)
  Buffers: shared hit=37
  ->  Limit (actual time=0.206..0.222 rows=101 loops=1)
        Buffers: shared hit=37
        ->  Merge Append (actual time=0.206..0.216 rows=101 loops=1)
              Sort Key: source_2.grp, source_2.id DESC
              Buffers: shared hit=37
              ->  Limit (actual time=0.005..0.005 rows=1 loops=1)
                    Buffers: shared hit=4
                    ->  Index Scan Backward using t_grp_desc_id on t source_2 (actual time=0.004..0.005 rows=1 loops=1)
                          Index Cond: (grp > 9)
                          Buffers: shared hit=4
              ->  Sort (actual time=0.201..0.205 rows=100 loops=1)
                    Sort Key: source_3.grp, source_3.id DESC
                    Sort Method: quicksort  Memory: 38kB
                    Buffers: shared hit=33
                    ->  Limit (actual time=0.007..0.186 rows=100 loops=1)
                          Buffers: shared hit=33
                          ->  Index Scan Backward using t_pkey on t source_3 (actual time=0.007..0.180 rows=100 loops=1)
                                Index Cond: (id < '2009'::bigint)
                                Filter: (grp = 9)
                                Rows Removed by Filter: 1908
                                Buffers: shared hit=33
Planning:
  Buffers: shared hit=4
Planning Time: 0.121 ms
Execution Time: 0.319 ms
```

### grp DESC, id (mixed; index grp DESC, id) · forward · row 998000 · Single

```
Subquery Scan on source (actual time=0.732..0.816 rows=101 loops=1)
  Buffers: shared hit=425
  ->  Limit (actual time=0.728..0.738 rows=101 loops=1)
        Buffers: shared hit=425
        ->  Sort (actual time=0.728..0.732 rows=101 loops=1)
              Sort Key: source_1.grp DESC, source_1.id
              Sort Method: top-N heapsort  Memory: 39kB
              Buffers: shared hit=425
              ->  Bitmap Heap Scan on t source_1 (actual time=0.105..0.433 rows=2000 loops=1)
                    Recheck Cond: (((grp < 0) AND (grp <= 0)) OR ((grp = 0) AND (grp <= 0) AND (id > '960000'::bigint)))
                    Heap Blocks: exact=411
                    Buffers: shared hit=425
                    ->  BitmapOr (actual time=0.084..0.084 rows=0 loops=1)
                          Buffers: shared hit=14
                          ->  Bitmap Index Scan on t_grp_desc_id (actual time=0.003..0.003 rows=0 loops=1)
                                Index Cond: ((grp < 0) AND (grp <= 0))
                                Buffers: shared hit=3
                          ->  Bitmap Index Scan on t_grp_desc_id (actual time=0.081..0.081 rows=2000 loops=1)
                                Index Cond: ((grp = 0) AND (grp <= 0) AND (id > '960000'::bigint))
                                Buffers: shared hit=11
Planning Time: 0.085 ms
Execution Time: 0.837 ms
```

### grp DESC, id (mixed; index grp DESC, id) · forward · row 998000 · Union

```
Subquery Scan on source (actual time=0.216..0.305 rows=101 loops=1)
  Buffers: shared hit=33
  ->  Limit (actual time=0.212..0.227 rows=101 loops=1)
        Buffers: shared hit=33
        ->  Merge Append (actual time=0.212..0.221 rows=101 loops=1)
              Sort Key: source_2.grp DESC, source_2.id
              Buffers: shared hit=33
              ->  Limit (actual time=0.002..0.002 rows=0 loops=1)
                    Buffers: shared hit=3
                    ->  Index Scan using t_grp_desc_id on t source_2 (actual time=0.002..0.002 rows=0 loops=1)
                          Index Cond: (grp < 0)
                          Buffers: shared hit=3
              ->  Sort (actual time=0.210..0.213 rows=101 loops=1)
                    Sort Key: source_3.grp DESC, source_3.id
                    Sort Method: quicksort  Memory: 39kB
                    Buffers: shared hit=30
                    ->  Limit (actual time=0.008..0.197 rows=101 loops=1)
                          Buffers: shared hit=30
                          ->  Index Scan using t_pkey on t source_3 (actual time=0.008..0.191 rows=101 loops=1)
                                Index Cond: (id > '960000'::bigint)
                                Filter: (grp = 0)
                                Rows Removed by Filter: 1919
                                Buffers: shared hit=30
Planning Time: 0.110 ms
Execution Time: 0.325 ms
```

### grp DESC, id (mixed; index grp DESC, id) · backward · row 998000 · Single

```
Subquery Scan on source (actual time=0.253..0.358 rows=101 loops=1)
  Buffers: shared hit=430
  ->  Limit (actual time=0.250..0.280 rows=101 loops=1)
        Buffers: shared hit=430
        ->  Index Scan Backward using t_grp_desc_id on t source_1 (actual time=0.250..0.274 rows=101 loops=1)
              Index Cond: (grp >= 0)
              Filter: ((grp > 0) OR ((grp = 0) AND (id < '962020'::bigint)))
              Rows Removed by Filter: 1900
              Buffers: shared hit=430
Planning Time: 0.074 ms
Execution Time: 0.374 ms
```

### grp DESC, id (mixed; index grp DESC, id) · backward · row 998000 · Union

```
Subquery Scan on source (actual time=0.216..0.306 rows=101 loops=1)
  Buffers: shared hit=40
  ->  Limit (actual time=0.213..0.229 rows=101 loops=1)
        Buffers: shared hit=40
        ->  Merge Append (actual time=0.212..0.222 rows=101 loops=1)
              Sort Key: source_2.grp, source_2.id DESC
              Buffers: shared hit=40
              ->  Limit (actual time=0.005..0.005 rows=1 loops=1)
                    Buffers: shared hit=4
                    ->  Index Scan Backward using t_grp_desc_id on t source_2 (actual time=0.005..0.005 rows=1 loops=1)
                          Index Cond: (grp > 0)
                          Buffers: shared hit=4
              ->  Sort (actual time=0.207..0.210 rows=101 loops=1)
                    Sort Key: source_3.grp, source_3.id DESC
                    Sort Method: quicksort  Memory: 39kB
                    Buffers: shared hit=36
                    ->  Limit (actual time=0.006..0.193 rows=101 loops=1)
                          Buffers: shared hit=36
                          ->  Index Scan Backward using t_pkey on t source_3 (actual time=0.006..0.188 rows=101 loops=1)
                                Index Cond: (id < '962020'::bigint)
                                Filter: (grp = 0)
                                Rows Removed by Filter: 1919
                                Buffers: shared hit=36
Planning Time: 0.111 ms
Execution Time: 0.326 ms
```

### other DESC, id (mixed; only index other, id) · forward · row 1000 · Single

```
Subquery Scan on source (actual time=13.537..15.508 rows=101 loops=1)
  Buffers: shared hit=10821
  ->  Limit (actual time=13.528..15.395 rows=101 loops=1)
        Buffers: shared hit=10821
        ->  Gather Merge (actual time=13.527..15.379 rows=101 loops=1)
              Workers Planned: 2
              Workers Launched: 2
              Buffers: shared hit=10821
              ->  Incremental Sort (actual time=11.702..11.706 rows=101 loops=3)
                    Sort Key: source_1.other DESC, source_1.id
                    Presorted Key: source_1.other
                    Full-sort Groups: 1  Sort Method: quicksort  Average Memory: 34kB  Peak Memory: 34kB
                    Pre-sorted Groups: 1  Sort Method: top-N heapsort  Average Memory: 53kB  Peak Memory: 53kB
                    Buffers: shared hit=10821
                    Worker 0:  Full-sort Groups: 1  Sort Method: quicksort  Average Memory: 34kB  Peak Memory: 34kB
                      Pre-sorted Groups: 1  Sort Method: top-N heapsort  Average Memory: 53kB  Peak Memory: 53kB
                    Worker 1:  Full-sort Groups: 1  Sort Method: quicksort  Average Memory: 34kB  Peak Memory: 34kB
                      Pre-sorted Groups: 1  Sort Method: top-N heapsort  Average Memory: 53kB  Peak Memory: 53kB
                    ->  Parallel Index Scan Backward using t_other_id on t source_1 (actual time=0.012..8.084 rows=16334 loops=3)
                          Index Cond: (other <= 19)
                          Filter: ((other < 19) OR ((other = 19) AND (id > '19999'::bigint)))
                          Rows Removed by Filter: 333
                          Buffers: shared hit=10691
Planning Time: 0.156 ms
Execution Time: 15.547 ms
```

### other DESC, id (mixed; only index other, id) · forward · row 1000 · Union

```
Subquery Scan on source (actual time=13.124..14.559 rows=101 loops=1)
  Buffers: shared hit=10847
  ->  Limit (actual time=13.117..14.474 rows=101 loops=1)
        Buffers: shared hit=10847
        ->  Merge Append (actual time=13.117..14.467 rows=101 loops=1)
              Sort Key: source_2.other DESC, source_2.id
              Buffers: shared hit=10847
              ->  Limit (actual time=12.874..14.213 rows=1 loops=1)
                    Buffers: shared hit=10818
                    ->  Gather Merge (actual time=12.873..14.212 rows=1 loops=1)
                          Workers Planned: 2
                          Workers Launched: 2
                          Buffers: shared hit=10818
                          ->  Incremental Sort (actual time=10.979..10.981 rows=68 loops=3)
                                Sort Key: source_2.other DESC, source_2.id
                                Presorted Key: source_2.other
                                Full-sort Groups: 1  Sort Method: quicksort  Average Memory: 34kB  Peak Memory: 34kB
                                Pre-sorted Groups: 1  Sort Method: top-N heapsort  Average Memory: 53kB  Peak Memory: 53kB
                                Buffers: shared hit=10818
                                Worker 0:  Full-sort Groups: 1  Sort Method: quicksort  Average Memory: 34kB  Peak Memory: 34kB
                                  Pre-sorted Groups: 1  Sort Method: top-N heapsort  Average Memory: 53kB  Peak Memory: 53kB
                                Worker 1:  Full-sort Groups: 1  Sort Method: quicksort  Average Memory: 34kB  Peak Memory: 34kB
                                  Pre-sorted Groups: 1  Sort Method: top-N heapsort  Average Memory: 53kB  Peak Memory: 53kB
                                ->  Parallel Index Scan Backward using t_other_id on t source_2 (actual time=0.011..7.040 rows=16668 loops=3)
                                      Index Cond: (other < 19)
                                      Buffers: shared hit=10688
              ->  Sort (actual time=0.242..0.245 rows=101 loops=1)
                    Sort Key: source_3.other DESC, source_3.id
                    Sort Method: quicksort  Memory: 38kB
                    Buffers: shared hit=29
                    ->  Limit (actual time=0.013..0.223 rows=101 loops=1)
                          Buffers: shared hit=29
                          ->  Index Scan using t_pkey on t source_3 (actual time=0.013..0.216 rows=101 loops=1)
                                Index Cond: (id > '19999'::bigint)
                                Filter: (other = 19)
                                Rows Removed by Filter: 1919
                                Buffers: shared hit=29
Planning Time: 0.186 ms
Execution Time: 14.592 ms
```

### other DESC, id (mixed; only index other, id) · backward · row 1000 · Single

```
Subquery Scan on source (actual time=0.612..0.703 rows=101 loops=1)
  Buffers: shared hit=217
  ->  Limit (actual time=0.608..0.617 rows=101 loops=1)
        Buffers: shared hit=217
        ->  Sort (actual time=0.608..0.611 rows=101 loops=1)
              Sort Key: source_1.other, source_1.id DESC
              Sort Method: top-N heapsort  Memory: 52kB
              Buffers: shared hit=217
              ->  Bitmap Heap Scan on t source_1 (actual time=0.059..0.240 rows=1100 loops=1)
                    Recheck Cond: (((other > 19) AND (other >= 19)) OR ((other = 19) AND (other >= 19) AND (id < '22019'::bigint)))
                    Heap Blocks: exact=206
                    Buffers: shared hit=217
                    ->  BitmapOr (actual time=0.045..0.045 rows=0 loops=1)
                          Buffers: shared hit=11
                          ->  Bitmap Index Scan on t_other_id (actual time=0.002..0.002 rows=0 loops=1)
                                Index Cond: ((other > 19) AND (other >= 19))
                                Buffers: shared hit=3
                          ->  Bitmap Index Scan on t_other_id (actual time=0.043..0.043 rows=1100 loops=1)
                                Index Cond: ((other = 19) AND (other >= 19) AND (id < '22019'::bigint))
                                Buffers: shared hit=8
Planning Time: 0.100 ms
Execution Time: 0.725 ms
```

### other DESC, id (mixed; only index other, id) · backward · row 1000 · Union

```
Subquery Scan on source (actual time=0.217..0.303 rows=101 loops=1)
  Buffers: shared hit=38
  ->  Limit (actual time=0.213..0.223 rows=101 loops=1)
        Buffers: shared hit=38
        ->  Sort (actual time=0.213..0.217 rows=101 loops=1)
              Sort Key: source_2.other, source_2.id DESC
              Sort Method: quicksort  Memory: 38kB
              Buffers: shared hit=38
              ->  Append (actual time=0.007..0.200 rows=101 loops=1)
                    Buffers: shared hit=38
                    ->  Limit (actual time=0.002..0.002 rows=0 loops=1)
                          Buffers: shared hit=3
                          ->  Sort (actual time=0.002..0.002 rows=0 loops=1)
                                Sort Key: source_2.other, source_2.id DESC
                                Sort Method: quicksort  Memory: 25kB
                                Buffers: shared hit=3
                                ->  Index Scan using t_other_id on t source_2 (actual time=0.001..0.002 rows=0 loops=1)
                                      Index Cond: (other > 19)
                                      Buffers: shared hit=3
                    ->  Limit (actual time=0.005..0.192 rows=101 loops=1)
                          Buffers: shared hit=35
                          ->  Index Scan Backward using t_pkey on t source_3 (actual time=0.005..0.186 rows=101 loops=1)
                                Index Cond: (id < '22019'::bigint)
                                Filter: (other = 19)
                                Rows Removed by Filter: 1919
                                Buffers: shared hit=35
Planning Time: 0.111 ms
Execution Time: 0.323 ms
```

### other DESC, id (mixed; only index other, id) · forward · row 500000 · Single

```
Subquery Scan on source (actual time=44.623..44.708 rows=101 loops=1)
  Buffers: shared hit=21102
  ->  Limit (actual time=44.613..44.623 rows=101 loops=1)
        Buffers: shared hit=21102
        ->  Incremental Sort (actual time=44.613..44.616 rows=101 loops=1)
              Sort Key: source_1.other DESC, source_1.id
              Presorted Key: source_1.other
              Full-sort Groups: 1  Sort Method: quicksort  Average Memory: 34kB  Peak Memory: 34kB
              Pre-sorted Groups: 1  Sort Method: top-N heapsort  Average Memory: 52kB  Peak Memory: 52kB
              Buffers: shared hit=21102
              ->  Index Scan Backward using t_other_id on t source_1 (actual time=14.433..33.591 rows=50001 loops=1)
                    Index Cond: (other <= 10)
                    Filter: ((other < 10) OR ((other = 10) AND (id > '999990'::bigint)))
                    Rows Removed by Filter: 50000
                    Buffers: shared hit=21102
Planning:
  Buffers: shared hit=4
Planning Time: 0.164 ms
Execution Time: 44.741 ms
```

### other DESC, id (mixed; only index other, id) · forward · row 500000 · Union

```
Subquery Scan on source (actual time=36.012..36.108 rows=101 loops=1)
  Buffers: shared hit=10555
  ->  Limit (actual time=36.003..36.024 rows=101 loops=1)
        Buffers: shared hit=10555
        ->  Merge Append (actual time=36.002..36.018 rows=101 loops=1)
              Sort Key: source_2.other DESC, source_2.id
              Buffers: shared hit=10555
              ->  Limit (actual time=35.970..35.979 rows=101 loops=1)
                    Buffers: shared hit=10552
                    ->  Incremental Sort (actual time=35.969..35.973 rows=101 loops=1)
                          Sort Key: source_2.other DESC, source_2.id
                          Presorted Key: source_2.other
                          Full-sort Groups: 1  Sort Method: quicksort  Average Memory: 34kB  Peak Memory: 34kB
                          Pre-sorted Groups: 1  Sort Method: top-N heapsort  Average Memory: 52kB  Peak Memory: 52kB
                          Buffers: shared hit=10552
                          ->  Index Scan Backward using t_other_id on t source_2 (actual time=0.009..25.120 rows=50001 loops=1)
                                Index Cond: (other < 10)
                                Buffers: shared hit=10552
              ->  Sort (actual time=0.031..0.031 rows=0 loops=1)
                    Sort Key: source_3.other DESC, source_3.id
                    Sort Method: quicksort  Memory: 25kB
                    Buffers: shared hit=3
                    ->  Limit (actual time=0.024..0.024 rows=0 loops=1)
                          Buffers: shared hit=3
                          ->  Index Scan using t_other_id on t source_3 (actual time=0.023..0.023 rows=0 loops=1)
                                Index Cond: ((other = 10) AND (id > '999990'::bigint))
                                Buffers: shared hit=3
Planning:
  Buffers: shared hit=4
Planning Time: 0.213 ms
Execution Time: 36.141 ms
```

### other DESC, id (mixed; only index other, id) · backward · row 500000 · Single

```
Subquery Scan on source (actual time=18.501..47.864 rows=101 loops=1)
  Buffers: shared hit=20719
  ->  Limit (actual time=18.490..47.769 rows=101 loops=1)
        Buffers: shared hit=20719
        ->  Incremental Sort (actual time=18.489..47.761 rows=101 loops=1)
              Sort Key: source_1.other, source_1.id DESC
              Presorted Key: source_1.other
              Full-sort Groups: 2  Sort Methods: top-N heapsort, quicksort  Average Memory: 33kB  Peak Memory: 33kB
              Pre-sorted Groups: 2  Sort Methods: top-N heapsort, quicksort  Average Memory: 38kB  Peak Memory: 38kB
              Buffers: shared hit=20719
              ->  Index Scan using t_other_id on t source_1 (actual time=0.010..40.777 rows=50101 loops=1)
                    Index Cond: (other >= 9)
                    Filter: ((other > 9) OR ((other = 9) AND (id < '2009'::bigint)))
                    Rows Removed by Filter: 49900
                    Buffers: shared hit=20719
Planning:
  Buffers: shared hit=4
Planning Time: 0.195 ms
Execution Time: 47.903 ms
```

### other DESC, id (mixed; only index other, id) · backward · row 500000 · Union

```
Subquery Scan on source (actual time=32.589..32.691 rows=101 loops=1)
  Buffers: shared hit=10395
  ->  Limit (actual time=32.580..32.600 rows=101 loops=1)
        Buffers: shared hit=10395
        ->  Merge Append (actual time=32.579..32.593 rows=101 loops=1)
              Sort Key: source_2.other, source_2.id DESC
              Buffers: shared hit=10395
              ->  Limit (actual time=32.324..32.327 rows=1 loops=1)
                    Buffers: shared hit=10362
                    ->  Incremental Sort (actual time=32.323..32.326 rows=1 loops=1)
                          Sort Key: source_2.other, source_2.id DESC
                          Presorted Key: source_2.other
                          Full-sort Groups: 1  Sort Method: quicksort  Average Memory: 33kB  Peak Memory: 33kB
                          Pre-sorted Groups: 1  Sort Method: top-N heapsort  Average Memory: 53kB  Peak Memory: 53kB
                          Buffers: shared hit=10362
                          ->  Index Scan using t_other_id on t source_2 (actual time=0.008..22.694 rows=50001 loops=1)
                                Index Cond: (other > 9)
                                Buffers: shared hit=10362
              ->  Sort (actual time=0.253..0.257 rows=100 loops=1)
                    Sort Key: source_3.other, source_3.id DESC
                    Sort Method: quicksort  Memory: 38kB
                    Buffers: shared hit=33
                    ->  Limit (actual time=0.024..0.227 rows=100 loops=1)
                          Buffers: shared hit=33
                          ->  Index Scan Backward using t_pkey on t source_3 (actual time=0.023..0.220 rows=100 loops=1)
                                Index Cond: (id < '2009'::bigint)
                                Filter: (other = 9)
                                Rows Removed by Filter: 1908
                                Buffers: shared hit=33
Planning:
  Buffers: shared hit=4
Planning Time: 0.248 ms
Execution Time: 32.766 ms
```

### other DESC, id (mixed; only index other, id) · forward · row 998000 · Single

```
Subquery Scan on source (actual time=0.773..0.859 rows=101 loops=1)
  Buffers: shared hit=425
  ->  Limit (actual time=0.767..0.777 rows=101 loops=1)
        Buffers: shared hit=425
        ->  Sort (actual time=0.767..0.770 rows=101 loops=1)
              Sort Key: source_1.other DESC, source_1.id
              Sort Method: top-N heapsort  Memory: 39kB
              Buffers: shared hit=425
              ->  Bitmap Heap Scan on t source_1 (actual time=0.128..0.474 rows=2000 loops=1)
                    Recheck Cond: (((other < 0) AND (other <= 0)) OR ((other = 0) AND (other <= 0) AND (id > '960000'::bigint)))
                    Heap Blocks: exact=411
                    Buffers: shared hit=425
                    ->  BitmapOr (actual time=0.090..0.090 rows=0 loops=1)
                          Buffers: shared hit=14
                          ->  Bitmap Index Scan on t_other_id (actual time=0.002..0.002 rows=0 loops=1)
                                Index Cond: ((other < 0) AND (other <= 0))
                                Buffers: shared hit=3
                          ->  Bitmap Index Scan on t_other_id (actual time=0.087..0.088 rows=2000 loops=1)
                                Index Cond: ((other = 0) AND (other <= 0) AND (id > '960000'::bigint))
                                Buffers: shared hit=11
Planning Time: 0.127 ms
Execution Time: 0.885 ms
```

### other DESC, id (mixed; only index other, id) · forward · row 998000 · Union

```
Subquery Scan on source (actual time=0.226..0.310 rows=101 loops=1)
  Buffers: shared hit=33
  ->  Limit (actual time=0.223..0.232 rows=101 loops=1)
        Buffers: shared hit=33
        ->  Sort (actual time=0.223..0.226 rows=101 loops=1)
              Sort Key: source_2.other DESC, source_2.id
              Sort Method: quicksort  Memory: 39kB
              Buffers: shared hit=33
              ->  Append (actual time=0.013..0.210 rows=101 loops=1)
                    Buffers: shared hit=33
                    ->  Limit (actual time=0.002..0.002 rows=0 loops=1)
                          Buffers: shared hit=3
                          ->  Sort (actual time=0.002..0.002 rows=0 loops=1)
                                Sort Key: source_2.other DESC, source_2.id
                                Sort Method: quicksort  Memory: 25kB
                                Buffers: shared hit=3
                                ->  Index Scan Backward using t_other_id on t source_2 (actual time=0.002..0.002 rows=0 loops=1)
                                      Index Cond: (other < 0)
                                      Buffers: shared hit=3
                    ->  Limit (actual time=0.011..0.201 rows=101 loops=1)
                          Buffers: shared hit=30
                          ->  Index Scan using t_pkey on t source_3 (actual time=0.011..0.196 rows=101 loops=1)
                                Index Cond: (id > '960000'::bigint)
                                Filter: (other = 0)
                                Rows Removed by Filter: 1919
                                Buffers: shared hit=30
Planning Time: 0.111 ms
Execution Time: 0.330 ms
```

### other DESC, id (mixed; only index other, id) · backward · row 998000 · Single

```
Subquery Scan on source (actual time=11.453..13.221 rows=101 loops=1)
  Buffers: shared hit=10633
  ->  Limit (actual time=11.445..13.109 rows=101 loops=1)
        Buffers: shared hit=10633
        ->  Gather Merge (actual time=11.444..13.102 rows=101 loops=1)
              Workers Planned: 2
              Workers Launched: 2
              Buffers: shared hit=10633
              ->  Incremental Sort (actual time=9.709..9.711 rows=68 loops=3)
                    Sort Key: source_1.other, source_1.id DESC
                    Presorted Key: source_1.other
                    Full-sort Groups: 1  Sort Method: quicksort  Average Memory: 33kB  Peak Memory: 33kB
                    Pre-sorted Groups: 1  Sort Method: top-N heapsort  Average Memory: 53kB  Peak Memory: 53kB
                    Buffers: shared hit=10633
                    Worker 0:  Full-sort Groups: 1  Sort Method: quicksort  Average Memory: 34kB  Peak Memory: 34kB
                      Pre-sorted Groups: 1  Sort Method: top-N heapsort  Average Memory: 53kB  Peak Memory: 53kB
                    Worker 1:  Full-sort Groups: 1  Sort Method: quicksort  Average Memory: 33kB  Peak Memory: 33kB
                      Pre-sorted Groups: 1  Sort Method: top-N heapsort  Average Memory: 53kB  Peak Memory: 53kB
                    ->  Parallel Index Scan using t_other_id on t source_1 (actual time=0.010..6.681 rows=16034 loops=3)
                          Index Cond: (other >= 0)
                          Filter: ((other > 0) OR ((other = 0) AND (id < '962020'::bigint)))
                          Rows Removed by Filter: 633
                          Buffers: shared hit=10505
Planning Time: 0.146 ms
Execution Time: 13.249 ms
```

### other DESC, id (mixed; only index other, id) · backward · row 998000 · Union

```
Subquery Scan on source (actual time=11.640..13.025 rows=101 loops=1)
  Buffers: shared hit=10674
  ->  Limit (actual time=11.632..12.942 rows=101 loops=1)
        Buffers: shared hit=10674
        ->  Merge Append (actual time=11.632..12.935 rows=101 loops=1)
              Sort Key: source_2.other, source_2.id DESC
              Buffers: shared hit=10674
              ->  Limit (actual time=11.393..12.685 rows=1 loops=1)
                    Buffers: shared hit=10638
                    ->  Gather Merge (actual time=11.392..12.685 rows=1 loops=1)
                          Workers Planned: 2
                          Workers Launched: 2
                          Buffers: shared hit=10638
                          ->  Incremental Sort (actual time=9.579..9.582 rows=68 loops=3)
                                Sort Key: source_2.other, source_2.id DESC
                                Presorted Key: source_2.other
                                Full-sort Groups: 1  Sort Method: quicksort  Average Memory: 33kB  Peak Memory: 33kB
                                Pre-sorted Groups: 1  Sort Method: top-N heapsort  Average Memory: 53kB  Peak Memory: 53kB
                                Buffers: shared hit=10638
                                Worker 0:  Full-sort Groups: 1  Sort Method: quicksort  Average Memory: 34kB  Peak Memory: 34kB
                                  Pre-sorted Groups: 1  Sort Method: top-N heapsort  Average Memory: 53kB  Peak Memory: 53kB
                                Worker 1:  Full-sort Groups: 1  Sort Method: quicksort  Average Memory: 34kB  Peak Memory: 34kB
                                  Pre-sorted Groups: 1  Sort Method: top-N heapsort  Average Memory: 53kB  Peak Memory: 53kB
                                ->  Parallel Index Scan using t_other_id on t source_2 (actual time=0.008..6.376 rows=16668 loops=3)
                                      Index Cond: (other > 0)
                                      Buffers: shared hit=10510
              ->  Sort (actual time=0.238..0.242 rows=101 loops=1)
                    Sort Key: source_3.other, source_3.id DESC
                    Sort Method: quicksort  Memory: 39kB
                    Buffers: shared hit=36
                    ->  Limit (actual time=0.012..0.220 rows=101 loops=1)
                          Buffers: shared hit=36
                          ->  Index Scan Backward using t_pkey on t source_3 (actual time=0.011..0.213 rows=101 loops=1)
                                Index Cond: (id < '962020'::bigint)
                                Filter: (other = 0)
                                Rows Removed by Filter: 1919
                                Buffers: shared hit=36
Planning Time: 0.157 ms
Execution Time: 13.054 ms
```

### maybe ASC NULLS LAST, id (nullable; index maybe, id) · forward · row 1000 · Single

```
Subquery Scan on source (actual time=0.133..0.237 rows=101 loops=1)
  Buffers: shared hit=230
  ->  Limit (actual time=0.130..0.158 rows=101 loops=1)
        Buffers: shared hit=230
        ->  Index Scan using t_maybe_id on t source_1 (actual time=0.130..0.152 rows=101 loops=1)
              Filter: ((maybe > 0) OR (maybe IS NULL) OR ((maybe = 0) AND (id > '21660'::bigint)))
              Rows Removed by Filter: 1000
              Buffers: shared hit=230
Planning Time: 0.073 ms
Execution Time: 0.253 ms
```

### maybe ASC NULLS LAST, id (nullable; index maybe, id) · forward · row 1000 · Union

```
Subquery Scan on source (actual time=0.239..0.330 rows=101 loops=1)
  Buffers: shared hit=38
  ->  Limit (actual time=0.236..0.252 rows=101 loops=1)
        Buffers: shared hit=38
        ->  Merge Append (actual time=0.236..0.246 rows=101 loops=1)
              Sort Key: source_2.maybe, source_2.id
              Buffers: shared hit=38
              ->  Limit (actual time=0.003..0.003 rows=1 loops=1)
                    Buffers: shared hit=4
                    ->  Index Scan using t_maybe_id on t source_2 (actual time=0.003..0.003 rows=1 loops=1)
                          Index Cond: (maybe > 0)
                          Buffers: shared hit=4
              ->  Limit (actual time=0.002..0.002 rows=1 loops=1)
                    Buffers: shared hit=4
                    ->  Index Scan using t_maybe_id on t source_3 (actual time=0.002..0.002 rows=1 loops=1)
                          Index Cond: (maybe IS NULL)
                          Buffers: shared hit=4
              ->  Sort (actual time=0.230..0.233 rows=101 loops=1)
                    Sort Key: source_4.maybe, source_4.id
                    Sort Method: quicksort  Memory: 39kB
                    Buffers: shared hit=30
                    ->  Limit (actual time=0.007..0.216 rows=101 loops=1)
                          Buffers: shared hit=30
                          ->  Index Scan using t_pkey on t source_4 (actual time=0.007..0.210 rows=101 loops=1)
                                Index Cond: (id > '21660'::bigint)
                                Filter: (maybe = 0)
                                Rows Removed by Filter: 2079
                                Buffers: shared hit=30
Planning Time: 0.132 ms
Execution Time: 0.352 ms
```

### maybe ASC NULLS LAST, id (nullable; index maybe, id) · backward · row 1000 · Single

```
Subquery Scan on source (actual time=0.534..0.618 rows=101 loops=1)
  Buffers: shared hit=233
  ->  Limit (actual time=0.531..0.540 rows=101 loops=1)
        Buffers: shared hit=233
        ->  Sort (actual time=0.531..0.534 rows=101 loops=1)
              Sort Key: source_1.maybe DESC, source_1.id DESC
              Sort Method: top-N heapsort  Memory: 53kB
              Buffers: shared hit=233
              ->  Bitmap Heap Scan on t source_1 (actual time=0.051..0.230 rows=1100 loops=1)
                    Recheck Cond: ((maybe < 0) OR ((maybe = 0) AND (id < '23840'::bigint)))
                    Heap Blocks: exact=223
                    Buffers: shared hit=233
                    ->  BitmapOr (actual time=0.041..0.041 rows=0 loops=1)
                          Buffers: shared hit=10
                          ->  Bitmap Index Scan on t_maybe_id (actual time=0.001..0.001 rows=0 loops=1)
                                Index Cond: (maybe < 0)
                                Buffers: shared hit=3
                          ->  Bitmap Index Scan on t_maybe_id (actual time=0.040..0.040 rows=1100 loops=1)
                                Index Cond: ((maybe = 0) AND (id < '23840'::bigint))
                                Buffers: shared hit=7
Planning Time: 0.074 ms
Execution Time: 0.637 ms
```

### maybe ASC NULLS LAST, id (nullable; index maybe, id) · backward · row 1000 · Union

```
Subquery Scan on source (actual time=0.227..0.319 rows=101 loops=1)
  Buffers: shared hit=39
  ->  Limit (actual time=0.224..0.239 rows=101 loops=1)
        Buffers: shared hit=39
        ->  Merge Append (actual time=0.224..0.233 rows=101 loops=1)
              Sort Key: source_2.maybe DESC, source_2.id DESC
              Buffers: shared hit=39
              ->  Limit (actual time=0.002..0.002 rows=0 loops=1)
                    Buffers: shared hit=3
                    ->  Index Scan Backward using t_maybe_id on t source_2 (actual time=0.002..0.002 rows=0 loops=1)
                          Index Cond: (maybe < 0)
                          Buffers: shared hit=3
              ->  Sort (actual time=0.222..0.225 rows=101 loops=1)
                    Sort Key: source_3.maybe DESC, source_3.id DESC
                    Sort Method: quicksort  Memory: 39kB
                    Buffers: shared hit=36
                    ->  Limit (actual time=0.004..0.208 rows=101 loops=1)
                          Buffers: shared hit=36
                          ->  Index Scan Backward using t_pkey on t source_3 (actual time=0.004..0.203 rows=101 loops=1)
                                Index Cond: (id < '23840'::bigint)
                                Filter: (maybe = 0)
                                Rows Removed by Filter: 2079
                                Buffers: shared hit=36
Planning Time: 0.110 ms
Execution Time: 0.338 ms
```

### maybe ASC NULLS LAST, id (nullable; index maybe, id) · forward · row 500000 · Single

```
Subquery Scan on source (actual time=126.862..126.996 rows=101 loops=1)
  Buffers: shared hit=112057
  ->  Limit (actual time=126.852..126.905 rows=101 loops=1)
        Buffers: shared hit=112057
        ->  Index Scan using t_maybe_id on t source_1 (actual time=126.851..126.898 rows=101 loops=1)
              Filter: ((maybe > 10) OR (maybe IS NULL) OR ((maybe = 10) AND (id > '833310'::bigint)))
              Rows Removed by Filter: 500000
              Buffers: shared hit=112057
Planning Time: 0.164 ms
Execution Time: 127.027 ms
```

### maybe ASC NULLS LAST, id (nullable; index maybe, id) · forward · row 500000 · Union

```
Subquery Scan on source (actual time=0.245..0.341 rows=101 loops=1)
  Buffers: shared hit=41
  ->  Limit (actual time=0.242..0.258 rows=101 loops=1)
        Buffers: shared hit=41
        ->  Merge Append (actual time=0.242..0.253 rows=101 loops=1)
              Sort Key: source_2.maybe, source_2.id
              Buffers: shared hit=41
              ->  Limit (actual time=0.006..0.006 rows=1 loops=1)
                    Buffers: shared hit=4
                    ->  Index Scan using t_maybe_id on t source_2 (actual time=0.006..0.006 rows=1 loops=1)
                          Index Cond: (maybe > 10)
                          Buffers: shared hit=4
              ->  Limit (actual time=0.003..0.003 rows=1 loops=1)
                    Buffers: shared hit=4
                    ->  Index Scan using t_maybe_id on t source_3 (actual time=0.003..0.003 rows=1 loops=1)
                          Index Cond: (maybe IS NULL)
                          Buffers: shared hit=4
              ->  Sort (actual time=0.233..0.236 rows=101 loops=1)
                    Sort Key: source_4.maybe, source_4.id
                    Sort Method: quicksort  Memory: 39kB
                    Buffers: shared hit=33
                    ->  Limit (actual time=0.005..0.218 rows=101 loops=1)
                          Buffers: shared hit=33
                          ->  Index Scan using t_pkey on t source_4 (actual time=0.005..0.212 rows=101 loops=1)
                                Index Cond: (id > '833310'::bigint)
                                Filter: (maybe = 10)
                                Rows Removed by Filter: 2079
                                Buffers: shared hit=33
Planning Time: 0.143 ms
Execution Time: 0.365 ms
```

### maybe ASC NULLS LAST, id (nullable; index maybe, id) · backward · row 500000 · Single

```
Subquery Scan on source (actual time=158.089..158.221 rows=101 loops=1)
  Buffers: shared hit=107206
  ->  Limit (actual time=158.079..158.130 rows=101 loops=1)
        Buffers: shared hit=107206
        ->  Index Scan Backward using t_maybe_id on t source_1 (actual time=158.078..158.123 rows=101 loops=1)
              Filter: ((maybe < 10) OR ((maybe = 10) AND (id < '835490'::bigint)))
              Rows Removed by Filter: 499900
              Buffers: shared hit=107206
Planning Time: 0.169 ms
Execution Time: 158.251 ms
```

### maybe ASC NULLS LAST, id (nullable; index maybe, id) · backward · row 500000 · Union

```
Subquery Scan on source (actual time=0.254..0.348 rows=101 loops=1)
  Buffers: shared hit=43
  ->  Limit (actual time=0.251..0.267 rows=101 loops=1)
        Buffers: shared hit=43
        ->  Merge Append (actual time=0.250..0.260 rows=101 loops=1)
              Sort Key: source_2.maybe DESC, source_2.id DESC
              Buffers: shared hit=43
              ->  Limit (actual time=0.005..0.005 rows=1 loops=1)
                    Buffers: shared hit=4
                    ->  Index Scan Backward using t_maybe_id on t source_2 (actual time=0.005..0.005 rows=1 loops=1)
                          Index Cond: (maybe < 10)
                          Buffers: shared hit=4
              ->  Sort (actual time=0.245..0.248 rows=101 loops=1)
                    Sort Key: source_3.maybe DESC, source_3.id DESC
                    Sort Method: quicksort  Memory: 39kB
                    Buffers: shared hit=39
                    ->  Limit (actual time=0.009..0.231 rows=101 loops=1)
                          Buffers: shared hit=39
                          ->  Index Scan Backward using t_pkey on t source_3 (actual time=0.009..0.225 rows=101 loops=1)
                                Index Cond: (id < '835490'::bigint)
                                Filter: (maybe = 10)
                                Rows Removed by Filter: 2079
                                Buffers: shared hit=39
Planning Time: 0.119 ms
Execution Time: 0.368 ms
```

### maybe ASC NULLS LAST, id (nullable; index maybe, id) · forward · row 998000 · Single

```
Subquery Scan on source (actual time=0.008..0.102 rows=101 loops=1)
  Buffers: shared hit=19
  ->  Limit (actual time=0.005..0.030 rows=101 loops=1)
        Buffers: shared hit=19
        ->  Index Scan using t_maybe_id on t source_1 (actual time=0.004..0.024 rows=101 loops=1)
              Index Cond: ((maybe IS NULL) AND (id > '973999'::bigint))
              Buffers: shared hit=19
Planning Time: 0.072 ms
Execution Time: 0.118 ms
```

### maybe ASC NULLS LAST, id (nullable; index maybe, id) · forward · row 998000 · Union

```
Subquery Scan on source (actual time=0.013..0.111 rows=101 loops=1)
  Buffers: shared hit=19
  ->  Limit (actual time=0.007..0.035 rows=101 loops=1)
        Buffers: shared hit=19
        ->  Index Scan using t_maybe_id on t source_1 (actual time=0.007..0.029 rows=101 loops=1)
              Index Cond: ((maybe IS NULL) AND (id > '973999'::bigint))
              Buffers: shared hit=19
Planning Time: 0.106 ms
Execution Time: 0.132 ms
```

### maybe ASC NULLS LAST, id (nullable; index maybe, id) · backward · row 998000 · Single

```
Subquery Scan on source (actual time=0.212..0.312 rows=101 loops=1)
  Buffers: shared hit=287
  ->  Limit (actual time=0.208..0.234 rows=101 loops=1)
        Buffers: shared hit=287
        ->  Index Scan Backward using t_maybe_id on t source_1 (actual time=0.208..0.228 rows=101 loops=1)
              Filter: ((maybe IS NOT NULL) OR ((maybe IS NULL) AND (id < '975312'::bigint)))
              Rows Removed by Filter: 1900
              Buffers: shared hit=287
Planning Time: 0.074 ms
Execution Time: 0.328 ms
```

### maybe ASC NULLS LAST, id (nullable; index maybe, id) · backward · row 998000 · Union

```
Subquery Scan on source (actual time=0.011..0.121 rows=101 loops=1)
  Buffers: shared hit=23
  ->  Limit (actual time=0.008..0.045 rows=101 loops=1)
        Buffers: shared hit=23
        ->  Merge Append (actual time=0.008..0.039 rows=101 loops=1)
              Sort Key: source_2.maybe DESC, source_2.id DESC
              Buffers: shared hit=23
              ->  Limit (actual time=0.005..0.005 rows=1 loops=1)
                    Buffers: shared hit=4
                    ->  Index Scan Backward using t_maybe_id on t source_2 (actual time=0.004..0.004 rows=1 loops=1)
                          Index Cond: (maybe IS NOT NULL)
                          Buffers: shared hit=4
              ->  Limit (actual time=0.003..0.028 rows=101 loops=1)
                    Buffers: shared hit=19
                    ->  Index Scan Backward using t_maybe_id on t source_3 (actual time=0.003..0.022 rows=101 loops=1)
                          Index Cond: ((maybe IS NULL) AND (id < '975312'::bigint))
                          Buffers: shared hit=19
Planning Time: 0.144 ms
Execution Time: 0.141 ms
```

### maybe DESC NULLS LAST, id (mixed, nullable; no matching index) · forward · row 1000 · Single

```
Subquery Scan on source (actual time=94.588..96.705 rows=101 loops=1)
  Buffers: shared hit=10294
  ->  Limit (actual time=94.561..96.577 rows=101 loops=1)
        Buffers: shared hit=10294
        ->  Gather Merge (actual time=94.561..96.569 rows=101 loops=1)
              Workers Planned: 2
              Workers Launched: 2
              Buffers: shared hit=10294
              ->  Sort (actual time=92.676..92.679 rows=79 loops=3)
                    Sort Key: source_1.maybe DESC NULLS LAST, source_1.id
                    Sort Method: top-N heapsort  Memory: 48kB
                    Buffers: shared hit=10294
                    Worker 0:  Sort Method: top-N heapsort  Memory: 48kB
                    Worker 1:  Sort Method: top-N heapsort  Memory: 48kB
                    ->  Parallel Seq Scan on t source_1 (actual time=0.005..47.728 rows=333000 loops=3)
                          Filter: ((maybe < 19) OR (maybe IS NULL) OR ((maybe = 19) AND (id > '21679'::bigint)))
                          Rows Removed by Filter: 333
                          Buffers: shared hit=10166
Planning Time: 0.183 ms
Execution Time: 96.734 ms
```

### maybe DESC NULLS LAST, id (mixed, nullable; no matching index) · forward · row 1000 · Union

```
Subquery Scan on source (actual time=113.974..115.854 rows=101 loops=1)
  Buffers: shared hit=20876
  ->  Limit (actual time=113.966..115.758 rows=101 loops=1)
        Buffers: shared hit=20876
        ->  Merge Append (actual time=113.965..115.750 rows=101 loops=1)
              Sort Key: source_2.maybe DESC NULLS LAST, source_2.id
              Buffers: shared hit=20876
              ->  Limit (actual time=93.835..93.859 rows=1 loops=1)
                    Buffers: shared hit=10294
                    ->  Gather Merge (actual time=93.835..93.858 rows=1 loops=1)
                          Workers Planned: 2
                          Workers Launched: 2
                          Buffers: shared hit=10294
                          ->  Sort (actual time=91.782..91.785 rows=68 loops=3)
                                Sort Key: source_2.maybe DESC NULLS LAST, source_2.id
                                Sort Method: top-N heapsort  Memory: 48kB
                                Buffers: shared hit=10294
                                Worker 0:  Sort Method: top-N heapsort  Memory: 48kB
                                Worker 1:  Sort Method: top-N heapsort  Memory: 49kB
                                ->  Parallel Seq Scan on t source_2 (actual time=0.005..49.363 rows=292308 loops=3)
                                      Filter: (maybe < 19)
                                      Rows Removed by Filter: 41025
                                      Buffers: shared hit=10166
              ->  Limit (actual time=19.815..21.563 rows=1 loops=1)
                    Buffers: shared hit=10552
                    ->  Gather Merge (actual time=19.814..21.562 rows=1 loops=1)
                          Workers Planned: 2
                          Workers Launched: 2
                          Buffers: shared hit=10552
                          ->  Sort (actual time=17.493..17.497 rows=68 loops=3)
                                Sort Key: source_3.maybe DESC NULLS LAST, source_3.id
                                Sort Method: top-N heapsort  Memory: 32kB
                                Buffers: shared hit=10552
                                Worker 0:  Sort Method: top-N heapsort  Memory: 32kB
                                Worker 1:  Sort Method: top-N heapsort  Memory: 32kB
                                ->  Parallel Bitmap Heap Scan on t source_3 (actual time=2.368..13.158 rows=25641 loops=3)
                                      Recheck Cond: (maybe IS NULL)
                                      Heap Blocks: exact=4457
                                      Buffers: shared hit=10464
                                      ->  Bitmap Index Scan on t_maybe_id (actual time=2.969..2.969 rows=76923 loops=1)
                                            Index Cond: (maybe IS NULL)
                                            Buffers: shared hit=298
              ->  Sort (actual time=0.313..0.317 rows=101 loops=1)
                    Sort Key: source_4.maybe DESC NULLS LAST, source_4.id
                    Sort Method: quicksort  Memory: 39kB
                    Buffers: shared hit=30
                    ->  Limit (actual time=0.017..0.293 rows=101 loops=1)
                          Buffers: shared hit=30
                          ->  Index Scan using t_pkey on t source_4 (actual time=0.016..0.274 rows=101 loops=1)
                                Index Cond: (id > '21679'::bigint)
                                Filter: (maybe = 19)
                                Rows Removed by Filter: 2079
                                Buffers: shared hit=30
Planning Time: 0.272 ms
Execution Time: 115.902 ms
```

### maybe DESC NULLS LAST, id (mixed, nullable; no matching index) · backward · row 1000 · Single

```
Subquery Scan on source (actual time=0.699..0.798 rows=101 loops=1)
  Buffers: shared hit=234
  ->  Limit (actual time=0.695..0.705 rows=101 loops=1)
        Buffers: shared hit=234
        ->  Sort (actual time=0.695..0.698 rows=101 loops=1)
              Sort Key: source_1.maybe NULLS FIRST, source_1.id DESC
              Sort Method: top-N heapsort  Memory: 53kB
              Buffers: shared hit=234
              ->  Bitmap Heap Scan on t source_1 (actual time=0.062..0.272 rows=1100 loops=1)
                    Recheck Cond: ((maybe > 19) OR ((maybe = 19) AND (id < '23859'::bigint)))
                    Heap Blocks: exact=223
                    Buffers: shared hit=234
                    ->  BitmapOr (actual time=0.051..0.051 rows=0 loops=1)
                          Buffers: shared hit=11
                          ->  Bitmap Index Scan on t_maybe_id (actual time=0.002..0.002 rows=0 loops=1)
                                Index Cond: (maybe > 19)
                                Buffers: shared hit=3
                          ->  Bitmap Index Scan on t_maybe_id (actual time=0.049..0.049 rows=1100 loops=1)
                                Index Cond: ((maybe = 19) AND (id < '23859'::bigint))
                                Buffers: shared hit=8
Planning Time: 0.088 ms
Execution Time: 0.820 ms
```

### maybe DESC NULLS LAST, id (mixed, nullable; no matching index) · backward · row 1000 · Union

```
Subquery Scan on source (actual time=0.271..0.371 rows=101 loops=1)
  Buffers: shared hit=39
  ->  Limit (actual time=0.267..0.278 rows=101 loops=1)
        Buffers: shared hit=39
        ->  Sort (actual time=0.266..0.270 rows=101 loops=1)
              Sort Key: source_2.maybe NULLS FIRST, source_2.id DESC
              Sort Method: quicksort  Memory: 39kB
              Buffers: shared hit=39
              ->  Append (actual time=0.008..0.252 rows=101 loops=1)
                    Buffers: shared hit=39
                    ->  Limit (actual time=0.002..0.003 rows=0 loops=1)
                          Buffers: shared hit=3
                          ->  Sort (actual time=0.002..0.002 rows=0 loops=1)
                                Sort Key: source_2.maybe NULLS FIRST, source_2.id DESC
                                Sort Method: quicksort  Memory: 25kB
                                Buffers: shared hit=3
                                ->  Index Scan using t_maybe_id on t source_2 (actual time=0.002..0.002 rows=0 loops=1)
                                      Index Cond: (maybe > 19)
                                      Buffers: shared hit=3
                    ->  Limit (actual time=0.005..0.242 rows=101 loops=1)
                          Buffers: shared hit=36
                          ->  Index Scan Backward using t_pkey on t source_3 (actual time=0.005..0.235 rows=101 loops=1)
                                Index Cond: (id < '23859'::bigint)
                                Filter: (maybe = 19)
                                Rows Removed by Filter: 2079
                                Buffers: shared hit=36
Planning Time: 0.131 ms
Execution Time: 0.395 ms
```

### maybe DESC NULLS LAST, id (mixed, nullable; no matching index) · forward · row 500000 · Single

```
Subquery Scan on source (actual time=64.286..66.324 rows=101 loops=1)
  Buffers: shared hit=10294
  ->  Limit (actual time=64.277..66.200 rows=101 loops=1)
        Buffers: shared hit=10294
        ->  Gather Merge (actual time=64.276..66.193 rows=101 loops=1)
              Workers Planned: 2
              Workers Launched: 2
              Buffers: shared hit=10294
              ->  Sort (actual time=62.716..62.719 rows=80 loops=3)
                    Sort Key: source_1.maybe DESC NULLS LAST, source_1.id
                    Sort Method: top-N heapsort  Memory: 47kB
                    Buffers: shared hit=10294
                    Worker 0:  Sort Method: top-N heapsort  Memory: 47kB
                    Worker 1:  Sort Method: top-N heapsort  Memory: 47kB
                    ->  Parallel Seq Scan on t source_1 (actual time=0.005..39.219 rows=166667 loops=3)
                          Filter: ((maybe < 9) OR (maybe IS NULL) OR ((maybe = 9) AND (id > '833329'::bigint)))
                          Rows Removed by Filter: 166667
                          Buffers: shared hit=10166
Planning Time: 0.134 ms
Execution Time: 66.351 ms
```

### maybe DESC NULLS LAST, id (mixed, nullable; no matching index) · forward · row 500000 · Union

```
Subquery Scan on source (actual time=77.356..79.162 rows=101 loops=1)
  Buffers: shared hit=20879
  ->  Limit (actual time=77.347..79.061 rows=101 loops=1)
        Buffers: shared hit=20879
        ->  Merge Append (actual time=77.346..79.055 rows=101 loops=1)
              Sort Key: source_2.maybe DESC NULLS LAST, source_2.id
              Buffers: shared hit=20879
              ->  Limit (actual time=57.501..57.526 rows=1 loops=1)
                    Buffers: shared hit=10294
                    ->  Gather Merge (actual time=57.501..57.525 rows=1 loops=1)
                          Workers Planned: 2
                          Workers Launched: 2
                          Buffers: shared hit=10294
                          ->  Sort (actual time=55.537..55.540 rows=68 loops=3)
                                Sort Key: source_2.maybe DESC NULLS LAST, source_2.id
                                Sort Method: top-N heapsort  Memory: 48kB
                                Buffers: shared hit=10294
                                Worker 0:  Sort Method: top-N heapsort  Memory: 48kB
                                Worker 1:  Sort Method: top-N heapsort  Memory: 48kB
                                ->  Parallel Seq Scan on t source_2 (actual time=0.005..34.971 rows=138462 loops=3)
                                      Filter: (maybe < 9)
                                      Rows Removed by Filter: 194872
                                      Buffers: shared hit=10166
              ->  Limit (actual time=19.486..21.155 rows=1 loops=1)
                    Buffers: shared hit=10552
                    ->  Gather Merge (actual time=19.485..21.154 rows=1 loops=1)
                          Workers Planned: 2
                          Workers Launched: 2
                          Buffers: shared hit=10552
                          ->  Sort (actual time=17.314..17.317 rows=68 loops=3)
                                Sort Key: source_3.maybe DESC NULLS LAST, source_3.id
                                Sort Method: top-N heapsort  Memory: 32kB
                                Buffers: shared hit=10552
                                Worker 0:  Sort Method: top-N heapsort  Memory: 32kB
                                Worker 1:  Sort Method: top-N heapsort  Memory: 32kB
                                ->  Parallel Bitmap Heap Scan on t source_3 (actual time=2.395..12.854 rows=25641 loops=3)
                                      Recheck Cond: (maybe IS NULL)
                                      Heap Blocks: exact=4458
                                      Buffers: shared hit=10464
                                      ->  Bitmap Index Scan on t_maybe_id (actual time=2.901..2.901 rows=76923 loops=1)
                                            Index Cond: (maybe IS NULL)
                                            Buffers: shared hit=298
              ->  Sort (actual time=0.357..0.362 rows=101 loops=1)
                    Sort Key: source_4.maybe DESC NULLS LAST, source_4.id
                    Sort Method: quicksort  Memory: 39kB
                    Buffers: shared hit=33
                    ->  Limit (actual time=0.013..0.335 rows=101 loops=1)
                          Buffers: shared hit=33
                          ->  Index Scan using t_pkey on t source_4 (actual time=0.013..0.328 rows=101 loops=1)
                                Index Cond: (id > '833329'::bigint)
                                Filter: (maybe = 9)
                                Rows Removed by Filter: 2079
                                Buffers: shared hit=33
Planning Time: 0.240 ms
Execution Time: 79.207 ms
```

### maybe DESC NULLS LAST, id (mixed, nullable; no matching index) · backward · row 500000 · Single

```
Subquery Scan on source (actual time=69.811..71.706 rows=101 loops=1)
  Buffers: shared hit=10292
  ->  Limit (actual time=69.786..71.580 rows=101 loops=1)
        Buffers: shared hit=10292
        ->  Gather Merge (actual time=69.785..71.567 rows=101 loops=1)
              Workers Planned: 2
              Workers Launched: 2
              Buffers: shared hit=10292
              ->  Sort (actual time=68.033..68.036 rows=80 loops=3)
                    Sort Key: source_1.maybe NULLS FIRST, source_1.id DESC
                    Sort Method: top-N heapsort  Memory: 49kB
                    Buffers: shared hit=10292
                    Worker 0:  Sort Method: top-N heapsort  Memory: 49kB
                    Worker 1:  Sort Method: top-N heapsort  Memory: 49kB
                    ->  Parallel Seq Scan on t source_1 (actual time=0.006..40.861 rows=166700 loops=3)
                          Filter: ((maybe > 9) OR ((maybe = 9) AND (id < '835509'::bigint)))
                          Rows Removed by Filter: 166633
                          Buffers: shared hit=10166
Planning Time: 0.147 ms
Execution Time: 71.735 ms
```

### maybe DESC NULLS LAST, id (mixed, nullable; no matching index) · backward · row 500000 · Union

```
Subquery Scan on source (actual time=64.989..67.229 rows=101 loops=1)
  Buffers: shared hit=10331
  ->  Limit (actual time=64.979..67.112 rows=101 loops=1)
        Buffers: shared hit=10331
        ->  Merge Append (actual time=64.979..67.105 rows=101 loops=1)
              Sort Key: source_2.maybe NULLS FIRST, source_2.id DESC
              Buffers: shared hit=10331
              ->  Limit (actual time=64.604..66.714 rows=1 loops=1)
                    Buffers: shared hit=10292
                    ->  Gather Merge (actual time=64.603..66.713 rows=1 loops=1)
                          Workers Planned: 2
                          Workers Launched: 2
                          Buffers: shared hit=10292
                          ->  Sort (actual time=62.784..62.787 rows=68 loops=3)
                                Sort Key: source_2.maybe NULLS FIRST, source_2.id DESC
                                Sort Method: top-N heapsort  Memory: 49kB
                                Buffers: shared hit=10292
                                Worker 0:  Sort Method: top-N heapsort  Memory: 49kB
                                Worker 1:  Sort Method: top-N heapsort  Memory: 49kB
                                ->  Parallel Seq Scan on t source_2 (actual time=0.005..36.267 rows=153846 loops=3)
                                      Filter: (maybe > 9)
                                      Rows Removed by Filter: 179487
                                      Buffers: shared hit=10166
              ->  Sort (actual time=0.373..0.379 rows=101 loops=1)
                    Sort Key: source_3.maybe NULLS FIRST, source_3.id DESC
                    Sort Method: quicksort  Memory: 39kB
                    Buffers: shared hit=39
                    ->  Limit (actual time=0.029..0.347 rows=101 loops=1)
                          Buffers: shared hit=39
                          ->  Index Scan Backward using t_pkey on t source_3 (actual time=0.029..0.340 rows=101 loops=1)
                                Index Cond: (id < '835509'::bigint)
                                Filter: (maybe = 9)
                                Rows Removed by Filter: 2079
                                Buffers: shared hit=39
Planning Time: 0.203 ms
Execution Time: 67.269 ms
```

### maybe DESC NULLS LAST, id (mixed, nullable; no matching index) · forward · row 998000 · Single

```
Subquery Scan on source (actual time=2.831..2.912 rows=101 loops=1)
  Buffers: shared hit=342
  ->  Limit (actual time=2.827..2.836 rows=101 loops=1)
        Buffers: shared hit=342
        ->  Sort (actual time=2.827..2.830 rows=101 loops=1)
              Sort Key: source_1.maybe DESC NULLS LAST, source_1.id
              Sort Method: top-N heapsort  Memory: 39kB
              Buffers: shared hit=342
              ->  Index Scan using t_pkey on t source_1 (actual time=0.008..2.523 rows=2000 loops=1)
                    Index Cond: (id > '973999'::bigint)
                    Filter: (maybe IS NULL)
                    Rows Removed by Filter: 24001
                    Buffers: shared hit=342
Planning Time: 0.084 ms
Execution Time: 2.929 ms
```

### maybe DESC NULLS LAST, id (mixed, nullable; no matching index) · forward · row 998000 · Union

```
Subquery Scan on source (actual time=2.682..2.762 rows=101 loops=1)
  Buffers: shared hit=342
  ->  Limit (actual time=2.679..2.688 rows=101 loops=1)
        Buffers: shared hit=342
        ->  Sort (actual time=2.679..2.682 rows=101 loops=1)
              Sort Key: source_1.maybe DESC NULLS LAST, source_1.id
              Sort Method: top-N heapsort  Memory: 39kB
              Buffers: shared hit=342
              ->  Index Scan using t_pkey on t source_1 (actual time=0.007..2.380 rows=2000 loops=1)
                    Index Cond: (id > '973999'::bigint)
                    Filter: (maybe IS NULL)
                    Rows Removed by Filter: 24001
                    Buffers: shared hit=342
Planning Time: 0.072 ms
Execution Time: 2.778 ms
```

### maybe DESC NULLS LAST, id (mixed, nullable; no matching index) · backward · row 998000 · Single

```
Subquery Scan on source (actual time=92.015..93.862 rows=101 loops=1)
  Buffers: shared hit=10292
  ->  Limit (actual time=92.009..93.779 rows=101 loops=1)
        Buffers: shared hit=10292
        ->  Gather Merge (actual time=92.008..93.772 rows=101 loops=1)
              Workers Planned: 2
              Workers Launched: 2
              Buffers: shared hit=10292
              ->  Sort (actual time=90.381..90.384 rows=78 loops=3)
                    Sort Key: source_1.maybe NULLS FIRST, source_1.id DESC
                    Sort Method: top-N heapsort  Memory: 49kB
                    Buffers: shared hit=10292
                    Worker 0:  Sort Method: top-N heapsort  Memory: 49kB
                    Worker 1:  Sort Method: top-N heapsort  Memory: 49kB
                    ->  Parallel Seq Scan on t source_1 (actual time=0.006..44.563 rows=332700 loops=3)
                          Filter: ((maybe IS NOT NULL) OR ((maybe IS NULL) AND (id < '975312'::bigint)))
                          Rows Removed by Filter: 633
                          Buffers: shared hit=10166
Planning Time: 0.113 ms
Execution Time: 94.108 ms
```

### maybe DESC NULLS LAST, id (mixed, nullable; no matching index) · backward · row 998000 · Union

```
Subquery Scan on source (actual time=123.308..125.640 rows=101 loops=1)
  Buffers: shared hit=20523
  ->  Limit (actual time=123.297..125.531 rows=101 loops=1)
        Buffers: shared hit=20523
        ->  Merge Append (actual time=123.297..125.517 rows=101 loops=1)
              Sort Key: source_2.maybe NULLS FIRST, source_2.id DESC
              Buffers: shared hit=20523
              ->  Limit (actual time=97.745..97.768 rows=1 loops=1)
                    Buffers: shared hit=10292
                    ->  Gather Merge (actual time=97.745..97.767 rows=1 loops=1)
                          Workers Planned: 2
                          Workers Launched: 2
                          Buffers: shared hit=10292
                          ->  Sort (actual time=95.817..95.820 rows=68 loops=3)
                                Sort Key: source_2.maybe NULLS FIRST, source_2.id DESC
                                Sort Method: top-N heapsort  Memory: 48kB
                                Buffers: shared hit=10292
                                Worker 0:  Sort Method: top-N heapsort  Memory: 49kB
                                Worker 1:  Sort Method: top-N heapsort  Memory: 49kB
                                ->  Parallel Seq Scan on t source_2 (actual time=0.006..48.128 rows=307692 loops=3)
                                      Filter: (maybe IS NOT NULL)
                                      Rows Removed by Filter: 25641
                                      Buffers: shared hit=10166
              ->  Limit (actual time=25.550..27.740 rows=101 loops=1)
                    Buffers: shared hit=10231
                    ->  Gather Merge (actual time=25.549..27.732 rows=101 loops=1)
                          Workers Planned: 2
                          Workers Launched: 2
                          Buffers: shared hit=10231
                          ->  Sort (actual time=23.193..23.196 rows=81 loops=3)
                                Sort Key: source_3.maybe NULLS FIRST, source_3.id DESC
                                Sort Method: top-N heapsort  Memory: 47kB
                                Buffers: shared hit=10231
                                Worker 0:  Sort Method: top-N heapsort  Memory: 47kB
                                Worker 1:  Sort Method: top-N heapsort  Memory: 47kB
                                ->  Parallel Bitmap Heap Scan on t source_3 (actual time=3.348..13.722 rows=25008 loops=3)
                                      Recheck Cond: ((maybe IS NULL) AND (id < '975312'::bigint))
                                      Heap Blocks: exact=4068
                                      Buffers: shared hit=10203
                                      ->  Bitmap Index Scan on t_maybe_id (actual time=3.887..3.888 rows=75023 loops=1)
                                            Index Cond: ((maybe IS NULL) AND (id < '975312'::bigint))
                                            Buffers: shared hit=291
Planning Time: 0.221 ms
Execution Time: 125.685 ms
```

### selective indexed equality (k = 7, 1,000 rows) · first

```
Subquery Scan on source (actual time=0.007..0.100 rows=101 loops=1)
  Buffers: shared hit=105
  ->  Limit (actual time=0.004..0.038 rows=101 loops=1)
        Buffers: shared hit=105
        ->  Index Scan using t_k_id on t source_1 (actual time=0.004..0.032 rows=101 loops=1)
              Index Cond: (k = 7)
              Buffers: shared hit=105
Planning Time: 0.052 ms
Execution Time: 0.114 ms
```

### selective indexed equality (k = 7, 1,000 rows) · next

```
Subquery Scan on source (actual time=0.009..0.097 rows=101 loops=1)
  Buffers: shared hit=104
  ->  Limit (actual time=0.006..0.038 rows=101 loops=1)
        Buffers: shared hit=104
        ->  Index Scan using t_k_id on t source_1 (actual time=0.006..0.031 rows=101 loops=1)
              Index Cond: ((k = 7) AND (id > '99007'::bigint))
              Buffers: shared hit=104
Planning Time: 0.053 ms
Execution Time: 0.110 ms
```

### selective indexed equality (k = 7, 1,000 rows) · deep

```
Subquery Scan on source (actual time=0.006..0.098 rows=101 loops=1)
  Buffers: shared hit=105
  ->  Limit (actual time=0.003..0.037 rows=101 loops=1)
        Buffers: shared hit=105
        ->  Index Scan using t_k_id on t source_1 (actual time=0.003..0.032 rows=101 loops=1)
              Index Cond: ((k = 7) AND (id > '799007'::bigint))
              Buffers: shared hit=105
Planning Time: 0.050 ms
Execution Time: 0.111 ms
```

### indexed range (100 <= k < 200, 10 %) · first

```
Subquery Scan on source (actual time=0.015..0.177 rows=101 loops=1)
  Buffers: shared hit=17
  ->  Limit (actual time=0.012..0.117 rows=101 loops=1)
        Buffers: shared hit=17
        ->  Index Scan using t_pkey on t source_1 (actual time=0.012..0.111 rows=101 loops=1)
              Filter: ((k >= 100) AND (k < 200))
              Rows Removed by Filter: 999
              Buffers: shared hit=17
Planning Time: 0.055 ms
Execution Time: 0.191 ms
```

### indexed range (100 <= k < 200, 10 %) · next

```
Subquery Scan on source (actual time=0.111..0.293 rows=101 loops=1)
  Buffers: shared hit=27
  ->  Limit (actual time=0.108..0.227 rows=101 loops=1)
        Buffers: shared hit=27
        ->  Index Scan using t_pkey on t source_1 (actual time=0.108..0.216 rows=101 loops=1)
              Index Cond: (id > '199'::bigint)
              Filter: ((k >= 100) AND (k < 200))
              Rows Removed by Filter: 1800
              Buffers: shared hit=27
Planning:
  Buffers: shared hit=4
Planning Time: 0.064 ms
Execution Time: 0.313 ms
```

### indexed range (100 <= k < 200, 10 %) · deep

```
Subquery Scan on source (actual time=0.100..0.284 rows=101 loops=1)
  Buffers: shared hit=28
  ->  Limit (actual time=0.097..0.220 rows=101 loops=1)
        Buffers: shared hit=28
        ->  Index Scan using t_pkey on t source_1 (actual time=0.097..0.214 rows=101 loops=1)
              Index Cond: (id > '898199'::bigint)
              Filter: ((k >= 100) AND (k < 200))
              Rows Removed by Filter: 1800
              Buffers: shared hit=28
Planning Time: 0.070 ms
Execution Time: 0.298 ms
```

### duplicate-heavy, mixed (grp = 3 or 4, grp DESC, id) · first

```
Subquery Scan on source (actual time=0.008..0.102 rows=101 loops=1)
  Buffers: shared hit=22
  ->  Limit (actual time=0.005..0.027 rows=101 loops=1)
        Buffers: shared hit=22
        ->  Index Scan using t_grp_desc_id on t source_1 (actual time=0.004..0.020 rows=101 loops=1)
              Index Cond: (grp = ANY ('{3,4}'::integer[]))
              Buffers: shared hit=22
Planning Time: 0.070 ms
Execution Time: 0.118 ms
```

### duplicate-heavy, mixed (grp = 3 or 4, grp DESC, id) · next

```
Subquery Scan on source (actual time=0.054..0.143 rows=101 loops=1)
  Buffers: shared hit=28
  ->  Limit (actual time=0.050..0.066 rows=101 loops=1)
        Buffers: shared hit=28
        ->  Merge Append (actual time=0.050..0.060 rows=101 loops=1)
              Sort Key: source_2.grp DESC, source_2.id
              Buffers: shared hit=28
              ->  Limit (actual time=0.006..0.006 rows=1 loops=1)
                    Buffers: shared hit=4
                    ->  Index Scan using t_grp_desc_id on t source_2 (actual time=0.006..0.006 rows=1 loops=1)
                          Index Cond: ((grp = ANY ('{3,4}'::integer[])) AND (grp < 4))
                          Buffers: shared hit=4
              ->  Sort (actual time=0.044..0.047 rows=101 loops=1)
                    Sort Key: source_3.grp DESC, source_3.id
                    Sort Method: quicksort  Memory: 38kB
                    Buffers: shared hit=24
                    ->  Limit (actual time=0.003..0.030 rows=101 loops=1)
                          Buffers: shared hit=24
                          ->  Index Scan using t_grp_desc_id on t source_3 (actual time=0.003..0.024 rows=101 loops=1)
                                Index Cond: ((grp = ANY ('{3,4}'::integer[])) AND (grp = 4) AND (id > '1984'::bigint))
                                Buffers: shared hit=24
Planning:
  Buffers: shared hit=4
Planning Time: 0.131 ms
Execution Time: 0.164 ms
```

### duplicate-heavy, mixed (grp = 3 or 4, grp DESC, id) · deep

```
Subquery Scan on source (actual time=0.049..0.139 rows=101 loops=1)
  Buffers: shared hit=25
  ->  Limit (actual time=0.046..0.061 rows=101 loops=1)
        Buffers: shared hit=25
        ->  Merge Append (actual time=0.046..0.055 rows=101 loops=1)
              Sort Key: source_2.grp DESC, source_2.id
              Buffers: shared hit=25
              ->  Limit (actual time=0.001..0.001 rows=0 loops=1)
                    ->  Index Scan using t_grp_desc_id on t source_2 (actual time=0.001..0.001 rows=0 loops=1)
                          Index Cond: ((grp = ANY ('{3,4}'::integer[])) AND (grp < 3))
              ->  Sort (actual time=0.044..0.048 rows=101 loops=1)
                    Sort Key: source_3.grp DESC, source_3.id
                    Sort Method: quicksort  Memory: 39kB
                    Buffers: shared hit=25
                    ->  Limit (actual time=0.008..0.030 rows=101 loops=1)
                          Buffers: shared hit=25
                          ->  Index Scan using t_grp_desc_id on t source_3 (actual time=0.008..0.024 rows=101 loops=1)
                                Index Cond: ((grp = ANY ('{3,4}'::integer[])) AND (grp = 3) AND (id > '797983'::bigint))
                                Buffers: shared hit=25
Planning Time: 0.124 ms
Execution Time: 0.160 ms
```

### combined (grp = 3, k >= 500, maybe not null) · first

```
Sort (actual time=0.591..0.594 rows=101 loops=1)
  Sort Key: source.grp DESC, source.id
  Sort Method: quicksort  Memory: 35kB
  Buffers: shared hit=59
  ->  Subquery Scan on source (actual time=0.053..0.553 rows=101 loops=1)
        Buffers: shared hit=59
        ->  Limit (actual time=0.049..0.466 rows=101 loops=1)
              Buffers: shared hit=59
              ->  Index Scan using t_pkey on t source_1 (actual time=0.049..0.460 rows=101 loops=1)
                    Filter: ((maybe IS NOT NULL) AND (k >= 500) AND (grp = 3))
                    Rows Removed by Filter: 4562
                    Buffers: shared hit=59
Planning Time: 0.075 ms
Execution Time: 0.617 ms
```

### combined (grp = 3, k >= 500, maybe not null) · next

```
Subquery Scan on source (actual time=0.068..0.152 rows=101 loops=1)
  Buffers: shared hit=43
  ->  Limit (actual time=0.064..0.073 rows=101 loops=1)
        Buffers: shared hit=43
        ->  Sort (actual time=0.064..0.068 rows=101 loops=1)
              Sort Key: source_2.grp DESC, source_2.id
              Sort Method: quicksort  Memory: 39kB
              Buffers: shared hit=43
              ->  Append (actual time=0.008..0.050 rows=101 loops=1)
                    Buffers: shared hit=43
                    ->  Limit (actual time=0.001..0.001 rows=0 loops=1)
                          ->  Index Scan using t_grp_desc_id on t source_2 (actual time=0.000..0.000 rows=0 loops=1)
                                Index Cond: ((grp < 3) AND (grp = 3))
                                Filter: ((maybe IS NOT NULL) AND (k >= 500))
                    ->  Limit (actual time=0.008..0.044 rows=101 loops=1)
                          Buffers: shared hit=43
                          ->  Index Scan using t_grp_desc_id on t source_3 (actual time=0.008..0.038 rows=101 loops=1)
                                Index Cond: ((grp = 3) AND (id > '4643'::bigint))
                                Filter: ((maybe IS NOT NULL) AND (k >= 500))
                                Rows Removed by Filter: 108
                                Buffers: shared hit=43
Planning:
  Buffers: shared hit=4
Planning Time: 0.140 ms
Execution Time: 0.173 ms
```

### combined (grp = 3, k >= 500, maybe not null) · deep

```
Subquery Scan on source (actual time=0.481..0.565 rows=101 loops=1)
  Buffers: shared hit=58
  ->  Limit (actual time=0.477..0.486 rows=101 loops=1)
        Buffers: shared hit=58
        ->  Sort (actual time=0.477..0.480 rows=101 loops=1)
              Sort Key: source_2.grp DESC, source_2.id
              Sort Method: quicksort  Memory: 39kB
              Buffers: shared hit=58
              ->  Append (actual time=0.008..0.464 rows=101 loops=1)
                    Buffers: shared hit=58
                    ->  Limit (actual time=0.001..0.001 rows=0 loops=1)
                          ->  Index Scan using t_grp_desc_id on t source_2 (actual time=0.001..0.001 rows=0 loops=1)
                                Index Cond: ((grp < 3) AND (grp = 3))
                                Filter: ((maybe IS NOT NULL) AND (k >= 500))
                    ->  Limit (actual time=0.007..0.457 rows=101 loops=1)
                          Buffers: shared hit=58
                          ->  Index Scan using t_pkey on t source_3 (actual time=0.007..0.450 rows=101 loops=1)
                                Index Cond: (id > '895803'::bigint)
                                Filter: ((maybe IS NOT NULL) AND (k >= 500) AND (grp = 3))
                                Rows Removed by Filter: 4079
                                Buffers: shared hit=58
Planning Time: 0.136 ms
Execution Time: 0.587 ms
```

### text prefix, indexed (label starts with 'label 01234') · first

```
Subquery Scan on source (actual time=0.053..0.124 rows=100 loops=1)
  Buffers: shared hit=103
  ->  Limit (actual time=0.051..0.060 rows=100 loops=1)
        Buffers: shared hit=103
        ->  Sort (actual time=0.051..0.054 rows=100 loops=1)
              Sort Key: source_1.id
              Sort Method: quicksort  Memory: 39kB
              Buffers: shared hit=103
              ->  Index Scan using t_label on t source_1 (actual time=0.004..0.032 rows=100 loops=1)
                    Index Cond: ((label >= 'label 01234'::text) AND (label < 'label 01235'::text))
                    Filter: (label ~~ 'label 01234%'::text)
                    Buffers: shared hit=103
Planning Time: 0.057 ms
Execution Time: 0.138 ms
```

### text contains, no usable index (label contains '9999') · first

```
Subquery Scan on source (actual time=36.877..39.222 rows=101 loops=1)
  Buffers: shared hit=10280
  ->  Limit (actual time=36.870..39.123 rows=101 loops=1)
        Buffers: shared hit=10280
        ->  Gather Merge (actual time=36.870..39.115 rows=101 loops=1)
              Workers Planned: 2
              Workers Launched: 2
              Buffers: shared hit=10280
              ->  Sort (actual time=35.027..35.029 rows=55 loops=3)
                    Sort Key: source_1.id
                    Sort Method: quicksort  Memory: 32kB
                    Buffers: shared hit=10280
                    Worker 0:  Sort Method: quicksort  Memory: 33kB
                    Worker 1:  Sort Method: quicksort  Memory: 35kB
                    ->  Parallel Seq Scan on t source_1 (actual time=1.216..34.953 rows=63 loops=3)
                          Filter: (label ~~ '%9999%'::text)
                          Rows Removed by Filter: 333270
                          Buffers: shared hit=10166
Planning Time: 0.097 ms
Execution Time: 39.253 ms
```

### text contains, no usable index (label contains '9999') · next

```
Subquery Scan on source (actual time=37.809..39.878 rows=90 loops=1)
  Buffers: shared hit=7023
  ->  Limit (actual time=37.800..39.809 rows=90 loops=1)
        Buffers: shared hit=7023
        ->  Gather Merge (actual time=37.799..39.803 rows=90 loops=1)
              Workers Planned: 2
              Workers Launched: 2
              Buffers: shared hit=7023
              ->  Parallel Index Scan using t_pkey on t source_1 (actual time=1.285..23.975 rows=30 loops=3)
                    Index Cond: (id > '549999'::bigint)
                    Filter: (label ~~ '%9999%'::text)
                    Rows Removed by Filter: 149970
                    Buffers: shared hit=7023
Planning Time: 0.119 ms
Execution Time: 39.901 ms
```

