//! The child of the trial. It gets the host's socket as descriptor `LINUX_SURFACE_FD`, makes a
//! wgpu 30 Vulkan device on the host's GPU, and draws into each surface the host sends: a
//! background that changes every frame and a magenta rectangle that moves. It sends `Frame`
//! after its GPU work is done and waits for the host's `Ack` before the next one.

#[cfg(target_os = "linux")]
mod linux {
    use linux_surface_vk::proto::{Mode, ToChild, ToHost};
    use linux_surface_vk::{self as vk, Config, ipc};
    use std::collections::HashMap;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use wgpu::hal::api::Vulkan;

    const SHADER: &str = "
struct Params { rect: vec4<f32>, color: vec4<f32> };
@group(0) @binding(0) var<uniform> params: Params;
@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = select(params.rect.x, params.rect.z, (i & 1u) == 1u);
    let y = select(params.rect.y, params.rect.w, (i & 2u) == 2u);
    return vec4<f32>(x, y, 0.0, 1.0);
}
@fragment
fn fs() -> @location(0) vec4<f32> { return params.color; }
";

    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

    type Res<T> = Result<T, String>;

    struct Pipeline {
        pipeline: wgpu::RenderPipeline,
        buffer: wgpu::Buffer,
        group: wgpu::BindGroup,
    }

    /// Where the frames of one surface go.
    enum Kind {
        /// The texture is the imported dma-buf.
        DmaBuf,
        /// The texture is private; its pixels are copied to `readback` and written to the mapping.
        Memfd {
            readback: wgpu::Buffer,
            padded_row: u32,
            map: ipc::Mapping,
            stride: u32,
        },
    }

    struct Target {
        width: u32,
        height: u32,
        texture: wgpu::Texture,
        view: wgpu::TextureView,
        kind: Kind,
    }

    struct Gpu {
        adapter_name: String,
        backend: String,
        device: wgpu::Device,
        queue: wgpu::Queue,
        pipeline: Pipeline,
        dmabuf_ok: bool,
    }

    fn hsv(h: f32, s: f32, v: f32) -> [f64; 3] {
        let c = v * s;
        let hp = (h % 360.0) / 60.0;
        let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
        let (r, g, b) = match hp as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let m = v - c;
        [f64::from(r + m), f64::from(g + m), f64::from(b + m)]
    }

    fn pick_adapter(
        instance: &wgpu::Instance,
        wanted: Option<[u8; 16]>,
    ) -> Res<(wgpu::Adapter, bool)> {
        let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN));
        if adapters.is_empty() {
            return Err("no Vulkan adapter".into());
        }
        if let Some(uuid) = wanted {
            for adapter in &adapters {
                let found = unsafe { adapter.as_hal::<Vulkan>() }.map(|hal| {
                    vk::device_uuid(hal.shared_instance().raw_instance(), hal.raw_physical_device())
                });
                if found == Some(uuid) {
                    return Ok((adapter.clone(), true));
                }
            }
            eprintln!(
                "child: no adapter has the host's device UUID {}, using the first",
                vk::uuid_hex(&uuid)
            );
        }
        let first = adapters.into_iter().next().ok_or("no adapter")?;
        Ok((first, false))
    }

    fn open_device(adapter: &wgpu::Adapter, with_dmabuf: bool) -> Res<(wgpu::Device, wgpu::Queue)> {
        let descriptor = wgpu::DeviceDescriptor {
            label: Some("child"),
            ..Default::default()
        };
        if !with_dmabuf {
            return pollster::block_on(adapter.request_device(&descriptor))
                .map_err(|e| format!("request_device: {e}"));
        }
        let open = {
            let hal = unsafe { adapter.as_hal::<Vulkan>() }.ok_or("not a Vulkan adapter")?;
            let extensions =
                vk::wanted_device_extensions(hal.shared_instance().raw_instance(), hal.raw_physical_device());
            let callback = move |args: wgpu::hal::vulkan::CreateDeviceCallbackArgs<'_, '_, '_>| {
                for name in extensions {
                    if !args.extensions.contains(&name) {
                        args.extensions.push(name);
                    }
                }
            };
            unsafe {
                hal.open_with_callback(
                    wgpu::Features::empty(),
                    &wgpu::Limits::default(),
                    &wgpu::MemoryHints::default(),
                    Some(Box::new(callback)),
                )
            }
            .map_err(|e| format!("open_with_callback: {e:?}"))?
        };
        unsafe { adapter.create_device_from_hal::<Vulkan>(open, &descriptor) }
            .map_err(|e| format!("create_device_from_hal: {e}"))
    }

    fn make_pipeline(device: &wgpu::Device) -> Pipeline {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rect"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("params"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rect"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(FORMAT.into())],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Pipeline {
            pipeline,
            buffer,
            group,
        }
    }

    fn start_gpu(hello_mode: Mode, uuid_hex: &str) -> Res<(Gpu, bool, String, Result<(), String>)> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let (adapter, matched) = pick_adapter(&instance, vk::uuid_from_hex(uuid_hex))?;
        let (probe, uuid) = {
            let hal = unsafe { adapter.as_hal::<Vulkan>() }.ok_or("not a Vulkan adapter")?;
            let raw_instance = hal.shared_instance().raw_instance();
            let phys = hal.raw_physical_device();
            let probe = vk::probe(raw_instance, phys);
            eprintln!("child: adapter {}", vk::describe(raw_instance, phys));
            (probe, vk::uuid_hex(&vk::device_uuid(raw_instance, phys)))
        };
        let dmabuf_ok = hello_mode == Mode::Dmabuf && probe.is_ok();
        let (device, queue) = open_device(&adapter, dmabuf_ok)?;
        let info = adapter.get_info();
        let pipeline = make_pipeline(&device);
        let gpu = Gpu {
            adapter_name: info.name,
            backend: format!("{:?}", info.backend),
            device,
            queue,
            pipeline,
            dmabuf_ok,
        };
        Ok((gpu, matched, uuid, probe.map(|_| ())))
    }

    fn import_dmabuf(
        gpu: &Gpu,
        fd: OwnedFd,
        width: u32,
        height: u32,
        stride: u32,
        config: Config,
    ) -> Res<Target> {
        if std::env::var_os("SURFACE_SIM_CHILD_IMPORT_FAIL").is_some() {
            return Err("simulated import failure (SURFACE_SIM_CHILD_IMPORT_FAIL)".into());
        }
        if !gpu.dmabuf_ok {
            return Err("this device was not created with the dma-buf extensions".into());
        }
        let hal_texture = {
            let hal = unsafe { gpu.device.as_hal::<Vulkan>() }.ok_or("not a Vulkan device")?;
            let image = unsafe {
                vk::import(
                    hal.shared_instance().raw_instance(),
                    hal.raw_device(),
                    hal.raw_physical_device(),
                    config,
                    width,
                    height,
                    stride,
                    fd,
                )
            }?;
            let hal_desc = wgpu::hal::TextureDescriptor {
                label: Some("shared"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUses::COLOR_TARGET,
                memory_flags: wgpu::hal::MemoryFlags::empty(),
                view_formats: vec![],
            };
            let destroy_device = hal.raw_device().clone();
            unsafe {
                hal.texture_from_raw(
                    image.image,
                    &hal_desc,
                    Some(Box::new(move || vk::destroy(&destroy_device, image))),
                    wgpu::hal::vulkan::TextureMemory::External,
                )
            }
        };
        let texture = unsafe {
            gpu.device.create_texture_from_hal::<Vulkan>(
                hal_texture,
                &wgpu::TextureDescriptor {
                    label: Some("shared"),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                },
                wgpu::TextureUses::UNINITIALIZED,
            )
        };
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Ok(Target {
            width,
            height,
            texture,
            view,
            kind: Kind::DmaBuf,
        })
    }

    fn open_memfd(gpu: &Gpu, fd: OwnedFd, width: u32, height: u32, stride: u32) -> Res<Target> {
        let len = stride as usize * height as usize;
        let map = ipc::Mapping::new(fd.as_raw_fd(), len, true).map_err(|e| format!("mmap: {e}"))?;
        // The mapping stays valid after the descriptor is closed, so the child keeps no fd.
        drop(fd);
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("private"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let padded_row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let readback = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(padded_row) * u64::from(height),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(Target {
            width,
            height,
            texture,
            view,
            kind: Kind::Memfd {
                readback,
                padded_row,
                map,
                stride,
            },
        })
    }

    /// Draws frame `seq` and returns when the GPU work, and for a memfd the write, is done.
    fn draw(gpu: &Gpu, target: &mut Target, seq: u64) -> Res<()> {
        let hue = (seq * 7 % 360) as f32;
        let [r, g, b] = hsv(hue, 0.6, 0.5);
        // The rectangle is 40% wide and 30% tall and moves right by 1/60 of the width a frame.
        let x0 = -0.9 + (seq % 60) as f32 / 60.0 * 1.4;
        let params: [f32; 8] = [x0, -0.2, x0 + 0.4, 0.4, 1.0, 0.0, 1.0, 1.0];
        gpu.queue
            .write_buffer(&gpu.pipeline.buffer, 0, as_bytes(&params));
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&gpu.pipeline.pipeline);
            pass.set_bind_group(0, &gpu.pipeline.group, &[]);
            pass.draw(0..4, 0..1);
        }
        if let Kind::Memfd {
            readback,
            padded_row,
            ..
        } = &target.kind
        {
            encoder.copy_texture_to_buffer(
                target.texture.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(*padded_row),
                        rows_per_image: Some(target.height),
                    },
                },
                wgpu::Extent3d {
                    width: target.width,
                    height: target.height,
                    depth_or_array_layers: 1,
                },
            );
        }
        gpu.queue.submit(Some(encoder.finish()));
        if let Kind::Memfd {
            readback,
            padded_row,
            map,
            stride,
        } = &mut target.kind
        {
            let (tx, rx) = std::sync::mpsc::channel();
            readback.slice(..).map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
            gpu.device
                .poll(wgpu::PollType::wait_indefinitely())
                .map_err(|e| format!("poll: {e}"))?;
            rx.recv()
                .map_err(|e| format!("map_async: {e}"))?
                .map_err(|e| format!("map_async: {e}"))?;
            {
                let data = readback
                    .slice(..)
                    .get_mapped_range()
                    .map_err(|e| format!("get_mapped_range: {e}"))?;
                let out = map.as_mut_slice();
                let row_bytes = (target.width * 4) as usize;
                for y in 0..target.height as usize {
                    let src = y * *padded_row as usize;
                    let dst = y * *stride as usize;
                    out[dst..dst + row_bytes].copy_from_slice(&data[src..src + row_bytes]);
                }
            }
            readback.unmap();
        } else {
            gpu.device
                .poll(wgpu::PollType::wait_indefinitely())
                .map_err(|e| format!("poll: {e}"))?;
        }
        Ok(())
    }

    fn as_bytes(values: &[f32; 8]) -> &[u8] {
        unsafe { std::slice::from_raw_parts(values.as_ptr() as *const u8, size_of::<[f32; 8]>()) }
    }

    pub fn run() -> Res<()> {
        let fd: RawFd = std::env::var("LINUX_SURFACE_FD")
            .map_err(|_| "LINUX_SURFACE_FD is not set".to_string())?
            .parse()
            .map_err(|e| format!("LINUX_SURFACE_FD: {e}"))?;
        // Own it, so it closes when the child exits.
        let sock = unsafe { OwnedFd::from_raw_fd(fd) };
        let sock = sock.as_raw_fd();
        let (hello, _) = ipc::recv::<ToChild>(sock)
            .map_err(|e| format!("recv hello: {e}"))?
            .ok_or("the host closed the socket")?;
        let ToChild::Hello { mode, adapter_uuid } = hello else {
            return Err("the first message is not hello".into());
        };
        let (gpu, matched, uuid, dmabuf) = start_gpu(mode, &adapter_uuid)?;
        eprintln!(
            "child: device on {} ({}), uuid matched: {matched}, dma-buf: {dmabuf:?}",
            gpu.adapter_name, gpu.backend
        );
        ipc::send_to_host(
            sock,
            &ToHost::Ready {
                adapter: gpu.adapter_name.clone(),
                backend: gpu.backend.clone(),
                adapter_uuid: uuid,
                uuid_matched: matched,
                dmabuf,
            },
            &[],
        )
        .map_err(|e| format!("send ready: {e}"))?;

        let mut current: Option<(u64, Target)> = None;
        let mut retired: HashMap<u64, Target> = HashMap::new();
        let mut seq = 0u64;
        let mut waiting_ack = false;
        let mut want_render = false;
        loop {
            if want_render && !waiting_ack {
                if let Some((id, target)) = current.as_mut() {
                    draw(&gpu, target, seq)?;
                    ipc::send_to_host(
                        sock,
                        &ToHost::Frame {
                            id: *id,
                            seq,
                            t_ns: ipc::now_ns(),
                        },
                        &[],
                    )
                    .map_err(|e| format!("send frame: {e}"))?;
                    waiting_ack = true;
                    want_render = false;
                }
            }
            let Some((message, mut fds)) =
                ipc::recv::<ToChild>(sock).map_err(|e| format!("recv: {e}"))?
            else {
                eprintln!("child: the host closed the socket");
                return Ok(());
            };
            match message {
                ToChild::Hello { .. } => {}
                ToChild::Surface {
                    id,
                    width,
                    height,
                    mode,
                    tiling,
                    stride,
                } => {
                    if fds.is_empty() {
                        return Err("a surface message came without a descriptor".into());
                    }
                    let fd = fds.remove(0);
                    let made = match mode {
                        Mode::Dmabuf => match Config::from_name(&tiling) {
                            Some(config) => import_dmabuf(&gpu, fd, width, height, stride, config),
                            None => Err(format!("unknown config {tiling:?}")),
                        },
                        Mode::Memfd => open_memfd(&gpu, fd, width, height, stride),
                    };
                    match made {
                        Ok(target) => {
                            eprintln!("child: surface {id} {width}x{height} {}", mode.name());
                            if let Some((old_id, old)) = current.replace((id, target)) {
                                retired.insert(old_id, old);
                            }
                            want_render = true;
                        }
                        Err(reason) => {
                            eprintln!("child: surface {id} failed: {reason}");
                            ipc::send_to_host(
                                sock,
                                &ToHost::ImportFailed { id, reason },
                                &[],
                            )
                            .map_err(|e| format!("send import_failed: {e}"))?;
                        }
                    }
                }
                ToChild::Release { id } => {
                    retired.remove(&id);
                    if current.as_ref().is_some_and(|(cur, _)| *cur == id) {
                        current = None;
                    }
                    // Free what wgpu holds for the dropped texture before the host closes its end.
                    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
                    ipc::send_to_host(sock, &ToHost::Released { id }, &[])
                        .map_err(|e| format!("send released: {e}"))?;
                }
                ToChild::Ack { seq: acked } => {
                    if acked == seq {
                        seq += 1;
                        waiting_ack = false;
                        want_render = true;
                    }
                }
                ToChild::Quit => {
                    drop(current);
                    drop(retired);
                    let _ = ipc::send_to_host(sock, &ToHost::Bye, &[]);
                    return Ok(());
                }
            }
        }
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    {
        if let Err(error) = linux::run() {
            eprintln!("child: {error}");
            std::process::exit(1);
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("surface-child runs on Linux only");
        std::process::exit(2);
    }
}
