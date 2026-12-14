//! Page WebGPU objects, owned by the document's bridge.
//!
//! Native commands execute in page call order. GPU resources remain on the
//! Rust side, and canvas readback uses Blitz's raster image path.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::Duration;

use blitz_dom::net::JxlDecodeBudget;
use blitz_dom::node::RasterImageData;
use serde_json::{Map, Value, json};

mod binary;
mod buffer;
mod buffer_capture;
mod buffer_inspection;
mod canvas;
mod canvas2d;
mod encoder;
mod external;
mod host;
mod inspector;
#[path = "webgpu/webgpu_host_bridge.rs"]
pub mod native_host;
mod pipeline;
mod readback;
mod resources;
mod texture;

use resources::{Command, GpuError, Resources};

/// Construct a page through the registered native page runtime.
pub fn script_document(
    html: &str,
    config: blitz_dom::DocumentConfig,
    host_config: crate::script_host::HostInstallContext,
) -> Result<crate::page_document::PageDocument, String> {
    canvas2d::from_html(html, config, host_config)
}

pub(crate) fn inspect_gpu(
    document: &mut crate::page_document::PageDocument,
) -> Result<blitz_control_protocol::WebGpuReport, blitz_control_protocol::DebugError> {
    inspector::inspect_document(document)
}

pub(crate) fn gpu_allocation_totals(document: &crate::page_document::PageDocument) -> Vec<Value> {
    native_host::native_bridge(&*document.host())
        .map(|bridge| bridge.backend_allocation_totals())
        .unwrap_or_default()
}

pub(crate) fn capture_gpu(
    document: &mut crate::page_document::PageDocument,
    target: &str,
) -> Result<blitz_control_protocol::CapturedImage, blitz_control_protocol::DebugError> {
    inspector::capture_document(document, target)
}

pub(crate) fn capture_gpu_buffer(
    document: &mut crate::page_document::PageDocument,
    target: &str,
    offset: u64,
    length: Option<u64>,
) -> Result<blitz_control_protocol::WebGpuBufferSnapshot, blitz_control_protocol::DebugError> {
    inspector::buffer_document(document, target, offset, length)
}

const DEADLINE: Duration = Duration::from_secs(10);
pub(crate) fn capture_gpu_buffer_reply(
    document: &mut crate::page_document::PageDocument,
    target: &str,
    offset: u64,
    length: Option<u64>,
    reply: Arc<blitz_control_protocol::latest::Once<blitz_control_protocol::DebugResponse>>,
) {
    inspector::buffer_document_reply(document, target, offset, length, reply);
}

const OBJECT_LIMIT: usize = 64;
const REQUEST_LIMIT: usize = 4096;

// Export only WebGPU limits, excluding wgpu's native extensions.
const LIMIT_NAMES: &[&str] = &[
    "maxTextureDimension1D",
    "maxTextureDimension2D",
    "maxTextureDimension3D",
    "maxTextureArrayLayers",
    "maxBindGroups",
    "maxBindingsPerBindGroup",
    "maxDynamicUniformBuffersPerPipelineLayout",
    "maxDynamicStorageBuffersPerPipelineLayout",
    "maxSampledTexturesPerShaderStage",
    "maxSamplersPerShaderStage",
    "maxStorageBuffersPerShaderStage",
    "maxStorageTexturesPerShaderStage",
    "maxUniformBuffersPerShaderStage",
    "maxUniformBufferBindingSize",
    "maxStorageBufferBindingSize",
    "minUniformBufferOffsetAlignment",
    "minStorageBufferOffsetAlignment",
    "maxVertexBuffers",
    "maxBufferSize",
    "maxVertexAttributes",
    "maxVertexBufferArrayStride",
    "maxInterStageShaderVariables",
    "maxColorAttachments",
    "maxColorAttachmentBytesPerSample",
    "maxComputeWorkgroupStorageSize",
    "maxComputeInvocationsPerWorkgroup",
    "maxComputeWorkgroupSizeX",
    "maxComputeWorkgroupSizeY",
    "maxComputeWorkgroupsPerDimension",
];

