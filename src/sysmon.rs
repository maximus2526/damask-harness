//! Легкий монітор ПК: CPU/RAM/диск — через kernel32, GPU — через NVML (nvml.dll),
//! без запуску nvidia-smi і без додаткових залежностей. Опитування 1.5 с, коли
//! панель відкрита, і 4 с у фоні (для рядка стану).
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, Default)]
pub struct GpuInfo {
    pub name: String,
    pub util: u32,
    pub vram_used: u64,
    pub vram_total: u64,
    pub temp: u32,
    pub power_w: f32,
}

impl GpuInfo {
    pub fn vram_pct(&self) -> f32 {
        if self.vram_total == 0 {
            0.0
        } else {
            self.vram_used as f32 * 100.0 / self.vram_total as f32
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub cpu: f32,
    pub ram_used: u64,
    pub ram_total: u64,
    pub gpu: Option<GpuInfo>,
    /// (вільно, всього) для диска папки проєкту.
    pub disk: Option<(u64, u64)>,
    /// Процеси, що використовують GPU (ім'я, VRAM або 0 якщо WDDM не дає).
    pub gpu_procs: Vec<(String, u64)>,
    /// Історія для спарклайнів: (cpu%, gpu%, vram%).
    pub hist: VecDeque<(f32, f32, f32)>,
}

impl Snapshot {
    pub fn ram_pct(&self) -> f32 {
        if self.ram_total == 0 {
            0.0
        } else {
            self.ram_used as f32 * 100.0 / self.ram_total as f32
        }
    }
}

/// Спільний стан монітора.
pub struct Monitor {
    pub snap: Mutex<Snapshot>,
    /// Панель «Система» відкрита — частіше опитування і список процесів.
    pub detailed: AtomicBool,
    pub disk_path: Mutex<String>,
}

pub fn gib(b: u64) -> f32 {
    b as f32 / 1_073_741_824.0
}

/// Запустити фоновий потік монітора. `wake` викликається після кожного заміру.
pub fn spawn(wake: impl Fn(bool) + Send + 'static) -> Arc<Monitor> {
    let m = Arc::new(Monitor { snap: Mutex::new(Snapshot::default()), detailed: AtomicBool::new(false), disk_path: Mutex::new(String::new()) });
    let mon = m.clone();
    std::thread::Builder::new()
        .name("sysmon".into())
        .spawn(move || {
            let mut cpu = imp::CpuSampler::new();
            let nvml = imp::Nvml::load();
            loop {
                let detailed = mon.detailed.load(Ordering::Relaxed);
                let mut s = Snapshot { cpu: cpu.sample(), ..Default::default() };
                (s.ram_used, s.ram_total) = imp::memory();
                if let Some(n) = &nvml {
                    s.gpu = n.info();
                    if detailed {
                        s.gpu_procs = n.processes();
                    }
                }
                let disk = mon.disk_path.lock().map(|p| p.clone()).unwrap_or_default();
                s.disk = imp::disk_free(if disk.is_empty() { "C:\\" } else { &disk });
                if let Ok(mut cur) = mon.snap.lock() {
                    let mut hist = std::mem::take(&mut cur.hist);
                    let g = s.gpu.as_ref();
                    hist.push_back((s.cpu, g.map(|g| g.util as f32).unwrap_or(0.0), g.map(|g| g.vram_pct()).unwrap_or(0.0)));
                    while hist.len() > 60 {
                        hist.pop_front();
                    }
                    s.hist = hist;
                    *cur = s;
                }
                wake(detailed);
                std::thread::sleep(Duration::from_millis(if detailed { 1500 } else { 4000 }));
            }
        })
        .expect("sysmon thread");
    m
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct FileTime {
        lo: u32,
        hi: u32,
    }
    impl FileTime {
        fn v(&self) -> u64 {
            ((self.hi as u64) << 32) | self.lo as u64
        }
    }

    #[repr(C)]
    struct MemoryStatusEx {
        length: u32,
        load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page: u64,
        avail_page: u64,
        total_virt: u64,
        avail_virt: u64,
        avail_ext: u64,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
        fn GlobalMemoryStatusEx(buf: *mut MemoryStatusEx) -> i32;
        fn GetDiskFreeSpaceExW(dir: *const u16, free_caller: *mut u64, total: *mut u64, free_total: *mut u64) -> i32;
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(m: *mut c_void, name: *const u8) -> *mut c_void;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn QueryFullProcessImageNameW(h: *mut c_void, flags: u32, buf: *mut u16, size: *mut u32) -> i32;
        fn CloseHandle(h: *mut c_void) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub struct CpuSampler {
        last: Option<(u64, u64)>,
    }
    impl CpuSampler {
        pub fn new() -> Self {
            let mut s = CpuSampler { last: None };
            s.sample();
            s
        }
        /// Загальне навантаження CPU (%) з моменту попереднього заміру.
        pub fn sample(&mut self) -> f32 {
            let (mut i, mut k, mut u) = (FileTime::default(), FileTime::default(), FileTime::default());
            if unsafe { GetSystemTimes(&mut i, &mut k, &mut u) } == 0 {
                return 0.0;
            }
            let idle = i.v();
            let total = k.v() + u.v(); // kernel включає idle
            let pct = match self.last {
                Some((li, lt)) if total > lt => {
                    let dt = (total - lt) as f32;
                    let di = idle.saturating_sub(li) as f32;
                    ((dt - di) / dt * 100.0).clamp(0.0, 100.0)
                }
                _ => 0.0,
            };
            self.last = Some((idle, total));
            pct
        }
    }

    pub fn memory() -> (u64, u64) {
        let mut m = MemoryStatusEx { length: std::mem::size_of::<MemoryStatusEx>() as u32, load: 0, total_phys: 0, avail_phys: 0, total_page: 0, avail_page: 0, total_virt: 0, avail_virt: 0, avail_ext: 0 };
        if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
            return (0, 0);
        }
        (m.total_phys - m.avail_phys, m.total_phys)
    }

    pub fn disk_free(path: &str) -> Option<(u64, u64)> {
        // корінь диска: "D:\proj" → "D:\"
        let root: String = path.chars().take(2).collect::<String>() + "\\";
        let w = wide(&root);
        let (mut fc, mut total, mut ft) = (0u64, 0u64, 0u64);
        (unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut fc, &mut total, &mut ft) } != 0).then_some((fc, total))
    }

