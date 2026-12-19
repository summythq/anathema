import tempfile
import unittest
import wave
import struct
from pathlib import Path
from make_playback import GAP, RATE, generate


class PlaybackFixture(unittest.TestCase):
    def test_wavs(self):
        with tempfile.TemporaryDirectory() as temp:
            dest = Path(temp) / "wav"
            generate(dest)
            for number, tones in [
                (1, [(500, 1, 0), (500, 0, 1)]),
                (2, [(500, 1, 1), (125, 1, 1), (180, 1, 1)]),
            ]:
                p, = dest.glob(f"0{number}-*.wav")
                with wave.open(str(p)) as f:
                    self.assertEqual((f.getnchannels(), f.getsampwidth(), f.getframerate()), (2, 2, RATE))
                    self.assertEqual(f.getnframes(), len(tones) * (RATE + GAP) + GAP)
                    frames = list(struct.iter_unpack("<hh", f.readframes(f.getnframes())))
                self.assertEqual(set(frames[:GAP]), {(0, 0)})
                self.assertEqual(set(frames[-GAP:]), {(0, 0)})
                for i, (frequency, left, right) in enumerate(tones):
                    base = GAP + i * (RATE + GAP)
                    block = frames[base:base+RATE]
                    self.assertEqual(block[0], (0, 0))
                    self.assertEqual(block[-1], (0, 0))
                    for samples, active in zip(zip(*block), (left, right)):
                        peak = max(map(abs, samples))
                        self.assertEqual(1200 <= peak <= 1311, bool(active))
                        if not active:
                            self.assertEqual(peak, 0)
                            continue
                        signs = [x > 0 for x in samples if x]
                        self.assertEqual(sum(a != b for a, b in zip(signs, signs[1:])), 2*frequency-1)
            with self.assertRaises(FileExistsError):
                generate(dest)


if __name__ == "__main__":
    unittest.main()
