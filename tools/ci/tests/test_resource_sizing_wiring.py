from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[3]
SOURCE = ROOT / 'ci/src/index.ts'
MAKEFILE = ROOT / 'Makefile'


class ResourceSizingWiringTests(unittest.TestCase):
    def method(self, source, name):
        match = re.search(rf'^  (?:private )?(?:async )?{name}\(', source, re.MULTILINE)
        self.assertIsNotNone(match, name)
        end = source.find('\n  @func()', match.end())
        self.assertGreater(end, match.end(), name)
        return source[match.start():end]

    def func_bodies(self, source):
        starts = list(re.finditer(r'^  @func\(\)\n  (?:async )?(\w+)\(', source, re.MULTILINE))
        self.assertGreater(len(starts), 0)
        bodies = {}
        for match in starts:
            end = source.find('\n  }\n', match.end())
            self.assertGreater(end, match.end(), match.group(1))
            body = source[match.start():end]
            delegated = re.search(rf'return this\.{match.group(1)}Body\(', body)
            if delegated:
                body_start = source.find(f'  private async {match.group(1)}Body(')
                self.assertGreaterEqual(body_start, 0, match.group(1))
                body_end = source.find('\n  }\n', body_start)
                self.assertGreater(body_end, body_start, match.group(1))
                body += source[body_start:body_end]
            bodies[match.group(1)] = body
        return bodies

    RELEASE_PROFILE_LITERALS = ('--release', 'bench', 'release', 'daemon-release')

    def release_profile_constants(self, source):
        starts = list(re.finditer(
            r'^(?:export\s+)?const\s+(\w+)(?:\s*:[^=\n]+)?\s*=',
            source,
            re.MULTILINE,
        ))
        declarations = {}
        for index, match in enumerate(starts):
            end = starts[index + 1].start() if index + 1 < len(starts) else len(source)
            tokens = re.findall(r"'[^']*'|\"[^\"]*\"|`[^`]*`|\b[A-Za-z_$][\w$]*\b",
                                source[match.end():end])
            declarations[match.group(1)] = {
                'literals': {token[1:-1] for token in tokens
                             if token[:1] in "'\"`"},
                'references': {token for token in tokens
                               if token[:1] not in "'\"`"},
            }
        marked = {name for name, value in declarations.items()
                  if value['literals'].intersection(self.RELEASE_PROFILE_LITERALS)}
        changed = True
        while changed:
            referenced = {name for name, value in declarations.items()
                          if value['references'].intersection(marked)}
            expanded = marked | referenced
            changed = expanded != marked
            marked = expanded
        return marked

    def release_profile_marker(self, source):
        alternatives = [f"'{value}'" for value in self.RELEASE_PROFILE_LITERALS]
        alternatives += [rf'\b{name}\b' for name in sorted(self.release_profile_constants(source))]
        return re.compile('|'.join(alternatives))

    def release_profile_functions(self, source):
        marker = self.release_profile_marker(source)
        return {name: body for name, body in self.func_bodies(source).items()
                if marker.search(body)}

    def test_release_marker_follows_constants_carrying_release_flags(self):
        fixture = (
            "const RELEASE_FLAG = '--release'\n"
            "export const BENCH_VERB: string = 'bench'\n"
            "const PACKAGE_FLAGS = [\n"
            "  '-p',\n"
            "  'release',\n"
            "]\n"
            "const BUILD_FLAGS = PACKAGE_FLAGS\n"
            "const UNRELATED = 'debug'\n"
        )
        self.assertEqual(self.release_profile_constants(fixture),
                         {'RELEASE_FLAG', 'BENCH_VERB', 'PACKAGE_FLAGS', 'BUILD_FLAGS'})
        marker = self.release_profile_marker(fixture)
        for body in ["['build', RELEASE_FLAG]", "[BENCH_VERB]", "BUILD_FLAGS", "['--release']"]:
            self.assertIsNotNone(marker.search(body), body)
        self.assertIsNone(marker.search("['build', UNRELATED]"))

    def test_all_cargo_container_paths_receive_probed_jobs(self):
        source = SOURCE.read_text()
        for constructor in ['rustToolchainContainer', 'muslContainer']:
            body = self.method(source, constructor)
            self.assertIn(".withEnvVariable('CARGO_BUILD_JOBS', String(cargoJobs))", body)
        for constructor in ['rustToolchainContainer', 'muslContainer',
                            'frontendContainer', 'rawGeneratedTypes']:
            self.assertNotIn(f'this.{constructor}(source)', source)
        body = self.method(source, 'cliBuild')
        self.assertIn('await this.probedCargoJobs(source)', body)
        self.assertIn(".withEnvVariable('CARGO_BUILD_JOBS', String(cargoJobs))", body)
        self.assertIn(".withEnvVariable('CARGO_BUILD_JOBS', String(cargoJobs))",
                      self.method(source, 'macosCrossToolchain'))
        for name in ['tauriMacosExperimentalBuild', 'gpuiMacosReleaseBinary']:
            self.assertIn('this.macosCrossToolchain(source, macosSdk, cargoJobs, target)',
                          self.method(source, name))
        for name in ['cliBuildLinux', 'clippy', 'test']:
            self.assertIn('await this.probedCargoJobs(source)', self.method(source, name))
        for name in ['vitest', 'typecheck']:
            self.assertIn('await this.probedCargoJobs(source, cargoJobs)', self.method(source, name))

    def test_vitest_lane_prints_json_failure_summary_before_preserving_exit_status(self):
        source = SOURCE.read_text()
        body = self.method(source, 'vitestBody')
        self.assertIn("--reporter=default --reporter=json", body)
        self.assertIn('VITEST_FAILURE_REPORT', body)
        self.assertIn('VITEST_FAILURE_SUMMARY', body)
        self.assertIn('exit "$vitest_status"', body)

    def test_release_lto_paths_use_the_release_job_sizing(self):
        source = SOURCE.read_text()
        release_helper = self.method(source, 'probedReleaseCargoJobs')
        self.assertIn('sizeReleaseBuild(await this.engineCapacity(source))', release_helper)
        release_only = ['daemonBuild', 'daemonMacosBuild', 'gpuiMacosReleaseBinary', 'gpuiLinuxReleaseBinary', 'tauriLinuxBundle',
                        'restackRenameMeasurement', 'restackRepresentativeMeasurement',
                        'historyIndexRangeBenchmark']
        profile_split = 'await (qaMcp ? this.probedCargoJobs(source) : this.probedReleaseCargoJobs(source))'
        profile_split_names = ['tauriBuild', 'tauriMacosExperimentalBuild']
        mixed_profile_names = ['verify']
        derived = self.release_profile_functions(source)
        self.assertGreater(len(derived), 0)
        self.assertEqual(set(derived), set(release_only) | set(profile_split_names) | set(mixed_profile_names))
        for name, body in derived.items():
            self.assertIn('this.probedReleaseCargoJobs(source)', body, name)
            self.assertNotIn('DAEMON_TEST_PROFILE', body, name)
            self.assertNotIn('release-test', body, name)
            remainder = body.replace(profile_split, '') if name in profile_split_names else body
            self.assertNotIn('probedCargoJobs', remainder, name)
        for name in profile_split_names:
            self.assertIn(profile_split, derived[name], name)
        verify = derived['verify']
        release_jobs = ".withEnvVariable('CARGO_BUILD_JOBS', String(releaseJobs))"
        self.assertIn('const releaseJobs = await this.probedReleaseCargoJobs(source)', verify)
        self.assertLess(verify.index('debug_override_embeds_and_fetches_dev_pins'),
                        verify.index(release_jobs))
        self.assertLess(verify.index(release_jobs),
                        verify.index('release_build_ignores_invalid_dev_override'))
        debug_cargo = {name: body for name, body in self.func_bodies(source).items()
                       if name not in derived and 'probedCargoJobs' in body}
        self.assertGreater(len(debug_cargo), 0)
        for name in ['cliBuild', 'cliBuildLinux', 'tauriWdio']:
            self.assertIn(name, debug_cargo)
        for name, body in debug_cargo.items():
            self.assertNotIn('probedReleaseCargoJobs', body, name)
        sizing = (ROOT / 'ci/src/resource-sizing.ts').read_text()
        self.assertIn('const RELEASE_LTO_JOB_PEAK_MEMORY_BUDGET_BYTES = 4 * GIB', sizing)
        self.assertEqual(sizing.count('RELEASE_LTO_JOB_PEAK_MEMORY_BUDGET_BYTES'), 2)

    def test_daemon_build_functions_run_no_cargo_tests(self):
        source = SOURCE.read_text()
        build_functions = {
            name: body for name, body in self.func_bodies(source).items()
            if name in {'daemonBuild', 'daemonMacosBuild'}
        }
        self.assertGreater(len(build_functions), 0)
        self.assertEqual(set(build_functions), {'daemonBuild', 'daemonMacosBuild'})
        for name, body in build_functions.items():
            self.assertNotIn("'test'", body, name)
            self.assertNotIn('LANE_POPULATION', body, name)
            self.assertNotIn('--tests', body, name)
            self.assertIn('this.probedReleaseCargoJobs(source)', body, name)
        snapshot_verbs = re.findall(
            r'\.withExec\(\[\.\.\.CARGO_SNAPSHOT, ([^,]+)', build_functions['daemonBuild'])
        self.assertGreater(len(snapshot_verbs), 0)
        self.assertEqual(snapshot_verbs, ["cross ? 'zigbuild' : 'build'"])
        linux_build = build_functions['daemonBuild']
        self.assertEqual(linux_build.count("'--profile', DAEMON_RELEASE_PROFILE"), 1)
        self.assertEqual(linux_build.count("'--profile', profile"), 1)
        self.assertIn('const profile = devGuestPins === undefined ? DAEMON_RELEASE_PROFILE : DAEMON_DEV_PROFILE',
                      linux_build)
        self.assertIn('const output = devGuestPins === undefined ? DAEMON_RELEASE_PROFILE : DAEMON_DEV_OUTPUT',
                      linux_build)
        self.assertIn('const buildOutput = `${CARGO_TARGET_PATH}/${target}/${output}`', linux_build)
        self.assertIn('`${buildOutput}/${DAEMON_BINARY}`', linux_build)
        self.assertNotIn('CARGO_SNAPSHOT', build_functions['daemonMacosBuild'])
        macos_build = build_functions['daemonMacosBuild']
        self.assertEqual(macos_build.count("'--profile', profile"), 2)
        self.assertIn('const profile = devGuestPins === undefined ? DAEMON_RELEASE_PROFILE : DAEMON_DEV_PROFILE',
                      macos_build)
        self.assertIn('const output = devGuestPins === undefined ? DAEMON_RELEASE_PROFILE : DAEMON_DEV_OUTPUT',
                      macos_build)
        self.assertIn(".withEnvVariable(DEV_GUEST_IMAGE_PINS_VARIABLE, DAEMON_DEV_GUEST_PINS_PATH)", macos_build)
        self.assertIn("const DAEMON_DEV_PROFILE = 'dev'", source)
        self.assertIn("['CARGO_PROFILE_DEV_OPT_LEVEL', '2'], ['CARGO_PROFILE_DEV_DEBUG', '0'], ['CARGO_PROFILE_DEV_STRIP', 'symbols']", source)
        self.assertIn('DAEMON_DEV_PROFILE_OVERRIDES.reduce(', macos_build)
        self.assertIn("const DAEMON_DEV_OUTPUT = 'debug'", source)
        self.assertIn("const DEV_GUEST_IMAGE_PINS_VARIABLE = 'GITVANE_DEV_GUEST_IMAGE_PINS'", source)
        self.assertNotIn("'--release'", macos_build)
        self.assertIn('target/${DAEMON_MACOS_TARGET}/${output}/${DAEMON_BINARY}', macos_build)
        self.assertIn('target/${output}/verify_daemon_bundle', macos_build)
        self.assertIn('target/${output}/${DAEMON_BINARY}', macos_build)
        makefile = (ROOT / 'Makefile').read_text()
        dev_pins_argument = '$(if $(DAEMON_DEV_GUEST_PINS),--dev-guest-pins="$(DAEMON_DEV_GUEST_PINS)")'
        self.assertIn(f'daemon-macos-build --source=. --macos-sdk="$$sdk" {dev_pins_argument}', makefile)
        self.assertIn(f'daemon-build --source=. --target="$$DAEMON_TARGET" {dev_pins_argument}', makefile)
        self.assertNotIn('build-daemon: DAEMON_DEV_GUEST_PINS requires DAEMON_TARGET=', makefile)
        self.assertNotIn('daemonBundle', source)
        self.assertNotIn('DAEMON_TEST_PROFILE', source)
        self.assertIn('[profile.test.package."*"]', (ROOT / 'Cargo.toml').read_text())

    def test_cargo_containers_install_the_pinned_toolchain_before_the_source_mount(self):
        source = SOURCE.read_text()
        helper = self.method(source, 'withInstalledToolchain').split('\n  }\n', 1)[0]
        self.assertIn('source.file(TOOLCHAIN_FILE)', helper)
        pin = ".withEnvVariable('RUSTUP_TOOLCHAIN', RUST_TOOLCHAIN)"
        self.assertIn(pin, helper)
        self.assertLess(helper.index(pin), helper.index(".withExec(['cargo', '--version'])"))
        self.assertIn(".withExec(['cargo', '--version'])", helper)
        self.assertNotIn('rustup default', helper)
        constructors = ['rustToolchainContainer', 'muslContainer']
        for constructor in constructors:
            body = self.method(source, constructor)
            installed = body.index('this.withInstalledToolchain(packaged, source)')
            self.assertLess(installed, body.index("'/src'"), constructor)
            self.assertLess(installed, body.index('CARGO_REGISTRY_PATH'), constructor)
        probe = self.method(source, 'nativeLinuxTauriTarget')
        installed = probe.index('this.withInstalledToolchain(dag.container().from(RUST_IMAGE), source)')
        self.assertLess(installed, probe.index(".withExec(['rustc', '-vV'])"))
        self.assertIn('this.requireLinuxTauriTarget(target)', probe)
        self.assertIn('await this.nativeLinuxTauriTarget(source)', self.method(source, 'tauriWdio'))
        self.assertEqual(source.count('this.withInstalledToolchain('), 3)

    def test_each_capacity_probe_has_a_unique_cache_key(self):
        source = SOURCE.read_text()
        probe = self.method(source, 'engineCapacity')
        self.assertIn('${Date.now()}-${Math.random()}', probe)
        self.assertNotIn('capacityProbeSequence', source)
        self.assertIn('.withEnvVariable(CAPACITY_PROBE_RUN_ID_VARIABLE, probeRunId)', probe)
        self.assertLess(probe.index('CAPACITY_PROBE_RUN_ID_VARIABLE'), probe.index("'--capacity'"))
        self.assertEqual(source.count("'tools/ci/resource_observation.py'"), 1)
        verify = self.method(source, 'verify')
        self.assertIn('await this.engineCapacity(source, runId)', verify)
        self.assertIn('? VERIFY_LANE_NAMES', verify)
        self.assertIn('CARGO_LANE_NAMES', verify)
        for name in ['muslClippy', 'muslDaemonTests', 'repositoryLeaseTests', 'vitest', 'typecheck']:
            self.assertIn('cargoJobs: number = -1', self.method(source, name))

    def test_make_and_docs_expose_positive_shared_engine_overrides(self):
        make = MAKEFILE.read_text()
        self.assertIn('read_dagger_var.py', make)
        self.assertIn('GATE_SIZING_ARGS', make)
        self.assertIn('__INVALID_DAGGER_VAR__', make)
        self.assertIn('GATE_CARGO_JOBS', make)
        self.assertIn('GATE_LANES', make)

    def test_lane_cache_bust_is_opt_in(self):
        make = MAKEFILE.read_text()
        self.assertIn('override LANE_CACHE_BUST := $(call read-dagger-var,LANE_CACHE_BUST)', make)
        self.assertIn("override LANE_RUN_ID := $(if $(LANE_CACHE_BUST),$(shell $(GATE_PRECOMMAND) python3 -c 'import uuid; print(uuid.uuid4())'),)", make)

    def test_rust_lane_mounts_every_wiring_test_input(self):
        source = SOURCE.read_text()
        rust_source = re.search(r'^const RUST_SOURCE = \[(.*?)\]$', source, re.MULTILINE)
        self.assertIsNotNone(rust_source)
        mounted = set(re.findall(r"'([^']+)'", rust_source.group(1)))
        inputs = ['ci/src/index.ts', 'ci/src/resource-sizing.ts', 'ci/src/verify-lane-names.ts', 'Makefile',
                  'tools/ci/tests/test_resource_sizing_wiring.py']
        checked = 0
        for path in inputs:
            self.assertTrue(path in mounted or (path.startswith('tools/ci/') and 'tools/ci/**' in mounted), path)
            checked += 1
        self.assertGreater(checked, 0)
        self.assertEqual(checked, len(inputs))

    def test_lane_memory_reserve_is_independent_of_cpu_reservation(self):
        source = (ROOT / 'ci/src/resource-sizing.ts').read_text()
        self.assertIn('const VERIFY_LANE_PROCESS_RESERVE_BYTES = GIB', source)
        self.assertNotIn('CPU_CORES_RESERVED_PER_LANE', source)

    def test_cargo_feature_lanes_share_only_compatible_target_volumes(self):
        source = SOURCE.read_text()
        volumes = re.findall(r'const (CARGO_\w*VOLUME) = `\$\{CARGO_CACHE_PREFIX\}-([^`]+)`', source)
        self.assertEqual(len(volumes), 4)
        self.assertEqual(len({key for _, key in volumes}), 4)
        self.assertIn("CARGO_CACHE_PREFIX = `ngg-cargo-target-${RUST_IMAGE.split('-')[0].replace(':', '-')}`", source)
        self.assertEqual(source.count("'debug-mcp'"), 1)
        self.assertEqual(source.count("'release-default'"), 1)
        self.assertIn('CARGO_GENERATED_TYPES_VOLUME', self.method(source, 'rawGeneratedTypes'))
        self.assertIn('const jobs = await this.probedCargoJobs(source, cargoJobs)', self.method(source, 'repositoryLeaseTests'))
        self.assertIn('this.rustToolchainContainer(source, jobs, CARGO_SHARDED_TEST_VOLUME)', self.method(source, 'repositoryLeaseTests'))
        verify = self.method(source, 'verify')
        self.assertIn(
            'let rust = this.withLaneRunId(this.withGnuGateLinker(this.rustToolchainContainer(source, sizing.cargoJobs, CARGO_SHARDED_TEST_VOLUME)), runId)',
            verify,
        )
        self.assertIn('const workspaceRust = (): Container => tests', verify)
        self.assertIn("run: () => workspaceRust().withExec([...CARGO_SNAPSHOT, 'test'", verify)
        self.assertIn('CARGO_CLI_BUILD_VOLUME_PREFIX', self.method(source, 'cliBuildLinux'))
        self.assertIn('this.linuxTauriBuilder(', self.method(source, 'tauriBuild'))
        self.assertIn('CARGO_NATIVE_BUILD_VOLUME_PREFIX', self.method(source, 'linuxTauriBuilder'))
        self.assertIn('CARGO_MACOS_BUILD_VOLUME_PREFIX', self.method(source, 'tauriMacosExperimentalBuild'))
        self.assertNotIn('await this.generatedTypes(source, sizing.cargoJobs).sync()', verify)
        self.assertIn('laneTiming(name, started)', verify)
        self.assertEqual(source.count('ci_lane_time lane=${name} elapsed_s='), 1)

    def test_real_snapshot_acceptance_shares_the_rust_lane_budget(self):
        source = SOURCE.read_text()
        verify = self.method(source, 'verify')
        self.assertIn("const CARGO_REAL_ACCEPTANCE = 'tools/ci/acceptance/run_parallel.py'", source)
        self.assertIn("const CARGO_REAL_ACCEPTANCE_JOBS = '1'", source)
        self.assertIn('acceptanceBase = rust', verify)
        self.assertIn("acceptance.withEnvVariable('CARGO_BUILD_JOBS', CARGO_REAL_ACCEPTANCE_JOBS)", verify)
        self.assertIn(".withExec(['python3', CARGO_REAL_ACCEPTANCE])", verify)
        self.assertIn('return verifyLanes([', verify)
        self.assertIn("{ name: 'workspace', run: () => workspaceRust().stdout() }", verify)
        self.assertIn("{ name: 'acceptance', run: () => acceptance.withEnvVariable", verify)
        self.assertIn('maxConcurrent: 1, reportAll: true', verify)
        self.assertNotIn(".withExec(['python3', 'tools/ci/acceptance/cargo_snapshot_real.py'])", verify)
        precompile = ".withExec(['python3', SHARDED_CARGO_TESTS, 'prepare', RUST_TEST_MANIFEST, 'workspace', JSON.stringify(ROOT_ONLY_TESTS)])"
        lease_compile = ".withExec(['python3', SHARDED_CARGO_TESTS, 'prepare', LEASE_TEST_MANIFEST, 'lease'])"
        discovery = ".withExec(['python3', SHARDED_CARGO_TESTS, 'prepare', RUST_TEST_MANIFEST"
        execution = 'this.runPreparedTestShards(preparedShards, RUST_TEST_MANIFEST, RUST_TEST_SHARDS, sizing.cargoJobs)'
        self.assertEqual(verify.count(precompile), 1)
        self.assertEqual(verify.count(lease_compile), 1)
        self.assertLess(verify.index(precompile), verify.index(lease_compile))
        self.assertLess(verify.index(precompile), verify.index("SHARDED_CARGO_TESTS, 'run-root'"))
        self.assertLess(verify.index("SHARDED_CARGO_TESTS, 'run-root'"), verify.index('rust = this.rustTestContainer(rust)'))
        self.assertLess(verify.index(discovery), verify.index('rust = this.rustTestContainer(rust)'))
        self.assertLess(verify.index(discovery), verify.index(execution))
        self.assertIn('const workspaceRust = (): Container => tests', verify)

    def test_shard_concurrency_uses_the_cargo_job_budget(self):
        source = SOURCE.read_text()
        shards = self.method(source, 'runPreparedTestShards')
        self.assertIn('const output = await verifyLanes(', shards)
        self.assertIn('const concurrentShards = Math.min(count, cargoJobs, MAX_CONCURRENT_TEST_SHARDS)', shards)
        self.assertIn('maxConcurrent: concurrentShards', shards)
        self.assertIn(".withEnvVariable('RUST_TEST_THREADS', String(sizeRustTestThreads(cargoJobs, concurrentShards)))", shards)
        container = self.method(source, 'rustToolchainContainer')
        self.assertIn(".withEnvVariable('RUST_TEST_THREADS', String(sizeRustTestThreads(cargoJobs)))", container)
        musl = self.method(source, 'muslContainer')
        self.assertIn(".withEnvVariable('RUST_TEST_THREADS', String(sizeRustTestThreads(cargoJobs)))", musl)
        self.assertIn('const MAX_CONCURRENT_TEST_SHARDS = 2', source)
        self.assertIn('reportAll: true', shards)
        self.assertIn('Number(population[3]) !== Number(population[2])', shards)
        runner = (ROOT / 'tools/ci/sharded_cargo_tests.py').read_text()
        self.assertIn("SERIAL_TEST_BINARIES = frozenset({('providers-remote', 'ssh_bootstrap')})", runner)
        self.assertIn("if (binary['package'], binary['target']) in SERIAL_TEST_BINARIES:", runner)
        self.assertEqual(runner.count("command.append('--test-threads=1')"), 1)

    def test_tauri_mcp_rust_uses_its_isolated_volume(self):
        source = SOURCE.read_text()
        body = self.method(source, 'tauriMcpRust')
        self.assertIn(
            'this.rustToolchainContainer(source, await this.probedCargoJobs(source), CARGO_TAURI_MCP_VOLUME)',
            body,
        )

    def test_sizing_counts_distinct_cargo_artifact_lanes_in_schedule_order(self):
        source = SOURCE.read_text()
        lane_source = (ROOT / 'ci/src/verify-lane-names.ts').read_text()
        names = re.search(r'export const CARGO_LANE_NAMES = new Set<.*?>\(\[(.*?)\]\)', lane_source, re.DOTALL)
        self.assertIsNotNone(names)
        cargo_lanes = re.findall(r"'(\w+)'", names.group(1))
        self.assertEqual(len(cargo_lanes), 10)
        self.assertEqual(
            set(cargo_lanes),
            {'rust', 'muslClippy', 'muslDaemonTests', 'macosClippy', 'repositoryLeaseTests', 'gitCredentialAttributes', 'typecheck', 'tauriWdio', 'licenseAudit', 'ipcBindings'},
        )
        self.assertIn('  PRODUCTION_CHECK_LANE,\n', names.group(1))
        for lane in ('typecheck', 'vitest'):
            body = self.method(source, lane)
            self.assertIn('this.frontendContainer(', body)
        self.assertIn('return this.rawGeneratedTypes(source, cargoJobs)', self.method(source, 'checkedGeneratedTypes'))
        self.assertIn('laneNames, CARGO_LANE_NAMES', self.method(source, 'verify'))
        sizing = (ROOT / 'ci/src/resource-sizing.ts').read_text()
        self.assertIn('concurrentCargoLanes(laneNames.slice(0, activeLanes), cargoLaneNames)', sizing)
        self.assertIn("const SHARED_TARGET_CARGO_LANE = 'gitCredentialAttributes'", sizing)
        self.assertIn('.map(name => name === SHARED_TARGET_CARGO_LANE ? DEFAULT_LANE_NAME : name)', sizing)
        credential = self.method(source, 'gitCredentialAttributes')
        self.assertIn('this.rustToolchainContainer(source, await this.probedCargoJobs(source, cargoJobs))', credential)
