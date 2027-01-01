## Placeholder styles

| Style | Kept protect-en-de | Second pass protect-en-de | COMET protect-en-de | Kept protect-de-en | Second pass protect-de-en | COMET protect-de-en |
|---|---|---|---|---|---|---|
| none | 32/32 |  | 0.915 [0.901, 0.928] | 32/33 |  | 0.909 [0.897, 0.920] |
| double-bracket | 32/32 | 0 | 0.905 [0.888, 0.921] | 33/33 | 0 | 0.906 [0.893, 0.919] |
| white-bracket | 32/32 | 0 | 0.903 [0.885, 0.920] | 33/33 | 0 | 0.908 [0.894, 0.921] |
| brace | 32/32 | 0 | 0.905 [0.887, 0.921] | 33/33 | 0 | 0.906 [0.893, 0.918] |
| tag | 32/32 | 0 | 0.905 [0.887, 0.922] | 33/33 | 0 | 0.909 [0.895, 0.921] |

## Chunking and context

| Run | Chunks | COMET | chrF++ | Flagged segments | tok/s |
|---|---|---|---|---|---|
| segments |  | 0.833 [0.822, 0.843] | 54.2 | 0 | 17.1 |
| sentences | 448 | 0.827 [0.816, 0.837] | 53.7 | 3 | 6.8 |
| paragraphs | 185 | 0.833 [0.822, 0.843] | 54.2 | 3 | 7.0 |
| sentences-context | 448 | 0.832 [0.821, 0.841] | 53.4 | 4 | 5.8 |
| paragraphs-context | 185 | 0.836 [0.825, 0.845] | 53.8 | 4 | 6.6 |

## The long document

20 pages of 3000 characters (61413 in all, 19 documents).

| Run | Units | Chunks | Second passes | Flags | Wall time | tok/s | GPU |
|---|---|---|---|---|---|---|---|
| long-1 | 190 | 190 | 0 | 7 | 2889 s | 7.2 | throttled, up to 58 C |
| long-2 | 190 | 190 | 0 | 0 | 903 s | 23.2 | throttled, up to 84 C |