    fn process_name(pid: u32) -> String {
        const QUERY_LIMITED: u32 = 0x1000;
        unsafe {
            let h = OpenProcess(QUERY_LIMITED, 0, pid);
            if h.is_null() {
                return format!("pid {pid}");
            }
            let mut buf = [0u16; 520];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
            CloseHandle(h);
            if ok == 0 {
                return format!("pid {pid}");
            }
            let full = String::from_utf16_lossy(&buf[..len as usize]);
            full.rsplit('\\').next().unwrap_or(&full).to_string()
        }
    }

    #[repr(C)]
    struct NvUtil {
        gpu: u32,
        mem: u32,
    }
    #[repr(C)]
    struct NvMem {
        total: u64,
        free: u64,
        used: u64,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct NvProc {
        pid: u32,
        used: u64,
        gi: u32,
        ci: u32,
    }

    type Dev = *mut c_void;
    type FInit = unsafe extern "C" fn() -> i32;
    type FHandle = unsafe extern "C" fn(u32, *mut Dev) -> i32;
    type FName = unsafe extern "C" fn(Dev, *mut u8, u32) -> i32;
    type FUtil = unsafe extern "C" fn(Dev, *mut NvUtil) -> i32;
    type FMem = unsafe extern "C" fn(Dev, *mut NvMem) -> i32;
    type FTemp = unsafe extern "C" fn(Dev, u32, *mut u32) -> i32;
    type FPower = unsafe extern "C" fn(Dev, *mut u32) -> i32;
    type FProcs = unsafe extern "C" fn(Dev, *mut u32, *mut NvProc) -> i32;

    pub struct Nvml {
        dev: Dev,
        name: String,
        util: FUtil,
        mem: FMem,
        temp: FTemp,
        power: Option<FPower>,
        procs: [Option<FProcs>; 2],
    }
    // хендл NVML потокобезпечний; використовується лише з потоку монітора
    unsafe impl Send for Nvml {}

