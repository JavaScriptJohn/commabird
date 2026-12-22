"""Check only public, read-only website and update routes. Never run a download."""
import base64
import hashlib
import json
import re
from html.parser import HTMLParser
from time import sleep
from urllib.error import HTTPError, URLError
from urllib.parse import urljoin, urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener

SITE = "https://commabird.com"
PROJECT = "https://github.com/JavaScriptJohn/commabird"
TOUR = "/assets/CommaBird-tour.mp4"
CAPTIONS = "/assets/CommaBird-tour.vtt"
POSTER = "/assets/CommaBird-poster.webp"


class SameSite(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if not newurl.startswith(SITE + "/"):
            raise ValueError("Unexpected redirect off site")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


class Page(HTMLParser):
    def __init__(self, content):
        super().__init__()
        self.links = set()
        self.ids = set()
        self.media = set()
        self.hashes = {"script": [], "style": []}
        self.inline = None
        self.feed(content.decode())
        self.close()

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag in self.hashes:
            self.inline = tag
        if tag == "a":
            self.links.add(attrs.get("href"))
        if "id" in attrs:
            self.ids.add(attrs["id"])
        if tag == "video" and "controls" in attrs and "autoplay" not in attrs:
            self.media.add(attrs.get("poster"))
        if tag == "source" and attrs.get("type") == "video/mp4":
            self.media.add(attrs.get("src"))
        if tag == "track" and attrs.get("kind") == "captions" and attrs.get("srclang") == "en":
            self.media.add(attrs.get("src"))

    def handle_endtag(self, tag):
        if tag == self.inline:
            self.inline = None

    def handle_data(self, data):
        if self.inline:
            digest = hashlib.sha256(data.encode()).digest()
            self.hashes[self.inline].append("'sha256-" + base64.b64encode(digest).decode() + "'")


def fetch(path, *, head=False, mime=None, include_headers=False):
    url = urljoin(SITE, path)
    if not url.startswith(SITE + "/"):
        raise ValueError("Unexpected download host")
    for attempt in range(3):
        try:
            request = Request(url, method="HEAD" if head else "GET")
            with build_opener(SameSite()).open(request, timeout=25) as response:
                if response.status != 200:
                    raise ValueError("Unexpected response status")
                if mime and response.headers.get_content_type() != mime:
                    raise ValueError(f"Unexpected content type for {path}")
                if head:
                    if response.headers.get_content_type() == "text/html":
                        raise ValueError("Download returned a web page")
                    return urlsplit(response.geturl()).path
                body = response.read(1024 * 1024)
                return (body, response.headers) if include_headers else body
        except (URLError, TimeoutError) as error:
            if attempt == 2 or (isinstance(error, HTTPError) and error.code < 500):
                raise
            sleep(2 ** attempt)


def check_field_page(body, headers):
    # Inspect the public HTML only. Never type anything or submit a result.
    page = Page(body)
    if not {"f0", "f1", "f2", "report", "private", "copy", "clear"} <= page.ids:
        raise ValueError("Incomplete field exercise")
    if not {PROJECT + "/issues/5", PROJECT + "/security/advisories/new"} <= page.links:
        raise ValueError("Missing community or private reporting link")
    permissions = [p.strip() for p in headers.get("Permissions-Policy", "").split(",")]
    if (sorted(permissions) != ["camera=()", "geolocation=()", "microphone=()"]
            or headers.get("Referrer-Policy") != "no-referrer"
            or "no-store" not in {d.strip().lower() for d in headers.get("Cache-Control", "").split(",")}):
        raise ValueError("Missing field exercise privacy headers")
    # No additional sources. Even a new directive can override default-src.
    expected = [[name, "'none'"] for name in ("default-src", "connect-src", "form-action",
                                              "base-uri", "frame-ancestors")]
    expected.append(["img-src", "data:"])
    for kind, hashes in page.hashes.items():
        if len(hashes) != 1:
            raise ValueError(f"Expected one inline {kind} block on the field exercise")
        expected.append([kind + "-src", hashes[0]])
    actual = [d.split() for d in headers.get("Content-Security-Policy", "").split(";") if d.strip()]
    if sorted(actual) != sorted(expected):
        raise ValueError("Field exercise policy does not match the page or allows unexpected sources")


def check_tour(home):
    if not {TOUR, CAPTIONS, POSTER} <= home.media:
        raise ValueError("Missing player controls, poster, video or English captions")
    fetch(TOUR, head=True, mime="video/mp4")
    fetch(POSTER, head=True, mime="image/webp")
    text = fetch(CAPTIONS, mime="text/vtt")
    if not text.startswith(b"WEBVTT") or b" --> " not in text:
        raise ValueError("Missing WebVTT cues")
    print("Tour, poster and captions are available.")


def main():
    home = Page(fetch("/"))
    privacy = Page(fetch("/privacy"))
    if not {"support", "download", "demo"} <= home.ids or not {"publisher", "diagnostics"} <= privacy.ids:
        raise ValueError("Missing public help sections")
    required = {"/privacy#publisher", "https://ko-fi.com/johnsz", PROJECT, "/test", "#demo",
                PROJECT + "/releases/latest/download/CommaBird-demo.zip"}
    if not required <= home.links:
        raise ValueError("Missing publisher, tip, source, tour or test link")
    check_tour(home)
    check_field_page(*fetch("/test", mime="text/html", include_headers=True))
    print("Field exercise, reporting links and privacy headers checked.")

    feed = json.loads(fetch("/latest.json"))
    version = feed["version"]
    if not re.fullmatch(r"\d+\.\d+\.\d+", version):
        raise ValueError("Invalid version in the public feed")
    for platform, key, installer, update in [
        ("windows", "windows-x86_64", ".exe", ".exe"),
        ("mac", "darwin-aarch64", ".dmg", ".app.tar.gz"),
        ("linux", "linux-x86_64-deb", ".deb", ".deb"),
    ]:
        link = "/download/" + platform
        if link not in home.links:
            raise ValueError(f"Missing {platform} download")
        entry = feed["platforms"][key]
        if not entry["signature"] or not entry["url"].startswith(SITE + "/"):
            raise ValueError(f"Missing signature or unexpected {platform} update host")
        for path, extension in [(link, installer), (entry["url"], update)]:
            target = fetch(path, head=True)
            if not target.endswith(extension) or f"_{version}_" not in target:
                raise ValueError(f"Unexpected {platform} package or version")
        print(f"{platform} {version} installer and update routes are reachable.")


if __name__ == "__main__":
    main()