// A deliberately explicit mapping: native-only wgpu flags are never exposed
// as WebGPU feature names or accepted in a device descriptor.
const FEATURE_NAMES: &[(&str, wgpu::Features)] = &[
    ("depth-clip-control", wgpu::Features::DEPTH_CLIP_CONTROL),
    (
        "depth32float-stencil8",
        wgpu::Features::DEPTH32FLOAT_STENCIL8,
    ),
    (
        "texture-compression-bc",
        wgpu::Features::TEXTURE_COMPRESSION_BC,
    ),
    (
        "texture-compression-etc2",
        wgpu::Features::TEXTURE_COMPRESSION_ETC2,
    ),
    (
        "texture-compression-astc",
        wgpu::Features::TEXTURE_COMPRESSION_ASTC,
    ),
    // Do not advertise timestamps until timestampWrites can be replayed.
    (
        "indirect-first-instance",
        wgpu::Features::INDIRECT_FIRST_INSTANCE,
    ),
    ("shader-f16", wgpu::Features::SHADER_F16),
    (
        "rg11b10ufloat-renderable",
        wgpu::Features::RG11B10UFLOAT_RENDERABLE,
    ),
    ("bgra8unorm-storage", wgpu::Features::BGRA8UNORM_STORAGE),
    ("float32-filterable", wgpu::Features::FLOAT32_FILTERABLE),
];

#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AdapterOptions {
    power_preference: Option<String>,
    #[serde(default)]
    force_fallback_adapter: bool,
}

#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeviceOptions {
    #[serde(default)]
    label: String,
    #[serde(default)]
    required_features: Vec<String>,
    #[serde(default)]
    required_limits: Map<String, Value>,
}

#[derive(serde::Deserialize)]
#[serde(tag = "webgpu", deny_unknown_fields)]
enum Request {
    #[serde(rename = "requestAdapter")]
    Adapter { id: u64, options: AdapterOptions },
    #[serde(rename = "requestDevice")]
    Device {
        id: u64,
        adapter: u64,
        options: DeviceOptions,
    },
    #[serde(rename = "command")]
    Command {
        id: u64,
        device: u64,
        command: Command,
        #[serde(default)]
        fire: bool,
        #[serde(skip)]
        bytes: binary::Lease,
        #[serde(skip)]
        resource_identity: Option<ResourceIdentity>,
        #[serde(skip)]
        external_snapshot: Option<Arc<RasterImageData>>,
    },
    #[serde(skip)]
    ReleaseResource {
        device: u64,
        handle: u64,
        identity: ResourceIdentity,
    },
    // Only the native canvas callback can construct this request. Pixels
    // return directly as a typed array rather than as JSON through IPC.
    #[serde(skip)]
    Readback {
        id: u64,
        source: external::Source,
        completion: Arc<readback::Completion>,
    },
    // Diagnostics capture. Not a page command: the worker copies pixels into
    // `slot` and the document thread reads that slot.
    #[serde(skip)]
    Capture {
        id: u64,
        target: String,
        slot: Arc<readback::CaptureSlot>,
    },
    #[serde(skip)]
    BufferCapture {
        id: u64,
        key: buffer_capture::Key,
        slot: Arc<buffer_capture::Slot>,
    },
}

impl Request {
    fn id(&self) -> Option<u64> {
        match self {
            Self::Adapter { id, .. }
            | Self::Device { id, .. }
            | Self::Command { id, .. }
            | Self::Readback { id, .. }
            | Self::Capture { id, .. }
            | Self::BufferCapture { id, .. } => Some(*id),
            Self::ReleaseResource { .. } => None,
        }
    }

    fn reject_readback(&self, message: &str) {
        match self {
            Self::Readback { completion, .. } => {
                completion.finish(Err(GpuError::internal(message)));
            }
            Self::Capture { slot, .. } => {
                slot.finish(Err(blitz_control_protocol::DebugError {
                    code: "internal".to_owned(),
                    message: message.to_owned(),
                }));
            }
            Self::BufferCapture { slot, .. } => {
                slot.finish(Err(blitz_control_protocol::DebugError {
                    code: "internal".to_owned(),
                    message: message.to_owned(),
                }));
            }
            _ => {}
        }
    }

    fn delivers_reply(&self) -> bool {
        !matches!(self, Self::Capture { .. } | Self::BufferCapture { .. })
    }

    fn fire_device(&self) -> Option<u64> {
        match self {
            Self::Command {
                device, fire: true, ..
            } => Some(*device),
            _ => None,
        }
    }

