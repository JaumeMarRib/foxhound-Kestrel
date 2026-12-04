//! Textures the GPU writes that the title's own code then reads on the CPU.
//! On the console the CPU and the GPU share memory, so what a compute pass or
//! a draw stores into a texture is in title memory for the CPU to read. Here
//! it stays in the texture's host copy. The title's ocean is one: its wave
//! passes write a 256x256 height map (R32_FLOAT) and a displacement map
//! (R32G32_FLOAT), and its CPU code samples both, which is what boats float
//! on; it read memory nothing had written, and boats sank. The phone camera's
//! photo is another: it is drawn into a 960x536 linear RGBA8 target, and the
//! title's CPU encodes the gallery's JPEG from that texture's title memory;
//! it read zeros and saved black photos (from lobomfz/VIctory-xmem cca86c9,
//! Spel0).
//!
//! For textures of the kinds in `VICTORY_TEXTURE_BACK` (comma-separated
//! `<width>x<height>f<format>`; unset or `1`: the four water formats found by
//! the upstream trace and the photo target; `0`: none), a list in which
//! shaders write one, or which draws into or clears the photo target
//! ([`render_target_wanted`]), copies it into a read-back buffer of ours when
//! it closes, and once the list has run the texels are tiled into the
//! texture's title memory in the console's layout, as the console's GPU would
//! have left them.
//!
//! shortcut: by kind, not by texture: textures of those kinds the title never
//! reads are copied back too (about a megabyte per such list). The copy shows
//! what the list's last write left; a title read in between sees the frame
//! before, as it would before the console's GPU has run.
//!
//! Copies and resolves into textures the title fills go back the same way
//! (`VICTORY_COPY_BACK`; `0`: they stay on the host, as before): the title
//! streams the small levels of a texture into memory by a copy, then samples
//! them through a view it places over that memory, and such a view's host
//! copy is filled from title memory, which the copy never reached: faces in
//! blocks of colour, clothes in another texture's. Only the subresources a
//! copy wrote go back, and of them only the 4 KiB pages that change; a
//! copy's write goes into the memory whatever texture the title makes there
//! or lets go after it, as the console's, and only a change of mapping stops
//! it. After ProjectLeonida/mandy 804280d80 (NotRexed, `LEONIDA_COPY_BACK`)
//! and voidopcode/vilocity ee93826 (GPL-3.0-or-later, as this).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use windows::Win32::Graphics::Direct3D12::*;

use crate::object::This;

/// The kinds copied back: (width, height, format).
fn kinds() -> &'static [(u64, u32, u32)] {
    static KINDS: OnceLock<Vec<(u64, u32, u32)>> = OnceLock::new();
    KINDS.get_or_init(|| {
        // The water's four compute-written kinds, and the phone camera's
        // photo target.
        const DEFAULT: &str = "256x256f41,256x256f16,64x64f16,128x128f36,960x536f28";
        let list = match std::env::var("VICTORY_TEXTURE_BACK").as_deref() {
            Ok("1") | Err(_) => DEFAULT.to_owned(),
            Ok(spec) => spec.to_owned(),
        };
        let kinds: Vec<(u64, u32, u32)> = list
            .split(',')
            .filter_map(|k| {
                let (size, format) = k.trim().split_once('f')?;
                let (w, h) = size.split_once('x')?;
                Some((w.parse().ok()?, h.parse().ok()?, format.parse().ok()?))
            })
            .collect();
        if !kinds.is_empty() {
            tracing::info!(?kinds, "textures of these kinds are copied back into title memory (VICTORY_TEXTURE_BACK)");
        }
        kinds
    })
}

/// Whether title texture `resource` is of a kind copied back.
pub(crate) fn wanted(resource: This) -> bool {
    let kinds = kinds();
    !kinds.is_empty()
        && crate::resource::texture_kind(resource).is_some_and(|k| kinds.contains(&k))
}

/// Whether title render target `resource` is the phone camera's photo target:
/// a single-sample, one-level, linear RGBA8 texture of 960x536, which the
/// title draws the photo into before its CPU encodes it from title memory.
/// Only that one: copying every drawn target of a listed kind back would cost
/// a read-back for each list that draws into one.
pub(crate) fn render_target_wanted(resource: This) -> bool {
    const PHOTO: (u64, u32, u32) = (960, 536, 28);
    kinds().contains(&PHOTO)
        && crate::resource::linear_render_target_kind(resource) == Some(PHOTO)
}

