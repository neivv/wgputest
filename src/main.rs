use std::sync::Arc;

async fn create_device() -> (wgpu::Device, wgpu::Queue) {
    let instance_desc = wgpu::InstanceDescriptor::from_env_or_default();
    let instance = wgpu::Instance::new(&instance_desc);
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions::default())
        .await
        .expect("Failed to find an appropriate adapter");

    let device_desc = wgpu::DeviceDescriptor::default();

    adapter
        .request_device(&device_desc)
        .await
        .expect("Failed to create device")
}

fn init_wgpu() -> Arc<Wgpu> {
    let (device, queue) = pollster::block_on(create_device());
    let shaders = vec![
        create_shader(&device, "1.0,0.0,0.0"),
        create_shader(&device, "0.0,1.0,0.0"),
        create_shader(&device, "0.0,0.0,1.0"),
    ];
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[],
        push_constant_ranges: &[],
    });
    let pipelines = shaders.into_iter().enumerate().map(|(i, module)| {
        let desc = &wgpu::RenderPipelineDescriptor {
            label: Some(&format!("Pipeline {i}")),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: None,
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: None,
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: Default::default(),
                    write_mask: Default::default(),
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        };
        device.create_render_pipeline(desc)
    }).collect();
    Arc::new(Wgpu {
        device,
        queue,
        pipelines,
    })
}

fn create_shader(device: &wgpu::Device, fragment_color_rgb: &str) -> wgpu::ShaderModule {
    let text = format!("
var<private> vecpos: array<vec2<f32>, 3> = array<vec2<f32>, 3>(
    vec2<f32>(-1.0, 1.0),
    vec2<f32>(1.0, 1.0),
    vec2<f32>(0.0, -1.0),
);
@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {{
    return vec4<f32>(vecpos[idx], 0.0, 1.0);
}}
@fragment
fn fs_main() -> @location(0) vec4<f32> {{
    return vec4<f32>({}, 1.0);
}}
", fragment_color_rgb);
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("shader"),
        source: wgpu::ShaderSource::Wgsl(text.into()),
    })
}

struct Wgpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipelines: Vec<wgpu::RenderPipeline>,
}

fn create_target_texture(
    device: &wgpu::Device,
    (width, height): (u32, u32),
    debug_name: &str,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture_extent = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };

    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(&format!("Render Texture - {debug_name}")),
        size: texture_extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });

    let texture_view = texture.create_view(&wgpu::TextureViewDescriptor::default());

    (texture, texture_view)
}

fn read_texture_to_buffer(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    (width, height): (u32, u32),
    debug_name: &str,
) -> Vec<u8> {
    let texture_extent = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let aligned_width = (width.wrapping_sub(1) | 255) + 1;
    // Create a buffer to copy the texture to
    let buffer_size = (4 * aligned_width * height) as wgpu::BufferAddress;
    let output_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(&format!("Output Buffer - {debug_name}")),
        size: buffer_size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    // Create command encoder and copy texture to buffer
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Copy Encoder"),
    });

    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &output_buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * aligned_width),
                rows_per_image: Some(height),
            },
        },
        texture_extent,
    );

    let submission = queue.submit(Some(encoder.finish()));
    device.poll(wgpu::PollType::WaitForSubmissionIndex(submission))
        .expect("Failed to poll device");

    let thing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let thing_ = thing.clone();
    output_buffer.map_async(wgpu::MapMode::Read, .., move |result| {
        if let Err(e) = result {
            panic!("BUFFER MAP FAILED {e}");
        }
        thing_.store(true, std::sync::atomic::Ordering::Relaxed);
    });

    while thing.load(std::sync::atomic::Ordering::Relaxed) == false {
        device.poll(wgpu::PollType::Poll)
            .expect("Failed to poll device");
    }

    let data = output_buffer.get_mapped_range(..);
    let buffer = data.to_vec();
    drop(data);
    output_buffer.unmap();

    if width == aligned_width {
        buffer
    } else {
        let mut copy = Vec::with_capacity((width * height * 4) as usize);
        for row in buffer.chunks_exact((4 * aligned_width) as usize) {
            copy.extend_from_slice(&row[..(4 * width) as usize]);
        }
        copy
    }
}

fn test(
    gpu: &Wgpu,
    shader: usize,
    name: &str,
    color: (u8, u8, u8),
    i: usize,
) {
    let r = color.0 as f64;
    let g = color.1 as f64;
    let b = color.2 as f64;
    let wh = (256, 256);
    let device = &gpu.device;
    let queue = &gpu.queue;
    let (texture, view) = create_target_texture(device, wh, name);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Render Encoder"),
    });
    {
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(&format!("Render Pass - {name}")),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: r / 2.0,
                        g: g / 2.0,
                        b: b / 2.0,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
        });
        render_pass.set_pipeline(&gpu.pipelines[shader]);
        render_pass.draw(0..3, 0..1);
    }
    let submission = queue.submit(Some(encoder.finish()));
    device.poll(wgpu::PollType::WaitForSubmissionIndex(submission))
        .expect("Failed to poll device");
    let bytes = read_texture_to_buffer(device, queue, &texture, wh, name);
    let expected = (color.0 * 255, color.1 * 255, color.2 * 255);
    let val = (bytes[0], bytes[1], bytes[2]);
    if val != expected {
        panic!("Rendering for {name} failed on iteration {i}: got {val:?}, expected {expected:?}");
    }
}

fn main() {
    env_logger::Builder::from_default_env()
        .format(|buf, rec| {
            use std::io::Write;
            let f = env_logger::fmt::ConfigurableFormat::default();
            let _ = write!(buf, "{:?} ", std::thread::current().id());
            f.format(buf, rec)
        })
        .init();


    let gpu_ = init_wgpu();
    let gpu = gpu_.clone();
    let n = 50;
    let thread1 = std::thread::spawn(move || {
        for i in 0..n {
            test(&gpu, 0, "red", (1, 0, 0), i);
        }
    });
    let gpu = gpu_.clone();
    let thread2 = std::thread::spawn(move || {
        for i in 0..n {
            test(&gpu, 1, "green", (0, 1, 0), i);
        }
    });
    let gpu = gpu_.clone();
    let thread3 = std::thread::spawn(move || {
        for i in 0..n {
            test(&gpu, 2, "blue", (0, 0, 1), i);
        }
    });
    let _ = thread1.join();
    let _ = thread2.join();
    let _ = thread3.join();
}
