# Starts a program on foxhound-Kestrel with the settings tested on a 12 GB RTX card (Series X profile,
# 2560x1440 output, DLSS Quality when NVIDIA Streamline is set up).
#
#   .\scripts\play-kestrel.ps1 -Exe 'D:\Games\MyCopy'
#   .\scripts\play-kestrel.ps1 -Exe ... -Dlss off            the program's own upscaling, no DLSS
#   .\scripts\play-kestrel.ps1 -Exe ... -Dlss balanced -FrameGen
#   .\scripts\play-kestrel.ps1 -Exe ... -SeriesS             Series S profile (1280x720 inside, faster, softer)
#   .\scripts\play-kestrel.ps1 -Exe ... -Build diag          diagnostics build (slower; captures, timelines)
#   .\scripts\play-kestrel.ps1 -Exe ... -More @{VICTORY_AMBIENT_SPECULAR='0'}   add or override switches
#   .\scripts\play-kestrel.ps1 -Exe ... -PrepareOnly         translate shaders and compile pipelines, do not start
#   .\scripts\play-kestrel.ps1 -Exe ... -NoPrepare           start at once (the run compiles what is missing: stutter)
#
# Before the program starts, the launcher translates the program's shaders (a few minutes, once per build of foxhound-Kestrel
# and per set of switches) and compiles every pipeline earlier runs asked for (minutes after a new build or driver,
# seconds otherwise). Both use the very switches of the run: translations made with other switches are not found
# by the run, which then translates and compiles while you play.
#
# Build first (README). Run from a normal window, not as administrator. Each run writes a log to
# %LOCALAPPDATA%\victory\logs. Every VICTORY_... switch is described in a comment where the code reads it.
param(
    [Parameter(Mandatory)][string]$Exe,
    [ValidateSet('diag', 'release')][string]$Build = 'release',
    [switch]$SeriesS,
    # 1440: output and scene 2560x1440 (Series X, the image is patched); 3440: output and scene 3440x1440
    # ultrawide (Series X, the image is patched); 1080to1440: scene 1920x1080 upscaled by the program;
    # 4k: the stock Series X output (3840x2160).
    # (0.8.3's 1200 is gone: no profile patches the output to 1920x1200.)
    [ValidateSet('1440', '3440', '1080to1440', '4k')][string]$Res = '4k',
    # DLSS Super Resolution in place of the program's upscaling; needs NVIDIA Streamline (README).
    [ValidateSet('off', 'dlaa', 'quality', 'balanced', 'performance', 'ultraperformance')][string]$Dlss = 'quality',
    # DLSS Frame Generation (RTX 40 or later, hardware-accelerated GPU scheduling on); needs DLSS.
    [switch]$FrameGen,
    # Frames begin every 1/Fps s whatever the program asks (it asks 1/30); the frame time is the layer's limit.
    [ValidateRange(1, 1000)][int]$Fps = 0,
    [switch]$PrepareOnly,
    [switch]$NoPrepare,
    [hashtable]$More = @{}
)
$repo = Split-Path $PSScriptRoot -Parent
$settings = @{
    # Submission and copy machinery
    VICTORY_THIN = '1'; VICTORY_JOIN_PARTS = '8'; VICTORY_RELAY = '2'; VICTORY_RELAY_COPY = '1'; VICTORY_WIDE_BACK = '1'
    VICTORY_CARD_REHASH_RUNS = '1'; VICTORY_JOIN_COPIES = '1'; VICTORY_CARD_STEPS = '2'
    VICTORY_CARD_BUFFERS_MIN_KB = '64'; VICTORY_INDIRECT_WINDOW = '1'; VICTORY_INDIRECT_BATCH = '4'
    VICTORY_UPLOAD_AHEAD = '1'; VICTORY_SHOW_AFTER = '1'; VICTORY_MAP_THREADS = '1'
    # Shader writes into big write-combined copies stay on the card (-5 ms a frame)
    VICTORY_WC_NO_BACK = '1'; VICTORY_WC_NO_BACK_MIN_KB = '1024'
    # The program's page-mapping copies kept without Windows views (no heavy scene freezes at scene cuts)
    VICTORY_SOFT_VIEWS = 'copies'
    # Textures: pool with no blocks made ahead, no catch-up, levels not on demand (sharp); passes of 16 ms, the
    # layer's own default again (0.8.3 set 24 here and in the launcher without an A/B)
    VICTORY_TEXTURE_POOL = '1'; VICTORY_RIPE_BLOCKS = '0'; VICTORY_TEXTURE_NO_WAIT = '1'; VICTORY_TEXTURE_CATCHUP = '0'
    VICTORY_LEVELS_ON_DEMAND = '0'
    VICTORY_PRELUDE_UPLOADS = '1'; VICTORY_SHOW_NEW_LATER = '1'; VICTORY_POOL_SMALL = '1'; VICTORY_POOL_SMALL_APART = '1'; VICTORY_TABLED_REREAD = '1'
    VICTORY_QUEUE_HOST_TEXTURES = '0'
    # The card's texture blocks mostly free are emptied and their textures made again elsewhere (foxhound PR 556, mandy);
    # host view slots made from a record the title let go are made null so the card's memory comes back (VRAM at 4K)
    VICTORY_REPACK = '1'; VICTORY_RELEASE_STALE_SLOTS = '1'
    # Fills next to each other made as one (mandy #473)
    VICTORY_MERGE_FILLS = '1'
    # The copy behind an aliased R9G9B9E5 view goes from texture to texture, not through a buffer (mandy: -2.6 ms a frame)
    VICTORY_ALIAS_DIRECT = '1'
    # A frame's texture passes within 8 ms together; helpers woken at each submission's start (PR #13)
    VICTORY_TEXSPK_PASS_MS = '8'; VICTORY_PASSES_HOT = '1'
    VICTORY_SUBMIT_SPLIT = '1'; VICTORY_ASK_FIRST = '1'; VICTORY_OFF_LINE = '1'
    # Write faults without the guards' lock (issue #8): the program's threads waited 13-17 ms a frame; 2-3 % faster
    VICTORY_FAULT_UNLOCKED = '1'
    # Stores into guarded memory done beside the guard; blocks written again and again left open for 50 ms
    # (2026-11-28: waits for the guards 8.7 -> 2.5 ms a frame, changes of protection 14.3 -> 8.7 ms)
    VICTORY_STORE_BESIDE = '1'; VICTORY_GUARD_HOT = '50'
    # Descriptor heaps' records
    VICTORY_HEAP_SYNC_FIRST = '1'; VICTORY_SYNC_IN_PLACE = '1'; VICTORY_SPANS_QUICK = '1'; VICTORY_SYNC_FINE = '1'
    VICTORY_HEAP_SYNC_AT_SUBMIT = '1'
    # Keep the buffer range covered by each host copy up to date as the heap's slots change, instead of making
    # the spans again from the slots at every pass (After ProjectLeonida/mandy d367675c7: frame median -1.6 ms
    # standing on an RTX 4060 Ti, about -5 ms walking on an RX 6800).
    VICTORY_INDEX_HEAP_SPANS = '1'
    # The layer's own threads that a frame waits for run above normal priority (one run each: heavy scene frame time
    # mean 37.2 -> 36.6 ms, worst second 74.8 -> 63.8, median unchanged)
    VICTORY_HELPER_PRIORITY = '1'
    # Light without the program's ray tracing: an estimate of indirect light and of reflections
    VICTORY_AMBIENT = '0.8'; VICTORY_AMBIENT_AIR = '1.5'; VICTORY_AMBIENT_SPECULAR = '1'
    # The stand-in's bounds (after ProjectLeonida/mandy's launcher): what the title's own result may keep is 2 times the
    # estimate, not 4 (a room looked towards a window or the sky went very bright); reflections no brighter than half the
    # room's light (the sky every missed ray holds made eyes glow white and wooden floors an oily white sheen); the light of
    # glass, particles and the dust in a room's air no more than 4 times the light around (white specks all over rooms).
    # The last two follow programs the title profile names (roles ambient.reflect, ambient.alpha) and do nothing without them.
    VICTORY_AMBIENT_MOST = '2'; VICTORY_REFLECT_MOST = '0.5'; VICTORY_AMBIENT_ALPHA = '4'
    # A NaN a shader writes is made 0 before the title's blur and upscaler spread it (black blobs on faces and in the air);
    # an image store keeps its infinity (the water's 'no surface' value). mandy's LEONIDA_NAN_SCRUB.
    VICTORY_NAN_GUARD = '1'
    # The immediate samplers of the programs the title profile lists (role static_samplers_linear: the tonemap's) filter
    # linearly, for the posterized picture (its colour grading tables read unfiltered came out in bands).
    VICTORY_STATIC_SAMPLERS_LINEAR = 'profile'
    # With ray tracing off, ray walks end at the root (every ray a miss), and the resolve and ray-activation programs run
    # on those misses: left out, foliage in shade and blinds showed magenta blocks (mandy, klbf-lab 64ff6a0). The two belong together.
    # OFF here (user's call, 2026-12-04): they cost ~9 ms a frame on the boat with the walk script (50.5 vs 59.4 ms, one pair
    # of games). Not looked at in the picture: if the magenta blocks above come back, turn both on again.
    VICTORY_BVH_MISS = '0'; VICTORY_RT_RESOLVE = '0'
    # Pixel programs keep the console's early depth test
    VICTORY_EARLY_DEPTH = '1'
    # Pipelines the program makes are written down, so `victory warm` can make them ahead
    VICTORY_PIPELINE_BOOK = '1'
    # (KEEP_SHOWN, QUEUE_SNAPSHOT and PRESSURE_RELATIVE are no longer set here: the layer's defaults decide, as for
    # the launcher. 0.8.3 set KEEP_SHOWN=2, QUEUE_SNAPSHOT=1 and, above 16 GB of RAM, PRESSURE_RELATIVE=1 together
    # with 24 ms texture passes; the gain was measured for the four together, never one by one.)
    # A title copy or placed write in a submission's steps forgets only the copies refreshed ahead that it touches
    # (host.rs, title_written_at), not all of them. After mandy: RX 6800, frame -2.2 ms (+-1.0) median. '0' in -More: all.
    VICTORY_COPY_SCOPED = '1'
    # A thread also remembers what its asks for memory outside buffers found, while the buffers' and windows' tables
    # are unchanged (shadow.rs, quick_windows; after mandy d27ba8b68: frame -0.9 to -2.4 ms). '0' in -More: off.
    VICTORY_QUICK_FIND_WINDOWS = '1'
    # The title's physical pages in sections of 16 MiB instead of one section an allocation: the host walks a
    # section's views under its lock for each page it moves, and every map and unmap of the title's waits for it
    # (xmem.rs, section_pages; after mandy: frame mean 111.6 -> 94.4 ms, title memory held for mapping 43 -> 9 ms
    # a frame). Unset or '0' in -More: one section an allocation. Left out with VICTORY_PORT_CONSTANTS=1.
    VICTORY_SECTION_MB = '16'
    # The textures the title fills go back to its memory (texback.rs, PR 554), off: on the boat run of 2026-12-04 it
    # copied 3.56 GB back and took 'read-backs and lists' from 4.8 to 30 ms, frame 71.6 -> 50.5 ms with it off.
    VICTORY_COPY_BACK = '0'
    # foxhound-Kestrel performance pack (2026-12-04): guarded placed reads, pooled write-back scratch, 4 KiB guard pages,
    # tighter watch coalescing, card steps off submit lane, texture rehash backoff, lock-free journal mirror,
    # and soft dual-CCD placement (no-op on single-CCD / hybrid CPUs).
    VICTORY_PLACED_READS = '1'; VICTORY_SCRATCH_PLACED = '1'
    VICTORY_GUARD_PAGES = '1'; VICTORY_GUARD_PAGES_HOT_MS = '50'
    VICTORY_ASK_NEAR = '1'; VICTORY_CARD_STEPS_ASIDE = '1'
    VICTORY_TEXTURE_TURN_MAX = '64'; VICTORY_CARD_ALL = '1'
    VICTORY_JOURNAL_MIRROR = '1'; VICTORY_DUAL_CCD = '1'
    # v0.8.3.7 pack: window room, sliced texture sweeps, driver cache working-set eviction, late fence,
    # and verified DXIL shader passes (MASKED + LICM + mask recipes).
    VICTORY_WINDOW_ROOM = '1'; VICTORY_TEXTURE_SWEEP_STEPS = '1'; VICTORY_CACHE_FILES = '1'
    VICTORY_LATE_FENCE = '1'; VICTORY_SHADER_OPT = '447'; VICTORY_MASK_RECIPES = '1'
}
if (-not $SeriesS) {
    if ($Res -eq '1440') { $settings.VICTORY_NATIVE_1440P = '1' }
    elseif ($Res -eq '3440') { $settings.VICTORY_NATIVE_ULTRAWIDE = '1' }
    elseif ($Res -eq '1080to1440') { $settings.VICTORY_RENDER_1080P = '1' }
}
if ($Dlss -ne 'off') {
    $sl = if ($env:VICTORY_STREAMLINE_DIR) { $env:VICTORY_STREAMLINE_DIR } else { 'C:\dev\sdk\streamline-sdk-v2.14.16\bin\x64' }
    if (Test-Path (Join-Path $sl 'sl.interposer.dll')) {
        $settings.VICTORY_DLSS = '1'; $settings.VICTORY_DLSS_MODE = $Dlss; $settings.VICTORY_STREAMLINE_DIR = $sl
        if ($FrameGen) { $settings.VICTORY_FRAMEGEN = '1' }
    } else {
        Write-Host "No NVIDIA Streamline in $sl (set VICTORY_STREAMLINE_DIR, see README): running without DLSS."
    }
}
if ($Fps -gt 0) { $settings.VICTORY_FRAME_INTERVAL_US = [string][int][math]::Round(1000000 / $Fps) }
foreach ($k in $More.Keys) { $settings[$k] = $More[$k] }
$console = if ($SeriesS) { 'series-s' } else { 'series-x' }

