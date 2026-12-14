# Probe cost

`ttop measure --seconds 30` and `ttop measure --seconds 30 --full` on 2026-12-15, against 11 machines at once. Each figure is the probe's own CPU in percent of one core, after three warm-up snapshots. "First" is the time from starting ssh to the first snapshot.

| Machine | Summary tier (2.5 s) | Full tier (1 s) | ms per sample (summary) | Memory | Processes | First |
|---|---|---|---|---|---|---|
| Apple Silicon Mac, 12 cores | 1.78% | 5.68% | 45 | 25 MB | 1253 | 243 ms |
| Apple Silicon Mac, 12 cores | 2.50% | 5.61% | 65 | 30 MB | 623 | 251 ms |
| x86 NAS, 8 cores | 0.33% | 1.13% | 8 | 10 MB | 479 | 360 ms |
| ARM NAS (RK3588), 8 cores | 0.78% | 2.26% | 20 | 6 MB | 479 | 532 ms |
| x86 NAS, 4 cores | 0.43% | 1.52% | 11 | 6 MB | 322 | 59 ms |
| 2013 laptop (i7-3537U) | 1.51% | 4.04% | 38 | 5 MB | 333 | 303 ms |
| WSL2 VM, 8 cores | 0.31% | 0.46% | 7 | 4 MB | 57 | 325 ms |
| Desktop, GTX 1650, 16 threads | 0.19% | 0.84% | 5 | 5 MB | 455 | 155 ms |
| Desktop, Arc B50 and Radeon, 12 threads | 0.87% | 1.35% | 22 | 4 MB | 379 | 214 ms |
| VM, 4 vCPU | 0.14% | 0.39% | 3 | 4 MB | 167 | 168 ms |
| Ryzen AI Max, 32 threads | 0.29% | 1.11% | 7 | 4 MB | 595 | 138 ms |

Only the machine open in `detail` runs at the full tier, so the full-tier column is the cost while you look at that machine.

On macOS most of the cost is the `sysinfo` process scan. On Linux the full tier's extra cost is the per-process disk and GPU reads. A rescan of every process's open DRM files runs every 5 s at the full tier and every 30 s at the summary tier; in between, only the processes known to hold a GPU are read.
