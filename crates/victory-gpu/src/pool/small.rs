//! Small upload and shared buffers placed in blocks made once
//! (`VICTORY_SMALL_BUFFER_POOL`, on unless `0`).
//!
//! After ProjectLeonida/mandy 0a2c75d84 and b759677d8 (NotRexed), which took it from
//! trustno1-coder/VIctory-NVIDIA 95509b9 (GPL-3.0): upload and shared buffers of up to 4 MiB cut
//! from 64 MiB heaps. (The shared buffers of `VICTORY_BUFFER_POOL`, [`crate::pooled`], come from
//! MiniVI and are off by default; this pool takes them first when it is on, and covers upload
//! buffers, which that one does not.)
//!
//! [`crate::host::Host::upload_buffer`] and [`crate::host::Host::shared_buffer_now`] each made a
//! committed resource: an allocation, `MakeResident` and a mapping, and for a shared one a wait
//! until the card has the new memory ([`crate::host::mapped`]), on the thread that asked (the
//! title's threads that translate its lists, the submitting lane). Mandy measured 63 upload
//! buffers a second at 1.6 ms each and 47 shared at 2.9 ms, 14.5 ms a second with the pool, and
//! the frame 1.5 ms shorter walking (RTX 4060 Ti).
//!
//! One of up to [`MOST`] bytes is now a placed resource in a 64 MiB heap of the same kind
//! ([`super::BLOCK`]), made resident and waited for once; the buffer is one placement and one
//! mapping (`Map` of a placed buffer in a mapped heap gives its place in the heap's mapping, valid
//! until the buffer goes). It starts in the state a buffer of its own started in.
//!
//! A buffer's piece comes back when the device destroys the buffer (an object of ours that the
//! buffer holds says so, as for textures in blocks) and only once every submission begun or
//! queued by then has run ([`crate::host::retire`]). Nothing is given back from inside the
//! device's release: the piece waits in [`Small::back`] for the pool's next use. A piece used
//! before is zeroed by the CPU before it is handed out again (a buffer of its own is zeros, and
//! callers count on that). Empty blocks kept: [`KEPT`], one while memory is pressured, none when
//! commit is critical ([`super::room`]).

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

use super::{BLOCK, Piece, Pool, Ripe, now};

/// Buffers in the upload heap (write-combined for the CPU).
pub(crate) const UPLOAD: usize = 0;
/// Buffers in the PC's memory that the CPU maps write-back and shaders write.
pub(crate) const SHARED: usize = 1;
/// The lists' scratch chunks (`VICTORY_SCRATCH_PLACED`): mapped write-back, the card only reads
/// them, and nobody counts on their bytes (a chunk taken again from the lists' spare ones holds
/// what the last list wrote), so a piece used before is not zeroed.
pub(crate) const WRITEBACK: usize = 2;

/// The largest buffer placed in a block.
pub(crate) const MOST: u64 = 4 << 20;
/// Empty blocks of each kind kept while there is room.
pub(crate) const KEPT: usize = 2;
/// The heaps of [`WRITEBACK`] are smaller (a PC of 32 GB is short of memory), and more empty ones
/// are kept: the lists give their chunks back in bursts.
const WRITEBACK_BLOCK: u64 = 16 << 20;
const WRITEBACK_KEPT: usize = 4;
/// How long an empty block past those kept stays: a PC of 32 GB counts as pressured through all of
/// play, which keeps one, and blocks of 64 MiB were made and let go with every burst (348 made in
/// 9 minutes, up to 98 ms each, 2026-12-04).
const LINGER_MS: u64 = 8_000;
/// Where buffers lie in a block: whole 64 KiB, as a buffer of its own takes.
const ALIGN: u64 = D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT as u64;

/// Whether small buffers are placed in blocks (on by default;
/// `VICTORY_SMALL_BUFFER_POOL=0`: each is its own, as before; `VICTORY_AB` can name it).
pub(crate) fn on() -> bool {
    crate::toggled!("VICTORY_SMALL_BUFFER_POOL")
}

