#!/usr/bin/env python3
"""Check local links and assets in a built explainer, including its hosting base."""
import argparse
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urljoin, urlsplit


class Page(HTMLParser):
    def __init__(self):
        super().__init__()
        self.links = []
        self.ids = set()

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if "id" in attrs:
            self.ids.add(attrs["id"])
        for attribute in ("href", "src", "data-worker-url", "data-worker"):
            if attribute in attrs:
                # Starlight emits a canonical /404/ for the special 404.html file.
                if tag == "link" and attrs.get("rel") == "canonical" and attrs[attribute].endswith("/404/"):
                    continue
                self.links.append(attrs[attribute])
        if tag == "meta" and attrs.get("property") == "og:image":
            self.links.append(attrs["content"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("site")
    args = parser.parse_args()
    site = args.site.rstrip("/") + "/"
    origin = urlsplit(site)
    base = origin.path
    pages = {}
    for file in args.directory.rglob("*.html"):
        relative = file.relative_to(args.directory).as_posix()
        path = relative.removesuffix("index.html") if relative.endswith("index.html") else relative
        url = urlsplit(urljoin(site, path)).path
        page = Page()
        page.feed(file.read_text())
        pages[url] = page

    if not pages:
        raise AssertionError("No HTML pages found")
    errors = []
    for url, page in pages.items():
        for link in page.links:
            target = urlsplit(urljoin(f"{origin.scheme}://{origin.netloc}{url}", link))
            if (target.scheme, target.netloc) != (origin.scheme, origin.netloc):
                continue
            if not target.path.startswith(base):
                errors.append(f"{url}: {link} escapes hosting path {base}")
                continue
            local = args.directory / unquote(target.path[len(base):])
            if local.is_dir():
                local /= "index.html"
            if not local.is_file():
                errors.append(f"{url}: {link} is missing")
            if target.fragment and target.path in pages:
                if unquote(target.fragment) not in pages[target.path].ids:
                    errors.append(f"{url}: {link} has a missing fragment")
    for required in ("index.html", "llms.txt", "index.md", "lab/index.html",
                     "lab/worker.mjs", "lab/bridge.mjs", "lab/rcrs.wasm", "guide-card.png",
                     "THIRD-PARTY-LICENSES.txt"):
        if not (args.directory / required).is_file():
            errors.append(f"Missing {required}")
    if errors:
        raise SystemExit("\n".join(errors))
    print(f"Verified local links and assets on {len(pages)} HTML pages at {site}")


if __name__ == "__main__":
    main()
