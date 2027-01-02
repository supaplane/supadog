//! Quick readings for live graphs: every core, memory, network and disk space. Reads kernel
//! counters directly, so it can run every couple of seconds without starting any process.

use std::collections::HashMap;
use std::time::Instant;

use crate::collector::cpu_usage_between;

/// One reading. A field is `None` where the system would not say.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pulse {
    /// Busy share of all cores together, 0 to 100.
    pub cpu_pct: Option<f32>,
    /// Busy share of each core, 0 to 100.
    pub cores: Vec<f32>,
    pub free_pct: Option<f32>,
    pub swap_gb: Option<f32>,
    pub load: f32,
    /// Bytes per second over physical network interfaces.
    pub down: Option<f32>,
    pub up: Option<f32>,
    pub disk_free_gb: Option<f32>,
    pub disk_total_gb: Option<f32>,
}

type Ticks = [u32; 4];
/// Bytes received and sent, per interface.
type Traffic = HashMap<String, (u64, u64)>;

/// Remembers the previous counters, since CPU and network use are differences over time.
#[derive(Default)]
pub struct Sampler {
    cores: Vec<Ticks>,
    traffic: Option<(Traffic, Instant)>,
}

impl Sampler {
    pub fn new() -> Self {
        let mut sampler = Self::default();
        sampler.sample();
        sampler
    }

    /// Read now. CPU and network use cover the time since the previous call.
    pub fn sample(&mut self) -> Pulse {
        let after = core_ticks();
        let cores = busy_cores(&self.cores, &after);
        self.cores = after;

        let traffic = network_totals();
        let now = Instant::now();
        let rate = self.traffic.as_ref().and_then(|(before, at)| {
            let seconds = (now - *at).as_secs_f64();
            (seconds > 0.05).then(|| network_rate(before, &traffic, seconds))
        });
        self.traffic = Some((traffic, now));

        let disk = disk_space();
        Pulse {
            cpu_pct: (!cores.is_empty()).then(|| cores.iter().sum::<f32>() / cores.len() as f32),
            cores,
            free_pct: free_memory(),
            swap_gb: swap_used(),
            load: crate::collector::loadavg().0 as f32,
            down: rate.map(|r| r.0),
            up: rate.map(|r| r.1),
            disk_free_gb: disk.map(|d| d.0),
            disk_total_gb: disk.map(|d| d.1),
        }
    }
}

/// Empty until there are two readings with the same number of cores.
fn busy_cores(before: &[Ticks], after: &[Ticks]) -> Vec<f32> {
    if before.len() != after.len() {
        return Vec::new();
    }
    before
        .iter()
        .zip(after)
        .map(|(a, b)| cpu_usage_between(*a, *b).map_or(0.0, |(used, _, _)| used as f32))
        .collect()
}