/// Whether the lists' write-back scratch chunks are placed in blocks too (`VICTORY_SCRATCH_PLACED=1`;
/// off unless asked; `VICTORY_AB` can name it). Without it each was a committed resource of its own
/// ([`crate::host::Host::writeback_upload_buffer`]): an allocation and a wait for the card to have the
/// memory, some 25 a frame at 4K once the lists in the air held more chunks than are kept
/// (measured 2026-12-04: 283,000 in 9 minutes, 133 s of the threads' time, up to 650 ms one).
pub(crate) fn scratch_on() -> bool {
    crate::asked_for!("VICTORY_SCRATCH_PLACED")
}

/// The bytes a buffer of `size` takes in a block, if it is placed in one.
fn piece_len(size: u64) -> Option<u64> {
    let len = size.max(1).next_multiple_of(ALIGN);
    (len <= MOST).then_some(len)
}

/// The blocks of one kind of buffer.
pub(crate) struct Small {
    kind: usize,
    pool: Mutex<Pool<ID3D12Heap>>,
    /// Only misses wait for heap creation; existing pieces stay available.
    grow: Mutex<()>,
    /// Pieces whose buffers went and whose submissions have run, put back in [`Small::pool`] at
    /// its next use.
    back: Mutex<Vec<Piece>>,
    /// Bytes of the pieces buffers hold now.
    held: AtomicU64,
}

impl Small {
    const fn new(kind: usize) -> Small {
        let (kept, block) = if kind == WRITEBACK { (WRITEBACK_KEPT, WRITEBACK_BLOCK) } else { (KEPT, BLOCK) };
        Small {
            kind,
            pool: Mutex::new(Pool::lingering(kept, block, LINGER_MS)),
            grow: Mutex::new(()),
            back: Mutex::new(Vec::new()),
            held: AtomicU64::new(0),
        }
    }

    /// The pool, with the pieces that came back free again.
    #[cfg(test)]
    fn pool(&self) -> std::sync::MutexGuard<'_, Pool<ID3D12Heap>> {
        returned(&self.pool, &self.back)
    }
}

/// `pool` with the pieces in `back` free in it (given as if they had rested already).
fn returned<'a, B: Clone>(pool: &'a Mutex<Pool<B>>, back: &Mutex<Vec<Piece>>) -> std::sync::MutexGuard<'a, Pool<B>> {
    let back = std::mem::take(&mut *back.lock().unwrap_or_else(|e| e.into_inner()));
    let mut pool = pool.lock().unwrap_or_else(|e| e.into_inner());
    for piece in back {
        pool.give_at(piece, 0);
    }
    pool
}

/// A piece of `len` bytes from a block that has room (no block is made): from the fullest, so that
/// the others empty out and go back (the lists' chunks come and go in bursts).
fn take_free<B: Clone>(pool: &Mutex<Pool<B>>, back: &Mutex<Vec<Piece>>, len: u64) -> Option<(Piece, B, bool)> {
    returned(pool, back).take_with(len, ALIGN, now(), Ripe::ALL, true, || false, || None)
}

/// Driver work happens under `grow` alone. A waiter checks again because the previous grower may
/// have supplied enough memory for both requests.
fn take_with<B: Clone>(
    pool: &Mutex<Pool<B>>,
    back: &Mutex<Vec<Piece>>,
    grow: &Mutex<()>,
    len: u64,
    make: impl FnOnce() -> Option<B>,
) -> Option<(Piece, B, bool)> {
    if let Some(taken) = take_free(pool, back, len) {
        return Some(taken);
    }
    let _grow = grow.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(taken) = take_free(pool, back, len) {
        return Some(taken);
    }
    // A block that failed is not made again at once, for each small buffer.
    if now() < returned(pool, back).retry_growth_at {
        return None;
    }
    let memory = make();
    let mut pool = returned(pool, back);
    match memory {
        Some(memory) => {
            pool.add(memory, 0);
            pool.take_with(len, ALIGN, now(), Ripe::ALL, true, || false, || None)
        }
        None => {
            pool.retry_growth_at = now().saturating_add(500);
            None
        }
    }
}

