import subprocess
import sys
import unittest
from threading import Event

from corpus import classify, mar_pass, stop_stalled_process


class CorpusTests(unittest.TestCase):
    def test_no_reference_is_different_from_an_empty_chrome_page(self):
        self.assertEqual(classify(400, None, False), "mar has text")
        self.assertEqual(classify(399, None, False), "mar under 400")
        self.assertEqual(classify(400, 0, False), "chrome empty, mar has text")
        self.assertEqual(classify(240, 400, False), "reads")
        self.assertEqual(classify(239, 400, False), "mar partial")

    def test_stalled_subprocess_is_stopped(self):
        with subprocess.Popen([sys.executable, "-c", "import time; time.sleep(10)"]) as proc:
            stop_stalled_process(proc, Event(), 0.1)
            self.assertNotEqual(proc.wait(timeout=2), 0)

    @unittest.skipIf(sys.platform == "win32", "requires POSIX true")
    def test_missing_records_do_not_count_as_empty_pages(self):
        with self.assertRaisesRegex(SystemExit, "1 missing"):
            mar_pass("true", ["https://example.com/"], 1000, 1, [])


if __name__ == "__main__":
    unittest.main()
