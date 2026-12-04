//! A record of each slow frame (`VICTORY_SLOW_FRAMES=100`: presents that came 100 ms or
//! more after the one before; `1` means the same; off unless asked).
//!
//! The statistics lines are averages over a second, where one frame of 200 ms among twenty
//! of 40 ms barely shows. This says, for each slow frame, what the counters moved by since
//! the present before it and what Windows had to bring back to memory meanwhile. Every
//! ten seconds it says the same for the average frame under the limit, to compare against.
//!
//! The counters are the statistics lines' own. Those lines take them to zero, so the
//! record reads them just before the frame meter ([`before_meter`]) and takes its next
//! beginning just after it ([`after_meter`]). Work of threads other than the submitting
//! one is attributed to the frame during which it was counted.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Since the start: pipeline waits, the microseconds they took, and the microseconds
/// of the once-a-second sweep.
static PIPELINE_WAITS: AtomicU64 = AtomicU64::new(0);
static PIPELINE_WAIT_US: AtomicU64 = AtomicU64::new(0);
static SWEEP_US: AtomicU64 = AtomicU64::new(0);

/// A draw or dispatch waited this long for its host pipeline.
pub(crate) fn pipeline_waited(waited: Duration) {
    PIPELINE_WAITS.fetch_add(1, Relaxed);
    PIPELINE_WAIT_US.fetch_add(waited.as_micros() as u64, Relaxed);
}

/// The once-a-second sweep held the submitting thread this long.
pub(super) fn swept(us: u64) {
    SWEEP_US.fetch_add(us, Relaxed);
}

/// What the submitting thread's "lists' steps" are made of besides the refreshes and the
/// copies, which `super::SPLIT` already has. Each is timed where no other is, so their sum
/// with those two never counts a moment twice.
#[derive(Clone, Copy)]
pub(crate) enum Step {
    /// Staging buffers of textures brought up to date (a batch of them).
    Textures,
    /// Steps of our own run as they are (`Step::Run`, `Step::Host`).
    Runs,
    /// What shaders will write noted in its copy, snapshots included.
    ShaderWrites,
    /// The uploads a list's prelude records, looked at again.
    PreludeUploads,
    /// A list's prelude recorded, or handed to its thread.
    Preludes,
    /// Movie planes read.
    Planes,
}

const KINDS: usize = 6;
static STEP_NS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];
static STEP_COUNT: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];
/// The stretches of lists' steps: their wall time in time stamp counter ticks and the
/// submitting thread's own cycles in them (the same ticks: the share it was on a processor),
/// their wall time in ns, and the process's page faults meanwhile.
static STRETCHES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Whether the record is on: the timers below read no clock otherwise.
fn recording() -> bool {
    limit().is_some()
}

/// Times one step of `kind` until dropped.
pub(crate) struct Timed(Option<(Step, Instant)>);

pub(crate) fn step(kind: Step) -> Timed {
    Timed(recording().then(|| (kind, Instant::now())))
}

impl Drop for Timed {
    fn drop(&mut self) {
        if let Some((kind, began)) = self.0.take() {
            STEP_NS[kind as usize].fetch_add(began.elapsed().as_nanos() as u64, Relaxed);
            STEP_COUNT[kind as usize].fetch_add(1, Relaxed);
        }
    }
}

/// This thread's cycles since it began: time stamp counter ticks it spent on a processor.
fn thread_cycles() -> u64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> *mut std::ffi::c_void;
        // (As `crate::timeline` declares it.)
        fn QueryThreadCycleTime(thread: *mut std::ffi::c_void, cycles: *mut u64) -> i32;
    }
    let mut cycles = 0;
    // SAFETY: this thread's own pseudo handle and our out value.
    unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) };
    cycles
}

fn ticks() -> u64 {
    // SAFETY: reads the time stamp counter.
    unsafe { std::arch::x86_64::_rdtsc() }
}

/// One stretch of a submission's lists' steps, from here until dropped, on this thread.
pub(crate) struct Stretch(Option<(Instant, u64, u64, u32)>);

pub(crate) fn stretch() -> Stretch {
    Stretch(recording().then(|| (Instant::now(), ticks(), thread_cycles(), process_now().0)))
}