$victory = Join-Path $repo "target\$Build\victory.exe"
if (-not (Test-Path $victory)) { Write-Host "No $victory. Build it first (README)."; return }
if (-not (Test-Path -LiteralPath $Exe)) { Write-Host "No $Exe."; return }
# A folder in place of the executable: the one .exe in it (of several, the one whose name begins with 'game').
if (Test-Path -LiteralPath $Exe -PathType Container) {
    $found = @(Get-ChildItem -LiteralPath $Exe -Filter *.exe -File)
    if ($found.Count -gt 1) { $found = @($found | Where-Object Name -like 'game*') }
    if ($found.Count -ne 1) { Write-Host "$Exe is a folder without one clear executable: give the program's .exe."; return }
    $Exe = $found[0].FullName
}
# Switches left over in this window are cleared; path settings stay (victory.toml gives them otherwise).
$paths = 'VICTORY_CONFIG', 'VICTORY_GAME_DIR', 'VICTORY_CACHE_DIR', 'VICTORY_DATA_DIR', 'VICTORY_STREAMLINE_DIR'
Get-ChildItem Env:VICTORY_* -ErrorAction SilentlyContinue | Where-Object { $_.Name -notin $paths } | ForEach-Object { Remove-Item "Env:$($_.Name)" }
foreach ($k in $settings.Keys) { Set-Item "Env:$k" $settings[$k] }