/// Whether copies and resolves into textures the title fills go back into
/// title memory (`VICTORY_COPY_BACK=0`: not, as before; `VICTORY_AB` can name
/// it).
pub(crate) fn copies_back() -> bool {
    crate::toggled!("VICTORY_COPY_BACK")
}

/// An outstanding write to a specific allocation. Mapping and resource
/// changes invalidate only the writes that could touch the replaced memory.
struct Ticket {
    owner: usize,
    at: usize,
    end: usize,
    valid: AtomicBool,
    /// The write of a copy or resolve: the console's copy writes the memory
    /// whatever resource the title makes there or lets go after it, so only
    /// a change of mapping stops it.
    copy: bool,
    /// Held while a copy of it lands ([`land`]); an invalidation waits for
    /// it, so that nothing lands in memory after it was found changed.
    busy: Mutex<()>,
}

/// Whether landing copies back takes one lock per texture and lands only
/// the latest copy of each texture of a list (`VICTORY_READBACK_LATEST`, on
/// unless `=0`: every copy, under the one lock of all textures, as before).
/// After VIctory-xmem 9f573f8e (lobomfz, GPL-3.0-or-later, as this).
fn latest_only() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_READBACK_LATEST").is_none_or(|v| v != "0"))
}

static TICKETS: Mutex<Vec<Weak<Ticket>>> = Mutex::new(Vec::new());
static TRACKING: AtomicBool = AtomicBool::new(false);

fn track(owner: usize, at: usize, end: usize, copy: bool) -> Arc<Ticket> {
    let ticket = Arc::new(Ticket { owner, at, end, valid: AtomicBool::new(true), copy, busy: Mutex::new(()) });
    let mut tickets = TICKETS.lock().unwrap_or_else(|e| e.into_inner());
    tickets.retain(|weak| weak.strong_count() != 0);
    tickets.push(Arc::downgrade(&ticket));
    TRACKING.store(true, Ordering::Relaxed);
    ticket
}

fn invalidate(matches: impl Fn(&Ticket) -> bool) {
    if !TRACKING.load(Ordering::Relaxed) {
        return;
    }
    let mut hit = Vec::new();
    TICKETS.lock().unwrap_or_else(|e| e.into_inner()).retain(|weak| {
        let Some(ticket) = weak.upgrade() else { return false };
        if matches(&ticket) {
            ticket.valid.store(false, Ordering::Release);
            hit.push(ticket);
        }
        true
    });
    // A copy of one of them landing now finishes before this returns: what
    // changes that memory next does not have it written over afterwards.
    for ticket in hit {
        drop(ticket.busy.lock().unwrap_or_else(|e| e.into_inner()));
    }
}

pub(crate) fn released(owner: usize) {
    invalidate(|ticket| !ticket.copy && ticket.owner == owner);
}

pub(crate) fn replaced(at: usize) {
    invalidate(|ticket| !ticket.copy && ticket.at == at);
}

pub(crate) fn remapped(at: usize, len: usize) {
    let end = at.saturating_add(len);
    invalidate(|ticket| at < ticket.end && ticket.at < end);
}

pub(crate) struct Target {
    pub(crate) copy: Arc<crate::resource::HostTexture>,
    layout: victory_formats::texture::Layout,
    ticket: Arc<Ticket>,
    /// The subresources that go back, a bit each (all: every bit).
    subs: u64,
}

/// The bit of subresource `sub` (all: `None`, or one past the 64th).
fn sub_bits(sub: Option<u32>) -> u64 {
    sub.and_then(|s| 1u64.checked_shl(s)).unwrap_or(u64::MAX)
}

/// Whether subresource `i` is one of `subs` ([`Target::subs`]); past the
/// 64th, every one is.
fn has(subs: u64, i: usize) -> bool {
    u32::try_from(i).ok().and_then(|i| 1u64.checked_shl(i)).is_none_or(|bit| subs & bit != 0)
}

