"""Check only public, read-only website and update routes. Never run a download."""
import json
import re
from html.parser import HTMLParser
from time import sleep
from urllib.error import HTTPError, URLError
from urllib.parse import urljoin, urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener

SITE = "https://commabird.com"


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
        self.feed(content.decode())
        self.close()

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "a":
            self.links.add(attrs.get("href"))
        if "id" in attrs:
            self.ids.add(attrs["id"])


def fetch(path, *, head=False):
    url = urljoin(SITE, path)
    if not url.startswith(SITE + "/"):
        raise ValueError("Unexpected download host")
    for attempt in range(3):
        try:
            request = Request(url, method="HEAD" if head else "GET")
            with build_opener(SameSite()).open(request, timeout=25) as response:
                if response.status != 200:
                    raise ValueError("Unexpected response status")
                if head:
                    if response.headers.get_content_type() == "text/html":
                        raise ValueError("Download returned a web page")
                    return urlsplit(response.geturl()).path
                return response.read(1024 * 1024)
        except (URLError, TimeoutError) as error:
            if attempt == 2 or (isinstance(error, HTTPError) and error.code < 500):
                raise
            sleep(2 ** attempt)


def main():
    home = Page(fetch("/"))
    privacy = Page(fetch("/privacy"))
    if not {"support", "download"} <= home.ids or not {"publisher", "diagnostics"} <= privacy.ids:
        raise ValueError("Missing public help sections")
    required = {"/privacy#publisher", "https://ko-fi.com/johnsz", "https://github.com/JavaScriptJohn/commabird"}
    if not required <= home.links:
        raise ValueError("Missing publisher, tip or source link")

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