$logs = Join-Path $env:LOCALAPPDATA 'victory\logs'; New-Item -ItemType Directory -Force $logs | Out-Null
if (-not $NoPrepare) {
    # The tools cannot ask the card as a run does: NVIDIA and Intel cards run waves of 32 lanes, AMD cards the
    # console's 64 (no setting). With several cards the run uses the fast one, which an NVIDIA card is taken to be.
    $cards = @(Get-CimInstance Win32_VideoController -ErrorAction SilentlyContinue | ForEach-Object Name)
    if ($cards -match 'NVIDIA' -or -not ($cards -match 'AMD|Radeon')) { $env:VICTORY_HOST_WAVE = '32' }
    Push-Location $repo
    try {
        # Shaders: once per build and per set of switches (some change a translation; what is translated
        # already is found again, so a needless pass costs half a minute).
        $exeInfo = Get-Item $victory
        # The title profile decides translations too: its state line (which profile, its tables and roles) is part
        # of the stamp, so that a profile installed or changed later translates again.
        $profileLine = @(& $victory title-profile status $Exe 2>$null | Where-Object { "$_" -like 'PROFILE *' }) -join ' '
        $stamp = "$($exeInfo.Length) $($exeInfo.LastWriteTimeUtc.Ticks) $env:VICTORY_HOST_WAVE $profileLine " + (($settings.GetEnumerator() | Sort-Object Name | ForEach-Object { "$($_.Name)=$($_.Value)" }) -join ' ')
        $stampFile = Join-Path $env:LOCALAPPDATA "victory\prepared-$Build.txt"
        if ((Get-Content $stampFile -Raw -ErrorAction SilentlyContinue) -ne $stamp) {
            Write-Host 'Translating the program''s shaders (once per build: a few minutes, up to 15 on a first install; it uses the processor, not the card)...'
            & $victory shaders (Split-Path -Parent $Exe) 2>&1 | ForEach-Object { $l = "$_"; if ($l -match '^\d+ shaders in the cache') { Write-Host "  $l" } elseif ($l -notmatch '^\d{4}-\d\d-\d\dT') { $l } } | Select-Object -Last 3
            if ($LASTEXITCODE -eq 0) { [IO.File]::WriteAllText($stampFile, $stamp) }
        }
        Write-Host 'Compiling the pipelines earlier runs asked for (seconds, or minutes after a new build or driver)...'
        & $victory warm 2>&1 | ForEach-Object { $l = "$_"; if ($l -match '^\d+ of \d+') { Write-Host "  $l" } elseif ($l -notmatch '^\d{4}-\d\d-\d\dT') { $l } } | Select-Object -Last 2
    } finally { Pop-Location; Remove-Item Env:VICTORY_HOST_WAVE -ErrorAction SilentlyContinue }
}
if ($PrepareOnly) { return }
$log = Join-Path $logs ('foxhound-{0:yyyyMMdd-HHmmss}.log' -f (Get-Date))
$writer = [IO.StreamWriter]::new($log, $false, [Text.UTF8Encoding]::new($false)); $writer.AutoFlush = $true
$writer.WriteLine("# console=$console build=$Build switches: " + (($settings.GetEnumerator() | Sort-Object Name | ForEach-Object { "$($_.Name)=$($_.Value)" }) -join ' '))
Write-Host "Log: $log"
Push-Location $repo   # victory.toml is read from here
try { & $victory run $Exe --console $console --execute 2>&1 | ForEach-Object { $line = "$_"; $writer.WriteLine($line); $line } }
finally { Pop-Location; $writer.Dispose() }
