//! Microbenchmarks of how our memory costs grow, run by hand:
//! `cargo test --release -p victory-gpu --lib membench -- --ignored --nocapture --test-threads=1`

use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::*;
use windows_sys::Win32::System::Memory as mem;

const MIB: f64 = (1 << 20) as f64;

/// The process's private bytes.
fn private_bytes() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: plain data the call fills in, our own process.
    unsafe {
        let mut memory: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        memory.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut memory).cast(), memory.cb);
        memory.PrivateUsage as u64
    }
}

/// A command allocator keeps the memory of the most ever recorded into it: what that is per
/// command, what a reset gives back (nothing) and what taking a new one does.
#[test]
#[ignore = "a measurement: run by hand"]
fn a_command_allocator_keeps_its_high_water_mark() {
    const LISTS: usize = 64;
    const COMMANDS: u64 = 10_000;
    let Some(host) = crate::host::host() else {
        return;
    };
    let (from, _) = host.upload_buffer(1 << 16).expect("a source");
    let to = host.uav_buffer(1 << 16).expect("a destination");
    // SAFETY: plain creation, and recording of copies between two live buffers.
    unsafe {
        let make = || -> (ID3D12CommandAllocator, ID3D12GraphicsCommandList) {
            let allocator: ID3D12CommandAllocator =
                host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList =
                host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
            (allocator, list)
        };
        let record = |list: &ID3D12GraphicsCommandList, commands: u64| {
            for i in 0..commands {
                list.CopyBufferRegion(&to, (i % 1024) * 4, &from, (i % 1024) * 4, 4);
            }
            list.Close().unwrap();
        };
        let mut lists: Vec<_> = (0..LISTS).map(|_| make()).collect();
        for (_, list) in &lists {
            record(list, 16);
        }
        let small = private_bytes();
        for (allocator, list) in &lists {
            allocator.Reset().unwrap();
            list.Reset(allocator, None).unwrap();
            record(list, COMMANDS);
        }
        let big = private_bytes();
        for (allocator, list) in &lists {
            allocator.Reset().unwrap();
            list.Reset(allocator, None).unwrap();
            record(list, 16);
        }
        let reset = private_bytes();
        let started = Instant::now();
        for (allocator, list) in &mut lists {
            *allocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            list.Reset(&*allocator, None).unwrap();
            record(list, 16);
        }
        let each = started.elapsed().as_secs_f64() * 1e6 / LISTS as f64;
        let renewed = private_bytes();
        // The new ones record as much: taken from what the old ones left, or on top of it?
        for (allocator, list) in &lists {
            allocator.Reset().unwrap();
            list.Reset(allocator, None).unwrap();
            record(list, COMMANDS);
        }
        let again = private_bytes();
        drop(lists);
        let gone = private_bytes();
        let mb = |b: u64| b as f64 / MIB;
        let grown = mb(big) - mb(small);
        println!(
            "{LISTS} allocators, {COMMANDS} copies each: +{grown:.1} MB ({:.0} KB each, {:.0} bytes a command); after a reset \
            and 16 commands +{:.1} MB; with new allocators +{:.1} MB ({each:.0} us to take one anew); the new ones recording \
            as much +{:.1} MB; lists and allocators gone +{:.1} MB",
            grown * 1024.0 / LISTS as f64,
            grown * MIB / (LISTS as u64 * COMMANDS) as f64,
            mb(reset) - mb(small),
            mb(renewed) - mb(small),
            mb(again) - mb(small),
            mb(gone) - mb(small),
        );
        assert!(mb(reset) - mb(small) > grown * 0.8, "a reset gave memory back");
    }
}

/// The growth itself, as the title's lists make it: of many lists one records much at a time,
/// another one each time. With allocators kept, the process gains one list's worth every time
/// until each has had its turn; with a new allocator after each big recording
/// (`VICTORY_ALLOCATOR_TRIM`) the same memory serves them all.
/// `VICTORY_BENCH_TRIM=1` runs the second way (a process each: what the driver holds stays).
#[test]
#[ignore = "a measurement: run by hand, once with VICTORY_BENCH_TRIM=1 and once without"]
fn lists_that_take_turns_being_big_make_the_process_grow() {
    const LISTS: usize = 128;
    const COMMANDS: u64 = 10_000;
    let trim = std::env::var_os("VICTORY_BENCH_TRIM").is_some_and(|v| v == "1");
    let Some(host) = crate::host::host() else {
        return;
    };
    let (from, _) = host.upload_buffer(1 << 16).expect("a source");
    let to = host.uav_buffer(1 << 16).expect("a destination");
    // SAFETY: plain creation, and recording of copies between two live buffers.
    unsafe {
        let new_allocator = || -> ID3D12CommandAllocator {
            host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap()
        };
        let record = |list: &ID3D12GraphicsCommandList, commands: u64| {
            for i in 0..commands {
                list.CopyBufferRegion(&to, (i % 1024) * 4, &from, (i % 1024) * 4, 4);
            }
            list.Close().unwrap();
        };
        let mut lists: Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList)> = (0..LISTS)
            .map(|_| {
                let allocator = new_allocator();
                let list: ID3D12GraphicsCommandList =
                    host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
                record(&list, 16);
                (allocator, list)
            })
            .collect();
        let start = private_bytes();
        let mut said = Vec::new();
        for turn in 0..LISTS {
            let (allocator, list) = &mut lists[turn];
            allocator.Reset().unwrap();
            list.Reset(&*allocator, None).unwrap();
            record(list, COMMANDS);
            // Its next recording: small, as most are.
            if trim {
                *allocator = new_allocator();
            } else {
                allocator.Reset().unwrap();
            }
            list.Reset(&*allocator, None).unwrap();
            record(list, 16);
            if (turn + 1) % 32 == 0 {
                said.push(format!("{} turns +{:.1} MB", turn + 1, (private_bytes() as f64 - start as f64) / MIB));
            }
        }
        println!("{LISTS} lists, one big at a time, {}: {}", if trim { "new allocator after it" } else { "allocators kept" }, said.join(", "));
    }
}

