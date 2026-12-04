# foxhound-Kestrel Changelog (over `foxhound` v0.8.3.5)

foxhound-Kestrel is an independent performance- and stability-focused fork built on top of [`foxhound` v0.8.3.5](https://github.com/readmet3xt-lab/foxhound) (commit `5e44415b4`, GPL-3.0-or-later). It contains **zero** game files, assets, keys, or title-specific shader digests (`cargo xtask policy` verified).

## Measured impact (4K native Series X, no DLSS, RT off, RTX 5070 12 GB / Ryzen 9 5900X / 32 GB RAM)

| Metric | `foxhound` v0.8.3.5 base | foxhound-Kestrel (`dist`) |
| --- | :---: | :---: |
| Still scene median | 46.9 ms (~21 fps) | **35.3 ms (~28 fps)** |
| Still scene `p90` / frames >50 ms | 50.2 ms / 52.9% | **36.6 ms / 6.3%** |
| 12-min traversal median (draw-matched) | 60.9 ms (56.7 ms) | **49.4 ms (44.3 ms)** |
| 12-min traversal `p90` / frames >100 ms | 76.2 ms / 3.2% | **54.0 ms / 1.0%** |
| 12-min worst frame spike | 699 ms | **190 ms** |
| VRAM usage (still scene, `POOL_SMALL_APART`) | 11.76 GB | **9.42 GB (−2.2 GB)** |
| Private RAM peak (32 GB PC) | 30.2–31.1 GB | **~28–29 GB** (~2 GB saved) |
| Device removed / crashes | 0 | **0** (including 32-min & 51-min live sessions) |

## Added in v0.8.3.7 (over v0.8.3.6)
- **Small texture segregation (`VICTORY_POOL_SMALL=1`, `VICTORY_POOL_SMALL_APART=1`)**: allocates small textures out of dedicated blocks so they no longer punch holes in 64 MiB blocks — cuts wasted block space from **1,822 → 484 MB** and total VRAM from **11,757 → 9,419 MB (−2.2 GB)** while increasing textures fitting in VRAM from **2,604 → 3,613 MB** with 0 crashes.
- **Working-set & sweep tuning (`VICTORY_CACHE_FILES=1`, `VICTORY_TEXTURE_SWEEP_STEPS=1`, `VICTORY_WINDOW_ROOM=1`)**: evicts driver shader-cache files from the host working set, slices texture sweeps between submissions, and tracks card room for host windows.
- **Late-fence optimization (`VICTORY_LATE_FENCE=1`)**: avoids stalling the submission thread on fences already satisfied behind in-flight work.
- **DXIL translator passes (`VICTORY_SHADER_OPT=447`, `VICTORY_MASK_RECIPES=1`)**: adds guarded-write select elimination (`MASKED`, bit 128), pure loop-invariant code motion (`LICM`, bit 256), and `i1` mask recipes (Darner #312), cutting DXIL length by 9–21% on heavy shaders with bit-identical verified output.
- **GPU duration-bucketed profiler (`host/prof.rs`)**: adds per-duration-bucket breakdown under `VICTORY_PROFILE=1` (zero runtime cost when off).

## Key engineering changes

### 1. Submission lane, write-watch & CPU scheduling
- **Guarded `VICTORY_PLACED_READS=1`**: allows strictly safe fills ahead of placed copies without cutting submissions, while refusing any fill whose destination is touched by a subsequent refresh or overlapping copy.
- **Pooled write-back scratch buffers (`VICTORY_SCRATCH_PLACED=1`, `pool/small.rs`)**: eliminates hundreds of thousands of per-submission `CreateCommittedResource` + `MakeResident` calls on upload write-back chunks.
- **Lock-free journal mirror (`VICTORY_JOURNAL_MIRROR=1`, foxhound #527 over #528)**: lets `refresh_front` check for unchanged journal entries without taking the exclusive journal lock.
- **Per-thread resource retirement (`host/retire.rs`, foxhound #433)**: moves deferred COM retirement out of `host.rs` into per-thread shards.
- **Out-of-lock buffer copies (`VICTORY_COPY_UNLOCKED`)**: creates host copies of title buffers without holding the global buffer table lock.
- **Landing helpers spin-then-park**: short spin before parking on `Condvar` plus tighter spare-list caps under commit pressure.
- **Soft dual-CCD placement (`VICTORY_DUAL_CCD=1`, `cores.rs`)**: uses `SetThreadSelectedCpuSets` by `LastLevelCacheIndex` to group frame-critical submission threads onto one LLC die on homogeneous dual-CCD CPUs (Ryzen 9 5900X/7950X/etc.); automatic no-op on single-CCD and Intel hybrid CPUs.
- **Write-watch & host copies**: 4 KiB guard pages (`VICTORY_GUARD_PAGES=1`, `VICTORY_GUARD_PAGES_HOT_MS=50`), tighter range coalescing (`VICTORY_ASK_NEAR=1`), scoped copy invalidation (`VICTORY_COPY_SCOPED=1`), cached window lookups (`VICTORY_QUICK_FIND_WINDOWS=1`), 16 MiB physical memory sections (`VICTORY_SECTION_MB=16`), and per-page fault queries (`VICTORY_PAGE_ASK`).

### 2. VRAM, RAM & texture residency (12 GB VRAM / 32 GB RAM)
- **Texture block repacking & retry cooldown (`VICTORY_REPACK=1`, `VICTORY_RELEASE_STALE_SLOTS=1`)**: vacates sparse texture blocks, releases stale host view slots, and retries previously stuck blocks after 2 minutes instead of abandoning them permanently.
- **Send-buffer & small-buffer pool tuning**: caps send spare memory (256–768 MiB), evicts least-recently-used buffers first, packs fullest small-buffer blocks first, keeps empty small-buffer blocks warm for 8 seconds, and retains a bounded pool of 8 read-back buffers even under memory pressure.
- **Direct aliased texture copies (`VICTORY_ALIAS_DIRECT=1`)**: texture-to-texture copies for aliased `R9G9B9E5` views without staging buffers.
- **Texture rehash backoff (`VICTORY_TEXTURE_TURN_MAX=64`)** and **`VICTORY_COPY_BACK=0`** default (avoids multi-GB GPU→CPU texture readbacks on every list close).
- **Per-list view cache fix on NVIDIA**: avoids allocating raw buffer twins when heaps carry none.

### 3. Shader translation, indirect dispatches & correctness
- **Paired wave64 lowering (`VICTORY_PAIRED_LANES`)**: translates stuck wave64 compute shaders on 32-lane GPUs (NVIDIA/Intel) while capping register pressure at ≤120 VGPRs to prevent host register spilling.
- **Opt-in generic wave-wide lowering (`VICTORY_WAVE_WIDE_GENERIC=1`, `VICTORY_WAVE_WIDE_SKIP`)**: generic opt-in with zero hardcoded title digests in source code.
- **Indirect dispatches past 65,535 groups on NVIDIA** (`INDIRECT_BATCH=4`, `INDIRECT_WINDOW=1`).
- **Dispatch pipeline priority**: compiles pipelines waited on by compute dispatches ahead of draw pipelines.
- **Memory-directory lookup reuse** across shader blocks (`crates/victory-shader`).
- **Thin-list ordering (`VICTORY_THIN_UPLOAD_ORDER`, `VICTORY_THIN_HEAP_ORDER`)**: keeps uploads and heap buffer refreshes strictly ordered on thin command lists, preventing dark-skin / stale-buffer glitches.
- **Image bounds & guards**: `VICTORY_AMBIENT_MOST=2`, `VICTORY_REFLECT_MOST=0.5`, `VICTORY_AMBIENT_ALPHA=4`, `VICTORY_NAN_GUARD=1`, `VICTORY_STATIC_SAMPLERS_LINEAR=profile`, plus linear render-target copy-back for in-game camera captures.
- **Stability & concurrency fixes**: ports foxhound #457, #499, #500, #502, #503, #504, #508, #511, #525, #528, and Darner #104.

### 4. Diagnostics & launcher
- **Slow-frame profiler (`VICTORY_SLOW_FRAMES=100`, `host/slow.rs`)**: records detailed CPU/GPU/memory/paging breakdowns for every frame exceeding the threshold with negligible overhead.
- **Updated GUI launcher (`foxhound-Kestrel.exe`) & PowerShell launcher (`scripts/play-kestrel.ps1`)**: ships all measured defaults out of the box, supports external `foxhound` v0.8.3.5-compatible title profiles, 1440p-upscaled-to-4K (DLSS/FSR Quality) and native 4K modes, and strips all local PC paths during `-Package` builds.