impl Target {
    pub(crate) fn new(resource: This) -> Option<Self> {
        Self::make(resource, false, u64::MAX)
    }

    /// For a copy or resolve into `resource` that wrote its subresource
    /// `sub` (all of them: `None`).
    pub(crate) fn copied(resource: This, sub: Option<u32>) -> Option<Self> {
        Self::make(resource, true, sub_bits(sub))
    }

    /// The list also wrote subresource `sub` of it (all: `None`).
    pub(crate) fn also(&mut self, sub: Option<u32>) {
        self.subs |= sub_bits(sub);
    }

    fn make(resource: This, copy: bool, subs: u64) -> Option<Self> {
        // Keep the host copy independently of the title's resource lifetime.
        let host = crate::resource::host_copy(resource)?;
        // A host copy from a later level than the title's first has
        // subresources numbered otherwise than the title's.
        if host.base != 0 {
            return None;
        }
        let _mapping = crate::watch::title_memory_reading();
        let (layout, at, size) = crate::resource::title_texture(resource)?;
        let end = at.checked_add(size).filter(|&end| at != 0 && end > at)?;
        let ticket = track(resource as usize, at, end, copy);
        Some(Self { copy: host, layout, ticket, subs })
    }

    pub(crate) fn owner(&self) -> usize { self.ticket.owner }
}

/// The readback resources and the allocation the pixels belong to.
pub(crate) struct Back {
    buffer: ID3D12Resource,
    /// Its bytes, the size it goes back to the pool by ([`read_back_pool`]).
    size: u64,
    footprints: Vec<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>,
    rows: Vec<u32>,
    mips: u32,
    layout: victory_formats::texture::Layout,
    ticket: Arc<Ticket>,
    /// The subresources it holds ([`Target::subs`]).
    subs: u64,
}

/// Whether read-back buffers of textures copied back are kept for the next copy of the same size
/// (`VICTORY_READBACK_POOL=1`, on by default; `0`: one made for each copy and let go, as before;
/// `ab`: by turns every 20 seconds, said in the log).
///
/// Why: making one (`CreateCommittedResource`, a kernel allocation) at each list's close was some 3 %
/// of the list threads' busy time in the world, ~10 copies a frame of the same few sizes (RTX 4070,
/// Ryzen 5 5600X, Series S, 2026-11-30). A buffer goes back when its `Back` is let go: with the list's
/// deferred steps at its reset, after the list has run and [`land`] has read it. Kept (`ab`, 25
/// neighbouring 20 s windows): the list threads' translating 12.5 ms a frame less in all (24 of 25),
/// the frame median 0.85 ms less (23 of 25).
fn read_back_pool() -> bool {
    static MODE: OnceLock<u8> = OnceLock::new();
    let mode = *MODE.get_or_init(|| match std::env::var("VICTORY_READBACK_POOL").ok().as_deref().map(str::trim) {
        Some("0") => 0,
        Some("ab") => {
            tracing::info!("read-back buffers of textures copied back kept by turns, 20 seconds each (VICTORY_READBACK_POOL=ab)");
            2
        }
        _ => 1,
    });
    if mode != 2 {
        return mode == 1;
    }
    static STATE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(2);
    let unix_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    let on = (unix_ms / 20_000).is_multiple_of(2);
    if STATE.swap(u8::from(on), Ordering::Relaxed) != u8::from(on) {
        tracing::info!("readback-pool switch {unix_ms} {}", if on { "on" } else { "off" });
    }
    on
}

/// Read-back buffers let go, by size ([`read_back_pool`]).
struct Kept(ID3D12Resource);

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Kept {}

static POOL: Mutex<Vec<(u64, Kept)>> = Mutex::new(Vec::new());

/// The bytes of the buffers in [`POOL`] now (changed under its lock): memory of the PC that no list
/// holds, for the lines that say where the PC's memory is.
static POOL_BYTES: AtomicU64 = AtomicU64::new(0);

/// The bytes of read-back buffers kept for the next copy ([`read_back_pool`]).
pub(crate) fn pool_bytes() -> u64 {
    POOL_BYTES.load(Ordering::Relaxed)
}