impl Drop for Stretch {
    fn drop(&mut self) {
        let Some((began, tsc, cycles, faults)) = self.0.take() else {
            return;
        };
        let (ran, wall) = (thread_cycles().wrapping_sub(cycles), ticks().wrapping_sub(tsc));
        STRETCHES[0].fetch_add(wall, Relaxed);
        STRETCHES[1].fetch_add(ran.min(wall), Relaxed);
        STRETCHES[2].fetch_add(began.elapsed().as_nanos() as u64, Relaxed);
        STRETCHES[3].fetch_add(u64::from(process_now().0.wrapping_sub(faults)), Relaxed);
    }
}

// Where each counter is in a sample. The first sixteen are `super::SPLIT`'s parts.
const AFTER_SEND: usize = 16;
const SUBMISSION: usize = 17; // two: preparing, waiting for the card (us)
const CARD_CLOCK: usize = 19; // three: idle, idle behind us, stood (us)
const PREPARING: usize = 22; // four: copy us, copy bytes, texture us, texture bytes
const COPY_BACK: usize = 26; // two: us, bytes
const REFRESH: usize = 28; // three: us (all threads), bytes looked at, bytes copied
const ASKS: usize = 31; // two: write watch calls, ns
const TEXTURES: usize = 33; // three: refresh us (all threads), detiled, detiled bytes
const DESCRIPTORS: usize = 36; // two: mirroring us, us waited for it
const WAITS: usize = 38; // two: pipeline waits, us
const SWEEP: usize = 40;
const PIPELINES: usize = 41; // two: made, loaded
const DRAWS: usize = 43;
const STEP_TIME: usize = 44; // [`KINDS`] of them (ns), as [`STEP_NS`]
const STEP_TIMES: usize = STEP_TIME + KINDS; // as many, as [`STEP_COUNT`]
const STRETCH: usize = STEP_TIMES + KINDS; // four, as [`STRETCHES`]
const CPU_TIME: usize = STRETCH + 4; // of the process, in 100 ns
const FAULTS: usize = CPU_TIME + 1; // of the process, soft and hard (32 bits)
const PAGE_READS: usize = FAULTS + 1; // two: pages the PC read from disk, reads (32 bits)
const FIELDS: usize = PAGE_READS + 2;

type Sample = [u64; FIELDS];

/// What the system reads from disk to answer page faults, since it started: pages and
/// reads, then its free and committed pages (for the test of the offsets).
fn system_paging() -> Option<[u32; 4]> {
    #[link(name = "ntdll", kind = "raw-dylib")]
    unsafe extern "system" {
        /// `SystemPerformanceInformation` is class 2; an NTSTATUS, negative when it failed.
        fn NtQuerySystemInformation(class: u32, out: *mut std::ffi::c_void, len: u32, written: *mut u32) -> i32;
    }
    let mut buffer = [0u64; 256];
    let mut written = 0u32;
    // SAFETY: a buffer of that length, aligned for its 64-bit fields, and our own count.
    let status = unsafe {
        NtQuerySystemInformation(2, buffer.as_mut_ptr().cast(), std::mem::size_of_val(&buffer) as u32, &mut written)
    };
    if status < 0 || written < 88 {
        return None;
    }
    // The 32-bit field at byte offset `at`.
    let field = |at: usize| (buffer[at / 8] >> ((at % 8) * 8)) as u32;
    // PageReadCount, PageReadIoCount, AvailablePages, CommittedPages.
    Some([field(80), field(84), field(44), field(48)])
}

/// This process's page faults since it started, its working set in bytes and the
/// processor time of all its threads in 100 ns.
fn process_now() -> (u32, u64, u64) {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    // SAFETY: plain data the calls fill in, our own process.
    unsafe {
        let mut memory: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        memory.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        K32GetProcessMemoryInfo(GetCurrentProcess(), &mut memory, memory.cb);
        let [mut created, mut exited, mut kernel, mut user]: [FILETIME; 4] = std::mem::zeroed();
        GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user);
        let whole = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        (memory.PageFaultCount, memory.WorkingSetSize as u64, whole(kernel) + whole(user))
    }
}

