"""Sanity-check two native mic WAVs: quiet baseline and a spoken test take.

Export signed 16-bit PCM with identical settings. This measures signal,
not intelligibility, device identity, or whether a hardware route works.
"""
import argparse
import array
import json
import math
import sys
import wave


def measure(path):
    with wave.open(str(path), "rb") as audio:
        rate, channels = audio.getframerate(), audio.getnchannels()
        count = audio.getnframes()
        if audio.getsampwidth() != 2 or channels not in (1, 2) or rate <= 0:
            raise ValueError("expected 16-bit mono or stereo PCM")
        if not rate <= count <= 60 * rate:
            raise ValueError("expected 1 to 60 seconds of recorded audio")
        sums, squares, peaks, clipped = ([0] * channels for _ in range(4))
        frames = 0
        while block := audio.readframes(4096):
            if len(block) % (2 * channels):
                raise ValueError("partial PCM frame")
            samples = array.array("h", block)
            if sys.byteorder != "little":
                samples.byteswap()
            for i, sample in enumerate(samples):
                c = i % channels
                sums[c] += sample
                squares[c] += sample * sample
                peaks[c] = max(peaks[c], abs(sample))
                clipped[c] += abs(sample) >= 32760
            frames += len(samples) // channels
        if frames != count:
            raise ValueError("truncated PCM capture")
    result = []
    for c in range(channels):
        mean = sums[c] / count
        rms = math.sqrt(max(0, squares[c] / count - mean * mean))
        result.append(dict(ac_rms=rms, dc_offset=mean, peak=peaks[c],
                           clipping_fraction=clipped[c]/count))
    return dict(rate=rate, frames=count, channels=result)


def check(quiet_path, speech_path):
    quiet, speech = measure(quiet_path), measure(speech_path)
    if quiet["rate"] != speech["rate"] or len(quiet["channels"]) != len(speech["channels"]):
        raise ValueError("baseline and test take must use the same recording format")
    results = []
    for baseline, take in zip(quiet["channels"], speech["channels"]):
        # Floor the noise estimate to avoid dividing by zero. Remove DC above,
        # so a stuck codec with an offset cannot appear to record a signal.
        gain = 20 * math.log10(max(1, take["ac_rms"]) / max(1, baseline["ac_rms"]))
        results.append({"above_baseline_db": round(gain, 2),
                        "signal_without_heavy_clipping": gain >= 10 and take["ac_rms"] >= 32
                        and take["clipping_fraction"] < 0.01})
    return {"quiet": quiet, "speech": speech, "per_channel": results,
            "signal_sanity_passed": any(x["signal_without_heavy_clipping"] for x in results),
            "requires_listening_and_native_device_confirmation": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("quiet")
    parser.add_argument("speech")
    args = parser.parse_args()
    try:
        result = check(args.quiet, args.speech)
    except (OSError, EOFError, ValueError, wave.Error) as e:
        parser.error(str(e))
    print(json.dumps(result))
    return 0 if result["signal_sanity_passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
