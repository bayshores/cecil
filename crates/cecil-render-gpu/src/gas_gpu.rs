//! A burst of hot gas, worked out step by step in a box of cells on the GPU. The same second of
//! the same seed always gives the same gas: a picture from earlier starts the burst again.

use crate::RenderError;

/// Cells along each side of the box.
const CELLS: u32 = 128;
/// Steps in a second of the burst.
const RATE: f32 = 60.0;
/// The first moments are the fastest: this many steps are cut in half.
const FINE_STEPS: u32 = 24;
/// Rounds of the pressure solve on each grid, and on the smallest.
const ROUNDS: usize = 10;
const LEAST_ROUNDS: usize = 30;
const LEAST: u32 = 16;
/// How far the fire's light spreads in the smoke, in cells of the light grid.
const SHINE_ROUNDS: usize = 14;
/// Steps sent to the GPU at once.
const BATCH: u32 = 12;
/// Bursts kept at the same time. A frame with more is still right, but works the others out from
/// their start.
const MOST: usize = cecil_quality::MOST_BURSTS;
/// Pictures drawn without a burst before its memory is freed.
const KEPT: u64 = 60;

const ENTRIES: [&str; 14] = [
    "cs_still",
    "cs_start",
    "cs_carry_speed",
    "cs_carry_gas",
    "cs_mend_gas",
    "cs_turn",
    "cs_push",
    "cs_spread",
    "cs_half",
    "cs_guess",
    "cs_press",
    "cs_settle",
    "cs_light",
    "cs_shine",
];

type View = wgpu::TextureView;
type Pass = (usize, wgpu::BindGroup, u32);

/// What all bursts share: the passes and the grids that hold nothing between two steps.
struct Tools {
    pipes: Vec<wgpu::ComputePipeline>,
    settings: wgpu::Buffer,
    sampler: wgpu::Sampler,
    speeds: [View; 2],
    gas: View,
    turn: View,
    /// How much each cell spreads, on every grid of the pressure solve, and its two guesses.
    spreads: Vec<View>,
    pairs: Vec<[View; 2]>,
    nothing: View,
    light: View,
}

/// One burst.
struct Gas {
    start: Vec<Pass>,
    /// One whole step, for even and odd steps.
    steps: [Vec<Pass>; 2],
    light: [Vec<Pass>; 2],
    gases: [View; 2],
    lit: View,
    now: Holds,
    /// The way to the light it was last lit from.
    sun: Option<[f32; 4]>,
}

/// Which burst is held, and when it was drawn last.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Holds {
    /// Its seed, and how many steps it has made.
    burst: Option<(u32, u32)>,
    picture: u64,
}

/// The gas between two steps.
pub(crate) struct Seen {
    pub gas: View,
    pub before: View,
    pub lit: View,
    /// 0 is all `before`, 1 all `gas`.
    pub share: f32,
}