    fn error_device(&self) -> Option<u64> {
        match self {
            Self::Command {
                device, command, ..
            } if !matches!(
                command.op.as_str(),
                "popErrorScope"
                    | "pushErrorScope"
                    | "destroy"
                    | "getCompilationInfo"
                    | "createRenderPipelineAsync"
                    | "createComputePipelineAsync"
            ) =>
            {
                Some(*device)
            }
            _ => None,
        }
    }
}

struct ErrorScope {
    filter: String,
    error: Option<Value>,
}

struct DeviceConnection {
    id: u64,
    owner: Weak<Mutex<State>>,
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    lost: Arc<AtomicBool>,
    loss_reason: Arc<Mutex<Option<String>>>,
    scopes: Mutex<Vec<ErrorScope>>,
    resources: Mutex<Resources>,
    canvas_readback: Mutex<Option<canvas::Readback>>,
    inspection: Mutex<inspector::DeviceState>,
}

impl DeviceConnection {
    fn resources(&self) -> MutexGuard<'_, Resources> {
        lock(&self.resources)
    }

    fn report(&self, error: &GpuError) {
        let value = error.value();
        {
            let mut scopes = lock(&self.scopes);
            if let Some(scope) = scopes
                .iter_mut()
                .rev()
                .find(|scope| scope.filter == error.kind)
            {
                if scope.error.is_none() {
                    scope.error = Some(value);
                }
                return;
            }
        }
        post_event(
            &self.owner,
            self.id,
            json!({"type": "error", "error": value}),
        );
    }

    async fn execute(
        &self,
        command: Command,
        external_snapshot: Option<Arc<RasterImageData>>,
    ) -> Result<Value, GpuError> {
        self.begin_inspection_call(&command);
        if let Some(result) = self.inspection_command(&command) {
            self.end_inspection_call();
            return result;
        }
        let presenting = command.op == "present";
        let result = self.execute_inner(command, external_snapshot).await;
        if presenting && result.is_ok() {
            self.inspection_flush(true);
        }
        self.end_inspection_call();
        result
    }

    async fn execute_inner(
        &self,
        command: Command,
        external_snapshot: Option<Arc<RasterImageData>>,
    ) -> Result<Value, GpuError> {
        match command.op.as_str() {
            "destroy" => {
                self.inspection_flush(false);
                self.clear_canvas_readback();
                // Removing resources also releases mapped allocations and views.
                let resources = std::mem::take(&mut *self.resources());
                drop(resources);
                self.device.destroy();
                self.mark_lost("destroyed", "GPUDevice.destroy() was called".to_owned());
                Ok(Value::Null)
            }
            "pushErrorScope" => {
                let filter = command
                    .args
                    .as_str()
                    .ok_or_else(|| GpuError::validation("invalid GPUErrorFilter"))?;
                if !matches!(filter, "validation" | "out-of-memory" | "internal") {
                    return Err(GpuError::validation("invalid GPUErrorFilter"));
                }
                let mut scopes = lock(&self.scopes);
                if scopes.len() >= 256 {
                    return Err(GpuError::validation(
                        "WebGPU error scope limit reached in chuzz",
                    ));
                }
                scopes.push(ErrorScope {
                    filter: filter.to_owned(),
                    error: None,
                });
                Ok(Value::Null)
            }
            "popErrorScope" => lock(&self.scopes)
                .pop()
                .map(|scope| scope.error.unwrap_or(Value::Null))
                .ok_or_else(|| GpuError::validation("GPUDevice has no error scope")),
            _ => {
                if self.lost.load(Ordering::Acquire) {
                    return Err(GpuError::validation("GPUDevice is lost or destroyed"));
                }
                if command.op == "copyExternalImageToTexture" {
                    return self
                        .copy_external_image(command.args, external_snapshot)
                        .await;
                }
                self.execute_resource(command).await
            }
        }
    }
}

impl Drop for DeviceConnection {
    fn drop(&mut self) {
        self.clear_canvas_readback();
        self.device.destroy();
    }
}

