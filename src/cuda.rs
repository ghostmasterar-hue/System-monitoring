//! Minimal CUDA Driver API backend loaded dynamically at runtime.
//!
//! The binary still runs without an NVIDIA GPU. When CUDA is present, two
//! streams and pinned host buffers let one block move through the GPU while
//! the CPU prepares or collects the other.

use libloading::{Library, Symbol};
use std::ffi::{c_char, c_uint, c_void, CString};
use std::ptr;
use std::slice;

type CuResult = i32;
type CuDevice = i32;
type CuContext = *mut c_void;
type CuModule = *mut c_void;
type CuFunction = *mut c_void;
type CuStream = *mut c_void;
type CuDevicePtr = u64;

type CuInit = unsafe extern "C" fn(c_uint) -> CuResult;
type CuDeviceGet = unsafe extern "C" fn(*mut CuDevice, i32) -> CuResult;
type CuCtxCreate = unsafe extern "C" fn(*mut CuContext, c_uint, CuDevice) -> CuResult;
type CuCtxDestroy = unsafe extern "C" fn(CuContext) -> CuResult;
type CuCtxSetCurrent = unsafe extern "C" fn(CuContext) -> CuResult;
type CuModuleLoadData = unsafe extern "C" fn(*mut CuModule, *const c_void) -> CuResult;
type CuModuleUnload = unsafe extern "C" fn(CuModule) -> CuResult;
type CuModuleGetFunction =
    unsafe extern "C" fn(*mut CuFunction, CuModule, *const c_char) -> CuResult;
type CuMemAlloc = unsafe extern "C" fn(*mut CuDevicePtr, usize) -> CuResult;
type CuMemFree = unsafe extern "C" fn(CuDevicePtr) -> CuResult;
type CuMemAllocHost = unsafe extern "C" fn(*mut *mut c_void, usize) -> CuResult;
type CuMemFreeHost = unsafe extern "C" fn(*mut c_void) -> CuResult;
type CuMemcpyAsync = unsafe extern "C" fn(CuDevicePtr, *const c_void, usize, CuStream) -> CuResult;
type CuMemcpyDtoHAsync =
    unsafe extern "C" fn(*mut c_void, CuDevicePtr, usize, CuStream) -> CuResult;
type CuStreamCreate = unsafe extern "C" fn(*mut CuStream, c_uint) -> CuResult;
type CuStreamDestroy = unsafe extern "C" fn(CuStream) -> CuResult;
type CuStreamSynchronize = unsafe extern "C" fn(CuStream) -> CuResult;
type CuLaunchKernel = unsafe extern "C" fn(
    CuFunction,
    c_uint,
    c_uint,
    c_uint,
    c_uint,
    c_uint,
    c_uint,
    c_uint,
    CuStream,
    *mut *mut c_void,
    *mut *mut c_void,
) -> CuResult;

const CU_CTX_SCHED_BLOCKING_SYNC: c_uint = 4;
const CU_STREAM_NON_BLOCKING: c_uint = 1;

const PTX: &str = r#"
.version 7.0
.target sm_70
.address_size 64

.visible .entry dot_scores(
    .param .u64 vectors_param,
    .param .u64 query_param,
    .param .u64 scores_param,
    .param .u32 num_vectors_param,
    .param .u32 dim_param
)
{
    .reg .pred %p<2>;
    .reg .f32 %f<4>;
    .reg .b32 %r<9>;
    .reg .b64 %rd<13>;

    ld.param.u64 %rd1, [vectors_param];
    ld.param.u64 %rd2, [query_param];
    ld.param.u64 %rd3, [scores_param];
    ld.param.u32 %r5, [num_vectors_param];
    ld.param.u32 %r6, [dim_param];

    mov.u32 %r1, %ctaid.x;
    mov.u32 %r2, %ntid.x;
    mov.u32 %r3, %tid.x;
    mad.lo.u32 %r4, %r1, %r2, %r3;

    setp.ge.u32 %p1, %r4, %r5;
    @%p1 bra DONE;

    mul.wide.u32 %rd4, %r4, %r6;
    shl.b64 %rd4, %rd4, 2;
    add.u64 %rd5, %rd1, %rd4;

    mov.u32 %r7, 0;
    mov.f32 %f1, 0f00000000;

LOOP:
    setp.ge.u32 %p1, %r7, %r6;
    @%p1 bra STORE;

    cvt.u64.u32 %rd6, %r7;
    shl.b64 %rd6, %rd6, 2;

    add.u64 %rd7, %rd5, %rd6;
    ld.global.f32 %f2, [%rd7];

    add.u64 %rd8, %rd2, %rd6;
    ld.global.f32 %f3, [%rd8];

    fma.rn.f32 %f1, %f2, %f3, %f1;
    add.u32 %r7, %r7, 1;
    bra LOOP;

STORE:
    cvt.u64.u32 %rd9, %r4;
    shl.b64 %rd9, %rd9, 2;
    add.u64 %rd10, %rd3, %rd9;
    st.global.f32 [%rd10], %f1;

DONE:
    ret;
}
"#;


