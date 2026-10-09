import os
import subprocess


LIVE_TESTS = (
    'session::live_guest_egress_selected_model_package_and_denials_reach_run_stream',
    'session::live_microvm_measurement',
)


def run_live_tests(binary):
    for name in LIVE_TESTS:
        subprocess.run([binary, '--ignored', '--exact', name, '--nocapture'], check=True)


if __name__ == '__main__':
    run_live_tests(os.environ['MICROVM_TEST_BIN'])