/// Lets go of the read-back buffers kept past [`POOL_SHORT`]: the host's sweep calls it while the
/// PC's memory is short, beside the spare scratch chunks.
pub(crate) fn trim_pool() {
    let gone = {
        let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
        if pool.len() <= POOL_SHORT {
            return;
        }
        let gone = pool.split_off(POOL_SHORT);
        POOL_BYTES.fetch_sub(gone.iter().map(|(size, _)| size).sum(), Ordering::Relaxed);
        gone
    };
    // Released outside the lock.
    drop(gone);
}

/// The most buffers kept.
const POOL_MOST: usize = 64;

/// The most kept while the PC's memory is short: without them every read-back in such a stretch
/// (most of a long game on 32 GB) makes a buffer and has it made resident.
const POOL_SHORT: usize = 8;

/// A read-back buffer of `size` bytes: one kept, else a new one.
fn read_back_buffer(host: &crate::host::Host, size: u64) -> Option<ID3D12Resource> {
    if read_back_pool() {
        let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = pool.iter().position(|(s, _)| *s == size) {
            POOL_BYTES.fetch_sub(size, Ordering::Relaxed);
            return Some(pool.swap_remove(i).1.0);
        }
    }
    host.read_back_buffer(size)
}

impl Drop for Back {
    fn drop(&mut self) {
        if !read_back_pool() {
            return;
        }
        // (Few kept while the PC's memory is short: `trim_pool` lets the others go.)
        let most = if crate::residency::pressured() { POOL_SHORT } else { POOL_MOST };
        let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
        if pool.len() < most {
            pool.push((self.size, Kept(self.buffer.clone())));
            POOL_BYTES.fetch_add(self.size, Ordering::Relaxed);
        }
    }
}

impl Back {
    pub(crate) fn range(&self) -> (usize, usize) {
        (self.ticket.at, self.ticket.end)
    }
}

/// Records a host copy from a texture already in COPY_SOURCE.
pub(crate) fn record(list: &ID3D12GraphicsCommandList, target: Target) -> Option<Back> {
    if !target.ticket.valid.load(Ordering::Acquire) {
        return None;
    }
    let host = crate::host::host()?;
    let texture = &target.copy.texture;
    // SAFETY: a live texture kept through the command list's state tracking.
    let desc = unsafe { texture.GetDesc() };
    let mips = u32::from(desc.MipLevels.max(1));
    let subresources = mips * u32::from(desc.DepthOrArraySize.max(1));
    let n = subresources as usize;
    let mut footprints = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); n];
    let mut rows = vec![0u32; n];
    let mut total = 0u64;
    // SAFETY: out arrays of `n` entries.
    unsafe {
        host.device.GetCopyableFootprints(
            &desc,
            0,
            subresources,
            0,
            Some(footprints.as_mut_ptr()),
            Some(rows.as_mut_ptr()),
            None,
            Some(&mut total),
        )
    };
    // The last footprint's advertised extent can omit row-end padding.
    // The tiler reads a pitched slice, so the mapped buffer must include it.
    for (footprint, &rows) in footprints.iter().zip(&rows) {
        let format = footprint.Footprint;
        let pitched = u64::from(format.RowPitch)
            .checked_mul(u64::from(rows))?
            .checked_mul(u64::from(format.Depth))?;
        total = total.max(footprint.Offset.checked_add(pitched)?);
    }
    let buffer = read_back_buffer(host, total)?;
    for (i, footprint) in footprints.iter().enumerate() {
        if !has(target.subs, i) {
            continue;
        }
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(&buffer) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *footprint },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(texture) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: i as u32 },
        };
        // SAFETY: an open list; the texture is in the copy-source state.
        unsafe { list.CopyTextureRegion(&to, 0, 0, 0, &from, None) };
    }
    Some(Back { buffer, size: total, footprints, rows, mips, layout: target.layout, ticket: target.ticket, subs: target.subs })
}