#[derive(Default)]
struct State {
    adapters: HashMap<u64, Arc<wgpu::Adapter>>,
    devices: HashMap<u64, Arc<DeviceConnection>>,
    incoming: VecDeque<Request>,
    images: external::Images,
    jxl_decode_budget: JxlDecodeBudget,
    media_frames: Arc<crate::video::Frames>,
    bytes: Arc<binary::Table>,
    requests: VecDeque<Request>,
    running: bool,
    polling: bool,
    in_flight: HashMap<u64, host::Flight>,
    ready: Vec<(u64, Value)>,
    events: Vec<(u64, Value)>,
    frames: HashMap<u64, canvas::Frame>,
    buffer_captures: HashMap<buffer_capture::Key, Arc<buffer_capture::Slot>>,
    inspection: Arc<inspector::Session>,
    wake: crate::net_bridge::PageWake,
}

impl State {
    fn request_limit_reached(&self) -> bool {
        self.incoming.len() + self.in_flight.len() >= REQUEST_LIMIT
            && self
                .incoming
                .iter()
                .filter(|request| request.id().is_some())
                .count()
                + self.in_flight.len()
                >= REQUEST_LIMIT
    }
}

#[derive(Clone, Default)]
pub(crate) struct Bridge(Arc<Mutex<State>>);

// The worker publishes the exact registry allocation after successful creation.
#[derive(Clone)]
enum ResourceIdentity {
    Sampler(Arc<OnceLock<Weak<wgpu::Sampler>>>),
    BindGroup(Arc<OnceLock<Weak<wgpu::BindGroup>>>),
    ShaderModule(Arc<OnceLock<Weak<pipeline::Shader>>>),
    BindGroupLayout(Arc<OnceLock<Weak<wgpu::BindGroupLayout>>>),
    PipelineLayout(Arc<OnceLock<Weak<wgpu::PipelineLayout>>>),
    RenderPipeline(Arc<OnceLock<Weak<wgpu::RenderPipeline>>>),
    ComputePipeline(Arc<OnceLock<Weak<wgpu::ComputePipeline>>>),
}

struct ResourceGuard {
    owner: Weak<Mutex<State>>,
    device: u64,
    handle: u64,
    identity: ResourceIdentity,
}

impl Drop for ResourceGuard {
    fn drop(&mut self) {
        if let Some(owner) = self.owner.upgrade() {
            if crate::profile::enabled()
                && matches!(
                    &self.identity,
                    ResourceIdentity::RenderPipeline(_) | ResourceIdentity::ComputePipeline(_)
                )
            {
                crate::profile::span(
                    crate::profile::Kind::Gpu,
                    "WebGPU pipeline guard drop",
                    crate::profile::now(),
                    self.device,
                    self.handle,
                );
            }
            // Keep releases behind commands already admitted on the document thread.
            let wake = {
                let mut state = lock(&owner);
                state.incoming.push_back(Request::ReleaseResource {
                    device: self.device,
                    handle: self.handle,
                    identity: self.identity.clone(),
                });
                state.wake.clone()
            };
            wake.wake();
        }
    }
}