/// The counters as of now, and the process's working set.
fn sample() -> (Sample, u64) {
    let mut s = [0u64; FIELDS];
    let read = |a: &AtomicU64| a.load(Relaxed);
    for (to, from) in s.iter_mut().zip(super::SPLIT.iter()) {
        *to = read(from);
    }
    s[AFTER_SEND] = read(&super::AFTER_SEND);
    for i in 0..2 {
        s[SUBMISSION + i] = read(&super::SUBMISSION_US[i]);
        s[COPY_BACK + i] = read(&super::COPY_BACK[i]);
    }
    for i in 0..3 {
        s[CARD_CLOCK + i] = read(&super::CARD_CLOCK_US[i]);
    }
    for i in 0..4 {
        s[PREPARING + i] = read(&super::PREPARING[i]);
    }
    for path in &crate::shadow::REFRESH_PATHS {
        s[REFRESH] += read(&path[3]);
        s[REFRESH + 1] += read(&path[1]);
        s[REFRESH + 2] += read(&path[2]);
    }
    s[ASKS] = read(&crate::watch::KERNEL_ASKS[0]);
    s[ASKS + 1] = read(&crate::watch::KERNEL_ASKS[3]);
    s[TEXTURES] = read(&crate::texture::REFRESH_WAITS[3]);
    s[TEXTURES + 1] = read(&crate::texture::DETILES[0]);
    s[TEXTURES + 2] = read(&crate::texture::DETILES[1]);
    s[DESCRIPTORS] = read(&crate::descriptor::SYNCED[3]);
    s[DESCRIPTORS + 1] = read(&crate::descriptor::SYNCED[6]);
    s[WAITS] = read(&PIPELINE_WAITS);
    s[WAITS + 1] = read(&PIPELINE_WAIT_US);
    s[SWEEP] = read(&SWEEP_US);
    s[PIPELINES] = crate::pipeline::made();
    s[PIPELINES + 1] = crate::pipeline::loaded();
    s[DRAWS] = crate::draw::drawn();
    for i in 0..KINDS {
        s[STEP_TIME + i] = read(&STEP_NS[i]);
        s[STEP_TIMES + i] = read(&STEP_COUNT[i]);
    }
    for i in 0..4 {
        s[STRETCH + i] = read(&STRETCHES[i]);
    }
    let (faults, working_set, cpu) = process_now();
    s[CPU_TIME] = cpu;
    s[FAULTS] = u64::from(faults);
    let [pages, reads, ..] = system_paging().unwrap_or_default();
    s[PAGE_READS] = u64::from(pages);
    s[PAGE_READS + 1] = u64::from(reads);
    (s, working_set)
}

/// How far each counter moved. The system's 32-bit ones wrap; any other that is lower
/// than before was taken to zero meanwhile, so what it says now is what it gained.
fn moved(before: &Sample, now: &Sample) -> [f64; FIELDS] {
    std::array::from_fn(|i| {
        let by = if i >= FAULTS {
            u64::from((now[i] as u32).wrapping_sub(before[i] as u32))
        } else {
            now[i].checked_sub(before[i]).unwrap_or(now[i])
        };
        by as f64
    })
}

/// The counters' part of a line, for a frame (or an average one) of `ms`.
fn text(d: &[f64; FIELDS], ms: f64) -> String {
    let split = |i: usize| d[i] / 1e6;
    let all: f64 = [0, 1, 2, 3, 4, 5, 11, 12, 13, 14, 15].iter().map(|&i| split(i)).sum();
    let us = |i: usize| d[i] / 1e3;
    let mb = |i: usize| d[i] / (1 << 20) as f64;
    format!(
        "{:.0} draws; the submitting thread {all:.1} ms in submissions (watch {:.1}, under flights {:.1}, lists' steps {:.1} \
         of them refreshes {:.1}, copies {:.1}, snapshots {:.1}, card copies {:.1}, sending {:.1}, lock {:.1}, planning {:.1}, \
         flights {:.1}, heaps and sweep {:.1}, heap records {:.1}) and {:.1} after them; preparing {:.1}, waiting for the card \
         {:.1}; card idle {:.1} ({:.1} behind us), stood for it {:.1}; title memory copied {:.1} ms {:.1} MB, textures {:.1} ms \
         {:.1} MB, copied back {:.1} ms {:.1} MB; buffer refreshes, all threads, {:.1} ms, {:.0} MB looked at, {:.1} MB copied; \
         write watch {:.0} calls {:.1} ms; texture refreshes, all threads, {:.1} ms, {:.0} detiled {:.1} MB; descriptors {:.1} ms \
         ({:.1} waited for); pipelines {:.0} made, {:.0} loaded, {:.0} waits {:.1} ms; sweep {:.1} ms; processor {:.1} cores, \
         {:.0} page faults of ours, {:.0} pages read from disk by the PC in {:.0} reads{}",
        d[DRAWS],
        split(0),
        split(1),
        split(2),
        split(6),
        split(7),
        split(3),
        split(4),
        split(5),
        split(11),
        split(12),
        split(13),
        split(14),
        split(15),
        d[AFTER_SEND] / 1e6,
        us(SUBMISSION),
        us(SUBMISSION + 1),
        us(CARD_CLOCK),
        us(CARD_CLOCK + 1),
        us(CARD_CLOCK + 2),
        us(PREPARING),
        mb(PREPARING + 1),
        us(PREPARING + 2),
        mb(PREPARING + 3),
        us(COPY_BACK),
        mb(COPY_BACK + 1),
        us(REFRESH),
        mb(REFRESH + 1),
        mb(REFRESH + 2),
        d[ASKS],
        d[ASKS + 1] / 1e6,
        us(TEXTURES),
        d[TEXTURES + 1],
        mb(TEXTURES + 2),
        us(DESCRIPTORS),
        us(DESCRIPTORS + 1),
        d[PIPELINES],
        d[PIPELINES + 1],
        d[WAITS],
        us(WAITS + 1),
        us(SWEEP),
        if ms > 0.0 { d[CPU_TIME] / 1e4 / ms } else { 0.0 },
        d[FAULTS],
        d[PAGE_READS],
        d[PAGE_READS + 1],
        steps_text(d),
    )
}

