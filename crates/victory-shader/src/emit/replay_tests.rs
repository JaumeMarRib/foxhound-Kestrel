//! A replay of a compute program taken from a title, on the card, in two forms: the one the
//! translator gives it and the paired form (`VICTORY_PAIRED_PROGRAMS`). The program is not
//! part of the tree: the test reads a container from `VICTORY_REPLAY` (a `.cdxil` that
//! `translate` wrote with `VICTORY_DUMP_MATCH`) and does nothing without it.
//!
//! Every resource its descriptor tables hold is made up here from what the program says of it
//! (kind, stride, image dimension): the data is synthetic, so a run tells whether the two forms
//! write the same, and what each costs on that data — not what the title's own frame costs.
//!
//! `VICTORY_REPLAY_OPT=<a>,<b>` compares two sets of clean-up passes (`VICTORY_SHADER_OPT`
//! values) instead of the two wave64 forms.
//! `VICTORY_REPLAY_RECIPES=1` translates the second form with the mask recipes
//! (`VICTORY_MASK_RECIPES`) and the first without.
//! `VICTORY_REPLAY_FIRSTLANE=1`, the same with `VICTORY_FIRSTLANE_UNIFORM`.
//!
//! `VICTORY_REPLAY_GROUPS=x,y,z` (1,1,1), `VICTORY_REPLAY_REPEAT` (dispatches timed in one list,
//! 1), `VICTORY_REPLAY_ROUNDS` (timed lists per form, taken in turn, 3),
//! `VICTORY_REPLAY_DATA=zero|floats|ints|mixed` (floats), `VICTORY_REPLAY_SEED` (1),
//! `VICTORY_REPLAY_CB=<slot>.<table dword>.<dword>=<value>,...` (buffer dwords set by hand),
//! `VICTORY_REPLAY_TILES=<heap index>` (that typed UAV holds a tile list: element i is
//! `(i % 32) | (i / 32 % 32) << 8` in x), `VICTORY_REPLAY_DXIL=<dir>` (the two DXIL containers
//! written there).

use std::collections::BTreeMap;

use super::host::{Dispatch, Host, Root, Stride, View};
use super::{HostShader, PairedLanes, lower};
use crate::gfx10::Fields;
use crate::native::{HwStage, NativeProgram, ResourceType, RootType};
use crate::resource::{self, Source};
use crate::{Container, FourCC};

/// Descriptors of each root parameter's table, apart in the view heap.
const TABLE_DESCRIPTORS: u32 = 512;
/// Texels a side of every made-up texture, and its layers when it is an array.
const SIDE: u32 = 256;
const LAYERS: u32 = 8;
/// Dwords of every made-up buffer and constant buffer.
const BUFFER_DWORDS: usize = 1 << 16;
const CONSTANT_DWORDS: usize = 4096;

#[derive(Default, Clone, Copy)]
struct Seen {
    /// MIMG `dim` of the image instructions that read it.
    dim: Option<u8>,
    format: bool,
    indexed: bool,
}

/// What the program's instructions say of the descriptor at each (layout entry, byte offset).
fn accesses(native: &NativeProgram) -> BTreeMap<(usize, u32), Seen> {
    let p = crate::spill::build(native).expect("build");
    let st = crate::structure::structure(&p).expect("structure");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resources");
    let mut seen: BTreeMap<(usize, u32), Seen> = BTreeMap::new();
    for d in &res.descriptors {
        let (b, i) = d.site;
        let inst = &p.blocks[b].insts[i];
        for leaf in d.source.leaves() {
            let &Source::Loaded { load, first } = leaf else {
                continue;
            };
            let Some(&(_, at)) = res.scalar.iter().find(|s| s.0 == load) else {
                continue;
            };
            let s = seen
                .entry((at.param, at.offset + 4 * u32::from(first)))
                .or_default();
            match inst.fields {
                // (a sampler is read by an image instruction too)
                Fields::Image { dim, .. } if d.role == resource::Role::Resource => {
                    s.dim = Some(dim)
                }
                Fields::Buffer { idxen, .. } => {
                    s.format |= inst.name().contains("format");
                    s.indexed |= idxen;
                }
                _ => {}
            }
        }
    }
    seen
}

struct Random(u64);

impl Random {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }

    fn float(&mut self) -> f32 {
        (self.next() % 4096) as f32 / 4096.0
    }

    fn dword(&mut self, kind: &str) -> u32 {
        match kind {
            "zero" => 0,
            "ints" => self.next() % 16,
            "mixed" if self.next() % 2 == 0 => self.next() % 16,
            _ => self.float().to_bits(),
        }
    }

    fn dwords(&mut self, kind: &str, n: usize) -> Vec<u32> {
        (0..n).map(|_| self.dword(kind)).collect()
    }
}

