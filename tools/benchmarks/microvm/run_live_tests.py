import os
import subprocess


LIVE_TESTS = (
    'session::live_microvm_subscription_reaches_ready',
    'session::live_guest_allocation_past_memory_ceiling_is_refused_and_vm_survives',
    'session::live_guest_large_stdout_survives_delayed_reader_in_order',
    'session::live_guest_egress_selected_model_package_and_denials_reach_run_stream',
    'session::live_guest_agent_reads_file_written_by_setup_overlay',
)


def run_live_tests(binary):
    for name in LIVE_TESTS:
        subprocess.run([binary, '--ignored', '--exact', name, '--nocapture'], check=True)


if __name__ == '__main__':
    run_live_tests(os.environ['MICROVM_TEST_BIN'])