/// The lists' steps told apart: what each kind took, what is left of them, how much of their
/// time the submitting thread was on a processor (the rest it waited: a lock, a page read from
/// disk, or the scheduler) and the process's page faults meanwhile.
fn steps_text(d: &[f64; FIELDS]) -> String {
    let ms = |i: usize| d[STEP_TIME + i] / 1e6;
    let n = |i: usize| d[STEP_TIMES + i];
    // `super::SPLIT`: 2 the lists' steps, 6 their refreshes, 7 their copies and fills.
    let told: f64 = (0..KINDS).map(ms).sum();
    let rest = (d[2] - d[6] - d[7]) / 1e6 - told;
    let [wall, ran, wall_ns, faults] = [d[STRETCH], d[STRETCH + 1], d[STRETCH + 2], d[STRETCH + 3]];
    format!(
        "; the steps apart: textures {:.1} ms ({:.0}), runs {:.1} ({:.0}), shader writes {:.1} ({:.0}), prelude uploads {:.1} \
         ({:.0}), preludes {:.1} ({:.0}), planes {:.1} ({:.0}), not told apart {:.1}; on a processor {:.0}% of {:.1} ms, {:.0} page \
         faults of the process meanwhile",
        ms(0),
        n(0),
        ms(1),
        n(1),
        ms(2),
        n(2),
        ms(3),
        n(3),
        ms(4),
        n(4),
        ms(5),
        n(5),
        rest,
        if wall > 0.0 { 100.0 * ran / wall } else { 0.0 },
        wall_ns / 1e6,
        faults,
    )
}

/// Memory as it stands: the working set (and what it moved by), the PC's free memory,
/// the card's memory of this process against its budget, and the PC's shared with it.
fn memory(working_set: u64, before: u64) -> String {
    let free = crate::host::available_physical_ram().unwrap_or(0);
    let video = super::host().and_then(|h| h.video_memory_info());
    let [used, budget, shared] =
        video.map_or([0; 3], |[own, shared]| [own.CurrentUsage, own.Budget, shared.CurrentUsage]);
    format!(
        "working set {} MB ({:+}), {} MB free; card memory {} of {} MB, shared {} MB",
        working_set >> 20,
        (working_set as i64 - before as i64) / (1 << 20),
        free >> 20,
        used >> 20,
        budget >> 20,
        shared >> 20
    )
}

/// The limit in ms a value of `VICTORY_SLOW_FRAMES` asks for.
fn asked(value: Option<&str>) -> Option<f64> {
    match value?.trim() {
        "1" => Some(100.0),
        other => other.parse::<f64>().ok().filter(|&ms| ms > 1.0),
    }
}

fn limit() -> Option<f64> {
    static LIMIT: OnceLock<Option<f64>> = OnceLock::new();
    *LIMIT.get_or_init(|| asked(std::env::var("VICTORY_SLOW_FRAMES").ok().as_deref()))
}

struct Record {
    /// The counters and the working set after the last present's frame meter.
    from: Sample,
    working_set: u64,
    /// The last present.
    at: Instant,
    /// The frames under the limit since they were last said: their number, time and counters.
    usual: (u64, f64, [f64; FIELDS]),
    said: Instant,
}

static RECORD: Mutex<Option<Record>> = Mutex::new(None);

