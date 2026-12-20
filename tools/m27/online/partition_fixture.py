"""Generate disposable APFS test data with the checkout's Linux media tool."""
import argparse
from pathlib import Path
import subprocess
import uuid


def make_fixture(media, root):
    root.mkdir()
    identity = str(uuid.uuid4())
    (root / "volume-uuid").write_text(identity + "\n")
    # Above 512 MiB the writer creates both the system and Preboot volumes.
    subprocess.run([media, "apfs-mkfs", root / "apfs.img", "--blocks", "163840",
                    "--uuid", identity, "--demo"], check=True)
    subprocess.run([media, "apfs-mkfs", root / "single.img", "--blocks", "32768",
                    "--uuid", identity, "--preboot", "no"], check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("media", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    make_fixture(args.media.resolve(), args.destination)
