"""share-smoke.yml: print the brightness of decoded 8-bit gray frames and fail when they are black.

usage: luma-check.py FILE.gray MIN_MAX
"""

import sys

data = open(sys.argv[1], "rb").read()
if not data:
    print(f"{sys.argv[1]}: no decoded frames")
    sys.exit(1)
brightest, mean = max(data), sum(data) / len(data)
print(f"{sys.argv[1]}: brightest pixel {brightest}, mean {mean:.1f} (black is 0)")
if brightest < int(sys.argv[2]):
    print("::error::the frames are black")
    sys.exit(1)
