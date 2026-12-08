"""Regression checks for the bundled starter; no live user data is accessed."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
ASSETS = HERE.parent.parent.parent / "assets/starter-pack"

class FirstRun(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.package = self.root / "package"
        self.package.mkdir()
        shutil.copy2(HERE / "initialize.py", self.package)
        shutil.copytree(ASSETS, self.package / "starter-pack")
        self.env = dict(os.environ, XDG_CONFIG_HOME=str(self.root / "config"),
                        XDG_DATA_HOME=str(self.root / "data"))
        self.cfg = self.root / "config/bananasplit"
        self.cfg.mkdir(parents=True)
        self.board = self.cfg / "soundboard.json"
        self.ini = self.cfg / "bananasplit.ini"

    def start(self):
        subprocess.run([sys.executable, str(self.package / "initialize.py")],
                       env=self.env, check=True, capture_output=True, timeout=15)

    def snapshot(self):
        return {p.relative_to(self.root): p.read_bytes()
                for p in (self.root / "config").rglob("*")
                if p.is_file() and p.name != ".stinkwind-starter.lock"}

    def check_board(self):
        board = json.loads(self.board.read_text())
        self.assertEqual(len(board["pads"]), 12)
        self.assertEqual(board["master_db"], -12)
        for i, pad in enumerate(board["pads"], 1):
            self.assertEqual(pad["panel_slot"], i)
            self.assertEqual(pad["panel_art"], f"stinkwind-starter-v1-{i:02}")
            self.assertTrue(Path(pad["path"]).is_file())
        self.assertIn("look = stinkyway", self.ini.read_text())

    def test_fresh_and_repeat(self):
        self.start()
        self.check_board()
        before = self.snapshot()
        self.start()
        self.assertEqual(before, self.snapshot())

    def test_existing_empty_board(self):
        self.board.write_text('{"pads":[]}')
        before = self.snapshot()
        self.start()
        self.assertEqual(before, self.snapshot())

    def test_existing_custom_board(self):
        self.board.write_text('{"pads":[{"name":"Custom"}]}')
        before = self.snapshot()
        self.start()
        self.assertEqual(before, self.snapshot())

    def test_existing_mixer(self):
        self.ini.write_text("[gui]\nlook = classic\n")
        before = self.snapshot()
        self.start()
        self.assertEqual(before, self.snapshot())

    def test_legacy_mixer(self):
        old = self.root / "config/vmix/vmix.ini"
        old.parent.mkdir()
        old.write_text("legacy")
        before = self.snapshot()
        self.start()
        self.assertEqual(before, self.snapshot())

    def test_deleted_board(self):
        self.start()
        self.board.unlink()
        self.ini.unlink()
        before = self.snapshot()
        self.start()
        self.assertEqual(before, self.snapshot())

    def test_concurrent_launches(self):
        children = [subprocess.Popen([sys.executable, str(self.package / "initialize.py")],
                                     env=self.env, stdout=subprocess.PIPE,
                                     stderr=subprocess.PIPE) for _ in range(3)]
        for child in children:
            out, err = child.communicate(timeout=15)
            self.assertEqual(child.returncode, 0, (out, err))
        self.check_board()

if __name__ == "__main__":
    unittest.main()