#[derive(Clone, Copy)]
struct CudaSlot {
    stream: CuStream,
    d_vectors: CuDevicePtr,
    d_query: CuDevicePtr,
    d_scores: CuDevicePtr,
    h_vectors: *mut f32,
    h_query: *mut f32,
    h_scores: *mut f32,
    pending_vectors: Option<usize>,
}

impl CudaSlot {
    fn empty() -> Self {
        Self {
            stream: ptr::null_mut(),
            d_vectors: 0,
            d_query: 0,
            d_scores: 0,
            h_vectors: ptr::null_mut(),
            h_query: ptr::null_mut(),
            h_scores: ptr::null_mut(),
            pending_vectors: None,
        }
    }
}

pub struct CudaEngine {
    _library: Library,
    context: CuContext,
    module: CuModule,
    function: CuFunction,
    slots: [CudaSlot; 2],
    capacity_vectors: usize,
    dim: usize,

    ctx_destroy: CuCtxDestroy,
    ctx_set_current: CuCtxSetCurrent,
    module_unload: CuModuleUnload,
    mem_alloc: CuMemAlloc,
    mem_free: CuMemFree,
    mem_alloc_host: CuMemAllocHost,
    mem_free_host: CuMemFreeHost,
    memcpy_htod_async: CuMemcpyAsync,
    memcpy_dtoh_async: CuMemcpyDtoHAsync,
    stream_create: CuStreamCreate,
    stream_destroy: CuStreamDestroy,
    stream_synchronize: CuStreamSynchronize,
    launch_kernel: CuLaunchKernel,
}

fn check(operation: &str, result: CuResult) -> Result<(), String> {
    if result == 0 {
        Ok(())
    } else {
        Err(format!("{operation} failed with CUDA error {result}"))
    }
}

unsafe fn load_symbol<T: Copy>(library: &Library, names: &[&[u8]]) -> Result<T, String> {
    for name in names {
        if let Ok(symbol) = unsafe { library.get::<T>(*name) } {
            let value: Symbol<T> = symbol;
            return Ok(*value);
        }
    }
    Err(format!(
        "CUDA symbol not found: {}",
        String::from_utf8_lossy(names[0])
    ))
}

