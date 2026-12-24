"""Writes the seed inputs for fuzz_layout from the shared sizing and limit files. Standard library
only.

  python3 -I firmware/fuzz/make_layout_corpus.py protocol/v1/layout firmware/fuzz/corpus

Run it again when they change. It writes only files whose content isn't there already, so running
it with nothing to change changes nothing.

Each input starts with two bytes (see fuzz_layout.c): the page's width in steps of 4 pixels, with
the lowest bit set for letters of different widths, and half its height.
"""

import hashlib
import json
import pathlib
import sys


def main():
    if len(sys.argv) != 3:
        print(__doc__)
        return 2
    shared, corpus = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]) / "layout"
    corpus.mkdir(parents=True, exist_ok=True)
    seen = {hashlib.sha256(f.read_bytes()).hexdigest() for f in corpus.iterdir()}

    def write(prefix, width, height, data):
        text = json.dumps(data, separators=(",", ":"), ensure_ascii=False).encode()
        size = bytes([min(width // 4, 127) << 1 | len(text) & 1, min(height // 2, 255)])
        digest = hashlib.sha256(size + text).hexdigest()
        if digest not in seen:
            seen.add(digest)
            (corpus / f"{prefix}-{digest[:12]}").write_bytes(size + text)

    for path in sorted(shared.glob("*.json")):
        f = json.loads(path.read_text(encoding="utf-8"))
        write("sizing", f["width"], f["height"], f["layout"])
    for path in sorted((shared / "limits").glob("*.json")):
        for case in json.loads(path.read_text(encoding="utf-8"))["cases"]:
            write("limit", 336, 293, case["data"])
    print(f"{corpus}: {len(list(corpus.iterdir()))} files")
    return 0


if __name__ == "__main__":
    sys.exit(main())
