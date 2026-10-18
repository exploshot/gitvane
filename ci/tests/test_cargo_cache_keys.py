from pathlib import Path
import re
import tomllib
import unittest


SOURCE = Path(__file__).resolve().parents[1] / 'src/index.ts'


class CargoCacheKeyTests(unittest.TestCase):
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

    def test_package_toolchain_matches_manifest_and_subprocesses(self):
        source = SOURCE.read_text()
        toolchain = tomllib.loads((SOURCE.parents[2] / 'rust-toolchain.toml').read_text())
        version = re.search(r"^const RUST_TOOLCHAIN = '([^']+)'$", source, re.MULTILINE)
        self.assertIsNotNone(version)
        self.assertEqual(version.group(1), toolchain['toolchain']['channel'])
        self.assertIn('const RUST_IMAGE = `rust:${RUST_TOOLCHAIN}-bookworm`', source)
        installer = re.search(r'private withInstalledToolchain\(.*?\n  \}', source, re.DOTALL)
        self.assertIsNotNone(installer)
        pin = ".withEnvVariable('RUSTUP_TOOLCHAIN', RUST_TOOLCHAIN)"
        self.assertIn(pin, installer.group())
        self.assertLess(installer.group().index(pin),
                        installer.group().index(".withExec(['cargo', '--version'])"))
        install = re.search(
            r"\.withExec\(\['rustup', 'toolchain', 'install', RUST_TOOLCHAIN, '--profile', '([^']+)'\]\)",
            installer.group(),
        )
        self.assertIsNotNone(install)
        self.assertEqual(install.group(1), toolchain['toolchain']['profile'])
        components = re.search(
            r"\.withExec\(\['rustup', 'component', 'add', (.*?)'--toolchain', RUST_TOOLCHAIN\]\)",
            installer.group(),
        )
        self.assertIsNotNone(components)
        self.assertGreater(len(toolchain['toolchain']['components']), 0)
        self.assertEqual(re.findall(r"'([^']+)'", components.group(1)),
                         toolchain['toolchain']['components'])
        self.assertLess(installer.group().index(pin), install.start())
        self.assertLess(install.end(), components.start())
        self.assertLess(components.end(),
                        installer.group().index(".withExec(['cargo', '--version'])"))

    def test_run_values_never_enter_cache_volume_keys(self):
        source = SOURCE.read_text()
        mounts = re.findall(r'dag\.cacheVolume\(([^)]*)\)', source)
        self.assertGreaterEqual(len(mounts), 10)
        for mount in mounts:
            self.assertNotRegex(mount, r'runId|Date\.now|Math\.random|sourceDigest|LANE_CACHE_BUST')
        self.assertIn('cacheVolume === CARGO_SHARDED_TEST_VOLUME ? { sharing: CacheSharingMode.Locked } : {}', source)
        self.assertIn('.withMountedCache(CARGO_TARGET_PATH, dag.cacheVolume(cacheVolume), options)', source)
        self.assertIn('this.withGnuGateLinker(this.rustToolchainContainer(source, sizing.cargoJobs, CARGO_SHARDED_TEST_VOLUME))', source)
        self.assertIn('this.rustToolchainContainer(source, await this.probedCargoJobs(source, cargoJobs)))', source)
        self.assertIn('CARGO_GENERATED_TYPES_VOLUME)', source)
        self.assertIn('`${DAEMON_CACHE_PREFIX}-${MUSL_LINT_TARGET}-${DAEMON_TEST_CACHE}`', source)
        self.assertIn('`${DAEMON_CACHE_PREFIX}-${target}-${DAEMON_TEST_CACHE}`', source)


if __name__ == '__main__':
    unittest.main()