impl CudaEngine {
    pub fn new(dim: usize, initial_capacity_vectors: usize) -> Result<Self, String> {
        let library = unsafe {
            Library::new("libcuda.so.1")
                .or_else(|_| Library::new("libcuda.so"))
                .map_err(|e| format!("could not load libcuda: {e}"))?
        };

        let cu_init: CuInit = unsafe { load_symbol(&library, &[b"cuInit\0"])? };
        let cu_device_get: CuDeviceGet =
            unsafe { load_symbol(&library, &[b"cuDeviceGet\0"])? };
        let cu_ctx_create: CuCtxCreate = unsafe {
            load_symbol(&library, &[b"cuCtxCreate_v2\0", b"cuCtxCreate\0"])?
        };
        let ctx_destroy: CuCtxDestroy = unsafe {
            load_symbol(&library, &[b"cuCtxDestroy_v2\0", b"cuCtxDestroy\0"])?
        };
        let ctx_set_current: CuCtxSetCurrent =
            unsafe { load_symbol(&library, &[b"cuCtxSetCurrent\0"])? };
        let module_load_data: CuModuleLoadData =
            unsafe { load_symbol(&library, &[b"cuModuleLoadData\0"])? };
        let module_unload: CuModuleUnload =
            unsafe { load_symbol(&library, &[b"cuModuleUnload\0"])? };
        let module_get_function: CuModuleGetFunction =
            unsafe { load_symbol(&library, &[b"cuModuleGetFunction\0"])? };
        let mem_alloc: CuMemAlloc = unsafe {
            load_symbol(&library, &[b"cuMemAlloc_v2\0", b"cuMemAlloc\0"])?
        };
        let mem_free: CuMemFree = unsafe {
            load_symbol(&library, &[b"cuMemFree_v2\0", b"cuMemFree\0"])?
        };
        let mem_alloc_host: CuMemAllocHost =
            unsafe { load_symbol(&library, &[b"cuMemAllocHost_v2\0", b"cuMemAllocHost\0"])? };
        let mem_free_host: CuMemFreeHost =
            unsafe { load_symbol(&library, &[b"cuMemFreeHost\0"])? };
        let memcpy_htod_async: CuMemcpyAsync = unsafe {
            load_symbol(
                &library,
                &[b"cuMemcpyHtoDAsync_v2\0", b"cuMemcpyHtoDAsync\0"],
            )?
        };
        let memcpy_dtoh_async: CuMemcpyDtoHAsync = unsafe {
            load_symbol(
                &library,
                &[b"cuMemcpyDtoHAsync_v2\0", b"cuMemcpyDtoHAsync\0"],
            )?
        };
        let stream_create: CuStreamCreate =
            unsafe { load_symbol(&library, &[b"cuStreamCreate\0"])? };
        let stream_destroy: CuStreamDestroy =
            unsafe { load_symbol(&library, &[b"cuStreamDestroy_v2\0", b"cuStreamDestroy\0"])? };
        let stream_synchronize: CuStreamSynchronize =
            unsafe { load_symbol(&library, &[b"cuStreamSynchronize\0"])? };
        let launch_kernel: CuLaunchKernel =
            unsafe { load_symbol(&library, &[b"cuLaunchKernel\0"])? };

        unsafe {
            check("cuInit", cu_init(0))?;

            let mut device: CuDevice = 0;
            check("cuDeviceGet", cu_device_get(&mut device, 0))?;

            let mut context: CuContext = ptr::null_mut();
            // Blocking synchronization keeps the compute CPU from spinning
            // while it waits for a stream to finish.
            check(
                "cuCtxCreate",
                cu_ctx_create(&mut context, CU_CTX_SCHED_BLOCKING_SYNC, device),
            )?;

            let ptx = CString::new(PTX).map_err(|e| e.to_string())?;
            let mut module: CuModule = ptr::null_mut();
            if let Err(error) = check(
                "cuModuleLoadData",
                module_load_data(&mut module, ptx.as_ptr().cast()),
            ) {
                let _ = ctx_destroy(context);
                return Err(error);
            }

            let function_name = CString::new("dot_scores").unwrap();
            let mut function: CuFunction = ptr::null_mut();
            if let Err(error) = check(
                "cuModuleGetFunction",
                module_get_function(&mut function, module, function_name.as_ptr()),
            ) {
                let _ = module_unload(module);
                let _ = ctx_destroy(context);
                return Err(error);
            }

            let mut engine = Self {
                _library: library,
                context,
                module,
                function,
                slots: [CudaSlot::empty(), CudaSlot::empty()],
                capacity_vectors: 0,
                dim,
                ctx_destroy,
                ctx_set_current,
                module_unload,
                mem_alloc,
                mem_free,
                mem_alloc_host,
                mem_free_host,
                memcpy_htod_async,
                memcpy_dtoh_async,
                stream_create,
                stream_destroy,
                stream_synchronize,
                launch_kernel,
            };

            engine.allocate(initial_capacity_vectors.max(1))?;
            Ok(engine)
        }
    }

    fn set_current(&self) -> Result<(), String> {
        unsafe { check("cuCtxSetCurrent", (self.ctx_set_current)(self.context)) }
    }

