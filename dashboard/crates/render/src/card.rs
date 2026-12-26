//! What the graphics card draws, by WebGPU: the layers of so many points
//! or cells that it is worth its asking. There may be no card, or none the
//! browser lets a page have: then there is no [`Layer`], and everything is
//! drawn as it is without one.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use wasm_bindgen::JsCast;
use web_sys::HtmlCanvasElement;
use wgpu::util::{BufferInitDescriptor, DeviceExt};

use crate::cells;
use crate::chart::{Drawing, Mark, Room};
use crate::dots;

/// The card, as every chart of the page shares it.
struct Card {
    instance: wgpu::Instance,
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// What the card draws a canvas in with no copy.
    format: wgpu::TextureFormat,
    layout: wgpu::BindGroupLayout,
    lines: wgpu::RenderPipeline,
    areas: wgpu::RenderPipeline,
    alone: wgpu::RenderPipeline,
    dots: wgpu::RenderPipeline,
    cells: wgpu::RenderPipeline,
}

enum Asked {
    NotYet,
    Waiting,
    /// There is none, or no more.
    Never,
    Here(Rc<Card>),
}

thread_local! {
    static CARD: RefCell<Asked> = const { RefCell::new(Asked::NotYet) };
}

/// The size of `View` in `card.wgsl`, in numbers.
const VIEW: usize = 32;

/// The card if there is one by now. The first to ask has it asked for, and
/// is drawn without it meanwhile.
fn card() -> Option<Rc<Card>> {
    CARD.with_borrow_mut(|asked| match asked {
        Asked::Here(card) => Some(card.clone()),
        Asked::Waiting | Asked::Never => None,
        Asked::NotYet => {
            *asked = Asked::Waiting;
            wasm_bindgen_futures::spawn_local(async {
                let card = Card::ask().await;
                let now = card.map_or(Asked::Never, |c| Asked::Here(Rc::new(c)));
                CARD.set(now);
            });
            None
        }
    })
}

impl Card {
    async fn ask() -> Option<Card> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::BROWSER_WEBGPU,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .ok()?;
        let canvas = web_sys::window()?.document()?.create_element("canvas");
        let canvas: HtmlCanvasElement = canvas.ok()?.dyn_into().ok()?;
        let surface = instance.create_surface(wgpu::SurfaceTarget::Canvas(canvas));
        let format = *surface.ok()?.get_capabilities(&adapter).formats.first()?;
        let wanted = wgpu::DeviceDescriptor {
            required_limits: adapter.limits(),
            ..Default::default()
        };
        let (device, queue) = adapter.request_device(&wanted).await.ok()?;
        // Lost (a driver that restarts), or an error, the driver's or ours:
        // from there on the charts are drawn without it.
        device.set_device_lost_callback(|_, _| CARD.set(Asked::Never));
        device.on_uncaptured_error(Arc::new(|_: wgpu::Error| CARD.set(Asked::Never)));

        let module = device.create_shader_module(wgpu::include_wgsl!("card.wgsl"));
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                entry(0, wgpu::BufferBindingType::Uniform),
                entry(1, wgpu::BufferBindingType::Storage { read_only: true }),
            ],
        });
        let all = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |vertex, fragment| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(vertex),
                layout: Some(&all),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        Some(Card {
            lines: pipeline("line", "stroke"),
            areas: pipeline("area", "wash"),
            alone: pipeline("alone", "disc"),
            dots: pipeline("mote", "disc"),
            cells: pipeline("sheet", "cell"),
            instance,
            device,
            queue,
            format,
            layout,
        })
    }
}

/// A series or a grid on the card: what does not change until the next
/// result, and the axes it is drawn by, written each time.
struct Kept {
    view: wgpu::Buffer,
    data: wgpu::Buffer,
    bind: wgpu::BindGroup,
    has_gaps: bool,
}

/// At once, and not when the browser next looks for what is no longer
/// used: a live chart would have many of them by then.
impl Drop for Kept {
    fn drop(&mut self) {
        self.view.destroy();
        self.data.destroy();
    }
}