/// Once a list has run: its copies back land, the latest of each texture
/// alone ([`latest_only`]; an earlier one would only be written over).
pub(crate) fn land_all(backs: &[Back]) {
    static SKIPPED: AtomicU64 = AtomicU64::new(0);
    if !latest_only() {
        for back in backs {
            land(back);
        }
        return;
    }
    for (i, back) in backs.iter().enumerate() {
        // (A copy's read-back of one level is not another level's: the subresources are part of the key.)
        let key = (back.ticket.owner, back.ticket.at, back.ticket.end, back.subs);
        if backs[i + 1..].iter().any(|later| (later.ticket.owner, later.ticket.at, later.ticket.end, later.subs) == key) {
            let n = SKIPPED.fetch_add(1, Ordering::Relaxed) + 1;
            if n == 1 || n.is_power_of_two() {
                tracing::info!(skipped = n, "texture readbacks left out for a later copy of the same texture in the list (VICTORY_READBACK_LATEST)");
            }
            continue;
        }
        land(back);
    }
}

/// Once the list has run, tile its texels back into the same title allocation.
pub(crate) fn land(back: &Back) {
    static COPIED: AtomicU64 = AtomicU64::new(0);
    static STALE: AtomicU64 = AtomicU64::new(0);
    let _mapping = crate::watch::title_memory_reading();
    // This texture's lock alone (`latest_only`), or the lock of all, as before.
    let (_one, _all) = if latest_only() {
        (Some(back.ticket.busy.lock().unwrap_or_else(|e| e.into_inner())), None)
    } else {
        (None, Some(TICKETS.lock().unwrap_or_else(|e| e.into_inner())))
    };
    if !back.ticket.valid.load(Ordering::Acquire) {
        let skipped = STALE.fetch_add(1, Ordering::Relaxed) + 1;
        if skipped.is_power_of_two() {
            tracing::info!(skipped, "skipping texture readbacks whose title allocation changed");
        }
        return;
    }
    let (at, end) = back.range();
    let size = end - at;
    let mut tiled = vec![0u8; size];
    // Keep title bytes the subresources do not cover.
    if !crate::host::read_into(at as *const u8, &mut tiled) {
        return;
    }
    // What title memory held, for a copy's write: only the pages that change go back ([`changed_pages`]).
    let before = if back.ticket.copy { tiled.clone() } else { Vec::new() };
    let mut data = std::ptr::null_mut();
    // SAFETY: our read-back buffer, written by the list that has run.
    unsafe {
        if back.buffer.Map(0, None, Some(&mut data)).is_err() || data.is_null() {
            return;
        }
    }
    for (i, (footprint, &rows)) in back.footprints.iter().zip(&back.rows).enumerate() {
        if !has(back.subs, i) {
            continue;
        }
        let (mip, slice) = (i as u32 % back.mips, i as u32 / back.mips);
        let f = footprint.Footprint;
        let pitch = f.RowPitch as usize;
        let len = pitch * rows as usize * f.Depth as usize;
        // SAFETY: the subresource's part of the mapped buffer.
        let linear = unsafe { std::slice::from_raw_parts(data.cast::<u8>().add(footprint.Offset as usize), len) };
        if let Err(e) = back.layout.tile(&mut tiled, mip, slice, linear, pitch, pitch * rows as usize) {
            // Counted, not said once: a texture that never lands is one the
            // title's CPU keeps reading stale, after every list that writes it.
            static UNTILED: AtomicU64 = AtomicU64::new(0);
            let failed = UNTILED.fetch_add(1, Ordering::Relaxed) + 1;
            if failed.is_power_of_two() {
                let d = &back.layout.desc;
                tracing::warn!(
                    ?e,
                    failed,
                    mip,
                    slice,
                    swizzle = d.swizzle.0,
                    width = d.width,
                    height = d.height,
                    element_bytes = d.element_bytes,
                    "a texture copied back could not be tiled; title memory keeps what it had"
                );
            }
            // SAFETY: mapped above.
            unsafe { back.buffer.Unmap(0, None) };
            return;
        }
    }
    // SAFETY: mapped above.
    unsafe { back.buffer.Unmap(0, None) };
    if back.ticket.copy {
        let mut bytes = 0usize;
        for (start, end) in changed_pages(&before, &tiled) {
            crate::host::copy_mapped((at + start) as *mut u8, tiled[start..].as_ptr(), end - start, true);
            bytes += end - start;
        }
        let copies = COPIES[0].fetch_add(1, Ordering::Relaxed) + 1;
        let total = COPIES[1].fetch_add(bytes as u64, Ordering::Relaxed) + bytes as u64;
        if copies.is_power_of_two() || copies.is_multiple_of(1024) {
            tracing::info!(
                copies,
                bytes = total,
                "copies into textures the title fills, put into title memory since the start (VICTORY_COPY_BACK)"
            );
        }
        return;
    }
    crate::host::copy_mapped(at as *mut u8, tiled.as_ptr(), size, true);
    let copied = COPIED.fetch_add(1, Ordering::Relaxed) + 1;
    if copied == 1 || copied.is_multiple_of(128) {
        tracing::info!(copied, bytes = size, "texture readback landed");
    }
}

