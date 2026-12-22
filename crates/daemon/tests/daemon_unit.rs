#![cfg(unix)]
#![allow(dead_code)]

mod config {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/config.rs"));

    mod tests {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/config.rs"));
    }
}

mod owned_runtime {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/owned_runtime.rs"));
}

mod owner_channel {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/owner_channel.rs"));

    mod tests {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/owner_channel.rs"));
    }
}

mod host_transport {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/host_transport.rs"));

    mod tests {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/host_transport.rs"));
    }
}

mod worker_catalog {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/worker_catalog.rs"));

    mod tests {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/worker_catalog.rs"));
    }
}

#[cfg(target_os = "linux")]
mod prepare_bootstrap {
    mod linux {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/prepare_bootstrap_unix.rs"));

        mod tests {
            include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/prepare_bootstrap.rs"));
        }
    }
}

mod owned_runtime_tests {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/owned_runtime.rs"));
}

mod build_window_tick {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/build_window_tick.rs"));

    #[test]
    fn unavailable_host_errors_are_logged_once_until_recovery() {
        let error = shared_errors::Error::AgentRunHostUnavailable {
            reason: shared_errors::RunHostUnavailableReason::InitializationFailed,
        };
        let mut previous = None;
        assert!(!should_log_tick_error(
            &mut previous,
            &shared_errors::Error::AgentRunHostUnavailable {
                reason: shared_errors::RunHostUnavailableReason::Starting,
            }
        ));
        assert!(should_log_tick_error(&mut previous, &error));
        assert!(!should_log_tick_error(&mut previous, &error));
        previous = None;
        assert!(should_log_tick_error(&mut previous, &error));
        assert!(should_log_tick_error(&mut previous, &shared_errors::Error::Cancelled));
        assert!(should_log_tick_error(&mut previous, &error));
    }
}