/// What a page taken out of the working set costs the next time it is touched, and what that
/// does to a copy and to a write watch question over title memory.
#[test]
#[ignore = "a measurement: run by hand"]
fn pages_out_of_the_working_set_make_copies_slower() {
    const LEN: usize = 128 << 20;
    const PAGE: usize = 4096;
    let alloc = |extra| {
        // SAFETY: a plain allocation of our own, freed below.
        let at = unsafe { mem::VirtualAlloc(std::ptr::null(), LEN, mem::MEM_RESERVE | mem::MEM_COMMIT | extra, mem::PAGE_READWRITE) };
        assert!(!at.is_null());
        // SAFETY: the whole allocation, made just now.
        unsafe { std::ptr::write_bytes(at.cast::<u8>(), 1, LEN) };
        at.cast::<u8>()
    };
    const MEM_WRITE_WATCH: u32 = 0x0020_0000;
    let (title, ours) = (alloc(MEM_WRITE_WATCH), alloc(0));
    // Unlocking pages that are not locked takes them out of the working set.
    // SAFETY: our own allocation; the call changes nothing in it.
    let trim = |at: *mut u8| unsafe { mem::VirtualUnlock(at.cast(), LEN) };
    let held = |at: *mut u8| {
        let samples: Vec<_> = crate::residency::samples(at as usize, LEN as u64, 1 << 20).collect();
        crate::residency::resident_bytes(&samples).unwrap() as f64 / LEN as f64
    };
    let mut found = vec![std::ptr::null_mut(); LEN / PAGE];
    let mut ask = || {
        let (mut count, mut granularity) = (found.len(), 0u32);
        let started = Instant::now();
        // SAFETY: a write-watched allocation of ours, and room for every page's address.
        let status = unsafe { mem::GetWriteWatch(1, title.cast(), LEN, found.as_mut_ptr(), &mut count, &mut granularity) };
        assert_eq!(status, 0);
        (started.elapsed().as_secs_f64() * 1000.0, count)
    };
    let copy = || {
        let started = Instant::now();
        // SAFETY: both allocations of `LEN` bytes, apart.
        unsafe { std::ptr::copy_nonoverlapping(title, ours, LEN) };
        started.elapsed().as_secs_f64() * 1000.0
    };
    let write_some = || {
        for page in (0..LEN / PAGE).step_by(200) {
            // SAFETY: inside the allocation.
            unsafe { title.add(page * PAGE).write_volatile(2) };
        }
    };
    let (mut resident, mut trimmed) = (Vec::new(), Vec::new());
    for _ in 0..5 {
        ask();
        write_some();
        let (asked, count) = ask();
        resident.push((asked, copy(), held(title), count));
        write_some();
        trim(title);
        trim(ours);
        let out = held(title);
        let (asked, count) = ask();
        trimmed.push((asked, copy(), out, count));
    }
    for (name, runs) in [("in the working set", &mut resident), ("taken out of it", &mut trimmed)] {
        runs.sort_by(|a, b| a.1.total_cmp(&b.1));
        let (asked, copied, held, count) = runs[2];
        println!(
            "pages {name} ({:.0}% by the sample): the question over {} MB took {asked:.2} ms ({count} pages written), the copy \
             {copied:.1} ms ({:.1} GB/s)",
            held * 100.0,
            LEN >> 20,
            LEN as f64 / (copied / 1000.0) / 1e9,
        );
    }
    // SAFETY: the allocations made above, no longer used.
    unsafe {
        mem::VirtualFree(title.cast(), 0, mem::MEM_RELEASE);
        mem::VirtualFree(ours.cast(), 0, mem::MEM_RELEASE);
    }
}