static SMALL: [Small; 3] = [Small::new(UPLOAD), Small::new(SHARED), Small::new(WRITEBACK)];

/// The bytes of one block of `kind`.
const fn block_bytes(kind: usize) -> u64 {
    if kind == WRITEBACK { WRITEBACK_BLOCK } else { BLOCK }
}

/// A buffer's piece on its way back: in its pool's [`Small::back`] when dropped.
struct Back {
    small: &'static Small,
    piece: Piece,
}

impl Drop for Back {
    fn drop(&mut self) {
        self.small.back.lock().unwrap_or_else(|e| e.into_inner()).push(self.piece);
    }
}

/// What a buffer's token does when the buffer goes: its piece waits for the submissions that may
/// still read it ([`crate::host::retire`]).
fn retired(small: &'static Small, piece: Piece) {
    crate::host::retire(Back { small, piece });
}

/// The object a placed buffer holds: when the device releases it, the buffer is gone.
#[repr(C)]
struct Token {
    methods: &'static [*const (); 3],
    references: AtomicU32,
    small: &'static Small,
    piece: Piece,
    gone: fn(&'static Small, Piece),
}

struct Methods([*const (); 3]);
// SAFETY: function addresses only.
unsafe impl Sync for Methods {}

static TOKEN: Methods = Methods([query as *const (), add_ref as *const (), release as *const ()]);

unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: COM's arguments.
    unsafe {
        if out.is_null() {
            return HRESULT(0x8000_4003_u32 as i32);
        }
        if iid.as_ref().is_some_and(|iid| *iid == IUnknown::IID) {
            add_ref(this);
            *out = this;
            return HRESULT(0);
        }
        *out = std::ptr::null_mut();
    }
    HRESULT(0x8000_4002_u32 as i32)
}

unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
    // SAFETY: one of ours, alive while a reference to it is.
    unsafe { (*this.cast::<Token>()).references.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn release(this: *mut c_void) -> u32 {
    // SAFETY: as above; the last reference frees the box it was made as.
    // (The device may call this on any thread, under its own locks: no lock
    // of the pool is taken here.)
    unsafe {
        let left = (*this.cast::<Token>()).references.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            let gone = Box::from_raw(this.cast::<Token>());
            gone.small.held.fetch_sub(gone.piece.len, Ordering::Relaxed);
            (gone.gone)(gone.small, gone.piece);
        }
        left
    }
}

/// Makes `buffer` call `gone` with its piece when the device destroys it. `false`: it cannot, and
/// the piece stays taken.
fn give_back_with(buffer: &ID3D12Resource, small: &'static Small, piece: Piece, gone: fn(&'static Small, Piece)) -> bool {
    const KEY: GUID = GUID::from_u128(0x2d7c9b4e_8f13_4a6d_b05e_91c3a7e46f28);
    let made = Box::into_raw(Box::new(Token { methods: &TOKEN.0, references: AtomicU32::new(1), small, piece, gone }));
    // SAFETY: a COM object of ours with one reference, which this takes and
    // drops at the end; the buffer takes its own.
    unsafe {
        let object = IUnknown::from_raw(made.cast());
        if buffer.SetPrivateDataInterface(&KEY, &object).is_err() {
            // Never given back: nothing is reused under a buffer that may be alive.
            std::mem::forget(object);
            return false;
        }
    }
    true
}

/// The heap properties of a kind's blocks: those of its buffers of their own.
fn properties(kind: usize) -> D3D12_HEAP_PROPERTIES {
    if kind == UPLOAD {
        D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() }
    } else {
        D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_CUSTOM,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
            MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
            ..Default::default()
        }
    }
}

