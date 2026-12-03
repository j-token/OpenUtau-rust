"""Downloads the prebuilt ONNX Runtime that the `ort` crate would fetch and extracts it.

The Rust build sets ORT_SKIP_DOWNLOAD and links the static library in rust/ort-lib, which is not
in git. The URL and SHA-256 come from ort-sys's build/download/dist.tsv for the locked version.
pyke ships the archive as a raw LZMA2 stream (64 MiB dictionary) around a plain tar, which
neither `tar` nor 7-Zip reads, so it is decoded here.

Usage: fetch-onnxruntime.py <url> <sha256> <output dir>
"""

import hashlib
import io
import lzma
import sys
import tarfile
import urllib.request
from pathlib import Path

LZMA2_DICT_SIZE = 1 << 26


def main() -> None:
    url, expected_sha256, output_dir = sys.argv[1], sys.argv[2].lower(), Path(sys.argv[3])

    with urllib.request.urlopen(url) as response:
        archive = response.read()

    actual_sha256 = hashlib.sha256(archive).hexdigest()
    if actual_sha256 != expected_sha256:
        sys.exit(f"SHA-256 mismatch for {url}: expected {expected_sha256}, got {actual_sha256}")

    decompressor = lzma.LZMADecompressor(
        format=lzma.FORMAT_RAW,
        filters=[{"id": lzma.FILTER_LZMA2, "dict_size": LZMA2_DICT_SIZE}],
    )
    tar_bytes = decompressor.decompress(archive)

    output_dir.mkdir(parents=True, exist_ok=True)
    with tarfile.open(fileobj=io.BytesIO(tar_bytes)) as tar:
        tar.extractall(output_dir, filter="data")

    for path in sorted(output_dir.rglob("*")):
        print(path)


if __name__ == "__main__":
    main()
