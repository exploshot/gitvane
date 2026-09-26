from pathlib import Path
import unittest


SOURCE = Path(__file__).resolve().parents[1] / 'src/index.ts'
EXPECTED_GNU_TARGETS = ('X86_64_UNKNOWN_LINUX_GNU', 'AARCH64_UNKNOWN_LINUX_GNU')


class GnuGateLinkerTests(unittest.TestCase):
    def test_toolchain_uses_pinned_mold_for_gnu_targets(self):
        source = SOURCE.read_text()
        toolchain = source.split('  private rustToolchainContainer(', 1)[1].split('  private rustTestContainer(', 1)[0]

        self.assertIn("const MOLD_PACKAGE = 'mold=1.10.1+dfsg-1'", source)
        self.assertIn("'clang',", toolchain)
        self.assertIn('MOLD_PACKAGE,', toolchain)
        self.assertIn(".withEnvVariable(`CARGO_TARGET_${target}_LINKER`, 'clang')", toolchain)
        self.assertIn(".withEnvVariable(`CARGO_TARGET_${target}_RUSTFLAGS`, '-C link-arg=-fuse-ld=mold')", toolchain)
        self.assertIn('for (const target of GNU_RUST_TARGETS)', toolchain)

        targets = source.split('const GNU_RUST_TARGETS = [', 1)[1].split(']', 1)[0]
        actual = tuple(target.strip().strip("'") for target in targets.split(','))
        self.assertEqual(len(actual), len(EXPECTED_GNU_TARGETS))
        self.assertEqual(actual, EXPECTED_GNU_TARGETS)

    def test_musl_release_keeps_its_linker(self):
        source = SOURCE.read_text()
        musl = source.split('  private muslContainer(', 1)[1].split('  @func()', 1)[0]

        self.assertIn(".withEnvVariable(`CARGO_TARGET_${targetEnvironment}_LINKER`, 'gcc')", musl)
        self.assertNotIn('MOLD_PACKAGE', musl)
        self.assertNotIn('fuse-ld=mold', musl)


if __name__ == '__main__':
    unittest.main()