    impl Nvml {
        pub fn load() -> Option<Nvml> {
            unsafe {
                let lib = LoadLibraryW(wide("nvml.dll").as_ptr());
                if lib.is_null() {
                    return None;
                }
                let sym = |n: &str| {
                    let c = format!("{n}\0");
                    let p = GetProcAddress(lib, c.as_ptr());
                    (!p.is_null()).then_some(p)
                };
                let init: FInit = std::mem::transmute(sym("nvmlInit_v2")?);
                let handle: FHandle = std::mem::transmute(sym("nvmlDeviceGetHandleByIndex_v2")?);
                let name_f: FName = std::mem::transmute(sym("nvmlDeviceGetName")?);
                if init() != 0 {
                    return None;
                }
                let mut dev: Dev = std::ptr::null_mut();
                if handle(0, &mut dev) != 0 {
                    return None;
                }
                let mut buf = [0u8; 96];
                name_f(dev, buf.as_mut_ptr(), buf.len() as u32);
                let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                Some(Nvml {
                    dev,
                    name: String::from_utf8_lossy(&buf[..end]).replace("NVIDIA GeForce ", ""),
                    util: std::mem::transmute(sym("nvmlDeviceGetUtilizationRates")?),
                    mem: std::mem::transmute(sym("nvmlDeviceGetMemoryInfo")?),
                    temp: std::mem::transmute(sym("nvmlDeviceGetTemperature")?),
                    power: sym("nvmlDeviceGetPowerUsage").map(|p| std::mem::transmute::<*mut c_void, FPower>(p)),
                    procs: [
                        sym("nvmlDeviceGetComputeRunningProcesses_v3").map(|p| std::mem::transmute::<*mut c_void, FProcs>(p)),
                        sym("nvmlDeviceGetGraphicsRunningProcesses_v3").map(|p| std::mem::transmute::<*mut c_void, FProcs>(p)),
                    ],
                })
            }
        }

        pub fn info(&self) -> Option<super::GpuInfo> {
            unsafe {
                let mut u = NvUtil { gpu: 0, mem: 0 };
                let mut m = NvMem { total: 0, free: 0, used: 0 };
                if (self.mem)(self.dev, &mut m) != 0 {
                    return None;
                }
                (self.util)(self.dev, &mut u);
                let mut t = 0u32;
                (self.temp)(self.dev, 0, &mut t);
                let mut mw = 0u32;
                if let Some(p) = self.power {
                    p(self.dev, &mut mw);
                }
                Some(super::GpuInfo { name: self.name.clone(), util: u.gpu, vram_used: m.used, vram_total: m.total, temp: t, power_w: mw as f32 / 1000.0 })
            }
        }

        /// Процеси на GPU (compute + graphics), найважчі першими.
        pub fn processes(&self) -> Vec<(String, u64)> {
            let mut out: Vec<(u32, u64)> = Vec::new();
            for f in self.procs.iter().flatten() {
                let mut buf = [NvProc::default(); 64];
                let mut n = buf.len() as u32;
                if unsafe { f(self.dev, &mut n, buf.as_mut_ptr()) } != 0 {
                    continue;
                }
                for p in &buf[..(n as usize).min(buf.len())] {
                    let used = if p.used == u64::MAX { 0 } else { p.used };
                    match out.iter_mut().find(|(pid, _)| *pid == p.pid) {
                        Some(e) => e.1 = e.1.max(used),
                        None => out.push((p.pid, used)),
                    }
                }
            }
            out.sort_by(|a, b| b.1.cmp(&a.1));
            out.truncate(12);
            out.into_iter().map(|(pid, used)| (process_name(pid), used)).collect()
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub struct CpuSampler;
    impl CpuSampler {
        pub fn new() -> Self {
            CpuSampler
        }
        pub fn sample(&mut self) -> f32 {
            0.0
        }
    }
    pub fn memory() -> (u64, u64) {
        (0, 0)
    }
    pub fn disk_free(_p: &str) -> Option<(u64, u64)> {
        None
    }
    pub struct Nvml;
    impl Nvml {
        pub fn load() -> Option<Nvml> {
            None
        }
        pub fn info(&self) -> Option<super::GpuInfo> {
            None
        }
        pub fn processes(&self) -> Vec<(String, u64)> {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampler_reads_real_values() {
        let mut c = imp::CpuSampler::new();
        std::thread::sleep(Duration::from_millis(200));
        let pct = c.sample();
        assert!((0.0..=100.0).contains(&pct));
        let (used, total) = imp::memory();
        assert!(total > 0 && used <= total, "RAM {used}/{total}");
        assert!(imp::disk_free("C:\\Windows").map(|(f, t)| f <= t && t > 0).unwrap_or(false));
        // GPU — опційно (на машинах без NVIDIA просто None)
        if let Some(n) = imp::Nvml::load() {
            let g = n.info().expect("gpu info");
            assert!(g.vram_total > 0 && g.vram_used <= g.vram_total);
            let _ = n.processes();
        }
    }
}
