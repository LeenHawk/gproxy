"""Refresh the checked-in Han fonts after editing translations. See README.md."""
import subprocess
import sys
from pathlib import Path

src = Path(__file__).resolve().parents[1] / "src"
for locale, variant in [("zh-CN", "SC"), ("zh-TW", "TC")]:
    source = Path(sys.argv[1]) / f"NotoSans{variant}[wght].ttf"
    target = src / "styles" / "fonts" / f"noto-{variant.lower()}.woff2"
    chars = {
        char
        for path in src.rglob(f"{locale}.json")
        for char in path.read_text(encoding="utf-8")
        if ord(char) >= 0x3000
    }
    subprocess.run([
        "pyftsubset", source, "--text=" + "".join(sorted(chars)),
        "--flavor=woff2", f"--output-file={target}", "--no-recalc-timestamp",
    ], check=True)