    fn allocate(&mut self, capacity_vectors: usize) -> Result<(), String> {
        self.set_current()?;
        self.free_slots();

        // Build each slot in place. If an allocation fails, Drop sees every
        // pointer assigned so far and releases it after synchronizing.
        for slot in &mut self.slots {
            unsafe {
                check(
                    "cuStreamCreate",
                    (self.stream_create)(&mut slot.stream, CU_STREAM_NON_BLOCKING),
                )?;
                check(
                    "cuMemAlloc(vectors)",
                    (self.mem_alloc)(
                        &mut slot.d_vectors,
                        capacity_vectors * self.dim * size_of::<f32>(),
                    ),
                )?;
                check(
                    "cuMemAlloc(query)",
                    (self.mem_alloc)(&mut slot.d_query, self.dim * size_of::<f32>()),
                )?;
                check(
                    "cuMemAlloc(scores)",
                    (self.mem_alloc)(
                        &mut slot.d_scores,
                        capacity_vectors * size_of::<f32>(),
                    ),
                )?;

                let mut host = ptr::null_mut();
                check(
                    "cuMemAllocHost(vectors)",
                    (self.mem_alloc_host)(
                        &mut host,
                        capacity_vectors * self.dim * size_of::<f32>(),
                    ),
                )?;
                slot.h_vectors = host.cast();

                host = ptr::null_mut();
                check(
                    "cuMemAllocHost(query)",
                    (self.mem_alloc_host)(&mut host, self.dim * size_of::<f32>()),
                )?;
                slot.h_query = host.cast();

                host = ptr::null_mut();
                check(
                    "cuMemAllocHost(scores)",
                    (self.mem_alloc_host)(&mut host, capacity_vectors * size_of::<f32>()),
                )?;
                slot.h_scores = host.cast();
            }
        }

        self.capacity_vectors = capacity_vectors;
        Ok(())
    }

    fn free_slots(&mut self) {
        unsafe {
            for slot in &mut self.slots {
                if !slot.stream.is_null() {
                    // Never free pinned or device memory while async work may
                    // still reference it.
                    let _ = (self.stream_synchronize)(slot.stream);
                }
                if slot.d_vectors != 0 {
                    let _ = (self.mem_free)(slot.d_vectors);
                }
                if slot.d_query != 0 {
                    let _ = (self.mem_free)(slot.d_query);
                }
                if slot.d_scores != 0 {
                    let _ = (self.mem_free)(slot.d_scores);
                }
                if !slot.h_vectors.is_null() {
                    let _ = (self.mem_free_host)(slot.h_vectors.cast());
                }
                if !slot.h_query.is_null() {
                    let _ = (self.mem_free_host)(slot.h_query.cast());
                }
                if !slot.h_scores.is_null() {
                    let _ = (self.mem_free_host)(slot.h_scores.cast());
                }
                if !slot.stream.is_null() {
                    let _ = (self.stream_destroy)(slot.stream);
                }
                *slot = CudaSlot::empty();
            }
        }
        self.capacity_vectors = 0;
    }