fn grid(device: &wgpu::Device, side: u32, format: wgpu::TextureFormat) -> View {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("gas"),
        size: wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: side,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

fn four(device: &wgpu::Device, side: u32) -> View {
    grid(device, side, wgpu::TextureFormat::Rgba16Float)
}

impl Tools {
    fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gas"),
            source: wgpu::ShaderSource::Wgsl(include_str!("gas_passes.wgsl").into()),
        });
        let pipes: Vec<_> = ENTRIES
            .iter()
            .map(|entry| {
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(entry),
                    layout: None,
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache: None,
                })
            })
            .collect();
        let settings = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gas-settings"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let one = |side| grid(device, side, wgpu::TextureFormat::R32Float);
        let mut sides = vec![CELLS];
        while sides[sides.len() - 1] > LEAST {
            sides.push(sides[sides.len() - 1] / 2);
        }
        Self {
            pipes,
            settings,
            sampler,
            speeds: [four(device, CELLS), four(device, CELLS)],
            gas: four(device, CELLS),
            turn: four(device, CELLS),
            spreads: sides.iter().map(|s| one(*s)).collect(),
            pairs: sides.iter().map(|s| [one(*s), one(*s)]).collect(),
            nothing: one(1),
            light: four(device, CELLS / 2),
        }
    }

    /// A pass over a grid of `side` cells. Shared 0: it uses the settings, 1: the sampler.
    fn pass(
        &self,
        device: &wgpu::Device,
        name: &str,
        shared: &[u32],
        views: &[(u32, &View)],
        side: u32,
    ) -> Pass {
        let pipe = ENTRIES.iter().position(|e| *e == name).expect("a pass");
        let mut entries: Vec<_> = views
            .iter()
            .map(|(b, v)| wgpu::BindGroupEntry {
                binding: *b,
                resource: wgpu::BindingResource::TextureView(v),
            })
            .collect();
        if shared.contains(&0) {
            entries.push(wgpu::BindGroupEntry {
                binding: 0,
                resource: self.settings.as_entire_binding(),
            });
        }
        if shared.contains(&1) {
            entries.push(wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&self.sampler),
            });
        }
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(name),
            layout: &self.pipes[pipe].get_bind_group_layout(0),
            entries: &entries,
        });
        (pipe, bind, side.div_ceil(4))
    }

    /// Settings for the passes that follow in `enc`; many steps share one submit.
    fn tell(
        &self,
        device: &wgpu::Device,
        enc: &mut wgpu::CommandEncoder,
        step: u32,
        seed: u32,
        sun: [f32; 4],
    ) {
        use wgpu::util::DeviceExt;
        let (dt, now) = if step < FINE_STEPS {
            (0.5 / RATE, step as f32 * 0.5 / RATE)
        } else {
            (1.0 / RATE, (step - FINE_STEPS / 2) as f32 / RATE)
        };
        let all = [[dt, now, seed as f32, CELLS as f32], sun];
        let from = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&all),
            usage: wgpu::BufferUsages::COPY_SRC,
        });
        enc.copy_buffer_to_buffer(&from, 0, &self.settings, 0, 32);
    }

    fn run(&self, enc: &mut wgpu::CommandEncoder, passes: &[Pass]) {
        let mut pass = enc.begin_compute_pass(&Default::default());
        for (pipe, bind, groups) in passes {
            pass.set_pipeline(&self.pipes[*pipe]);
            pass.set_bind_group(0, bind, &[]);
            pass.dispatch_workgroups(*groups, *groups, *groups);
        }
    }
}

impl Gas {
    fn new(device: &wgpu::Device, tools: &Tools) -> Self {
        let n = CELLS;
        let pass = |name: &str, shared: &[u32], views: &[(u32, &View)], side: u32| {
            tools.pass(device, name, shared, views, side)
        };
        let Tools {
            speeds: [speed, pushed],
            turn,
            spreads,
            pairs,
            nothing,
            ..
        } = tools;
        // The two take turns: one is the step before.
        let speeds = [four(device, n), four(device, n)];
        let gases = [four(device, n), four(device, n)];
        let steps = [0, 1].map(|even: usize| {
            let (old, new) = (even, 1 - even);
            let mut all = vec![
                pass(
                    "cs_carry_gas",
                    &[0, 1],
                    &[(2, &speeds[old]), (3, &gases[old]), (5, &tools.gas)],
                    n,
                ),
                pass(
                    "cs_mend_gas",
                    &[0, 1],
                    &[
                        (2, &speeds[old]),
                        (3, &gases[old]),
                        (4, &tools.gas),
                        (5, &gases[new]),
                    ],
                    n,
                ),
                pass(
                    "cs_carry_speed",
                    &[0, 1],
                    &[(2, &speeds[old]), (5, speed)],
                    n,
                ),
                pass("cs_turn", &[0, 1], &[(2, speed), (5, turn)], n),
                pass(
                    "cs_push",
                    &[0, 1],
                    &[(2, speed), (3, &gases[new]), (4, turn), (5, pushed)],
                    n,
                ),
                pass(
                    "cs_spread",
                    &[0],
                    &[(2, pushed), (3, &gases[new]), (8, &spreads[0])],
                    n,
                ),
            ];
            for level in 1..spreads.len() {
                all.push(pass(
                    "cs_half",
                    &[],
                    &[(6, &spreads[level - 1]), (8, &spreads[level])],
                    n >> level,
                ));
            }
            let mut last = nothing;
            for level in (0..spreads.len()).rev() {
                let side = n >> level;
                all.push(pass(
                    "cs_guess",
                    &[],
                    &[(6, last), (8, &pairs[level][0])],
                    side,
                ));
                let rounds = if level + 1 == spreads.len() {
                    LEAST_ROUNDS
                } else {
                    ROUNDS
                };
                for r in 0..rounds {
                    all.push(pass(
                        "cs_press",
                        &[],
                        &[
                            (6, &pairs[level][r % 2]),
                            (7, &spreads[level]),
                            (8, &pairs[level][(r + 1) % 2]),
                        ],
                        side,
                    ));
                }
                last = &pairs[level][rounds % 2];
            }
            all.push(pass(
                "cs_settle",
                &[0],
                &[(2, pushed), (6, last), (5, &speeds[new])],
                n,
            ));
            all
        });
        let half = n / 2;
        let lit = four(device, half);
        let lights = [&lit, &tools.light];
        let light = [0, 1].map(|now: usize| {
            let mut all = vec![pass(
                "cs_light",
                &[0, 1],
                &[(3, &gases[now]), (5, lights[0])],
                half,
            )];
            for r in 0..SHINE_ROUNDS {
                all.push(pass(
                    "cs_shine",
                    &[],
                    &[(4, lights[r % 2]), (5, lights[(r + 1) % 2])],
                    half,
                ));
            }
            all
        });
        let start = vec![
            pass("cs_still", &[0], &[(5, &speeds[0])], n),
            pass("cs_start", &[0], &[(5, &gases[0])], n),
        ];
        Self {
            start,
            steps,
            light,
            gases,
            lit,
            now: Holds::default(),
            sun: None,
        }
    }

