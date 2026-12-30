"""Check the version transitions shared by the source and binary packages."""
import unittest
from importlib.util import find_spec
from shutil import which
from subprocess import check_output, run

from package_version import versions


class Versions(unittest.TestCase):
    def test_invalid(self):
        for v in ("2026.12.0-rc", "2026.12.0-rc.0", "2026.12.0-rc.01", "2026.12.0rc1",
                  "2027.01.0", "2026.13.0", "2026.0.0", "2026.12.01", "2026.12.0+local",
                  "2026.12.0-rc.1\n", "v2026.12.0", "2026.12.0-rc.1-1"):
            with self.subTest(version=v), self.assertRaises(ValueError):
                versions(v)

    def test_order(self):
        sequence = ["0.1.0", "2026.12.0-rc.1", "2026.12.0-rc.2", "2026.12.0-rc.10",
                    "2026.12.0", "2026.12.1", "2027.1.0-rc.1", "2027.1.0"]
        self.assertEqual(versions(sequence[1]), dict(source=sequence[1], deb="2026.12.0~rc1",
                                                    arch="2026.12.0rc1", recipe="2026.12.0_rc1"))
        for a, b in zip(sequence, sequence[1:]):
            left, right = versions(a), versions(b)
            if which("dpkg"):
                run(["dpkg", "--compare-versions", left["deb"]+"-1", "lt", right["deb"]+"-1"], check=True)
            if which("vercmp"):
                self.assertLess(int(check_output(["vercmp", left["arch"]+"-1", right["arch"]+"-1"])), 0)
            if find_spec("portage"):
                from portage.versions import vercmp
                self.assertLess(vercmp(left["recipe"], right["recipe"]), 0)


if __name__ == "__main__":
    unittest.main()