/// **The card's own canvas in a chart**, over the one drawn without it.
pub(crate) struct Layer {
    card: Rc<Card>,
    canvas: HtmlCanvasElement,
    surface: wgpu::Surface<'static>,
    size: (u32, u32),
    kept: Vec<Kept>,
}

impl Drop for Layer {
    fn drop(&mut self) {
        self.canvas.remove();
    }
}

impl Layer {
    /// The layer of a chart, if there is a card: `had`, or a new one after
    /// `before`, the canvas it covers.
    pub fn of(had: Option<Layer>, before: &HtmlCanvasElement) -> Option<Layer> {
        let card = card()?;
        if let Some(layer) = had.filter(|l| Rc::ptr_eq(&l.card, &card)) {
            return Some(layer);
        }
        let page = web_sys::window()?.document()?;
        let canvas = page.create_element("canvas").ok()?;
        let canvas: HtmlCanvasElement = canvas.dyn_into().ok()?;
        before.after_with_node_1(&canvas).ok()?;
        let target = wgpu::SurfaceTarget::Canvas(canvas.clone());
        let surface = card.instance.create_surface(target);
        let Ok(surface) = surface else {
            canvas.remove();
            return None;
        };
        Some(Layer {
            card,
            canvas,
            surface,
            size: (0, 0),
            kept: Vec::new(),
        })
    }