/// A block of `kind`, resident and mapped for the card; none while the PC's commit is critical
/// (buffers of their own take 64 KiB each, a block 64 MiB).
fn block(device: &ID3D12Device, kind: usize) -> Option<ID3D12Heap> {
    if crate::residency::critical_commit() {
        return None;
    }
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: block_bytes(kind),
        Properties: properties(kind),
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS | crate::host::not_resident(),
    };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: plain creation.
    if let Err(e) = unsafe { device.CreateHeap(&desc, &mut heap) } {
        crate::residency::allocation_error(&e);
        tracing::warn!(error = %e, kind, "no block of small buffers");
        return None;
    }
    let heap = heap?;
    if let Err(e) = crate::host::resident(device, &heap).and_then(|()| crate::host::mapped(device)) {
        tracing::warn!(error = %e, kind, "a block of small buffers is not resident");
        return None;
    }
    Some(heap)
}

/// A buffer of `size` bytes of `kind` placed in a block of `small`, mapped, all zeros, and its
/// piece; `gone` is called with the piece when the device destroys the buffer. `None`: too big,
/// or the host refused.
fn place(
    device: &ID3D12Device,
    small: &'static Small,
    size: u64,
    gone: fn(&'static Small, Piece),
) -> Option<(ID3D12Resource, *mut u8, Piece)> {
    let len = piece_len(size)?;
    let kind = small.kind;
    let (piece, heap, again) = take_with(&small.pool, &small.back, &small.grow, len, || block(device, kind))?;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: if kind == SHARED { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
        ..Default::default()
    };
    let state = if kind == UPLOAD { D3D12_RESOURCE_STATE_GENERIC_READ } else { D3D12_RESOURCE_STATE_COMMON };
    let mut made: Option<ID3D12Resource> = None;
    let mut data = std::ptr::null_mut();
    // SAFETY: the piece is no one else's; the heap lives while a piece of it
    // is taken (and the buffer holds it too).
    let result = unsafe {
        device.CreatePlacedResource(&heap, piece.start, &desc, state, None, &mut made).and_then(|()| {
            made.as_ref().ok_or_else(windows::core::Error::empty)?.Map(0, None, Some(&mut data))
        })
    };
    let buffer = match (result, made) {
        (Ok(()), Some(buffer)) if !data.is_null() => buffer,
        (result, made) => {
            if let Err(e) = result {
                tracing::warn!(error = %e, kind, size, "no small buffer placed in a block");
            }
            // Never seen by the card: free at once (the buffer, if any, goes first, without a
            // token).
            drop(made);
            small.back.lock().unwrap_or_else(|e| e.into_inner()).push(piece);
            return None;
        }
    };
    if !give_back_with(&buffer, small, piece, gone) {
        return None;
    }
    small.held.fetch_add(piece.len, Ordering::Relaxed);
    let data = data.cast::<u8>();
    if again && kind != WRITEBACK {
        // SAFETY: the mapping holds the buffer's bytes, which are ours alone.
        unsafe { std::ptr::write_bytes(data, 0, size as usize) };
    }
    #[cfg(feature = "diagnostics")]
    crate::book::made(&buffer, || {
        match kind {
            UPLOAD => "an upload buffer in a block",
            SHARED => "a shared buffer in a block",
            _ => "a write-back upload buffer in a block",
        }
        .into()
    });
    Some((buffer, data, piece))
}

/// A buffer of `size` bytes of `kind` ([`UPLOAD`], [`SHARED`]) placed in a block, mapped and all
/// zeros, if small buffers are pooled ([`on`]) and it is small enough; `None`: the caller makes
/// one of its own.
pub(crate) fn buffer(device: &ID3D12Device, kind: usize, size: u64) -> Option<(ID3D12Resource, *mut u8)> {
    if !on() || piece_len(size).is_none() {
        return None;
    }
    place(device, &SMALL[kind], size, retired).map(|(buffer, data, _)| (buffer, data))
}

/// A scratch chunk of `size` bytes in a block ([`WRITEBACK`]), if they are placed in blocks
/// ([`scratch_on`]) and it is small enough.
pub(crate) fn scratch(device: &ID3D12Device, size: u64) -> Option<(ID3D12Resource, *mut u8)> {
    if !scratch_on() || piece_len(size).is_none() {
        return None;
    }
    place(device, &SMALL[WRITEBACK], size, retired).map(|(buffer, data, _)| (buffer, data))
}

/// Makes free what came back and lets go of empty blocks past `limit` (asked once a second,
/// [`super::room`]); the scratch chunks' blocks keep twice as many.
pub(crate) fn room(tick: u64, limit: usize) {
    for small in &SMALL {
        let limit = if small.kind == WRITEBACK { limit * 2 } else { limit };
        let back = std::mem::take(&mut *small.back.lock().unwrap_or_else(|e| e.into_inner()));
        let gone = match small.pool.try_lock() {
            Ok(mut pool) => {
                for piece in back {
                    pool.give_at(piece, 0);
                }
                pool.reclaim(tick, limit, true);
                Vec::new()
            }
            Err(_) => back,
        };
        // (The pool was busy: the pieces wait for its next use.)
        small.back.lock().unwrap_or_else(|e| e.into_inner()).extend(gone);
    }
}

/// [`blocks_bytes`] with what lies free in those blocks: `[bytes, free]` of upload buffers (the
/// lists' scratch chunks among them) and of shared ones. A piece on its way back counts as held.
pub(crate) fn blocks_and_free() -> [[u64; 2]; 2] {
    let of = |s: &'static Small| {
        let pool = s.pool.lock().unwrap_or_else(|e| e.into_inner());
        let free: u64 = pool.blocks.iter().flatten().map(|b| b.free.1).sum();
        [pool.blocks() as u64 * block_bytes(s.kind), free]
    };
    let [upload, writeback, shared] = [of(&SMALL[UPLOAD]), of(&SMALL[WRITEBACK]), of(&SMALL[SHARED])];
    [[upload[0] + writeback[0], upload[1] + writeback[1]], shared]
}

