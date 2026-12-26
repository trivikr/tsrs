use std::num::NonZero;
use std::process::Command;

use tsrs_core::cores::{available_cores, count_available_cores};

fn hardware_threads() -> usize {
    std::thread::available_parallelism().map_or(1, NonZero::get)
}

#[test]
fn cores_are_at_least_one_and_at_most_the_hardware_threads() {
    let cores = count_available_cores();
    assert!(
        (1..=hardware_threads()).contains(&cores),
        "{cores} cores, {} threads",
        hardware_threads()
    );
    assert_eq!(available_cores(), cores);
}

const CHILD: &str = "TSRS_CORES_TEST_EXPECT";

/// On Linux with SMT, a process pinned to the two hardware threads of one core sees two threads and one core, and one
/// pinned to one thread of each of two cores sees two cores. Skipped without SMT or `taskset`.
#[test]
fn hardware_threads_of_one_core_count_once() {
    if let Ok(expected) = std::env::var(CHILD) {
        assert_eq!(hardware_threads(), 2);
        assert_eq!(count_available_cores(), expected.parse::<usize>().unwrap());
        return;
    }
    if !cfg!(target_os = "linux") {
        return;
    }
    let Some(siblings) = cpu0_siblings() else { return };
    let Some(&sibling) = siblings.iter().find(|&&cpu| cpu != 0) else { return };
    let Some(other_core) = (1..hardware_threads()).find(|cpu| !siblings.contains(cpu)) else {
        return;
    };
    for (cpus, expected) in [(format!("0,{sibling}"), 1), (format!("0,{other_core}"), 2)] {
        let output = Command::new("taskset")
            .args(["-c", &cpus])
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", "cores_test::hardware_threads_of_one_core_count_once", "--nocapture"])
            .env(CHILD, expected.to_string())
            .output();
        let Ok(output) = output else { return };
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "taskset -c {cpus}: {stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(stdout.contains("1 passed;"), "taskset -c {cpus} must run the case:\n{stdout}");
    }
}

// The CPUs that share cpu0's core, from sysfs ("0,8" or "0-1").
fn cpu0_siblings() -> Option<Vec<usize>> {
    let list = std::fs::read_to_string("/sys/devices/system/cpu/cpu0/topology/core_cpus_list")
        .or_else(|_| {
            std::fs::read_to_string("/sys/devices/system/cpu/cpu0/topology/thread_siblings_list")
        })
        .ok()?;
    let mut cpus = Vec::new();
    for part in list.trim().split(',') {
        match part.split_once('-') {
            Some((first, last)) => cpus.extend(first.parse::<usize>().ok()?..=last.parse().ok()?),
            None => cpus.push(part.parse().ok()?),
        }
    }
    (cpus.len() > 1).then_some(cpus)
}