/// Virtual interfaces (VPN, Docker, loopback) carry bytes already counted on a physical one.
fn is_physical(name: &str) -> bool {
    ["en", "eth", "wl", "ww", "usb"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

fn network_rate(before: &Traffic, after: &Traffic, seconds: f64) -> (f32, f32) {
    let mut total = (0u64, 0u64);
    for (name, now) in after {
        let Some(then) = before.get(name) else {
            continue;
        };
        total.0 += counted(then.0, now.0);
        total.1 += counted(then.1, now.1);
    }
    (
        (total.0 as f64 / seconds) as f32,
        (total.1 as f64 / seconds) as f32,
    )
}

/// Growth of a counter that is 32 bits wide on macOS. A restarted interface counts as no growth.
fn counted(before: u64, after: u64) -> u64 {
    if after >= before {
        return after - before;
    }
    let wrapped = (after as u32).wrapping_sub(before as u32) as u64;
    if before <= u32::MAX as u64 && wrapped < 1 << 31 {
        wrapped
    } else {
        0
    }
}

#[cfg(unix)]
fn disk_space() -> Option<(f32, f32)> {
    let home = std::ffi::CString::new(crate::util::home_dir().to_str()?).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    if unsafe { libc::statvfs(home.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return None;
    }
    let stat = unsafe { stat.assume_init() };
    let gb = |blocks: u64| (blocks as f64 * stat.f_frsize as f64 / 1_073_741_824.0) as f32;
    Some((gb(stat.f_bavail as u64), gb(stat.f_blocks as u64)))
}

#[cfg(not(unix))]
fn disk_space() -> Option<(f32, f32)> {
    None
}

#[cfg(target_os = "macos")]
use macos::{core_ticks, free_memory, network_totals, swap_used};

#[cfg(target_os = "macos")]
mod macos {
    use super::{Ticks, Traffic, is_physical};
    use std::ffi::CStr;

    // libc marks its Mach functions as deprecated in favor of a crate we have no other use for.
    unsafe extern "C" {
        fn mach_host_self() -> u32;
        static mach_task_self_: u32;
        fn host_processor_info(
            host: u32,
            flavor: i32,
            count: *mut u32,
            info: *mut *mut i32,
            info_count: *mut u32,
        ) -> i32;
        fn vm_deallocate(task: u32, address: usize, size: usize) -> i32;
    }

    pub fn core_ticks() -> Vec<Ticks> {
        const PROCESSOR_CPU_LOAD_INFO: i32 = 2;
        let (mut cores, mut info, mut len) = (0u32, std::ptr::null_mut::<i32>(), 0u32);
        unsafe {
            let rc = host_processor_info(
                mach_host_self(),
                PROCESSOR_CPU_LOAD_INFO,
                &mut cores,
                &mut info,
                &mut len,
            );
            if rc != 0 || info.is_null() {
                return Vec::new();
            }
            let ticks = std::slice::from_raw_parts(info as *const u32, len as usize)
                .as_chunks::<4>()
                .0
                .iter()
                .take(cores as usize)
                .copied()
                .collect();
            vm_deallocate(mach_task_self_, info as usize, len as usize * 4);
            ticks
        }
    }

    /// Read a fixed-size value by name. `T` must be plain old data.
    fn sysctl<T>(name: &CStr) -> Option<T> {
        let mut value = std::mem::MaybeUninit::<T>::zeroed();
        let mut size = std::mem::size_of::<T>();
        let rc = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                value.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        (rc == 0 && size == std::mem::size_of::<T>()).then(|| unsafe { value.assume_init() })
    }

    pub fn free_memory() -> Option<f32> {
        sysctl::<i32>(c"kern.memorystatus_level").map(|v| v as f32)
    }

    pub fn swap_used() -> Option<f32> {
        sysctl::<libc::xsw_usage>(c"vm.swapusage")
            .map(|s| (s.xsu_used as f64 / 1_073_741_824.0) as f32)
    }

    pub fn network_totals() -> Traffic {
        let mut totals = Traffic::new();
        let mut list = std::ptr::null_mut::<libc::ifaddrs>();
        unsafe {
            if libc::getifaddrs(&mut list) != 0 {
                return totals;
            }
            let mut next = list;
            while let Some(entry) = next.as_ref() {
                next = entry.ifa_next;
                let is_link = entry
                    .ifa_addr
                    .as_ref()
                    .is_some_and(|a| a.sa_family as i32 == libc::AF_LINK);
                let name = CStr::from_ptr(entry.ifa_name).to_string_lossy();
                if !is_link || entry.ifa_data.is_null() || !is_physical(&name) {
                    continue;
                }
                let data = &*entry.ifa_data.cast::<libc::if_data>();
                totals.insert(
                    name.into_owned(),
                    (data.ifi_ibytes as u64, data.ifi_obytes as u64),
                );
            }
            libc::freeifaddrs(list);
        }
        totals
    }
}

#[cfg(not(target_os = "macos"))]
fn core_ticks() -> Vec<Ticks> {
    parse_core_ticks(&std::fs::read_to_string("/proc/stat").unwrap_or_default())
}

#[cfg(not(target_os = "macos"))]
fn network_totals() -> Traffic {
    parse_net_dev(&std::fs::read_to_string("/proc/net/dev").unwrap_or_default())
}

#[cfg(not(target_os = "macos"))]
fn meminfo(key: &str) -> Option<i64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    crate::collector::parse_linux_meminfo(&text)
        .get(key)
        .copied()
}

#[cfg(not(target_os = "macos"))]
fn free_memory() -> Option<f32> {
    let total = meminfo("MemTotal").filter(|t| *t > 0)?;
    Some((meminfo("MemAvailable")? as f64 / total as f64 * 100.0) as f32)
}

#[cfg(not(target_os = "macos"))]
fn swap_used() -> Option<f32> {
    let used = meminfo("SwapTotal")? - meminfo("SwapFree")?;
    Some((used as f64 / 1_073_741_824.0) as f32)
}

/// The `cpu0`, `cpu1`… lines of `/proc/stat`.
#[cfg(any(test, not(target_os = "macos")))]
fn parse_core_ticks(text: &str) -> Vec<Ticks> {
    text.lines()
        .filter(|l| l.starts_with("cpu") && !l.starts_with("cpu "))
        .filter_map(|l| {
            let numbers = l.split_once(' ')?.1;
            crate::collector::parse_proc_stat(&format!("cpu {numbers}"))
        })
        .collect()
}

#[cfg(any(test, not(target_os = "macos")))]
fn parse_net_dev(text: &str) -> Traffic {
    text.lines()
        .filter_map(|line| {
            let (name, rest) = line.split_once(':')?;
            let name = name.trim();
            let n: Vec<u64> = rest
                .split_whitespace()
                .filter_map(|v| v.parse().ok())
                .collect();
            (is_physical(name) && n.len() > 8).then(|| (name.to_string(), (n[0], n[8])))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_core_is_measured_on_its_own() {
        let before = [[100, 0, 100, 0], [50, 0, 50, 0]];
        let after = [[200, 0, 100, 0], [50, 0, 150, 0]];
        assert_eq!(busy_cores(&before, &after), vec![100.0, 0.0]);
        assert!(busy_cores(&[], &after).is_empty(), "needs two readings");
    }

    #[test]
    fn linux_core_lines() {
        let text = "cpu  9 9 9 9\ncpu0 10 2 5 100 20 1 1 0 0 0\ncpu1 1 1 1 1\nintr 5\n";
        assert_eq!(parse_core_ticks(text), vec![[10, 7, 120, 2], [1, 1, 1, 1]]);
    }

    #[test]
    fn network_counts_physical_interfaces_once() {
        let text = "Inter-| Receive\n face |bytes\n    lo: 9 0 0 0 0 0 0 0 9 0\n  eth0: 1000 1 0 0 0 0 0 0 500 1 0\n docker0: 7 0 0 0 0 0 0 0 7 0\n";
        let before = parse_net_dev(text);
        assert_eq!(before.len(), 1);
        let after = Traffic::from([("eth0".to_string(), (3000, 1500))]);
        assert_eq!(network_rate(&before, &after, 2.0), (1000.0, 500.0));
    }

    #[test]
    fn network_counters_may_wrap_or_restart() {
        assert_eq!(counted(u32::MAX as u64 - 9, 40), 50);
        assert_eq!(counted(3_000_000_000, 100), 1_294_967_396);
        assert_eq!(counted(1_000_000, 100), 0, "interface restarted");
    }

    #[test]
    fn reads_this_machine() {
        let mut sampler = Sampler::new();
        std::thread::sleep(std::time::Duration::from_millis(120));
        let pulse = sampler.sample();
        let cores = std::thread::available_parallelism().unwrap().get();
        assert!(pulse.cores.len() >= cores, "{pulse:?}");
        assert!(pulse.cores.iter().all(|c| (0.0..=100.0).contains(c)));
        assert!((0.0..=100.0).contains(&pulse.cpu_pct.unwrap()));
        assert!((0.0..=100.0).contains(&pulse.free_pct.unwrap()));
        assert!(pulse.disk_free_gb.unwrap() <= pulse.disk_total_gb.unwrap());
        assert!(pulse.down.unwrap() >= 0.0);
    }
}
