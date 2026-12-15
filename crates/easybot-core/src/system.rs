//! 系统信息采集
//!
//! 使用 `sysinfo` crate 获取服务器软硬件信息及性能负载。
//! 所有字段在 Windows 上可能不可用，调用方检查 `Option` 值。

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use sysinfo::{Disks, ProcessesToUpdate, System};

/// 持久化的采样器：sysinfo 的 CPU / 进程 CPU 使用率基于**两次采样的差值**，
/// 每次新建 `System` 只刷新一次会得到恒为 100% 的假值（首次采样无基线）。
struct Sampler {
    sys: System,
    last_refresh: Option<Instant>,
}

fn sampler() -> &'static Mutex<Sampler> {
    static SAMPLER: OnceLock<Mutex<Sampler>> = OnceLock::new();
    SAMPLER.get_or_init(|| {
        Mutex::new(Sampler {
            sys: System::new(),
            last_refresh: None,
        })
    })
}

/// 系统信息快照
#[derive(Debug, Clone, serde::Serialize)]
pub struct SystemInfo {
    pub os: OsInfo,
    pub cpu: CpuInfo,
    pub memory: MemoryInfo,
    pub disk: DiskInfo,
    pub process: ProcessInfo,
    pub binary: BinaryInfo,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct OsInfo {
    pub name: String,
    pub version: String,
    pub hostname: String,
    pub kernel: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CpuInfo {
    pub brand: String,
    pub cores: usize,
    /// CPU 使用率百分比 (0.0–100.0)
    pub usage: f64,
    /// 1 分钟负载均值（Windows 不可用 = None）
    pub load_avg_1: Option<f64>,
    pub load_avg_5: Option<f64>,
    pub load_avg_15: Option<f64>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct MemoryInfo {
    pub total_gb: f64,
    pub used_gb: f64,
    /// 内存使用百分比 (0.0–100.0)
    pub percent: f64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DiskInfo {
    pub total_gb: f64,
    pub used_gb: f64,
    /// 磁盘使用百分比 (0.0–100.0)
    pub percent: f64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ProcessInfo {
    /// 进程内存占用（MB）
    pub memory_mb: f64,
    /// 进程 CPU 占用百分比
    pub cpu_percent: f64,
    /// 进程运行时长（秒）
    pub uptime: u64,
    /// 进程启动时间戳（Unix 秒）
    pub start_time: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct BinaryInfo {
    pub profile: String,
    /// 二进制版本（与 `/health` 的 version 相同；`/system` 需认证，
    /// 因此不受 `api.probe_details` 的收敛影响）
    pub version: String,
}

/// 采集系统信息（首次调用约耗时 200ms：建立 CPU/进程采样基线；之后通常无需等待）
pub fn collect_system_info() -> SystemInfo {
    let mutex = sampler();
    let mut guard = mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let sampler = &mut *guard;
    let pid = sysinfo::get_current_pid().ok();

    // sysinfo 的 CPU 使用率需要两次刷新（间隔 ≥ MINIMUM_CPU_UPDATE_INTERVAL）才有意义。
    // 首次调用：先建立基线（CPU 列表 + 目标进程），等待最小间隔后再采样；
    // 后续调用：距上次刷新不足最小间隔时补足等待，避免拿到未更新的旧值。
    match sampler.last_refresh {
        None => {
            sampler.sys.refresh_cpu_all();
            if let Some(pid) = pid {
                sampler
                    .sys
                    .refresh_processes(ProcessesToUpdate::Some(&[pid]), false);
            }
            std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        }
        Some(last) => {
            if let Some(remaining) =
                sysinfo::MINIMUM_CPU_UPDATE_INTERVAL.checked_sub(last.elapsed())
            {
                std::thread::sleep(remaining);
            }
        }
    }
    let sys = &mut sampler.sys;
    sys.refresh_cpu_all();
    if let Some(pid) = pid {
        sys.refresh_processes(ProcessesToUpdate::Some(&[pid]), false);
    }
    sampler.last_refresh = Some(Instant::now());

    // CPU
    let cpu_cores = System::physical_core_count().unwrap_or(sys.cpus().len());
    let cpu_brand = if !sys.cpus().is_empty() {
        sys.cpus()[0].brand().to_string()
    } else {
        "Unknown".to_string()
    };
    let cpu_usage = sys.global_cpu_usage().clamp(0.0, 100.0) as f64;

    // 负载均值（Windows 不可用）
    let load_avg = System::load_average();
    let load_avg_1 = if load_avg.one > 0.0 {
        Some(load_avg.one)
    } else {
        None
    };
    let load_avg_5 = if load_avg.five > 0.0 {
        Some(load_avg.five)
    } else {
        None
    };
    let load_avg_15 = if load_avg.fifteen > 0.0 {
        Some(load_avg.fifteen)
    } else {
        None
    };

    // 内存
    sys.refresh_memory();
    let total_mem = sys.total_memory();
    let used_mem = sys.used_memory();
    let mem_percent = if total_mem > 0 {
        (used_mem as f64 / total_mem as f64) * 100.0
    } else {
        0.0
    };

    // 磁盘：取容量最大的分区（即主磁盘，自动跳过 /proc 等虚拟分区且避免 APFS 重复计数）
    let disks = Disks::new_with_refreshed_list();
    let (disk_total, disk_used) = disks
        .iter()
        .max_by_key(|d| d.total_space())
        .map(|d| {
            let used = d.total_space().saturating_sub(d.available_space());
            (d.total_space(), used)
        })
        .unwrap_or((0, 0));
    let disk_percent = if disk_total > 0 {
        (disk_used as f64 / disk_total as f64) * 100.0
    } else {
        0.0
    };

    // 进程信息（已在上面完成 CPU/进程采样）
    let (proc_mem, proc_cpu, proc_uptime, proc_start) = if let Some(pid) = pid {
        if let Some(process) = sys.process(pid) {
            let mem = process.memory() as f64 / (1024.0 * 1024.0);
            // sysinfo 进程 CPU 以单核为 100%（多核可 >100）；换算为整机占比 0–100%
            let cpu = (process.cpu_usage() / cpu_cores.max(1) as f32).clamp(0.0, 100.0) as f64;
            let run_time = process.run_time();
            let start_time = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
                - run_time;
            (mem, cpu, run_time, start_time)
        } else {
            (0.0, 0.0, 0, 0)
        }
    } else {
        (0.0, 0.0, 0, 0)
    };

    // OS 展示：sysinfo 的 name 与 long_os_version 在 Windows 上会重复前缀
    // （"Windows" + "Windows 11 Home" → 前端拼成 "Windows Windows 11 Home"）。
    let os_name = System::name().unwrap_or_else(|| "Unknown".into());
    let raw_version = System::long_os_version().unwrap_or_else(|| "Unknown".into());
    let os_version = normalize_os_version(&os_name, &raw_version);

    SystemInfo {
        os: OsInfo {
            name: os_name,
            version: os_version,
            hostname: System::host_name().unwrap_or_else(|| "Unknown".into()),
            kernel: System::kernel_version(),
        },
        cpu: CpuInfo {
            brand: cpu_brand,
            cores: cpu_cores,
            usage: cpu_usage,
            load_avg_1,
            load_avg_5,
            load_avg_15,
        },
        memory: MemoryInfo {
            total_gb: (total_mem as f64) / (1024.0 * 1024.0 * 1024.0),
            used_gb: (used_mem as f64) / (1024.0 * 1024.0 * 1024.0),
            percent: mem_percent,
        },
        disk: DiskInfo {
            total_gb: (disk_total as f64) / (1024.0 * 1024.0 * 1024.0),
            used_gb: (disk_used as f64) / (1024.0 * 1024.0 * 1024.0),
            percent: disk_percent,
        },
        process: ProcessInfo {
            memory_mb: proc_mem,
            cpu_percent: proc_cpu,
            uptime: Duration::from_secs(proc_uptime).as_secs(),
            start_time: proc_start,
        },
        binary: BinaryInfo {
            profile: if cfg!(debug_assertions) {
                "debug".into()
            } else {
                "release".into()
            },
            version: env!("CARGO_PKG_VERSION").to_string(),
        },
    }
}

/// 去掉 `long_os_version` 与 `name` 重复的前缀（如 "Windows 11 Home" + "Windows" → "11 Home"）。
fn normalize_os_version(name: &str, version: &str) -> String {
    let stripped = version
        .strip_prefix(name)
        .map(str::trim_start)
        .filter(|rest| !rest.is_empty());
    stripped.unwrap_or(version).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_os_version_removes_duplicate_prefix() {
        assert_eq!(
            normalize_os_version("Windows", "Windows 11 Home"),
            "11 Home"
        );
        assert_eq!(
            normalize_os_version("Linux", "Ubuntu 24.04"),
            "Ubuntu 24.04"
        );
        assert_eq!(normalize_os_version("Windows", "Windows"), "Windows");
    }

    #[test]
    fn collect_system_info_returns_plausible_cpu_and_process_usage() {
        // 第一次调用建立基线（等待 200ms 最小采样间隔）
        let first = collect_system_info();
        assert!(
            (0.0..=100.0).contains(&first.cpu.usage),
            "cpu.usage out of range: {}",
            first.cpu.usage
        );
        // 连续第二次调用（不足最小间隔时应补足等待），仍应是合法值
        let second = collect_system_info();
        assert!((0.0..=100.0).contains(&second.cpu.usage));
        assert!(
            (0.0..=100.0).contains(&second.process.cpu_percent),
            "process.cpu_percent out of range: {}",
            second.process.cpu_percent
        );
        assert!(second.memory.total_gb > 0.0);
        assert!(second.disk.total_gb > 0.0);
        // 不再出现 "Windows Windows ..." 重复演示前缀
        assert!(
            !format!("{} {}", second.os.name, second.os.version).contains("Windows Windows"),
            "duplicated OS name: {} {}",
            second.os.name,
            second.os.version
        );
    }
}