    /// Queue one block on a slot without waiting for it. The caller must
    /// collect the same slot before submitting to it again.
    pub fn submit(
        &mut self,
        slot_index: usize,
        vectors: &[f32],
        query: &[f32],
    ) -> Result<(), String> {
        assert_eq!(query.len(), self.dim);
        assert_eq!(vectors.len() % self.dim, 0);
        let num_vectors = vectors.len() / self.dim;

        if slot_index >= self.slots.len() {
            return Err(format!("invalid CUDA slot {slot_index}"));
        }
        if self.slots[slot_index].pending_vectors.is_some() {
            return Err(format!("CUDA slot {slot_index} is still pending"));
        }
        if num_vectors > self.capacity_vectors {
            if self.slots.iter().any(|slot| slot.pending_vectors.is_some()) {
                return Err("CUDA block exceeds slot capacity while work is pending".into());
            }
            self.allocate(num_vectors.next_power_of_two())?;
        }

        self.set_current()?;
        let slot = &mut self.slots[slot_index];

        unsafe {
            slice::from_raw_parts_mut(slot.h_vectors, vectors.len()).copy_from_slice(vectors);
            slice::from_raw_parts_mut(slot.h_query, query.len()).copy_from_slice(query);
        }

        // Mark pending before enqueueing so an error path synchronizes the
        // stream before this pinned buffer can be reused.
        slot.pending_vectors = Some(num_vectors);
        let result = unsafe {
            (|| {
                check(
                    "cuMemcpyHtoDAsync(vectors)",
                    (self.memcpy_htod_async)(
                        slot.d_vectors,
                        slot.h_vectors.cast(),
                        vectors.len() * size_of::<f32>(),
                        slot.stream,
                    ),
                )?;
                check(
                    "cuMemcpyHtoDAsync(query)",
                    (self.memcpy_htod_async)(
                        slot.d_query,
                        slot.h_query.cast(),
                        query.len() * size_of::<f32>(),
                        slot.stream,
                    ),
                )?;

                let mut d_vectors = slot.d_vectors;
                let mut d_query = slot.d_query;
                let mut d_scores = slot.d_scores;
                let mut num_vectors_u32 = num_vectors as u32;
                let mut dim_u32 = self.dim as u32;
                let mut params: [*mut c_void; 5] = [
                    (&mut d_vectors as *mut CuDevicePtr).cast(),
                    (&mut d_query as *mut CuDevicePtr).cast(),
                    (&mut d_scores as *mut CuDevicePtr).cast(),
                    (&mut num_vectors_u32 as *mut u32).cast(),
                    (&mut dim_u32 as *mut u32).cast(),
                ];
                let block = 256u32;
                let grid = (num_vectors as u32).div_ceil(block).max(1);

                check(
                    "cuLaunchKernel",
                    (self.launch_kernel)(
                        self.function,
                        grid,
                        1,
                        1,
                        block,
                        1,
                        1,
                        0,
                        slot.stream,
                        params.as_mut_ptr(),
                        ptr::null_mut(),
                    ),
                )?;
                check(
                    "cuMemcpyDtoHAsync(scores)",
                    (self.memcpy_dtoh_async)(
                        slot.h_scores.cast(),
                        slot.d_scores,
                        num_vectors * size_of::<f32>(),
                        slot.stream,
                    ),
                )
            })()
        };

        if let Err(error) = result {
            unsafe {
                let _ = (self.stream_synchronize)(slot.stream);
            }
            slot.pending_vectors = None;
            return Err(error);
        }
        Ok(())
    }

    /// Wait for one submitted slot and copy its scores out of pinned memory.
    pub fn collect(&mut self, slot_index: usize, scores: &mut [f32]) -> Result<usize, String> {
        if slot_index >= self.slots.len() {
            return Err(format!("invalid CUDA slot {slot_index}"));
        }
        let num_vectors = self.slots[slot_index]
            .pending_vectors
            .ok_or_else(|| format!("CUDA slot {slot_index} has no pending work"))?;
        assert!(scores.len() >= num_vectors);

        self.set_current()?;
        let slot = &mut self.slots[slot_index];
        let result = unsafe {
            check(
                "cuStreamSynchronize",
                (self.stream_synchronize)(slot.stream),
            )
        };
        slot.pending_vectors = None;
        result?;

        unsafe {
            scores[..num_vectors]
                .copy_from_slice(slice::from_raw_parts(slot.h_scores, num_vectors));
        }
        Ok(num_vectors)
    }

    #[allow(dead_code)]
    pub fn score(
        &mut self,
        vectors: &[f32],
        query: &[f32],
        scores: &mut [f32],
    ) -> Result<(), String> {
        self.submit(0, vectors, query)?;
        self.collect(0, scores)?;
        Ok(())
    }
}

impl Drop for CudaEngine {
    fn drop(&mut self) {
        let _ = self.set_current();
        self.free_slots();
        unsafe {
            if !self.module.is_null() {
                let _ = (self.module_unload)(self.module);
            }
            if !self.context.is_null() {
                let _ = (self.ctx_destroy)(self.context);
            }
        }
    }
}

// The engine uniquely owns its CUDA context, streams, and allocations. It may
// move to the compute thread, where each operation makes the context current.
// It is intentionally not Sync, so slots cannot be used concurrently through
// shared references.
unsafe impl Send for CudaEngine {}
