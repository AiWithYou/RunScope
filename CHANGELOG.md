# Changelog

## 2.1.1 — 2027-01-01

### 記録中の重複処理を削減

- Windowsのプロセス一覧を記録間隔ごとに1回取得し、親子関係、RAM、CPU、I/Oの集計に使います。
- PIDと作成時刻で同じプロセスと確認できた場合は、実行ファイルのパスとコマンドラインを再利用します。プロセス操作時の確認は別途行います。
- 記録画面の再描画を記録処理からの通知に合わせ、収集用のバッファを再利用します。

### Changes

- Read the Windows process table once per sample for ancestry, working sets, CPU and I/O.
- Cache paths and command lines by PID and creation time. Keep action checks independent of the cache.
- Trigger recorder repaints from worker events, reuse sampling buffers and parse GPU counter names in place.

## 2.1.0 — 2026-12-12

### 作業前と現在のメモリ使用量を比較

作業前に **Load snapshot → Pin baseline** で比較の基準を固定します。モデルを読み込んだ後に **F5** で更新し、**VRAM growth** で並べると、どのプロセスでVRAMが増えたかを確認できます。**Unpin baseline** で直近2回の比較に戻ります。

- **new / changed / exited** の件数をクリックすると、終了したプロセスの名前、PID、基準時点のメモリ使用量を確認できます。
- コンパクト表示では幅900pxで全7列が収まります。行を選ぶと詳細が開き、**Deselect** で一覧を広げられます。
- 上部から **Flight Recorder** を開き、**Stop** で記録を停止できます。記録中に別の行を選んでも、記録対象の表示を維持します。

### Changes

- Pin a baseline across manual or automatic refreshes. Sort by RAM or VRAM growth and inspect a read-only list of processes missing since the baseline. Unpin to compare the two latest snapshots.
- Fit all seven compact columns at 900 px. Keep headers visible, show the sort direction, and scale each memory bar to its column's largest visible value. Unknown VRAM totals show as N/A.
- Open details on selection and access Flight Recorder from the toolbar. Keep the recorded tree's root visible when the inspector selection changes.
- Cache filtered rows and NVML sessions, query working directories on demand, and limit single-process action checks to the selected PID.
- Update locked dependencies including `serde_json` and `url` for the Windows dependency audit.

## 2.0.0 — 2026-09-10

### Added
- Opt-in flight recorder, separate from the existing manual process inspector.
- Record AI workload candidates and descendants, a creation-time-verified process tree,
  or all processes. Continue tracking known children after the original root disappears.
- Per-process working set, known VRAM, CPU (100% = one logical processor), cumulative
  and interval process I/O; machine available RAM and swap usage.
- Full-precision process identities prevent PID reuse from silently joining histories.
- First-seen, no-longer-observed, large RAM increase and system-memory-pressure observations.
  Disappearance events preserve the last sample and do not claim to diagnose crashes.
- Bounded, append-only JSONL journals with configurable disk limit; standalone JSON and
  script-free HTML summaries with timelines and last observations.
- Recovery of complete records after a truncated final JSONL write.
- Headless `--record` / `--report`, normal-exit load fixture, native Windows smoke tests.

### Changed
- Version 2.0.0; startup remains idle/manual, recording defaults to OFF.
- Process collector retains sysinfo state for CPU baselines and avoids repeated immutable
  metadata reads; process, GPU and listener work can overlap.
- Replace `typeperf` subprocess with a persistent, language-neutral native Windows PDH
  query behind a bounded, time-limited worker. NVML and nvidia-smi fallbacks remain.
- External helper output is file-backed and bounded, avoiding pipe-buffer deadlocks and
  inherited-grandchild-pipe joins after timeout. Console windows are suppressed.
- Reuse atomic file replacement for settings and derived reports.
- Update the locked webbrowser dependency to 1.2.2 (RUSTSEC-2026-0257, Unix-specific issue).
- Forward launcher arguments and propagate the actual executable exit status.

### Limits / compatibility
- Existing v1 settings, manual reload, filters, local links and guarded process actions remain.
- New journal schema is version 1, independent of the application version.
- HTML/JSON previews retain at most 600 aggregate samples and 256 events; JSONL retains
  every complete recorded sample up to the configured disk limit (default 256 MiB).
- No GPU utilization, exit-code inference, automatic process killing, remote server or telemetry.
- Windows CI does not substitute for GPU-driver, interactive GUI or long-duration hardware testing.