/// The bytes of the blocks of upload and of shared buffers (the PC's memory).
pub(crate) fn blocks_bytes() -> [u64; 2] {
    let blocks = |s: &'static Small| s.pool.lock().unwrap_or_else(|e| e.into_inner()).blocks() as u64 * block_bytes(s.kind);
    // The scratch chunks' blocks count with the upload ones: both are read by the card alone.
    [blocks(&SMALL[UPLOAD]) + blocks(&SMALL[WRITEBACK]), blocks(&SMALL[SHARED])]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn growth_unlocks_the_pool_and_concurrent_misses_share_one_block() {
        use std::sync::{Barrier, atomic::AtomicUsize, mpsc};
        let pool: Mutex<Pool<u32>> = Mutex::new(Pool::new(KEPT, BLOCK));
        let back = Mutex::new(Vec::new());
        let grow = Mutex::new(());
        let a = {
            let mut p = pool.lock().unwrap();
            p.add(1u32, 0);
            let (a, _, _) = p.take(BLOCK / 2, ALIGN, 0, || None).expect("first half-block");
            p.take(BLOCK / 2, ALIGN, 0, || None).expect("second half-block");
            a
        };
        let made = AtomicUsize::new(0);
        let (entered, creating) = mpsc::channel();
        let release = Barrier::new(2);
        let waiters_ready = Barrier::new(6);
        std::thread::scope(|scope| {
            // 1. Park the growing worker inside `make()` while holding `grow` alone.
            let grower = scope.spawn(|| {
                take_with(&pool, &back, &grow, ALIGN, || {
                    assert!(pool.try_lock().is_ok(), "heap creation must not own the pool lock");
                    made.fetch_add(1, Ordering::Relaxed);
                    entered.send(()).unwrap();
                    release.wait();
                    Some(2)
                })
                .unwrap()
            });
            creating.recv_timeout(std::time::Duration::from_secs(5)).unwrap();

            // 2. While `grow` is held, return `a` and reuse the full existing half-block.
            back.lock().unwrap().push(a);
            let reused = take_with(&pool, &back, &grow, BLOCK / 2, || panic!("free memory needs no growth")).unwrap();
            assert_eq!(reused.1, 1);
            assert!(reused.2);

            // 3. Block 1 is full again; five concurrent misses serialize behind the single
            //    in-flight growth and share block 2.
            let mut workers = Vec::with_capacity(6);
            workers.push(grower);
            for _ in 0..5 {
                let (pool, back, grow, waiters_ready) = (&pool, &back, &grow, &waiters_ready);
                workers.push(scope.spawn(move || {
                    waiters_ready.wait();
                    take_with(pool, back, grow, ALIGN, || panic!("concurrent misses must share one grown block")).unwrap()
                }));
            }
            waiters_ready.wait();
            std::thread::yield_now();
            release.wait();

            let pieces: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
            assert_eq!(made.load(Ordering::Relaxed), 1);
            for (i, &(piece, memory, _)) in pieces.iter().enumerate() {
                assert_eq!(memory, 2);
                for &(other, _, _) in &pieces[..i] {
                    assert!(piece.start + piece.len <= other.start || other.start + other.len <= piece.start);
                }
            }
        });
    }

    #[test]
    fn failed_growth_backs_off_but_existing_pieces_remain_usable() {
        let pool: Mutex<Pool<u32>> = Mutex::new(Pool::new(KEPT, BLOCK));
        let back = Mutex::new(Vec::new());
        let grow = Mutex::new(());
        assert!(take_with(&pool, &back, &grow, ALIGN, || None::<u32>).is_none());
        // Use a deterministic future deadline even if the test was descheduled.
        pool.lock().unwrap().retry_growth_at = u64::MAX;
        assert!(take_with(&pool, &back, &grow, ALIGN, || panic!("growth is backed off")).is_none());
        pool.lock().unwrap().add(7, 0);
        assert_eq!(take_with(&pool, &back, &grow, ALIGN, || panic!("existing block")).unwrap().1, 7);
    }

    /// Buffers of up to [`MOST`] take whole 64 KiB; larger ones are their own.
    #[test]
    fn small_buffers_take_whole_64_kib_up_to_the_bound() {
        assert_eq!(piece_len(0), Some(64 << 10));
        assert_eq!(piece_len(256), Some(64 << 10));
        assert_eq!(piece_len(64 << 10), Some(64 << 10));
        assert_eq!(piece_len((64 << 10) + 1), Some(128 << 10));
        assert_eq!(piece_len(MOST), Some(MOST));
        assert_eq!(piece_len(MOST + 1), None);
    }

    /// A piece comes back through its kind's queue only, is free at the pool's next use, and is
    /// used again before a new block is made; two pieces taken never overlap.
    #[test]
    fn small_pieces_come_back_through_their_queue_and_are_used_again() {
        static MINE: Small = Small::new(UPLOAD);
        let pool: Mutex<Pool<u32>> = Mutex::new(Pool::new(KEPT, BLOCK));
        let back = Mutex::new(Vec::new());
        let (a, _, again_a) = pool.lock().unwrap().take(64 << 10, ALIGN, 0, || Some(7)).unwrap();
        let (b, _, _) = pool.lock().unwrap().take(128 << 10, ALIGN, 0, || Some(8)).unwrap();
        assert!(!again_a);
        assert_eq!(pool.lock().unwrap().blocks(), 1);
        assert!(b.start >= a.start + a.len || a.start >= b.start + b.len);
        // Returned through the queue: free at the next use, and the same piece comes again.
        back.lock().unwrap().push(a);
        let (c, _, again_c) = take_with(&pool, &back, &Mutex::new(()), 64 << 10, || panic!("free memory needs no block")).unwrap();
        assert_eq!(c, a);
        assert!(again_c, "a piece used before is said to be, and is zeroed");
        assert_eq!(pool.lock().unwrap().blocks(), 1);
        assert!(back.lock().unwrap().is_empty());
        // Back's drop puts the piece in its kind's queue, and the pool's next use takes it.
        drop(Back { small: &MINE, piece: a });
        assert_eq!(MINE.back.lock().unwrap().as_slice(), &[a]);
        drop(MINE.pool());
        assert!(MINE.back.lock().unwrap().is_empty());
    }

    /// On the card: an upload and a shared buffer placed in blocks start as zeros, the card copies
    /// from one into the other, and a piece that came back is placed again (zeros again) and
    /// copied into as well.
    #[test]
    fn small_buffers_are_placed_in_blocks_and_used_again_on_the_card() {
        use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
        let Some(host) = crate::host::host() else {
            eprintln!("no D3D12 device; small buffers in blocks not tested");
            return;
        };
        static UPLOADS: Small = Small::new(UPLOAD);
        static SHAREDS: Small = Small::new(SHARED);
        /// Back at once, as if every submission had run.
        fn at_once(small: &'static Small, piece: Piece) {
            drop(Back { small, piece });
        }
        let device = &host.device;
        // A queue, list and fence of the test's own on the host's device.
        // SAFETY: plain creation.
        let (queue, allocator, list, fence, event) = unsafe {
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).unwrap();
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
            list.Close().unwrap();
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let event = windows::Win32::System::Threading::CreateEventW(None, false, false, None).unwrap();
            (queue, allocator, list, fence, event)
        };
        let mut value = 0;
        let mut copy = |from: &ID3D12Resource, to: &ID3D12Resource, len: u64| {
            value += 1;
            // SAFETY: both buffers hold `len` bytes and live until the wait; the list ran before
            // (or never did) when it is reset.
            unsafe {
                allocator.Reset().unwrap();
                list.Reset(&allocator, None).unwrap();
                list.CopyBufferRegion(to, 0, from, 0, len);
                list.Close().unwrap();
                queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
                queue.Signal(&fence, value).unwrap();
                fence.SetEventOnCompletion(value, event).unwrap();
                WaitForSingleObject(event, INFINITE);
            }
        };
        const LEN: u64 = 3000;
        // A first buffer in each block, so the ones tested lie past it.
        let first = place(device, &UPLOADS, 100, at_once).unwrap();
        let (up, up_data, up_piece) = place(device, &UPLOADS, LEN, at_once).unwrap();
        let (sh, sh_data, sh_piece) = place(device, &SHAREDS, LEN, at_once).unwrap();
        assert!(up_piece.start >= first.2.start + first.2.len);
        // SAFETY: the mappings hold LEN bytes each.
        unsafe {
            assert!(std::slice::from_raw_parts(up_data, LEN as usize).iter().all(|&b| b == 0));
            assert!(std::slice::from_raw_parts(sh_data, LEN as usize).iter().all(|&b| b == 0));
            for i in 0..LEN as usize {
                *up_data.add(i) = (i % 251) as u8;
            }
        }
        copy(&up, &sh, LEN);
        // SAFETY: the copy has run.
        assert!(unsafe { std::slice::from_raw_parts(sh_data, LEN as usize) }.iter().enumerate().all(|(i, &b)| b == (i % 251) as u8));
        assert_eq!(UPLOADS.held.load(Ordering::Relaxed), 2 * (64 << 10));
        drop((up, sh));
        assert_eq!(UPLOADS.held.load(Ordering::Relaxed), 64 << 10, "the buffer's token went with it");
        // The same pieces again, zeros again, and the card writes them.
        let (up, up_data, up_again) = place(device, &UPLOADS, LEN, at_once).unwrap();
        let (sh, sh_data, sh_again) = place(device, &SHAREDS, LEN, at_once).unwrap();
        assert_eq!((up_again, sh_again), (up_piece, sh_piece));
        // SAFETY: as above.
        unsafe {
            assert!(std::slice::from_raw_parts(sh_data, LEN as usize).iter().all(|&b| b == 0));
            assert!(std::slice::from_raw_parts(up_data, LEN as usize).iter().all(|&b| b == 0));
            up_data.write_bytes(0x5a, LEN as usize);
        }
        copy(&up, &sh, LEN);
        // SAFETY: the copy has run.
        assert!(unsafe { std::slice::from_raw_parts(sh_data, LEN as usize) }.iter().all(|&b| b == 0x5a));
        drop((up, sh, first));
        assert_eq!(UPLOADS.held.load(Ordering::Relaxed), 0);
        // SAFETY: the test's own event, waited on no more.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(event) };
        eprintln!("small buffers placed in blocks, copied on the card and placed again");
    }
}