/// What of our own memory in the PC's is where, said on a thread of its own (it walks every
/// two-sided copy and asks the system about their pages).
fn our_memory() {
    let spawned = std::thread::Builder::new().name("victory-our-memory".into()).spawn(|| {
        let began = Instant::now();
        let line = our_memory_text();
        tracing::info!("our memory (VICTORY_SLOW_FRAMES, {} ms to say): {line}", began.elapsed().as_millis());
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "no thread for the record of our memory");
    }
}

fn our_memory_text() -> String {
    let sides = crate::shadow::two_sides();
    let resident = crate::residency::resident_bytes(&sides.samples);
    let [copies, copied, _, _] = crate::shadow::copies_alive();
    let [staging, uploads, shared] = crate::pool::pc_pools();
    let trims = super::ALLOCATOR_TRIMS[0].load(Relaxed) + super::ALLOCATOR_TRIMS[1].load(Relaxed);
    let mb = |b: u64| b >> 20;
    let windows = crate::shadow::window_places();
    let place = |p: crate::shadow::WindowPlace| {
        let [n, bytes, used, used_bytes] = windows.by[p as usize];
        format!("{n} ({} MB), {used} used in the last second ({} MB)", mb(bytes), mb(used_bytes))
    };
    use crate::shadow::WindowPlace as W;
    let windows_text = format!(
        "windows outside buffers: on the card {}; in the PC's memory {}; mapped on the card {}; in place {}; tiled {};         the windows' card sides {} MB of at most {} MB",
        place(W::Card),
        place(W::Pc),
        place(W::Mapped),
        place(W::InPlace),
        place(W::Tiled),
        mb(windows.card_room[0]),
        mb(windows.card_room[1]),
    );
    format!(
        "{copies} host copies of {} MB of title memory; {} two-sided ({} tiled): {} MB on the CPU's sides ({} in the working \
        set), the sides shaders see {} MB in the card's memory and {} MB in the PC's, {} MB more for rounding to 64 KiB; \
        blocks in the PC's memory (of them free): staging of textures {} MB ({}), upload and scratch {} MB ({}), shared {} MB \
        ({}); {trims} command allocators taken anew (VICTORY_ALLOCATOR_TRIM); {windows_text}",
        mb(copied),
        sides.copies,
        sides.tiled,
        mb(sides.cpu_sides),
        resident.map_or("?".into(), |b| mb(b).to_string()),
        mb(sides.in_card),
        mb(sides.in_pc),
        mb(sides.rounding),
        mb(staging[0]),
        mb(staging[1]),
        mb(uploads[0]),
        mb(uploads[1]),
        mb(shared[0]),
        mb(shared[1]),
    )
}

/// At each present, before the frame meter may take the counters to zero.
pub(super) fn before_meter() {
    let Some(limit) = limit() else { return };
    let now = Instant::now();
    let mut record = RECORD.lock().unwrap_or_else(|e| e.into_inner());
    let Some(record) = record.as_mut() else { return };
    let ms = (now - record.at).as_secs_f64() * 1000.0;
    record.at = now;
    let (counters, working_set) = sample();
    let d = moved(&record.from, &counters);
    if ms >= limit {
        tracing::info!(
            "slow frame {} (VICTORY_SLOW_FRAMES): {ms:.0} ms; {}; {}",
            crate::frame::current(),
            text(&d, ms),
            memory(working_set, record.working_set)
        );
    } else {
        let (frames, time, sum) = &mut record.usual;
        *frames += 1;
        *time += ms;
        for (to, by) in sum.iter_mut().zip(d) {
            *to += by;
        }
    }
    if now - record.said >= Duration::from_secs(10) && record.usual.0 > 0 {
        let (frames, time, sum) = std::mem::replace(&mut record.usual, (0, 0.0, [0.0; FIELDS]));
        let count = frames as f64;
        tracing::info!(
            "usual frame under {limit:.0} ms (VICTORY_SLOW_FRAMES), average of {frames}: {:.1} ms; {}; {}",
            time / count,
            text(&sum.map(|v| v / count), time / count),
            memory(working_set, working_set)
        );
        record.said = now;
        our_memory();
    }
}