fn release_resource<T>(
    connection: &DeviceConnection,
    handle: u64,
    identity: &OnceLock<Weak<T>>,
    registry: impl FnOnce(&mut Resources) -> &mut HashMap<u64, Arc<T>>,
) {
    let Some(identity) = identity.get() else {
        return;
    };
    let mut resources = connection.resources();
    let registry = registry(&mut resources);
    if registry
        .get(&handle)
        .is_some_and(|resource| std::ptr::eq(Arc::as_ptr(resource), identity.as_ptr()))
    {
        let resource = registry.remove(&handle);
        lock(&connection.inspection).forget_resource(handle);
        drop(resources);
        drop(resource);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

fn post_event(owner: &Weak<Mutex<State>>, device: u64, value: Value) {
    if let Some(state) = owner.upgrade() {
        let wake = {
            let mut state = lock(&state);
            state.events.push((device, value));
            state.wake.clone()
        };
        wake.wake();
    }
}

fn post_loss(
    owner: &Weak<Mutex<State>>,
    device: u64,
    lost: &AtomicBool,
    loss_reason: &Mutex<Option<String>>,
    reason: &str,
    message: String,
) {
    let mut saved_reason = lock(loss_reason);
    if lost.swap(true, Ordering::AcqRel) {
        return;
    }
    *saved_reason = Some(format!("{reason}: {message}"));
    drop(saved_reason);
    post_event(
        owner,
        device,
        json!({"type": "lost", "reason": reason, "message": message}),
    );
}

impl DeviceConnection {
    fn mark_lost(&self, reason: &str, message: String) {
        post_loss(
            &self.owner,
            self.id,
            &self.lost,
            &self.loss_reason,
            reason,
            message,
        );
        self.clear_canvas_readback();
    }
}

impl Bridge {
    pub(crate) fn new(
        wake: crate::net_bridge::PageWake,
        jxl_decode_budget: JxlDecodeBudget,
    ) -> Self {
        Self(Arc::new(Mutex::new(State {
            wake,
            jxl_decode_budget,
            ..Default::default()
        })))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.0)
    }

    fn handle(
        &self,
        mut message: Value,
        snapshot: Option<Arc<RasterImageData>>,
    ) -> Result<Option<ResourceGuard>, serde_json::Error> {
        // The internally tagged Request decoder buffers its fields. Move the
        // owned argument tree out first so large command batches bypass that copy.
        let command_args = message.pointer_mut("/command/args").map(Value::take);
        let mut request = serde_json::from_value::<Request>(message)?;
        let id = request.id().expect("page request has an ID");
        if let Request::Command {
            command,
            bytes,
            external_snapshot,
            ..
        } = &mut request
        {
            *external_snapshot = snapshot;
            if let Some(args) = command_args {
                command.args = args;
            }
            match self.byte_table().claim(command) {
                Ok(lease) => *bytes = lease,
                Err(error) => {
                    self.record_request_error(&request, &error);
                    self.state().ready.push((
                        id,
                        json!({
                            "ok": false,
                            "error": error.message,
                            "kind": error.kind,
                            "reported": false,
                            "fireDevice": request.fire_device()
                        }),
                    ));
                    let wake = self.state().wake.clone();
                    wake.wake();
                    return Ok(None);
                }
            }
        }
        // DOM snapshots belong to the document thread. Prepare the whole
        // incoming batch there before passing it to the ordered host worker.
        let mut state = self.state();
        let guard = if state.request_limit_reached() {
            state.ready.push((
                id,
                json!({
                    "ok": false,
                    "error": "WebGPU request limit reached in chuzz",
                    "kind": "internal",
                    "reported": false,
                    "fireDevice": request.fire_device()
                }),
            ));
            drop(state);
            self.record_request_error(
                &request,
                &GpuError::internal("WebGPU request limit reached in chuzz"),
            );
            state = self.state();
            None
        } else {
            let guard = match &mut request {
                Request::Command {
                    device,
                    command,
                    fire,
                    resource_identity,
                    ..
                } if *device != 0 => {
                    let identity = match (*fire, command.op.as_str()) {
                        (true, "createSampler") => Some(ResourceIdentity::Sampler(Arc::default())),
                        (true, "createBindGroup") => {
                            Some(ResourceIdentity::BindGroup(Arc::default()))
                        }
                        (true, "createShaderModule") => {
                            Some(ResourceIdentity::ShaderModule(Arc::default()))
                        }
                        (true, "createBindGroupLayout" | "getBindGroupLayout") => {
                            Some(ResourceIdentity::BindGroupLayout(Arc::default()))
                        }
                        (true, "createPipelineLayout") => {
                            Some(ResourceIdentity::PipelineLayout(Arc::default()))
                        }
                        (true, "createRenderPipeline") | (false, "createRenderPipelineAsync") => {
                            Some(ResourceIdentity::RenderPipeline(Arc::default()))
                        }
                        (true, "createComputePipeline") | (false, "createComputePipelineAsync") => {
                            Some(ResourceIdentity::ComputePipeline(Arc::default()))
                        }
                        _ => None,
                    };
                    *resource_identity = identity.clone();
                    identity.map(|identity| ResourceGuard {
                        owner: Arc::downgrade(&self.0),
                        device: *device,
                        handle: command.handle,
                        identity,
                    })
                }
                _ => None,
            };
            state.incoming.push_back(request);
            guard
        };
        let wake = state.wake.clone();
        drop(state);
        wake.wake();
        Ok(guard)
    }

    async fn execute(&self, request: Request) -> Result<Value, GpuError> {
        match request {
            Request::Adapter { id, options } => self
                .request_adapter(id, options)
                .await
                .map_err(GpuError::validation),
            Request::Device {
                id,
                adapter,
                options,
            } => self
                .request_device(id, adapter, options)
                .await
                .map_err(GpuError::validation),
            Request::Readback {
                source, completion, ..
            } => {
                completion.finish(self.resolve_source(source, "readback").await);
                Ok(Value::Null)
            }
            Request::Capture { target, slot, .. } => {
                self.capture_on_worker(&target, slot).await;
                Ok(Value::Null)
            }
            Request::BufferCapture { key, slot, .. } => {
                slot.finish(self.read_buffer_capture(&key));
                Ok(Value::Null)
            }
            Request::ReleaseResource {
                device,
                handle,
                identity,
            } => {
                let connection = self.state().devices.get(&device).cloned();
                if let Some(connection) = connection {
                    match identity {
                        ResourceIdentity::Sampler(identity) => {
                            release_resource(&connection, handle, &identity, |r| &mut r.samplers);
                        }
                        ResourceIdentity::BindGroup(identity) => {
                            release_resource(&connection, handle, &identity, |r| {
                                &mut r.pipelines.groups
                            });
                        }
                        ResourceIdentity::ShaderModule(identity) => {
                            release_resource(&connection, handle, &identity, |r| {
                                &mut r.pipelines.shaders
                            });
                        }
                        ResourceIdentity::BindGroupLayout(identity) => {
                            release_resource(&connection, handle, &identity, |r| {
                                &mut r.pipelines.layouts
                            });
                        }
                        ResourceIdentity::PipelineLayout(identity) => {
                            release_resource(&connection, handle, &identity, |r| {
                                &mut r.pipelines.pipeline_layouts
                            });
                        }
                        ResourceIdentity::RenderPipeline(identity) => {
                            release_resource(&connection, handle, &identity, |r| {
                                &mut r.pipelines.render
                            });
                        }
                        ResourceIdentity::ComputePipeline(identity) => {
                            release_resource(&connection, handle, &identity, |r| {
                                &mut r.pipelines.compute
                            });
                        }
                    }
                }
                Ok(Value::Null)
            }
            Request::Command {
                id,
                device,
                command,
                bytes,
                resource_identity,
                external_snapshot,
                ..
            } => {
                let _bytes = bytes;
                // Image operations use the same ordered, bounded worker as
                // GPU commands, without requiring a GPUDevice.
                if device == 0 {
                    return self.execute_image(id, command).await;
                }
                let device = self
                    .state()
                    .devices
                    .get(&device)
                    .cloned()
                    .ok_or_else(|| GpuError::validation("invalid GPUDevice"))?;
                let call = device.inspection_call(&command);
                if let Some(flight) = self.state().in_flight.get_mut(&id) {
                    flight.inspection = Some(call);
                }
                let handle = command.handle;
                let result = device.execute(command, external_snapshot).await;
                if result.is_ok()
                    && let Some(identity) = resource_identity
                {
                    let resources = device.resources();
                    match identity {
                        ResourceIdentity::Sampler(identity) => {
                            if let Some(sampler) = resources.samplers.get(&handle) {
                                let _ = identity.set(Arc::downgrade(sampler));
                            }
                        }
                        ResourceIdentity::BindGroup(identity) => {
                            if let Some(group) = resources.pipelines.groups.get(&handle) {
                                let _ = identity.set(Arc::downgrade(group));
                            }
                        }
                        ResourceIdentity::ShaderModule(identity) => {
                            if let Some(shader) = resources.pipelines.shaders.get(&handle) {
                                let _ = identity.set(Arc::downgrade(shader));
                            }
                        }
                        ResourceIdentity::BindGroupLayout(identity) => {
                            if let Some(layout) = resources.pipelines.layouts.get(&handle) {
                                let _ = identity.set(Arc::downgrade(layout));
                            }
                        }
                        ResourceIdentity::PipelineLayout(identity) => {
                            if let Some(layout) = resources.pipelines.pipeline_layouts.get(&handle)
                            {
                                let _ = identity.set(Arc::downgrade(layout));
                            }
                        }
                        ResourceIdentity::RenderPipeline(identity) => {
                            if let Some(pipeline) = resources.pipelines.render.get(&handle) {
                                let _ = identity.set(Arc::downgrade(pipeline));
                            }
                        }
                        ResourceIdentity::ComputePipeline(identity) => {
                            if let Some(pipeline) = resources.pipelines.compute.get(&handle) {
                                let _ = identity.set(Arc::downgrade(pipeline));
                            }
                        }
                    }
                }
                result
            }
        }
    }

    async fn request_adapter(&self, id: u64, options: AdapterOptions) -> Result<Value, String> {
        let power_preference = match options.power_preference.as_deref() {
            None => wgpu::PowerPreference::None,
            Some("low-power") => wgpu::PowerPreference::LowPower,
            Some("high-performance") => wgpu::PowerPreference::HighPerformance,
            Some(_) => return Err("invalid GPURequestAdapterOptions.powerPreference".to_owned()),
        };
        // One guard: two `self.state()` temporaries in one expression would
        // lock the same mutex twice and deadlock this thread.
        let objects = {
            let state = self.state();
            state.adapters.len() + state.devices.len()
        };
        if objects >= OBJECT_LIMIT {
            return Err("WebGPU object limit reached in chuzz".to_owned());
        }

        // Headless capture uses the CPU painter and has no renderer device.
        // Open a native windowless adapter only when a page asks for WebGPU.
        let instance = wgpu::Instance::default();
        let adapter = match instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference,
                force_fallback_adapter: options.force_fallback_adapter,
                compatible_surface: None,
            })
            .await
        {
            Ok(adapter) => adapter,
            Err(_) => return Ok(Value::Null),
        };
        if !adapter.get_downlevel_capabilities().is_webgpu_compliant() {
            return Ok(Value::Null);
        }
        let value = json!({
            "handle": id,
            "features": feature_names(adapter.features()),
            "limits": limits_value(&adapter.limits())?,
            "info": adapter_info(&adapter),
            "isFallbackAdapter": adapter.get_info().device_type == wgpu::DeviceType::Cpu,
        });
        let mut state = self.state();
        if !state.in_flight.get(&id).is_some_and(host::Flight::live) {
            return Err("GPU adapter request expired in chuzz".to_owned());
        }
        if state.adapters.len() + state.devices.len() >= OBJECT_LIMIT {
            return Err("WebGPU object limit reached in chuzz".to_owned());
        }
        state.adapters.insert(id, Arc::new(adapter));
        Ok(value)
    }

    async fn request_device(
        &self,
        id: u64,
        adapter_id: u64,
        options: DeviceOptions,
    ) -> Result<Value, String> {
        // Consume the adapter before awaiting. wgpu warns that a second
        // request_device on the same adapter can panic.
        let adapter =
            self.state().adapters.remove(&adapter_id).ok_or_else(|| {
                "GPUAdapter is invalid or has already requested a device".to_owned()
            })?;

        let mut features = wgpu::Features::empty();
        for name in &options.required_features {
            let flag = FEATURE_NAMES
                .iter()
                .find(|(candidate, _)| candidate == name)
                .map(|(_, flag)| *flag)
                .ok_or_else(|| format!("unsupported WebGPU feature: {name}"))?;
            if !adapter.features().contains(flag) {
                return Err(format!("unsupported WebGPU feature: {name}"));
            }
            features |= flag;
        }

        let available = limits_value(&adapter.limits())?;
        for (name, value) in &options.required_limits {
            if !LIMIT_NAMES.contains(&name.as_str()) || available.get(name).is_none() {
                return Err(format!(
                    "not implemented in chuzz: GPUDeviceDescriptor.requiredLimits.{name}"
                ));
            }
            if value
                .as_u64()
                .is_none_or(|value| value > 9_007_199_254_740_991)
            {
                return Err(format!("invalid WebGPU limit: {name}"));
            }
        }
        let requested: wgpu::Limits =
            serde_json::from_value(Value::Object(options.required_limits))
                .map_err(|error| format!("invalid WebGPU limits: {error}"))?;
        let limits = wgpu::Limits::default().or_better_values_from(&requested);
        if !limits.check_limits(&adapter.limits()) {
            return Err("requested WebGPU limits exceed adapter capabilities".to_owned());
        }

        // A labelled MAP_READ buffer also gains COPY_SRC during inspection.
        // Native wgpu requires this feature for that combination of usages.
        if self.inspection_active()
            && adapter
                .features()
                .contains(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS)
        {
            features |= wgpu::Features::MAPPABLE_PRIMARY_BUFFERS;
        }
        let descriptor = wgpu::DeviceDescriptor {
            label: Some(options.label.as_str()),
            required_features: features,
            required_limits: limits,
            ..Default::default()
        };
        let (device, queue) = adapter
            .request_device(&descriptor)
            .await
            .map_err(|error| format!("GPUAdapter.requestDevice failed: {error}"))?;
        let value = json!({
            "handle": id,
            "label": options.label,
            "features": feature_names(device.features()),
            "limits": limits_value(&device.limits())?,
            "info": adapter_info(&adapter),
        });
        let inspection = inspector::device_report(id, &adapter, &options.label, &device)?;
        let connection = Arc::new(DeviceConnection {
            id,
            owner: Arc::downgrade(&self.0),
            device: Arc::new(device),
            queue: Arc::new(queue),
            lost: Arc::new(AtomicBool::new(false)),
            loss_reason: Arc::new(Mutex::new(None)),
            scopes: Mutex::new(Vec::new()),
            resources: Mutex::new(Resources::default()),
            canvas_readback: Mutex::new(None),
            inspection: Mutex::new(inspector::DeviceState::new(inspection)),
        });
        {
            // Zero-filled at creation; 64 KiB covers the vertices a draw over an
            // empty binding could legitimately index under robust access.
            let empty = connection.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("chuzz empty vertex/index binding"),
                size: 65_536,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::INDEX,
                mapped_at_creation: false,
            });
            lock(&connection.resources).empty_binding = Some(Arc::new(empty));
        }

        let owner = connection.owner.clone();
        let lost = Arc::clone(&connection.lost);
        let loss_reason = Arc::clone(&connection.loss_reason);
        let weak = Arc::downgrade(&connection);
        connection
            .device
            .set_device_lost_callback(move |reason, message| {
                let reason = match reason {
                    wgpu::DeviceLostReason::Destroyed => "destroyed",
                    wgpu::DeviceLostReason::Unknown => "unknown",
                };
                post_loss(&owner, id, &lost, &loss_reason, reason, message);
                if let Some(connection) = weak.upgrade() {
                    connection.clear_canvas_readback();
                }
            });
        let weak = Arc::downgrade(&connection);
        connection
            .device
            .on_uncaptured_error(Arc::new(move |error| {
                if let Some(connection) = weak.upgrade() {
                    let error = GpuError::from(error);
                    connection.record_native_error(&error);
                    connection.report(&error);
                }
            }));

        let mut state = self.state();
        if !state.in_flight.get(&id).is_some_and(host::Flight::live) {
            return Err("GPU device request expired in chuzz".to_owned());
        }
        if state.adapters.len() + state.devices.len() >= OBJECT_LIMIT {
            return Err("WebGPU object limit reached in chuzz".to_owned());
        }
        state.devices.insert(id, connection);
        Ok(value)
    }
}