enum Made {
    Texture(Vec<[f32; 4]>),
    TextureArray(Vec<[f32; 4]>),
    Texture3D(Vec<[f32; 4]>),
    Cube(Vec<[f32; 4]>),
    TextureUav,
    RawUav,
    TypedUav(Vec<u32>),
    Cbv(Vec<u32>),
    Buffer(Vec<u32>, Stride),
}

impl Made {
    fn view(&self) -> View<'_> {
        match self {
            Made::Texture(t) => View::Texture(SIDE, SIDE, t),
            Made::TextureArray(t) => View::TextureArray(SIDE, SIDE, LAYERS, t),
            Made::Texture3D(t) => View::Texture3D(32, 32, 32, t),
            Made::Cube(t) => View::Cube(64, 1, t),
            Made::TextureUav => View::TextureUav(SIDE, SIDE),
            Made::RawUav => View::RawUav(BUFFER_DWORDS as u32),
            Made::TypedUav(data) => View::TypedUav {
                data,
                format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32G32B32A32_FLOAT,
                elem_bytes: 16,
            },
            Made::Cbv(data) => View::Cbv(data),
            Made::Buffer(data, stride) => View::Buffer {
                data,
                stride: *stride,
            },
        }
    }
}

fn setting(name: &str, other: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| other.to_owned())
}

/// The view heap, in order, and each UAV's index in it (the order [`Host::dispatch`] returns
/// their contents in).
fn heap(native: &NativeProgram, data: &str, seed: u64) -> (Vec<Made>, Vec<u32>) {
    let seen = accesses(native);
    let mut at: BTreeMap<u32, Made> = BTreeMap::new();
    let mut uavs = Vec::new();
    let mut r = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    for u in &native.used {
        if u.root != RootType::Table || matches!(u.kind, ResourceType::Sampler) {
            continue;
        }
        let param = native
            .layout
            .iter()
            .position(|l| {
                l.slot == u.slot
                    && l.root == RootType::Table
                    && l.table_offset_dwords == u.table_offset_dwords
            })
            .or_else(|| {
                native
                    .layout
                    .iter()
                    .position(|l| l.slot == u.slot && l.root == RootType::Table)
            });
        let offset = 4 * u.table_offset_dwords;
        let index = u32::from(u.slot) * TABLE_DESCRIPTORS + offset / 32;
        // (the loads name the layout entry whose user SGPR holds the table's address)
        let s = seen
            .iter()
            .find(|((p, o), _)| {
                *o == offset
                    && param.is_some_and(|q| native.layout[*p].slot == native.layout[q].slot)
            })
            .map(|x| *x.1)
            .unwrap_or_default();
        let texels = |r: &mut Random, n: u32| {
            (0..n)
                .map(|_| std::array::from_fn(|_| if data == "zero" { 0.0 } else { r.float() }))
                .collect::<Vec<_>>()
        };
        let uav = matches!(u.kind, ResourceType::Uav);
        let made = if matches!(u.kind, ResourceType::Cbv) {
            Made::Cbv(r.dwords(data, CONSTANT_DWORDS))
        } else if u.dwords == 8 {
            match (uav, s.dim) {
                (true, _) => Made::TextureUav,
                (false, Some(2)) => Made::Texture3D(texels(&mut r, 32 * 32 * 32)),
                (false, Some(3)) => Made::Cube(texels(&mut r, 64 * 64 * 6)),
                (false, Some(4 | 5)) => Made::TextureArray(texels(&mut r, SIDE * SIDE * LAYERS)),
                _ => Made::Texture(texels(&mut r, SIDE * SIDE)),
            }
        } else if uav {
            if s.format {
                Made::TypedUav(r.dwords(data, BUFFER_DWORDS))
            } else {
                Made::RawUav
            }
        } else {
            let stride = if s.format {
                Stride::Typed
            } else if s.indexed && u.stride >= 4 {
                Stride::Structured(u.stride)
            } else {
                Stride::Raw
            };
            Made::Buffer(r.dwords(data, BUFFER_DWORDS), stride)
        };
        if uav {
            uavs.push(index);
        }
        at.insert(index, made);
    }
    for entry in setting("VICTORY_REPLAY_CB", "")
        .split(',')
        .filter(|e| !e.trim().is_empty())
    {
        let (place, value) = entry
            .split_once('=')
            .expect("<slot>.<table dword>.<dword>=<value>");
        let n: Vec<u32> = place
            .split('.')
            .map(|x| x.trim().parse().expect("a number"))
            .collect();
        let index = n[0] * TABLE_DESCRIPTORS + n[1] / 8;
        let Some(Made::Cbv(words) | Made::Buffer(words, _)) = at.get_mut(&index) else {
            panic!("no buffer at {place}")
        };
        words[n[2] as usize] = value.trim().parse().expect("a dword");
    }
    if let Ok(index) = std::env::var("VICTORY_REPLAY_TILES") {
        let index: u32 = index.trim().parse().expect("a heap index");
        let Some(Made::TypedUav(words)) = at.get_mut(&index) else {
            panic!("no typed UAV at {index}")
        };
        for (i, element) in words.chunks_mut(4).enumerate() {
            let i = i as u32;
            element.fill(0);
            element[0] = (i % 32) | (i / 32 % 32) << 8;
        }
    }
    uavs.sort_unstable();
    let size = at.keys().next_back().map_or(0, |&k| k + 1);
    let heap = (0..size)
        .map(|i| at.remove(&i).unwrap_or_else(|| Made::Cbv(vec![0; 64])))
        .collect();
    (heap, uavs)
}

