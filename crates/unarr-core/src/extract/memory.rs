//! How much memory an extraction may take: what the process can still get,
//! by the limit of its container when it has one and by the machine.

use std::path::Path;

/// Left for everything else Unarr does meanwhile.
const MARGIN: u64 = 64 * 1024 * 1024;
/// Where the system does not say.
const UNKNOWN: u64 = 512 * 1024 * 1024;

/// The bytes an extraction may use now.
pub(super) fn available() -> u64 {
    available_in(Path::new("/proc"), Path::new("/sys/fs/cgroup"))
}

fn available_in(proc: &Path, cgroup: &Path) -> u64 {
    let machine = std::fs::read_to_string(proc.join("meminfo"))
        .ok()
        .and_then(|info| field(&info, "MemAvailable:"))
        .map(|kb| kb.saturating_mul(1024));
    let groups = std::fs::read_to_string(proc.join("self/cgroup")).unwrap_or_default();
    groups
        .lines()
        .filter_map(|line| group_available(cgroup, line))
        .chain(machine)
        .min()
        .unwrap_or(UNKNOWN)
        .saturating_sub(MARGIN)
}

/// The number after a name, in the files of a name and a number per line.
fn field(text: &str, name: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some(name))
            .then(|| words.next()?.parse().ok())
            .flatten()
    })
}

/// What the limits of a line of `/proc/self/cgroup` (`0::/path` in version
/// 2, `4:memory:/path` in version 1) leave. A limit can be the group's own
/// or one of those above it; inside a container the path is often the
/// host's, and then only the top one is there.
fn group_available(root: &Path, line: &str) -> Option<u64> {
    let mut parts = line.splitn(3, ':').skip(1);
    let (controllers, path) = (parts.next()?, parts.next()?);
    let (root, limit, used, reclaimable) = if controllers.is_empty() {
        (
            root.to_path_buf(),
            "memory.max",
            "memory.current",
            ["inactive_file", "active_file"],
        )
    } else if controllers.split(',').any(|c| c == "memory") {
        (
            root.join("memory"),
            "memory.limit_in_bytes",
            "memory.usage_in_bytes",
            ["total_inactive_file", "total_active_file"],
        )
    } else {
        return None;
    };
    let number = |file: &Path| -> Option<u64> { std::fs::read_to_string(file).ok()?.trim().parse().ok() };
    root.join(path.trim_start_matches('/'))
        .ancestors()
        .take_while(|group| group.starts_with(&root))
        .filter_map(|group| {
            // `max`, no limit, is no number.
            let limit = number(&group.join(limit))?;
            let used = number(&group.join(used))?;
            // Files kept in memory count as used, and are let go when it
            // is needed, those read more than once too.
            let stat = std::fs::read_to_string(group.join("memory.stat")).unwrap_or_default();
            let files: u64 = reclaimable.iter().filter_map(|name| field(&stat, name)).sum();
            let used = used.saturating_sub(files);
            Some(limit.saturating_sub(used))
        })
        .min()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1024 * 1024;

    fn system(test: &str, files: &[(&str, &str)]) -> u64 {
        let root = std::env::temp_dir().join(format!("unarr-memory-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (path, text) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let available = available_in(&root.join("proc"), &root.join("cgroup"));
        let _ = std::fs::remove_dir_all(&root);
        available
    }

    const MACHINE: (&str, &str) = ("proc/meminfo", "MemTotal: 8388608 kB\nMemAvailable: 1048576 kB\n");

    #[test]
    fn the_memory_is_the_machines_without_a_container() {
        assert_eq!(system("machine", &[MACHINE]), 1024 * MB - MARGIN);
        assert_eq!(system("unknown", &[]), UNKNOWN - MARGIN);
    }

    #[test]
    fn the_memory_is_what_the_limit_of_the_container_leaves() {
        let v2 = [
            MACHINE,
            ("proc/self/cgroup", "0::/app/inner\n"),
            ("cgroup/app/inner/memory.max", "max\n"),
            ("cgroup/app/inner/memory.current", "1\n"),
            ("cgroup/app/memory.max", "536870912\n"),
            ("cgroup/app/memory.current", "314572800\n"),
            (
                "cgroup/app/memory.stat",
                "anon 1\ninactive_file 73400320\nactive_file 31457280\n",
            ),
        ];
        assert_eq!(system("v2", &v2), 312 * MB - MARGIN);
        let v1 = [
            MACHINE,
            ("proc/self/cgroup", "5:cpu,cpuacct:/x\n4:memory:/docker/abc\n"),
            // The path is the host's: here the container's group is the top.
            ("cgroup/memory/memory.limit_in_bytes", "268435456\n"),
            ("cgroup/memory/memory.usage_in_bytes", "104857600\n"),
            (
                "cgroup/memory/memory.stat",
                "active_file 1\ntotal_inactive_file 10485760\ntotal_active_file 20971520\n",
            ),
        ];
        assert_eq!(system("v1", &v1), 186 * MB - MARGIN);
    }
}
