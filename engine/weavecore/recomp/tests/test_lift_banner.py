# SPDX-License-Identifier: GPL-3.0-or-later
"""The start-of-lift line that names the imported nxrecomp code and interpreter (issue #150)."""
import pathlib
import re
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))

import nxrecomp  # noqa: E402
from nxrecomp.__main__ import lift_banner, package_digest  # noqa: E402


class LiftBannerTest(unittest.TestCase):
    def test_names_the_imported_package_digest_and_python(self):
        line = lift_banner()
        package = pathlib.Path(nxrecomp.__file__).resolve().parent
        self.assertIn(str(package), line)
        self.assertRegex(line, r'sha256 [0-9a-f]{64}')
        self.assertIn(package_digest(package), line)
        self.assertIn('python %d.%d' % sys.version_info[:2], line)
        self.assertIn(sys.executable, line)

    def test_digest_covers_every_source_file(self):
        # The digest is over the package sources, not just __init__.py (which is empty), so the file that differed
        # in issue #150 (opt.py) is part of it. A change, a new file or a rename must change it.
        with tempfile.TemporaryDirectory() as d:
            root = pathlib.Path(d)
            (root / 'a.py').write_text('a = 1\n', encoding='utf-8')
            (root / 'sub').mkdir()
            (root / 'sub' / 'b.py').write_text('b = 2\n', encoding='utf-8')
            first = package_digest(root)
            self.assertRegex(first, r'^[0-9a-f]{64}$')

            (root / 'sub' / 'b.py').write_text('b = 3\n', encoding='utf-8')
            self.assertNotEqual(package_digest(root), first)

            (root / 'sub' / 'b.py').unlink()
            (root / 'sub' / 'c.py').write_text('b = 2\n', encoding='utf-8')
            self.assertNotEqual(package_digest(root), first)


if __name__ == '__main__':
    unittest.main()