fn translated(bytes: &[u8], mode: PairedLanes, passes: Option<u32>) -> HostShader {
    let was = super::TEST_PAIRED_LANES.replace(Some(mode));
    let opt = super::TEST_SHADER_OPT.replace(passes);
    let host = lower::TEST_HOST_WAVE.replace(Some(32));
    let shader = super::translate(bytes);
    lower::TEST_HOST_WAVE.set(host);
    super::TEST_SHADER_OPT.set(opt);
    super::TEST_PAIRED_LANES.set(was);
    let mut shader = shader.expect("translate");
    if let Ok(mut v) =
        super::validator::Validator::load(super::validator::Validator::default_path().as_deref())
    {
        v.validate(&mut shader.dxil)
            .expect("DXIL validation failed");
    }
    shader
}

#[test]
fn a_title_program_writes_the_same_in_the_paired_form() {
    let Ok(path) = std::env::var("VICTORY_REPLAY") else {
        eprintln!("VICTORY_REPLAY not set; not run");
        return;
    };
    let bytes = std::fs::read(&path).expect("the container");
    let container = Container::parse(&bytes).expect("container");
    let dxil = container
        .part(FourCC::DXIL)
        .or(container.part(FourCC::ACCC))
        .expect("a program")
        .data;
    let native = crate::native_programs(dxil)
        .expect("native")
        .into_iter()
        .find(|n| n.stage == HwStage::Cs)
        .expect("a compute program");
    let data = setting("VICTORY_REPLAY_DATA", "floats");
    let seed = setting("VICTORY_REPLAY_SEED", "1").parse().expect("seed");
    let repeat: u32 = setting("VICTORY_REPLAY_REPEAT", "1")
        .parse()
        .expect("repeat");
    let rounds: u32 = setting("VICTORY_REPLAY_ROUNDS", "3")
        .parse()
        .expect("rounds");
    let groups: Vec<u32> = setting("VICTORY_REPLAY_GROUPS", "1,1,1")
        .split(',')
        .map(|x| x.trim().parse().expect("groups"))
        .collect();
    // `VICTORY_REPLAY_OPT=<a>,<b>`: two sets of clean-up passes (`VICTORY_SHADER_OPT`) instead
    // of the two wave64 forms, both as it is.
    let forms: Vec<(String, PairedLanes, Option<u32>)> = match std::env::var("VICTORY_REPLAY_OPT") {
        Ok(v) => v
            .split(',')
            .map(|x| {
                let passes = super::parse_shader_opt(Some(x));
                (format!("passes {passes}"), PairedLanes::BeforeWide, Some(passes))
            })
            .collect(),
        Err(_) => vec![
            ("as it is".into(), PairedLanes::BeforeWide, None),
            ("paired".into(), PairedLanes::First, None),
        ],
    };
    assert_eq!(forms.len(), 2, "two forms");
    // `VICTORY_REPLAY_RECIPES=1`: the second form is translated with the mask recipes
    // (`VICTORY_MASK_RECIPES`), the first without.
    let recipes = std::env::var_os("VICTORY_REPLAY_RECIPES").is_some_and(|v| v == "1");
    // `VICTORY_REPLAY_FIRSTLANE=1`: the same with `VICTORY_FIRSTLANE_UNIFORM`.
    let firstlane = std::env::var_os("VICTORY_REPLAY_FIRSTLANE").is_some_and(|v| v == "1");
    let shaders: Vec<HostShader> = forms
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let was = crate::structure::MASK_RECIPES_IN_TEST.replace(recipes.then_some(i == 1));
            let lanes = lower::FIRSTLANE_UNIFORM_IN_TEST.replace(firstlane.then_some(i == 1));
            let shader = translated(&bytes, f.1, f.2);
            lower::FIRSTLANE_UNIFORM_IN_TEST.set(lanes);
            crate::structure::MASK_RECIPES_IN_TEST.set(was);
            shader
        })
        .collect();
    if let Ok(dir) = std::env::var("VICTORY_REPLAY_DXIL") {
        for (f, s) in forms.iter().zip(&shaders) {
            std::fs::write(format!("{dir}/{}.dxil", f.0.replace(' ', "-")), &s.dxil)
                .expect("write");
        }
    }
    let (made, uav_at) = heap(&native, &data, seed);
    let views: Vec<View> = made.iter().map(Made::view).collect();
    // The strides of the heap's buffer views (`SLOT_TABLE_STRIDES`): what the entries say, and
    // 16 where the view made here is typed.
    let mut strides = vec![0u32; made.len()];
    for u in native
        .used
        .iter()
        .filter(|u| u.root == RootType::Table && u.dwords == 4)
    {
        let index = (u32::from(u.slot) * TABLE_DESCRIPTORS + u.table_offset_dwords / 8) as usize;
        if let Some(s) = strides.get_mut(index) {
            *s = u.stride;
        }
    }
    let _one = super::valu_tests::ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let host = Host::new(false).expect("a device");
    let pipelines: Vec<_> = shaders
        .iter()
        .map(|s| host.compute_pipeline(s).expect("pipeline"))
        .collect();
    let run = |k: usize, repeat: u32| {
        let s = &shaders[k];
        assert!(
            s.root_cbvs.is_empty()
                && s.root_uavs.is_empty()
                && s.root_srvs.iter().all(|&r| r == super::SLOT_TABLE_STRIDES),
            "root descriptors: cbvs {:?}, srvs {:?}, uavs {:?}",
            s.root_cbvs,
            s.root_srvs,
            s.root_uavs
        );
        let mut ud = vec![0u32; s.user_data_dwords().max(1) as usize];
        for u in &s.user_data {
            if u.root == RootType::Table {
                ud[u.index as usize] = u32::from(u.slot) * TABLE_DESCRIPTORS * 32;
            }
        }
        let mut roots = vec![(0, Root::Constants(ud))];
        if !s.root_srvs.is_empty() {
            roots.push((
                1,
                Root::View {
                    srv: true,
                    data: strides.clone(),
                },
            ));
        }
        host.dispatch_repeated(
            &pipelines[k].0,
            &pipelines[k].1,
            &Dispatch {
                roots,
                views: &views,
                samplers: &[],
                groups: [groups[0], groups[1], groups[2]],
            },
            repeat,
        )
        .unwrap_or_else(|e| panic!("dispatch failed ({}): {e}", forms[k].0))
    };
    // one dispatch each: what is written
    let (first, second) = (run(0, 1).0, run(1, 1).0);
    let mut differ = 0usize;
    for (k, (a, b)) in first.iter().zip(&second).enumerate() {
        let bad = a.iter().zip(b).filter(|(x, y)| x != y).count();
        let at = a.iter().zip(b).position(|(x, y)| x != y);
        // (against what the buffer held before)
        let written = match made.get(uav_at[k] as usize) {
            Some(Made::TypedUav(was)) => a.iter().zip(was).filter(|(x, y)| x != y).count(),
            _ => a.iter().filter(|&&x| x != 0).count(),
        };
        eprintln!(
            "REPLAY uav at {}: {} dwords, {written} written, {bad} differ{}",
            uav_at[k],
            a.len(),
            at.map_or(String::new(), |i| format!(
                " (first at {i}: {:#x} / {:#x})",
                a[i], b[i]
            )),
        );
        differ += bad;
    }
    let mut times = [Vec::new(), Vec::new()];
    for _ in 0..rounds {
        for (k, t) in times.iter_mut().enumerate() {
            t.push(run(k, repeat).1);
        }
    }
    for (k, t) in times.iter_mut().enumerate() {
        t.sort_by(f64::total_cmp);
        eprintln!(
            "REPLAY {}: median {:.3} ms, least {:.3}, for {repeat} dispatches of {groups:?} groups ({} bytes of DXIL)",
            forms[k].0,
            t.get(t.len() / 2).copied().unwrap_or(0.0),
            t.first().copied().unwrap_or(0.0),
            shaders[k].dxil.len(),
        );
    }
    assert_eq!(differ, 0, "the second form writes other values");
}
