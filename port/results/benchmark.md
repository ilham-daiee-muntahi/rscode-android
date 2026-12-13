# Benchmark

RSCode against VS Code 1.150.0 and Zed 1.32.0, all packaged release builds, opening the VS Code 1.148.0 checkout (21627 files, a git repository with its `node_modules`), measured from outside with `port/tools/bench`. Median of 5 runs after one warm-up run per app, runs alternating between the apps, on 2026-12-11.

| | RSCode | VS Code 1.150.0 | Zed 1.32.0 |
|---|---|---|---|
| Window with the folder | 0.83 s | 1.10 s | 1.07 s |
| Ready (CPU settled) | 1.94 s | 12.57 s | 2.71 s |
| CPU time until ready | 1.32 s | 9.99 s | 3.23 s |
| Peak memory (footprint, all processes) | 199 MiB | 1153 MiB | 326 MiB |
| Peak memory (RSS, all processes) | 339 MiB | 1956 MiB | 564 MiB |
| Memory at 90 s (footprint, all processes) | 176 MiB | 747 MiB | 185 MiB |
| of which the extension host | 78 MiB | 113 MiB | - |
| Memory at 90 s (RSS, all processes) | 270 MiB | 1375 MiB | 143 MiB |
| Sum of each process's peak footprint | 313 MiB | 1506 MiB | 473 MiB |
| Sum of each process's peak RSS | 681 MiB | 2501 MiB | 820 MiB |
| Idle CPU, 60 to 90 s after launch | 0.0 % of a core | 0.3 % of a core | 0.4 % of a core |
| Quit | 0.14 s | 0.98 s | 0.35 s |

Setup:

- Machine: Mac Studio, Apple M1 Max (10 cores), 32 GB, macOS 27.2.1. The Studio is shared with other build and test jobs: the run waited for a 1-minute load under 10 and started at 7, then the highest 1-minute load average of each run was 8.8 to 24.1 (11.9 at the port's median). Memory pressure was normal (level 1) in all but 2 runs (level 2), the compressor held 4.7 to 17.8 GiB of other processes' memory and swap was 1148 to 1156 MiB.
- RSCode: `rscode/main` at 21ee1804455, its release build (`cargo gc build --release -p app`) and `port/tools/build-exthost` bundle put into the GitHub release 1.148.0.4 app (`RSCode-1.148.0.4-darwin-arm64.zip`). A `port/tools/package-app` on the Studio has no `node_modules`, so its git extension does not activate (`port/notes.md`, "Zed gate, peak memory").
- VS Code: the official 1.150.0 darwin-arm64 build from `update.code.visualstudio.com`, started with `--disable-extension GitHub.copilot-chat`: the port leaves Copilot Chat out by decision (`port/notes.md`), so both run the same built-in extensions. The port is VS Code 1.148.0; 1.150.0 is the release out at the time of the run.
- Zed: the official 1.32.0 darwin-aarch64 build in `/Applications/Zed.app`, started by `port/tools/bench-zed`: AI features, updates and telemetry off.
- All: default settings except `"chat.disableAIFeatures": true` (without it VS Code opens its Copilot sign-in dialog on every start of a fresh profile and keeps a core busy drawing it), `--disable-workspace-trust` for RSCode and VS Code (otherwise both open the folder in Restricted Mode, without git and most extensions), an empty extensions folder, and one user data folder per app for all its runs, so caches are warm after the warm-up.

Method (`port/tools/bench`, header): window is launch to the first on-screen window of the launched process; ready is launch to the start of the first 2 s after the window in which the process tree used under 10% of a core in each 0.5 s; CPU time is the tree's at ready, without processes that exited before; idle CPU is the tree's from 60 s to 90 s after launch; quit is the quit Apple event until every process of the tree is gone.

Memory, plainly:

- Peak or snapshot: both. `port/tools/bench-memory.swift` reads every process of the tree with `proc_pid_rusage` (`RUSAGE_INFO_V4`) from launch to the end of the idle window, 90 s after launch: every 250 ms, and at once when a process of the tree forks or exits. Peak memory is the largest tree sum of one such scan, a sum at one instant. Memory at 90 s is the last scan, the settled snapshot. The sums of each process's peak add every process's own maximum, whenever it happened, so they are higher than any instant: the kernel's lifetime peak footprint (`ri_lifetime_max_phys_footprint`) per process, and the largest RSS seen per process (the kernel keeps no RSS peak).
- Footprint or RSS: both. Footprint (`ri_phys_footprint`) is what Activity Monitor calls Memory and `footprint(1)` prints: the process's own dirty, compressed and GPU memory. RSS (`ri_resident_size`) is Activity Monitor's Real Memory: resident pages, with shared pages (frameworks, Electron's mapped files) counted again in every process that maps them, so the RSS sums overstate the memory a tree takes.
- Subprocesses: included. The tree is the launched process and every descendant, git, ripgrep, tsserver and the extension host among them; a process stays counted after its parent exits, and a child that exits between two scans is read once more as a zombie when it exits, so its kernel peak counts.
- Cache: warm. Each app's user data folder keeps its caches across runs, after one warm-up run, and the file cache is not emptied. `COLD=1` runs `sudo -n purge` before every run for cold starts; that needs passwordless sudo for `purge`, which the Studio does not have, so no cold numbers here.
- Compression: footprint counts a process's compressed pages at their uncompressed size, RSS does not count them. Per run the bench records the machine's memory pressure level, compressor size, swap used and 1-minute load average (the highest of each over the run), in the samples below.

Read with care:

- The times are from a loaded machine: `port/tools/bench-check.ts` takes no time result above a load of 10. Each app has a slow run: RSCode's first (window 2.91 s, ready 7.82 s), VS Code's first (ready 21.68 s), Zed's second (ready 6.68 s). All stay in the samples.
- RSS at 90 s is bimodal in all three apps, by about 130 MiB in RSCode and Zed (RSCode 128 to 320, Zed 141 to 270), not traced; the compressor held 5 to 18 GiB of other jobs' memory, so macOS taking resident pages back is the likely cause. Footprint at 90 s does not move with it (RSCode 175 to 181 MiB, Zed 169 to 192).
- VS Code 1.150.0's ready is 12.31 to 12.72 s in 4 runs; 1.148.0 measured 4.58 to 16.02 s in the earlier run (this file's git history).
- Zed's sums of process peaks jump in 2 runs (727 and 820 MiB footprint against 466 to 473), which process was not traced. Its peak at one instant does not move with it.

Samples (s, %, MiB), in run order:

| metric | RSCode | VS Code 1.150.0 | Zed 1.32.0 |
|---|---|---|---|
| window | 2.91 1.69 0.83 0.82 0.82 | 3.21 1.01 1.19 1.10 1.05 | 1.07 2.78 0.84 1.44 0.59 |
| ready | 7.82 2.85 1.40 1.94 1.94 | 21.68 12.35 12.57 12.72 12.31 | 2.71 6.68 2.48 3.87 1.69 |
| CPU until ready | 2.16 1.55 1.32 1.30 1.26 | 12.38 8.88 9.36 10.37 9.99 | 3.23 4.29 3.10 3.77 2.71 |
| idle CPU | 0.1 0.0 0.0 0.0 0.1 | 0.4 0.3 0.3 0.2 0.1 | 0.3 0.4 0.4 0.4 0.3 |
| peak footprint | 197 198 202 199 199 | 1210 1145 1139 1153 1160 | 325 318 335 354 326 |
| peak RSS | 340 328 340 339 334 | 1630 1961 1956 1774 1996 | 580 564 553 634 563 |
| footprint at 90 s | 181 176 181 176 175 | 843 698 747 756 701 | 169 185 191 184 192 |
| extension host | 78 78 78 72 73 | 125 109 113 125 111 | - |
| RSS at 90 s | 128 270 184 317 320 | 658 1672 1256 1375 1662 | 141 143 142 261 270 |
| sum of process peak footprints | 305 313 317 312 314 | 1516 1497 1506 1534 1504 | 466 727 469 820 473 |
| sum of process peak RSS | 647 672 697 681 695 | 2223 2501 2509 2414 2525 | 808 1259 806 1412 820 |
| quit | 0.58 0.12 0.12 0.14 0.22 | 1.00 0.95 0.98 1.61 0.67 | 0.48 0.33 0.34 0.39 0.35 |
| memory pressure level | 1 2 1 1 1 | 1 1 1 1 1 | 2 1 1 1 1 |
| compressor | 14133 17701 5747 9402 7779 | 14400 8658 5460 11638 6953 | 17829 4850 8432 8312 6199 |
| swap used | 1156 1156 1156 1156 1148 | 1156 1156 1156 1148 1148 | 1156 1156 1156 1148 1148 |
| 1-minute load | 12.4 9.7 11.3 13.9 11.9 | 24.1 8.8 9.1 17.1 19.6 | 19.7 10.2 14.3 18.4 9.5 |

To rerun, on the Studio, with the release app unpacked in `/tmp/rel` and its binary and `out-exthost/bootstrap-exthost.js` replaced by the branch's, and the VS Code build unpacked in `/tmp/vscode` (add `COLD=1` for cold starts):

```
A=/tmp/rel/RSCode.app/Contents
FOLDER=$HOME/Developer/vscode-ref-1.148.0 SETTINGS='{"chat.disableAIFeatures": true}' \
APPS="rscode=$A/MacOS/rscode;vscode=\"/tmp/vscode/Visual Studio Code.app/Contents/MacOS/Code\" --disable-extension GitHub.copilot-chat;zed=port/tools/bench-zed \"\$BENCH_DATA\" \"\$FOLDER\"" \
port/tools/bench > run.tsv
```

The run against VS Code 1.148.0 with 7f83fce8753 (peak footprint 488 MiB), the earlier memory-only numbers (milestones 1 and 2: an idle empty window, a dev build of the reference) and the snapshot-only numbers before peaks were measured are in this file's git history.