    /// Moves on to `want` steps. All of it goes into `enc`, in order, so that a picture already in
    /// it keeps the gas it was drawn with; a long way is sent in parts, so none holds up the GPU.
    fn step_to(
        &mut self,
        device: &wgpu::Device,
        tools: &Tools,
        enc: &mut wgpu::CommandEncoder,
        (seed, want): (u32, u32),
        send: &mut Send<'_>,
    ) -> Result<(), RenderError> {
        let held = self.now.burst.take();
        let from = match held {
            Some((held, at)) if held == seed && at <= want => at,
            _ => {
                tools.tell(device, enc, 0, seed, [0.0; 4]);
                tools.run(enc, &self.start);
                0
            }
        };
        if held != Some((seed, want)) {
            self.sun = None;
        }
        for step in from..want {
            if step > from && (step - from).is_multiple_of(BATCH) {
                send(enc)?;
            }
            tools.tell(device, enc, step, seed, [0.0; 4]);
            tools.run(enc, &self.steps[(step % 2) as usize]);
        }
        self.now.burst = Some((seed, want));
        Ok(())
    }

    fn light_from(
        &mut self,
        device: &wgpu::Device,
        tools: &Tools,
        enc: &mut wgpu::CommandEncoder,
        sun: [f32; 4],
    ) {
        let Some((seed, at)) = self.now.burst.filter(|_| self.sun != Some(sun)) else {
            return;
        };
        tools.tell(device, enc, at, seed, sun);
        tools.run(enc, &self.light[(at % 2) as usize]);
        self.sun = Some(sun);
    }
}

/// Sends the work so far to the GPU and goes on in a new encoder.
pub(crate) type Send<'a> = dyn FnMut(&mut wgpu::CommandEncoder) -> Result<(), RenderError> + 'a;

/// The bursts that are kept from picture to picture, and what they share.
#[derive(Default)]
pub(crate) struct Gases {
    tools: Option<Tools>,
    held: Vec<Gas>,
    picture: u64,
}

impl Gases {
    /// A new picture begins. Bursts no picture showed for a while are freed.
    pub(crate) fn start_picture(&mut self) {
        self.picture += 1;
        let oldest = self.picture.saturating_sub(KEPT);
        self.held.retain(|gas| gas.now.picture >= oldest);
        if self.held.is_empty() {
            self.tools = None;
        }
    }

