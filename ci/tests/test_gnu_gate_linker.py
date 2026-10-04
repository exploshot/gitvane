from pathlib import Path
import unittest


SOURCE = Path(__file__).resolve().parents[1] / 'src/index.ts'
EXPECTED_GNU_TARGETS = ('X86_64_UNKNOWN_LINUX_GNU', 'AARCH64_UNKNOWN_LINUX_GNU')


class GnuGateLinkerTests(unittest.TestCase):
    def test_gate_containers_use_pinned_mold_for_gnu_targets(self):
        source = SOURCE.read_text()
        toolchain = source.split('  private rustToolchainContainer(', 1)[1].split('\n  }', 1)[0]

        self.assertIn("const MOLD_PACKAGE = 'mold=1.10.1+dfsg-1'", source)
        self.assertIn("'clang',", toolchain)
        self.assertIn('MOLD_PACKAGE,', toolchain)
        self.assertNotIn('CARGO_TARGET_${target}_LINKER', toolchain)
        self.assertNotIn('fuse-ld=mold', toolchain)
        gate_linker = source.split('  private withGnuGateLinker(', 1)[1].split('\n  }', 1)[0]
        self.assertIn(".withEnvVariable(`CARGO_TARGET_${target}_LINKER`, 'clang')", gate_linker)
        self.assertIn(".withEnvVariable(`CARGO_TARGET_${target}_RUSTFLAGS`, '-C link-arg=-fuse-ld=mold')", gate_linker)
        self.assertIn('for (const target of GNU_RUST_TARGETS)', gate_linker)

        for signature in ('async clippy(', 'async test(', 'async verify(', 'async gitCredentialAttributes(', 'async repositoryLeaseTests('):
            with self.subTest(signature=signature):
                body = source.split(signature, 1)[1].split('\n  }', 1)[0]
                self.assertIn('this.withGnuGateLinker(this.rustToolchainContainer(', body)

        targets = source.split('const GNU_RUST_TARGETS = [', 1)[1].split(']', 1)[0]
        actual = tuple(target.strip().strip("'") for target in targets.split(','))
        self.assertEqual(len(actual), len(EXPECTED_GNU_TARGETS))
        self.assertEqual(actual, EXPECTED_GNU_TARGETS)

    def test_native_release_container_keeps_default_linker(self):
        source = SOURCE.read_text()
        toolchain = source.split('  private rustToolchainContainer(', 1)[1].split('\n  }', 1)[0]
        release = source.split('  private linuxTauriBuilder(', 1)[1].split('\n  }', 1)[0]
        cli = source.split('  async cliBuildLinux(', 1)[1].split('\n  }', 1)[0]

        self.assertNotIn('CARGO_TARGET_${target}_LINKER', toolchain)
        self.assertNotIn('fuse-ld=mold', toolchain)
        self.assertIn('const builder = this.rustToolchainContainer(source, cargoJobs, cacheVolume)', release)
        self.assertNotIn('withGnuGateLinker', release)
        self.assertIn('this.rustToolchainContainer(source, await this.probedCargoJobs(source)', cli)
        self.assertNotIn('withGnuGateLinker', cli)

    def test_musl_release_keeps_its_linker(self):
        source = SOURCE.read_text()
        musl = source.split('  private muslContainer(', 1)[1].split('  @func()', 1)[0]

        self.assertIn(".withEnvVariable(`CARGO_TARGET_${targetEnvironment}_LINKER`, 'gcc')", musl)
        self.assertNotIn('MOLD_PACKAGE', musl)
        self.assertNotIn('fuse-ld=mold', musl)


if __name__ == '__main__':
    unittest.main()
