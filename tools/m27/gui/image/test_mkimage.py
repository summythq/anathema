"""python3 tools/m27/gui/image/test_mkimage.py"""
import unittest

import mkimage


class Ids(unittest.TestCase):
    def test_disk_and_partition_never_share_an_id(self):
        seen = set()
        # build.sh gives 16 characters, which once made the two the same and every stick "Offline" in Windows
        for n in range(1, 100):
            for image_id in ("0123456789abcdef" * 7)[:n], "a" * n:
                disk, part = mkimage.ids(image_id)
                front, back = mkimage.gpt(284672, 2048, 282623, disk, part)
                in_table = front[512 + 56:512 + 72], front[1024 + 16:1024 + 32]
                self.assertEqual(in_table, (disk, part))
                self.assertEqual((back[16384 + 56:16384 + 72], back[16:32]), in_table)
                self.assertNotEqual(*in_table, f"image id of {n} characters")
                self.assertEqual([len(x) for x in in_table], [16, 16])
                seen.update(in_table)
        self.assertEqual(mkimage.ids("d4789b1192087d60"), mkimage.ids("d4789b1192087d60"))
        self.assertEqual(len(seen), 2 * 2 * 99)


if __name__ == "__main__":
    unittest.main()
