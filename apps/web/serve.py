#!/usr/bin/env python3
"""Serves the built page (scripts/build-web.sh serve) on this computer
alone, with the headers apps/web/_headers names, as its site does: a page
that only works without its Content-Security-Policy does not work.

  python3 apps/web/serve.py DIR [PORT]

DIR holds the site's files (`site/`) and the headers (`_headers`).
"""

import fnmatch
import functools
import http.server
import os
import sys


def read_headers(path):
    """The rules of a _headers file (path blocks of headers), in order."""
    rules, names = [], None
    for line in open(path, encoding="utf-8"):
        text = line.rstrip()
        if not text or text.lstrip().startswith("#"):
            continue
        if not line.startswith((" ", "\t")):
            names = {}
            rules.append((text, names))
        elif not text.lstrip().startswith("!"):
            name, value = text.strip().split(":", 1)
            names[name.strip()] = value.strip()
    return rules


class Page(http.server.SimpleHTTPRequestHandler):
    rules = []
    extensions_map = {
        **http.server.SimpleHTTPRequestHandler.extensions_map,
        ".js": "text/javascript",
        ".wasm": "application/wasm",
    }

    def translate_path(self, path):
        # The site serves guest.html at /guest.
        real = super().translate_path(path)
        return real + ".html" if not os.path.splitext(real)[1] and os.path.isfile(real + ".html") else real

    def end_headers(self):
        path = self.path.split("?")[0].split("#")[0]
        for pattern, headers in self.rules:
            if fnmatch.fnmatchcase(path, pattern):
                for name, value in headers.items():
                    self.send_header(name, value)
        super().end_headers()

    def log_message(self, *args):
        pass


def main():
    if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
        print(__doc__.strip())
        return
    folder, port = sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 8797
    Page.rules = read_headers(os.path.join(folder, "_headers"))
    serve = functools.partial(Page, directory=os.path.join(folder, "site"))
    with http.server.ThreadingHTTPServer(("127.0.0.1", port), serve) as server:
        print(f"the guest page: http://localhost:{port}/guest#<the rest of an invite's link>")
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass


if __name__ == "__main__":
    main()
