import math
import pathlib
import struct
import tempfile
import unittest
import wave

from check_capture import check


def save(path, values, rate=8000):
    with wave.open(str(path), "wb") as audio:
        audio.setparams((1, 2, rate, 0, "NONE", "not compressed"))
        audio.writeframes(struct.pack(f"<{len(values)}h", *values))


class CaptureSignal(unittest.TestCase):
    def test_signal_sanity_and_bad_takes(self):
        with tempfile.TemporaryDirectory() as out:
            quiet, take = pathlib.Path(out)/"quiet.wav", pathlib.Path(out)/"take.wav"
            save(quiet, [4, -4] * 4000)
            for values, expected in (
                ([int(1200*math.sin(i / 10)) for i in range(8000)], True),
                ([4, -4] * 4000, False),
                ([2048] * 8000, False),
                ([32767, -32768] * 4000, False),
            ):
                save(take, values)
                met = check(quiet, take)
                self.assertEqual(met["signal_sanity_passed"], expected)
                self.assertTrue(met["requires_listening_and_native_device_confirmation"])

    def test_rejects_different_rates(self):
        with tempfile.TemporaryDirectory() as out:
            quiet, take = pathlib.Path(out)/"quiet.wav", pathlib.Path(out)/"take.wav"
            save(quiet, [0] * 8000)
            save(take, [0] * 16000, rate=16000)
            with self.assertRaisesRegex(ValueError, "same recording format"):
                check(quiet, take)


if __name__ == "__main__":
    unittest.main()