    /// The gas of `seed`, `seconds` after its start, with light from `sun`.
    pub(crate) fn at(
        &mut self,
        device: &wgpu::Device,
        enc: &mut wgpu::CommandEncoder,
        (seed, sun): (u32, [f32; 4]),
        seconds: f32,
        send: &mut Send<'_>,
    ) -> Result<Seen, RenderError> {
        let steps = seconds.max(0.0) * RATE;
        let fine = FINE_STEPS as f32;
        let made = (steps * 2.0).min(fine) + (steps - fine / 2.0).max(0.0);
        let want = made.ceil() as u32;
        let tools = self.tools.get_or_insert_with(|| Tools::new(device));
        let holds: Vec<_> = self.held.iter().map(|gas| gas.now).collect();
        let at = pick(&holds, self.picture, (seed, want)).unwrap_or_else(|| {
            self.held.push(Gas::new(device, tools));
            self.held.len() - 1
        });
        let gas = &mut self.held[at];
        gas.now.picture = self.picture;
        gas.step_to(device, tools, enc, (seed, want), send)?;
        gas.light_from(device, tools, enc, sun);
        let new = (want % 2) as usize;
        Ok(Seen {
            gas: gas.gases[new].clone(),
            before: gas.gases[1 - new].clone(),
            lit: gas.lit.clone(),
            share: if want == 0 {
                1.0
            } else {
                1.0 - (want as f32 - made)
            },
        })
    }
}

/// Which of the bursts in `held` goes on to `want` steps of `seed` for this picture; `None` is a new
/// one. The nearest one behind goes on. One this picture already showed is left where it is, or two
/// that burn side by side would take each other's place in every picture. The bursts over `MOST`
/// all share the last place, and start again there.
fn pick(held: &[Holds], picture: u64, (seed, want): (u32, u32)) -> Option<usize> {
    let behind = |now: &Holds| {
        let (of, at) = now.burst?;
        let fits = of == seed && (at == want || at < want && now.picture < picture);
        fits.then_some(at)
    };
    let places = held.iter().enumerate();
    let nearest = (places.filter_map(|(i, now)| Some((behind(now)?, i)))).max();
    // The picture before this one showed the others: they are needed again.
    let unused = || held.iter().position(|now| now.picture + 1 < picture);
    (nearest.map(|(_, i)| i))
        .or_else(unused)
        .or((held.len() >= MOST).then_some(MOST - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays pictures that show these steps of these seeds, and gives the bursts kept and the steps
    /// the last picture made.
    fn play(pictures: u32, shows: impl Fn(u32) -> Vec<(u32, u32)>) -> (usize, u32) {
        let (mut held, mut made) = (Vec::<Holds>::new(), 0);
        for picture in 1..=pictures {
            made = 0;
            for (seed, want) in shows(picture * 2) {
                let at = pick(&held, u64::from(picture), (seed, want)).unwrap_or_else(|| {
                    held.push(Holds::default());
                    held.len() - 1
                });
                let from = held[at].burst.filter(|(of, at)| *of == seed && *at <= want);
                made += want - from.map_or(0, |(_, at)| at);
                held[at] = Holds {
                    burst: Some((seed, want)),
                    picture: u64::from(picture),
                };
            }
        }
        (held.len(), made)
    }

    #[test]
    fn bursts_side_by_side_go_on_and_only_those_too_many_start_again() {
        // Four shapes at once, each two steps further in every picture.
        let four = |now: u32| (0..4).map(|seed| (seed, now)).collect();
        assert_eq!(play(40, four), (4, 8));
        // The same shape in many places at the same second is worked out once.
        assert_eq!(play(40, |now| vec![(1, now); 20]), (1, 2));
        // The longest echo: its earlier seconds, closer together than two pictures and farther.
        for apart in [1, 9] {
            let echo = |now: u32| {
                let past = (1..=8).rev().map(|k| (1, now + 100 - k * apart));
                std::iter::once((1, now + 100)).chain(past).collect()
            };
            let (kept, made) = play(40, echo);
            assert!(kept <= MOST && made <= 9 * 2 * 2, "{kept} {made}");
        }
        // Twelve: no more memory, and only the four that share the last place start again.
        let twelve = |now: u32| (0..12).map(|seed| (seed, now)).collect();
        assert_eq!(play(40, twelve), (MOST, 8 * 2 + 4 * 80));
    }

    #[test]
    fn a_burst_no_picture_shows_any_more_is_freed() {
        let ctx = crate::gpu_context::GpuContext::new().expect("a GPU");
        let mut gases = Gases::default();
        let mut enc = ctx.device.create_command_encoder(&Default::default());
        gases.start_picture();
        gases
            .at(&ctx.device, &mut enc, (1, [0.0; 4]), 0.0, &mut |_| Ok(()))
            .expect("gas");
        (0..KEPT).for_each(|_| gases.start_picture());
        assert_eq!(gases.held.len(), 1);
        gases.start_picture();
        assert!(gases.held.is_empty() && gases.tools.is_none());
    }
}
