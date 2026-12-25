#!/usr/bin/env python3
"""Observed road closures for the validation of the road model.

Source: Ministry of Land, Infrastructure, Transport and Tourism of Japan (MLIT),
passable road maps; Public Data License 1.0 (attribution, changes stated;
checked 2026-12-26):
- Kumamoto 2026 (Mw 6.8, 2026-07-28), closed and restricted sections:
  https://www.mlit.go.jp/road/saigai/r8kumamoto/index.html
- Noto 2024 (Mw 7.5, 2024-01-01), damaged places and warning sections:
  https://www.mlit.go.jp/road/r6noto/index2.html (500 MB archive). The
  geometry of the lines comes from the Japan Digital Road Map Association.
The files are NOT redistributed; only statistics are published
(docs/dogrulama.md).

Output: data/raw/kumamoto2026/, data/raw/noto_roads/ (not in the repository).

Usage (from the repository root): python3 scripts/fetch_road_closures.py
Then: seismira-data validate-roads (docs/dogrulama.md).
"""

import hashlib
import pathlib
import subprocess
import sys
import zipfile

RAW = pathlib.Path(__file__).resolve().parent.parent / "data" / "raw"
MLIT = "https://www.mlit.go.jp/road"
# (archive address, local archive, member, output, sha256 of the output)
FILES = [
    (f"{MLIT}/saigai/r8kumamoto/{n}.zip", f"kumamoto2026/{n}.zip", "dourokisei.geojson",
     f"kumamoto2026/{n}-dourokisei.geojson", digest)
    for n, digest in (
        ("2607291200data", "d10aab16bd80f753aafb9009fb8f37f37b0bc0d34dc061097c899b94860dbda1"),
        ("2607301600data", "e64a734deead63de42dfb63b9c721819c3e782cadc57639e3095511f50a8124e"),
        ("2608031600data", "df64caf1db59bbd564570e3d5ea5673c575dd371941cdbbeec1c5d111f0c9d47"),
    )
] + [
    (f"{MLIT}/r6noto/data.zip", "noto_roads/data.zip", f"road/r6noto/map/json/{n}.geojson",
     f"noto_roads/{n}.geojson", digest)
    for n, digest in (
        ("damaged_area", "8d48ec151c0f72e92b91ea655cea696324353af42c2a5c012aae7741bffc6d0f"),
        ("keikai", "796f976604289bff14f2cf1859044f46ba66d26ce79354273cc4e82f36622f13"),
    )
]


def main() -> int:
    for url, archive, member, output, digest in FILES:
        out, zip_path = RAW / output, RAW / archive
        if not out.exists() or hashlib.sha256(out.read_bytes()).hexdigest() != digest:
            zip_path.parent.mkdir(parents=True, exist_ok=True)
            if not zip_path.exists():
                print(f"indiriliyor: {url}", flush=True)
                part = zip_path.with_suffix(".part")
                # Resumes where it was interrupted.
                subprocess.run(
                    ["curl", "-fsSL", "-C", "-", "--retry", "5", "-A", "seismira-data",
                     "-o", str(part), url],
                    check=True,
                )
                part.replace(zip_path)
            with zipfile.ZipFile(zip_path) as z:
                out.write_bytes(z.read(member))
        if hashlib.sha256(out.read_bytes()).hexdigest() != digest:
            print(f"{output}: SHA256 uyuşmuyor (kaynak güncellenmiş olabilir)", file=sys.stderr)
            return 1
        print(f"tamam  {output}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
