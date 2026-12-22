use serde_json::{Value, json};

pub fn process_identity_json(pid: u32) -> String {
    let mut identity: Value = serde_json::from_str(
        &agents::current_process_identity_json().expect("current process identity"),
    )
    .expect("current identity JSON");
    identity["pid"] = pid.into();
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;

        const START_FIELD: usize = 19;
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).expect("process stat");
        let fields = stat.rsplit_once(')').expect("process command").1;
        let start: u64 = fields
            .split_whitespace()
            .nth(START_FIELD)
            .expect("process start field")
            .parse()
            .expect("process start time");
        let executable = std::fs::metadata(format!("/proc/{pid}/exe")).expect("process executable");
        identity["start_time"] = start.into();
        identity["executable"] =
            json!({ "kind": "file", "device": executable.dev(), "inode": executable.ino() });
    }
    #[cfg(target_os = "macos")]
    {
        const MICROS_PER_SECOND: u64 = 1_000_000;
        let raw_pid = i32::try_from(pid).expect("process PID");
        let mut info = unsafe { std::mem::zeroed::<libc::proc_bsdinfo>() };
        let size =
            i32::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).expect("process info size");
        let read = unsafe {
            libc::proc_pidinfo(
                raw_pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                size,
            )
        };
        assert_eq!(read, size);
        assert_eq!(info.pbi_pid, pid);
        let mut usage = unsafe { std::mem::zeroed::<libc::rusage_info_v0>() };
        assert_eq!(
            unsafe {
                libc::proc_pid_rusage(
                    raw_pid,
                    libc::RUSAGE_INFO_V0,
                    (&mut usage as *mut libc::rusage_info_v0).cast(),
                )
            },
            0
        );
        identity["start_time"] =
            (info.pbi_start_tvsec * MICROS_PER_SECOND + info.pbi_start_tvusec).into();
        identity["executable"] = json!({ "kind": "machO", "uuid": usage.ri_uuid });
    }
    let identity = identity.to_string();
    assert!(agents::process_identity_live_json(&identity).expect("live process identity"));
    identity
}
