#!/usr/bin/env python3
"""SSIM scorer for CI trace replay: actual snapshot vs golden image.

Usage: ssim_ci.py ACTUAL_PNG GOLDEN_PNG FIXTURE_NAME

Prints a GitHub summary table row (| fixture | ssim | verdict |), writes the
SSIM value to out/SSIM.txt, and exits 1 when SSIM falls below 0.99.
"""
import glob
import math
import os
import sys

from PIL import Image

THRESHOLD = 0.99


def load_rgb(path):
    im = Image.open(path).convert("RGB")
    return im.size[0], im.size[1], list(im.getdata())


def main():
    actual_path = sys.argv[1]
    golden_path = sys.argv[2]
    fixture = sys.argv[3]

    snap = glob.glob(os.path.join("out", "actual.*.png"))
    if snap:
        actual_path = snap[0]

    wa, ha, a = load_rgb(actual_path)
    wb, hb, b = load_rgb(golden_path)

    if (wa, ha) != (wb, hb):
        row = f"| {fixture} | - | ❌ size mismatch ({wa}x{ha} vs {wb}x{hb}) |"
        print(row)
        open(os.path.join("out", "SSIM.txt"), "w").write("SIZE-MISMATCH")
        sys.exit(1)

    c1 = (0.01 * 255) ** 2
    c2 = (0.03 * 255) ** 2
    la = [0.299 * r + 0.587 * g + 0.114 * bl for (r, g, bl) in a]
    lb = [0.299 * r + 0.587 * g + 0.114 * bl for (r, g, bl) in b]

    total = 0.0
    blocks = 0
    for by in range(0, ha - 7, 8):
        for bx in range(0, wb - 7, 8):
            ma = mb = 0.0
            for y in range(by, by + 8):
                base = y * wa
                for x in range(bx, bx + 8):
                    ma += la[base + x]
                    mb += lb[base + x]
            ma /= 64
            mb /= 64
            va = vb = cov = 0.0
            for y in range(by, by + 8):
                base = y * wa
                for x in range(bx, bx + 8):
                    da = la[base + x] - ma
                    db = lb[base + x] - mb
                    va += da * da
                    vb += db * db
                    cov += da * db
            va /= 7
            vb /= 7
            cov /= 7
            total += ((2 * ma * mb + c1) * (2 * cov + c2)) / (
                (ma * ma + mb * mb + c1) * (va + vb + c2)
            )
            blocks += 1

    ssim = total / blocks if blocks else 0.0
    mark = "✅ pass" if ssim >= THRESHOLD else "❌ fail"
    print(f"| {fixture} | {ssim:.6f} | {mark} |")
    out_dir = os.path.dirname(os.path.abspath(actual_path))
    with open(os.path.join(out_dir, "SSIM.txt"), "w") as f:
        f.write(f"{ssim:.6f}")
    sys.exit(0 if ssim >= THRESHOLD else 1)


if __name__ == "__main__":
    main()