//! Minimal CUDA Driver API backend loaded dynamically at runtime.
//!
//! The binary therefore still runs on machines without an NVIDIA GPU or CUDA
//! installation. When `libcuda.so.1` is present, a small PTX kernel computes
//! one dot-product score per database vector.

use libloading::{Library, Symbol};
use std::ffi::{c_char, c_uint, c_void, CString};
use std::ptr;

type CuResult = i32;
type CuDevice = i32;
type CuContext = *mut c_void;
type CuModule = *mut c_void;
type CuFunction = *mut c_void;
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
type CuMemcpyHtoD = unsafe extern "C" fn(CuDevicePtr, *const c_void, usize) -> CuResult;
type CuMemcpyDtoH = unsafe extern "C" fn(*mut c_void, CuDevicePtr, usize) -> CuResult;
type CuLaunchKernel = unsafe extern "C" fn(
    CuFunction,
    c_uint,
    c_uint,
    c_uint,
    c_uint,
    c_uint,
    c_uint,
    c_uint,
    *mut c_void,
    *mut *mut c_void,
    *mut *mut c_void,
) -> CuResult;
type CuCtxSynchronize = unsafe extern "C" fn() -> CuResult;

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

pub struct CudaEngine {
    _library: Library,
    context: CuContext,
    module: CuModule,
    function: CuFunction,
    d_vectors: CuDevicePtr,
    d_query: CuDevicePtr,
    d_scores: CuDevicePtr,
    capacity_vectors: usize,
    dim: usize,

    ctx_destroy: CuCtxDestroy,
    ctx_set_current: CuCtxSetCurrent,
    module_unload: CuModuleUnload,
    mem_alloc: CuMemAlloc,
    mem_free: CuMemFree,
    memcpy_htod: CuMemcpyHtoD,
    memcpy_dtoh: CuMemcpyDtoH,
    launch_kernel: CuLaunchKernel,
    ctx_synchronize: CuCtxSynchronize,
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
        let memcpy_htod: CuMemcpyHtoD = unsafe {
            load_symbol(&library, &[b"cuMemcpyHtoD_v2\0", b"cuMemcpyHtoD\0"])?
        };
        let memcpy_dtoh: CuMemcpyDtoH = unsafe {
            load_symbol(&library, &[b"cuMemcpyDtoH_v2\0", b"cuMemcpyDtoH\0"])?
        };
        let launch_kernel: CuLaunchKernel =
            unsafe { load_symbol(&library, &[b"cuLaunchKernel\0"])? };
        let ctx_synchronize: CuCtxSynchronize =
            unsafe { load_symbol(&library, &[b"cuCtxSynchronize\0"])? };

        unsafe {
            check("cuInit", cu_init(0))?;

            let mut device: CuDevice = 0;
            check("cuDeviceGet", cu_device_get(&mut device, 0))?;

            let mut context: CuContext = ptr::null_mut();
            check("cuCtxCreate", cu_ctx_create(&mut context, 0, device))?;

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
                d_vectors: 0,
                d_query: 0,
                d_scores: 0,
                capacity_vectors: 0,
                dim,
                ctx_destroy,
                ctx_set_current,
                module_unload,
                mem_alloc,
                mem_free,
                memcpy_htod,
                memcpy_dtoh,
                launch_kernel,
                ctx_synchronize,
            };

            engine.allocate(initial_capacity_vectors.max(1))?;
            Ok(engine)
        }
    }

    fn allocate(&mut self, capacity_vectors: usize) -> Result<(), String> {
        self.free_device_buffers();

        unsafe {
            check(
                "cuMemAlloc(vectors)",
                (self.mem_alloc)(
                    &mut self.d_vectors,
                    capacity_vectors * self.dim * size_of::<f32>(),
                ),
            )?;
            check(
                "cuMemAlloc(query)",
                (self.mem_alloc)(&mut self.d_query, self.dim * size_of::<f32>()),
            )?;
            check(
                "cuMemAlloc(scores)",
                (self.mem_alloc)(
                    &mut self.d_scores,
                    capacity_vectors * size_of::<f32>(),
                ),
            )?;
        }

        self.capacity_vectors = capacity_vectors;
        Ok(())
    }

    fn free_device_buffers(&mut self) {
        unsafe {
            if self.d_vectors != 0 {
                let _ = (self.mem_free)(self.d_vectors);
                self.d_vectors = 0;
            }
            if self.d_query != 0 {
                let _ = (self.mem_free)(self.d_query);
                self.d_query = 0;
            }
            if self.d_scores != 0 {
                let _ = (self.mem_free)(self.d_scores);
                self.d_scores = 0;
            }
        }
        self.capacity_vectors = 0;
    }

    pub fn score(
        &mut self,
        vectors: &[f32],
        query: &[f32],
        scores: &mut [f32],
    ) -> Result<(), String> {
        assert_eq!(query.len(), self.dim);
        assert_eq!(vectors.len() % self.dim, 0);

        let num_vectors = vectors.len() / self.dim;
        assert!(scores.len() >= num_vectors);

        if num_vectors > self.capacity_vectors {
            self.allocate(num_vectors.next_power_of_two())?;
        }

        unsafe {
            check("cuCtxSetCurrent", (self.ctx_set_current)(self.context))?;
            check(
                "cuMemcpyHtoD(vectors)",
                (self.memcpy_htod)(
                    self.d_vectors,
                    vectors.as_ptr().cast(),
                    vectors.len() * size_of::<f32>(),
                ),
            )?;
            check(
                "cuMemcpyHtoD(query)",
                (self.memcpy_htod)(
                    self.d_query,
                    query.as_ptr().cast(),
                    query.len() * size_of::<f32>(),
                ),
            )?;

            let mut d_vectors = self.d_vectors;
            let mut d_query = self.d_query;
            let mut d_scores = self.d_scores;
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
                    ptr::null_mut(),
                    params.as_mut_ptr(),
                    ptr::null_mut(),
                ),
            )?;
            check("cuCtxSynchronize", (self.ctx_synchronize)())?;

            check(
                "cuMemcpyDtoH(scores)",
                (self.memcpy_dtoh)(
                    scores.as_mut_ptr().cast(),
                    self.d_scores,
                    num_vectors * size_of::<f32>(),
                ),
            )?;
        }

        Ok(())
    }
}

impl Drop for CudaEngine {
    fn drop(&mut self) {
        self.free_device_buffers();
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

// The engine uniquely owns its CUDA context and device allocations. It may be
// moved to the compute thread; `score` makes the context current there before
// issuing work. It is intentionally not Sync.
unsafe impl Send for CudaEngine {}
