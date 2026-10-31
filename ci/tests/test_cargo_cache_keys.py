from pathlib import Path
import re
import tomllib
import unittest


SOURCE = Path(__file__).resolve().parents[1] / 'src/index.ts'


class CargoCacheKeyTests(unittest.TestCase):
    def test_frontend_contract_mounts_backend_error_classifications(self):
        source = SOURCE.read_text()
        frontend_tests = re.search(r'^const FRONTEND_TEST_SOURCE = \[(.*)\]$', source, re.MULTILINE)
        self.assertIsNotNone(frontend_tests)
        mounted = re.findall(r"'([^']+)'", frontend_tests.group(1))
        self.assertGreater(len(mounted), 0)
        self.assertIn('crates/shared-errors/src/code.rs', mounted)

    def test_gate_target_keys_are_stable_and_isolated(self):
        source = SOURCE.read_text()
        expected = {
            'CARGO_TARGET_VOLUME': 'default',
            'CARGO_SHARDED_TEST_VOLUME': 'sharded-tests-snapshot-v1',
            'CARGO_GENERATED_TYPES_VOLUME': 'generated-types',
            'CARGO_TAURI_MCP_VOLUME': 'tauri-mcp',
        }
        actual = dict(re.findall(
            r'^const (CARGO_\w+_VOLUME) = `\$\{CARGO_CACHE_PREFIX\}-([^`]+)`$',
            source,
            re.MULTILINE,
        ))
        self.assertGreater(len(actual), 0)
        self.assertEqual(actual, expected)
        self.assertEqual(len(set(actual.values())), len(actual))
        self.assertIn('const RUST_IMAGE = `rust:${RUST_TOOLCHAIN}-bookworm`', source)
        self.assertIn("const CARGO_CACHE_PREFIX = `ngg-cargo-target-${RUST_IMAGE.split('-')[0].replace(':', '-')}`", source)

    def test_package_toolchain_matches_manifest_and_installs_components(self):
        source = SOURCE.read_text()
        toolchain = tomllib.loads((SOURCE.parents[2] / 'rust-toolchain.toml').read_text())
        version = re.search(r"^const RUST_TOOLCHAIN = '([^']+)'$", source, re.MULTILINE)
        self.assertIsNotNone(version)
        self.assertEqual(version.group(1), toolchain['toolchain']['channel'])
        self.assertIn('const RUST_IMAGE = `rust:${RUST_TOOLCHAIN}-bookworm`', source)
        installer = re.search(r'private withInstalledToolchain\(.*?\n  \}', source, re.DOTALL)
        self.assertIsNotNone(installer)
        pin = ".withEnvVariable('RUSTUP_TOOLCHAIN', RUST_TOOLCHAIN)"
        components = toolchain['toolchain']['components']
        self.assertGreater(len(components), 0)
        install = ".withExec(['rustup', 'component', 'add', " + ', '.join(
            f"'{component}'" for component in components
        ) + '])'
        self.assertIn(pin, installer.group())
        self.assertIn(install, installer.group())
        self.assertLess(installer.group().index(pin), installer.group().index(install))
        self.assertLess(installer.group().index(install),
                        installer.group().index(".withExec(['cargo', '--version'])"))

    def test_cross_toolchain_installs_pin_the_toolchain_for_cargo(self):
        lines = SOURCE.read_text().splitlines()
        install = "subprocess.run(['rustup', 'toolchain', 'install'"
        pin = ".withEnvVariable('RUSTUP_TOOLCHAIN', RUST_TOOLCHAIN)"
        sites = [index for index, line in enumerate(lines) if install in line]
        self.assertGreaterEqual(len(sites), 5)
        unpinned = [index + 1 for index in sites if lines[index + 1].strip() != pin]
        self.assertEqual(unpinned, [])

    def test_run_values_never_enter_cache_volume_keys(self):
        source = SOURCE.read_text()
        mounts = re.findall(r'dag\.cacheVolume\(([^)]*)\)', source)
        self.assertGreaterEqual(len(mounts), 10)
        for mount in mounts:
            self.assertNotRegex(mount, r'runId|Date\.now|Math\.random|sourceDigest|LANE_CACHE_BUST')
        self.assertIn('cacheVolume === CARGO_SHARDED_TEST_VOLUME ? { sharing: CacheSharingMode.Locked } : {}', source)
        self.assertIn('.withMountedCache(CARGO_TARGET_PATH, dag.cacheVolume(this.cargoTargetVolume(cacheVolume)), options)', source)
        self.assertIn('return this.cacheSlot ? `${name}-slot-${this.cacheSlot}` : name', source)
        self.assertIn('this.withGnuGateLinker(this.rustToolchainContainer(source, sizing.cargoJobs, CARGO_SHARDED_TEST_VOLUME))', source)
        self.assertIn('this.rustToolchainContainer(source, await this.probedCargoJobs(source, cargoJobs)))', source)
        self.assertIn('CARGO_GENERATED_TYPES_VOLUME)', source)
        self.assertIn('`${DAEMON_CACHE_PREFIX}-${MUSL_LINT_TARGET}-${DAEMON_TEST_CACHE}`', source)
        self.assertIn('`${DAEMON_CACHE_PREFIX}-${target}-${DAEMON_TEST_CACHE}`', source)


if __name__ == '__main__':
    unittest.main()