/// Since the start: copies and resolves put into title memory
/// ([`copies_back`]), and the bytes of the pages they changed.
static COPIES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The runs of 4 KiB pages (from the texture's start) in which `new`
/// differs from `old`, as byte ranges; `old` shorter than `new`: all of it.
fn changed_pages(old: &[u8], new: &[u8]) -> Vec<(usize, usize)> {
    const PAGE: usize = 4096;
    if old.len() < new.len() {
        return if new.is_empty() { Vec::new() } else { vec![(0, new.len())] };
    }
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (i, (a, b)) in old.chunks(PAGE).zip(new.chunks(PAGE)).enumerate() {
        if a == b {
            continue;
        }
        let (start, end) = (i * PAGE, i * PAGE + b.len());
        match runs.last_mut() {
            Some(last) if last.1 == start => last.1 = end,
            _ => runs.push((start, end)),
        }
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A copy's write goes back whatever the title makes or lets go there,
    /// but not after a change of mapping.
    #[test]
    fn a_copy_goes_back_whatever_is_made_or_let_go_there_but_not_after_a_remap() {
        let copy = track(0x7e57_c0b1, 0xb000, 0xc000, true);
        released(0x7e57_c0b1);
        replaced(0xb000);
        assert!(copy.valid.load(Ordering::Acquire));
        remapped(0xb800, 0x100);
        assert!(!copy.valid.load(Ordering::Acquire));
    }

    #[test]
    fn only_changed_pages_go_back() {
        let old = vec![0u8; 4096 * 5 + 100];
        let mut new = old.clone();
        new[4096 + 7] = 1;
        new[4096 * 2] = 1;
        new[4096 * 5 + 99] = 1;
        assert_eq!(changed_pages(&old, &new), vec![(4096, 4096 * 3), (4096 * 5, 4096 * 5 + 100)]);
        assert!(changed_pages(&old, &old).is_empty());
        assert_eq!(changed_pages(&[], &new), vec![(0, new.len())]);
    }

    #[test]
    fn subresources_go_back_by_their_bits() {
        assert!(has(sub_bits(Some(3)), 3) && !has(sub_bits(Some(3)), 2));
        assert!(has(sub_bits(None), 0) && has(sub_bits(Some(70)), 5));
        // Past the 64th, every subresource goes back.
        assert!(has(sub_bits(Some(1)), 80));
        assert_eq!(sub_bits(Some(0)) | sub_bits(Some(2)), 0b101);
    }

    #[test]
    fn the_phone_photo_target_is_copied_back() {
        if std::env::var_os("VICTORY_TEXTURE_BACK").is_none() {
            assert!(kinds().contains(&(960, 536, 28)));
        }
    }

    #[test]
    fn only_readbacks_for_changed_allocations_are_invalidated() {
        let first = track(91, 0x1000, 0x2000, false);
        let next = track(92, 0x2000, 0x3000, false);
        let far = track(93, 0x4000, 0x5000, false);

        remapped(0x0f00, 0x200);
        assert!(!first.valid.load(Ordering::Acquire));
        assert!(next.valid.load(Ordering::Acquire));
        replaced(0x2000);
        assert!(!next.valid.load(Ordering::Acquire));
        assert!(far.valid.load(Ordering::Acquire));

        released(93);
        assert!(!far.valid.load(Ordering::Acquire));
        assert!(track(94, 0x2000, 0x3000, false).valid.load(Ordering::Acquire));
    }
}
