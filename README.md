# foxhound-Kestrel

[![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-2f6feb?style=flat-square)](LICENSE)
[![Base: foxhound v0.8.3.5](https://img.shields.io/badge/base-foxhound%20v0.8.3.5-555?style=flat-square)](CHANGELOG_KESTREL.md)
[![Windows 10/11 · D3D12](https://img.shields.io/badge/platform-Windows%2010%2F11%20%C2%B7%20D3D12-444?style=flat-square)](#quick-start)

A performance- and stability-focused fork of [`foxhound` v0.8.3.5](https://github.com/readmet3xt-lab/foxhound) for running Xbox Series (GDK) executables on Windows PCs.  
Built to cut CPU submission overhead, smooth out frame-time spikes, and keep memory under control on **12 GB VRAM / 32 GB RAM** systems — ready to run out of the box with tuned defaults.

> [!NOTE]
> **No game files, assets, keys, or title profiles are stored or distributed here.** The layer runs only files you already have the right to use. See [docs/asset-policy.md](docs/asset-policy.md).

---

## Benchmarks

Measured on **RTX 5070 12 GB · Ryzen 9 5900X · 32 GB RAM** at **4K native Series X** (no DLSS, no frame generation, RT off, `dist` build):

| Scenario | `foxhound` v0.8.3.5 | **foxhound-Kestrel** | Difference |
| :--- | :---: | :---: | :---: |
| Still scene (median / p90) | 46.9 / 50.2 ms (21.3 fps) | **35.3 / 36.6 ms (28.3 fps)** | **+33% fps** (−11.6 ms) |
| Still scene slow frames (>50 ms) | 52.9% | **6.3%** | **−46.6 pp** |
| 12-min traversal (median / p90) | 60.9 / 76.2 ms (16.4 fps) | **49.4 / 54.0 ms (20.2 fps)** | **+23% fps** (−11.5 ms) |
| 12-min traversal frames >100 ms | 3.2% | **1.0%** | **−2.2 pp** |
| 12-min worst stutter spike | 699 ms | **190 ms** | **−73%** |
| VRAM usage (still scene, `POOL_SMALL_APART`) | 11.76 GB | **9.42 GB** | **−2.2 GB VRAM** |
| Peak private RAM (32 GB host) | 30.2–31.1 GB | **28–29 GB** | **~2 GB lower** |
| 51-min live playtest | — | **63,200 frames · 0 crashes** | **0 device removed** |

### Scaling by Scene Load (Draw-Matched Traversal)

| Draws / frame | `foxhound` v0.8.3.5 | **foxhound-Kestrel** | Submit prep |
| :--- | :---: | :---: | :---: |
| 3,000–4,500 | 51.0 ms (19.6 fps) | **37.1 ms (27.0 fps)** | 26.3 → **18.9 ms** |
| 4,500–6,000 | 62.1 ms (16.1 fps) | **46.5 ms (21.5 fps)** | 36.0 → **20.1 ms** |
| 6,000–7,500 | 63.7 ms (15.7 fps) | **53.0 ms (18.9 fps)** | 28.4 → **15.6 ms** |
| **Weighted shared bins** | **57.4 ms (17.4 fps)** | **45.3 ms (22.1 fps)** | **+27% fps** |

---

## What Changed

| Area | What it solves | Main changes |
| :--- | :--- | :--- |
| **Submission & CPU** | Cuts submission stalls, lock contention, and cross-CCD latency on Ryzen 9 | Guarded `PLACED_READS`, pooled write-back scratch (`SCRATCH_PLACED`), lock-free `JOURNAL_MIRROR` (#527/#528), per-thread retirement (`host/retire.rs`, #433), `COPY_UNLOCKED`, `LATE_FENCE`, 4 KiB `GUARD_PAGES`, `ASK_NEAR`, soft `DUAL_CCD` |
| **VRAM & RAM** | Cuts VRAM by **−2.2 GB**, stops fragmentation holes, and reduces working-set pressure | Small textures segregated into dedicated blocks (`POOL_SMALL=1` + `POOL_SMALL_APART=1`, wasted block space 1.82 → 0.48 GB), `REPACK` 2-min retry, `RELEASE_STALE_SLOTS`, `CACHE_FILES=1`, sliced sweeps, `WINDOW_ROOM=1`, `SECTION_MB=16`, `COPY_BACK=0` |
| **Shaders & Stability** | Shortens heavy DXIL shaders by 9–21% and translates more wave64 compute safely | `SHADER_OPT=447` (`MASKED` + `LICM`), `MASK_RECIPES=1` (Darner #312), paired wave64 lowering capped at ≤120 VGPRs, `INDIRECT_BATCH=4`, dispatch pipeline priority, thin-list ordering, lighting/NaN guards, upstream fixes (#457, #499–#511, #525, #528, Darner #104) |
| **Diagnostics & Launcher** | Ready out of the box with PortWatch-compliant defaults (4K output, no frame gen, RT off) | All tuned defaults enabled in `foxhound-Kestrel.exe` and `scripts/play-kestrel.ps1`, plus `VICTORY_SLOW_FRAMES` (`host/slow.rs`) and duration-bucketed GPU profiler (`host/prof.rs`) |

Full technical breakdown: **[CHANGELOG_KESTREL.md](CHANGELOG_KESTREL.md)**.

---

## Quick Start

1. Download **`foxhound-kestrel-windows-x64.zip`** from [Releases](https://github.com/JaumeMarRib/foxhound-Kestrel/releases) and extract into one folder.
2. Run **`foxhound-Kestrel.exe`** *(unsigned binary: SmartScreen → More info → Run anyway)*.
3. Select the executable folder and load a **`foxhound` v0.8.3.5-compatible title profile** (`profile.toml` + `bcpack-tables.bin`, supplied separately).
4. *(Optional)* Point the launcher to [NVIDIA Streamline SDK](https://github.com/NVIDIA-RTX/Streamline/releases) for **DLSS**, or [AMD FidelityFX SDK 2.x](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/releases) for **FSR**.
5. Press **Play** and let the first-time shader translation and pipeline compilation finish once. Press **F1** in-game for settings or **F3** for the stats panel.

**Requirements:** Windows 11 (or Windows 10 22H2 with D3D12 Agility SDK) · Direct3D 12 SM 6.6 + Mesh Shaders (tuned for 12 GB+ NVIDIA RTX; AMD runs; Intel Arc untested) · 32 GB RAM recommended (16 GB minimum) · SSD with ~10 GB free for caches.

<details>
<summary><b>Build from Source & PowerShell Launcher</b></summary>

Requires Rust (`rust-toolchain.toml`) on Windows (`.NET Framework csc.exe` is built into Windows 10/11):

```powershell
# Build foxhound-Kestrel.exe + victory.exe + release zip (strips local paths)
powershell -ExecutionPolicy Bypass -File .\scripts\build-launcher.ps1 -Package
```

Direct PowerShell launch:

```powershell
.\scripts\play-kestrel.ps1 -Exe "C:\Path\To\Folder" -Res 1440 -Dlss quality
```

</details>

---

## Credits & License

Built on [`foxhound` v0.8.3.5](https://github.com/readmet3xt-lab/foxhound) and upstream community fixes — see [CHANGELOG_KESTREL.md](CHANGELOG_KESTREL.md) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).  
Licensed under **GPL-3.0-or-later** ([LICENSE](LICENSE)).