/// At each present, after the frame meter: where the next frame is counted from.
pub(super) fn after_meter() {
    if limit().is_none() {
        return;
    }
    let (from, working_set) = sample();
    let mut record = RECORD.lock().unwrap_or_else(|e| e.into_inner());
    match record.as_mut() {
        Some(record) => (record.from, record.working_set) = (from, working_set),
        None => {
            let now = Instant::now();
            *record = Some(Record { from, working_set, at: now, usual: (0, 0.0, [0.0; FIELDS]), said: now });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limit_is_asked_for() {
        assert_eq!(asked(None), None);
        assert_eq!(asked(Some("0")), None);
        assert_eq!(asked(Some("")), None);
        assert_eq!(asked(Some("x")), None);
        assert_eq!(asked(Some("1")), Some(100.0));
        assert_eq!(asked(Some("150")), Some(150.0));
    }

    #[test]
    fn counters_taken_to_zero_or_wrapped_still_count() {
        let mut before = [0u64; FIELDS];
        let mut now = [0u64; FIELDS];
        (before[0], now[0]) = (10, 25);
        (before[1], now[1]) = (1000, 7);
        (before[FAULTS], now[FAULTS]) = (u64::from(u32::MAX - 1), 3);
        let d = moved(&before, &now);
        assert_eq!((d[0], d[1], d[FAULTS]), (15.0, 7.0, 5.0));
    }

    #[test]
    fn the_systems_paging_fields_are_where_we_read_them() {
        use windows_sys::Win32::System::ProcessStatus::{K32GetPerformanceInfo, PERFORMANCE_INFORMATION};
        let [_, _, free, committed] = system_paging().expect("the system's counts");
        // SAFETY: a sized structure the call fills in.
        let known = unsafe {
            let mut p: PERFORMANCE_INFORMATION = std::mem::zeroed();
            p.cb = size_of::<PERFORMANCE_INFORMATION>() as u32;
            assert!(K32GetPerformanceInfo(&mut p, p.cb) != 0);
            p
        };
        // Both move while we ask: within an eighth, or a GiB.
        let close = |a: u64, b: u64| a.abs_diff(b) <= (b / 8).max((1 << 30) / known.PageSize as u64);
        assert!(close(u64::from(free), known.PhysicalAvailable as u64), "{free} {}", known.PhysicalAvailable);
        assert!(close(u64::from(committed), known.CommitTotal as u64), "{committed} {}", known.CommitTotal);
    }

    #[test]
    fn a_thread_that_sleeps_is_off_the_processor_and_one_that_spins_is_on_it() {
        // (Other tests run beside this one: the shares are far apart.)
        let share = |work: &dyn Fn()| {
            let (tsc, cycles) = (ticks(), thread_cycles());
            work();
            (thread_cycles() - cycles) as f64 / (ticks() - tsc) as f64
        };
        let slept = share(&|| std::thread::sleep(Duration::from_millis(50)));
        let spun = share(&|| {
            let began = Instant::now();
            while began.elapsed() < Duration::from_millis(50) {
                std::hint::black_box(0u64);
            }
        });
        assert!(slept < 0.2, "{slept}");
        assert!(spun > 0.5 && spun < 1.2, "{spun}");
    }

    #[test]
    fn the_steps_not_told_apart_are_what_is_left() {
        let mut d = [0.0; FIELDS];
        (d[2], d[6], d[7]) = (100e6, 15e6, 5e6);
        (d[STEP_TIME + Step::Runs as usize], d[STEP_TIMES + Step::Runs as usize]) = (30e6, 7.0);
        (d[STEP_TIME + Step::ShaderWrites as usize], d[STEP_TIMES + Step::ShaderWrites as usize]) = (20e6, 4000.0);
        (d[STRETCH], d[STRETCH + 1], d[STRETCH + 2]) = (200.0, 50.0, 101e6);
        let line = steps_text(&d);
        assert!(line.contains("runs 30.0 (7)"), "{line}");
        assert!(line.contains("shader writes 20.0 (4000)"), "{line}");
        assert!(line.contains("not told apart 30.0"), "{line}");
        assert!(line.contains("on a processor 25% of 101.0 ms"), "{line}");
    }

    #[test]
    fn a_line_says_where_our_memory_is() {
        let line = our_memory_text();
        assert!(line.contains("host copies of"), "{line}");
        assert!(line.contains("blocks in the PC's memory"), "{line}");
    }

    #[test]
    fn a_line_says_the_frame() {
        let mut d = [0.0; FIELDS];
        d[0] = 2e6;
        d[DRAWS] = 4000.0;
        d[CPU_TIME] = 12.0 * 100.0 * 1e4;
        let line = text(&d, 100.0);
        assert!(line.starts_with("4000 draws; the submitting thread 2.0 ms in submissions"), "{line}");
        assert!(line.contains("processor 12.0 cores"), "{line}");
    }
}