    /// Hands the card a result: false where it is more than it can hold.
    pub fn take(&mut self, drawing: &Drawing) -> bool {
        self.kept.clear();
        let device = &self.card.device;
        let most = device.limits().max_storage_buffer_binding_size as usize;
        let mut keep = |data: &[u8], has_gaps| {
            if data.len() > most {
                return false;
            }
            let view = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: (VIEW * 4) as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let data = device.create_buffer_init(&BufferInitDescriptor {
                label: None,
                contents: data,
                usage: wgpu::BufferUsages::STORAGE,
            });
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &self.card.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: view.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: data.as_entire_binding(),
                    },
                ],
            });
            self.kept.push(Kept {
                view,
                data,
                bind,
                has_gaps,
            });
            true
        };
        for s in &drawing.series {
            let has_gaps = s.points.iter().any(|p| p[1].is_nan());
            let fits = if s.points.is_empty() {
                // A buffer of nothing is no buffer.
                keep(bytemuck::bytes_of(&[0f32, f32::MAX]), true)
            } else if has_gaps {
                // A shader may take it that there is no NaN.
                let points = s.points.iter();
                let points: Vec<[f32; 2]> = points
                    .map(|[x, y]| [*x, if y.is_nan() { f32::MAX } else { *y }])
                    .collect();
                keep(bytemuck::cast_slice(&points), true)
            } else {
                keep(bytemuck::cast_slice(&s.points), false)
            };
            if !fits {
                return false;
            }
        }
        let grid = drawing.grid.as_ref();
        grid.is_none_or(|g| keep(bytemuck::cast_slice(&g.values), false))
    }

    /// Draws what it was handed: false where the browser gave no picture
    /// to draw on.
    pub fn draw(
        &mut self,
        room: &Room,
        drawing: &Drawing,
        hues: &[Option<[f32; 3]>],
        dots: f64,
    ) -> bool {
        let Card { device, queue, .. } = &*self.card;
        let dot = |css: i32| (f64::from(css) * dots).round().max(1.0) as u32;
        let size = (
            dot(self.canvas.client_width()),
            dot(self.canvas.client_height()),
        );
        if size != self.size {
            self.canvas.set_width(size.0);
            self.canvas.set_height(size.1);
            self.surface.configure(
                device,
                &wgpu::SurfaceConfiguration {
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    format: self.card.format,
                    color_space: wgpu::SurfaceColorSpace::Auto,
                    width: size.0,
                    height: size.1,
                    present_mode: wgpu::PresentMode::Fifo,
                    desired_maximum_frame_latency: 2,
                    alpha_mode: wgpu::CompositeAlphaMode::PreMultiplied,
                    view_formats: Vec::new(),
                },
            );
            self.size = size;
        }
        let picture = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            _ => return false,
        };
        let on = picture.texture.create_view(&Default::default());
        let mut work = device.create_command_encoder(&Default::default());
        let mut pass = work.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &on,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        // Nothing past the plot, on the axes' own room.
        let [left, above, wide, high] =
            [room.left, room.above, room.x.length, room.y.length].map(|v| (v * dots) as f32);
        pass.set_viewport(0.0, 0.0, size.0 as f32, size.1 as f32, 0.0, 1.0);
        let (x, y) = ((left as u32).min(size.0), (above as u32).min(size.1));
        let past = |at: f32, wide: f32, of: u32| ((at + wide).ceil() as u32 + 1).min(of);
        let (to_x, to_y) = (past(left, wide, size.0), past(above, high, size.1));
        pass.set_scissor_rect(x, y, to_x - x, to_y - y);

        let view = |stands: [f32; 4], width, alpha, cells: [f32; 3], hue: [f32; 3]| {
            let mut view = [0f32; VIEW];
            view[..4].copy_from_slice(&stands);
            let log = |log: bool| f32::from(u8::from(log));
            view[4..14].copy_from_slice(&[
                size.0 as f32,
                size.1 as f32,
                room.x.least as f32,
                room.y.least as f32,
                room.x.most as f32,
                room.y.most as f32,
                log(room.x.log),
                log(room.y.log),
                width,
                alpha,
            ]);
            view[14..17].copy_from_slice(&cells);
            for (at, colour) in [
                (20, hue),
                (24, cells::rgb("panel")),
                (28, cells::rgb("text")),
            ] {
                view[at..at + 3].copy_from_slice(&colour);
            }
            view
        };
        let shown: usize = (drawing.series.iter().zip(hues))
            .filter_map(|(s, hue)| hue.map(|_| s.points.len()))
            .sum();
        let (wide_dot, hides) = dots::weight(shown, room);
        let plot = [left, above, wide, high];
        let zoom = dots as f32;
        for ((s, kept), hue) in drawing.series.iter().zip(&self.kept).zip(hues) {
            let Some(hue) = hue else {
                continue;
            };
            let count = s.points.len() as u32;
            let (width, alpha) = match s.mark {
                Mark::Dots => (wide_dot * zoom, hides),
                // Where many points stand over one dot, the faint edges of
                // their lines add up to a dot more.
                _ if count as f32 > 4.0 * wide => ((1.5 * zoom - 1.0).max(0.5), 1.0),
                _ => (1.5 * zoom, 1.0),
            };
            let view = view(plot, width, alpha, [1.0; 3], *hue);
            queue.write_buffer(&kept.view, 0, bytemuck::cast_slice(&view));
            pass.set_bind_group(0, &kept.bind, &[]);
            let mut draw = |by: &wgpu::RenderPipeline, count: u32| {
                pass.set_pipeline(by);
                pass.draw(0..4, 0..count);
            };
            if s.mark == Mark::Dots {
                draw(&self.card.dots, count);
                continue;
            }
            if s.mark == Mark::Area {
                draw(&self.card.areas, count.saturating_sub(1));
            }
            draw(&self.card.lines, count.saturating_sub(1));
            if kept.has_gaps || count == 1 {
                draw(&self.card.alone, count);
            }
        }
        if let (Some(grid), Some(kept)) = (&drawing.grid, self.kept.last()) {
            let stands = grid.stands(room).map(|v| (v * dots) as f32);
            let cells = [grid.across.count as f32, grid.up.count as f32, grid.top];
            let view = view(stands, 1.0, 1.0, cells, cells::rgb("series-1"));
            queue.write_buffer(&kept.view, 0, bytemuck::cast_slice(&view));
            pass.set_pipeline(&self.card.cells);
            pass.set_bind_group(0, &kept.bind, &[]);
            pass.draw(0..4, 0..1);
        }
        drop(pass);
        queue.submit([work.finish()]);
        queue.present(picture);
        true
    }
}