fn adapter_info(adapter: &wgpu::Adapter) -> Value {
    let info = adapter.get_info();
    json!({
        "vendor": format!("{:04x}", info.vendor),
        "architecture": "",
        "device": format!("{:04x}", info.device),
        "description": info.name,
        "isFallbackAdapter": adapter.get_info().device_type == wgpu::DeviceType::Cpu,
    })
}

fn feature_names(features: wgpu::Features) -> Vec<&'static str> {
    FEATURE_NAMES
        .iter()
        .filter_map(|(name, flag)| features.contains(*flag).then_some(*name))
        .collect()
}

fn limits_value(limits: &wgpu::Limits) -> Result<Value, String> {
    let value = serde_json::to_value(limits).map_err(|error| error.to_string())?;
    let mut public = Map::new();
    for name in LIMIT_NAMES {
        if let Some(value) = value.get(*name) {
            public.insert((*name).to_owned(), value.clone());
        }
    }
    Ok(Value::Object(public))
}

#[cfg(test)]
#[path = "webgpu/compressed_tests.rs"]
mod compressed_tests;
#[cfg(test)]
mod feature_tests {
    use super::*;

    #[test]
    fn compression_features_match_native_capabilities() {
        for (name, flag) in [
            (
                "texture-compression-bc",
                wgpu::Features::TEXTURE_COMPRESSION_BC,
            ),
            (
                "texture-compression-etc2",
                wgpu::Features::TEXTURE_COMPRESSION_ETC2,
            ),
            (
                "texture-compression-astc",
                wgpu::Features::TEXTURE_COMPRESSION_ASTC,
            ),
        ] {
            assert_eq!(feature_names(flag), vec![name]);
            assert!(FEATURE_NAMES.contains(&(name, flag)));
        }
        assert!(feature_names(wgpu::Features::empty()).is_empty());
        assert!(feature_names(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS).is_empty());
    }
}
