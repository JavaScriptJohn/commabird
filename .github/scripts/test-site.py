"""Exercise the launch checks without opening a browser or sending data."""
import base64
import hashlib
from pathlib import Path
import runpy
import unittest

check = runpy.run_path(str(Path(__file__).with_name("check-site.py")))["check_field_page"]
PAGE = b"""
<style>body { color: black }</style>
<input id="f0"><textarea id="f1"></textarea><div id="f2"></div>
<p id="report"></p><button id="copy"></button><button id="clear"></button>
<a id="private" href="https://github.com/JavaScriptJohn/commabird/security/advisories/new">Private</a>
<a href="https://github.com/JavaScriptJohn/commabird/issues/5">Community</a>
<script>const sample = 1;</script>
"""


def source_hash(content):
    return base64.b64encode(hashlib.sha256(content).digest()).decode()


POLICY = ("default-src 'none'; base-uri 'none'; connect-src 'none'; frame-ancestors 'none'; "
          "form-action 'none'; img-src data:; "
          f"script-src 'sha256-{source_hash(b'const sample = 1;')}'; "
          f"style-src 'sha256-{source_hash(b'body { color: black }')}'")
HEADERS = {
    "Permissions-Policy": "camera=(), microphone=(), geolocation=()",
    "Cache-Control": "private, no-store",
    "Referrer-Policy": "no-referrer",
    "Content-Security-Policy": POLICY,
}


class FieldPage(unittest.TestCase):
    def test_expected_policy(self):
        check(PAGE, HEADERS)

    def test_missing_protections(self):
        for name in HEADERS:
            headers = HEADERS.copy()
            del headers[name]
            with self.subTest(header=name), self.assertRaises(ValueError):
                check(PAGE, headers)

    def test_relaxed_policies(self):
        for policy in (POLICY.replace("connect-src 'none'", "connect-src 'self'"),
                       POLICY.replace("form-action 'none'", "form-action *"),
                       POLICY.replace("img-src data:", "img-src data: https:"),
                       POLICY + "; script-src-elem 'unsafe-inline'"):
            with self.subTest(policy=policy), self.assertRaises(ValueError):
                check(PAGE, {**HEADERS, "Content-Security-Policy": policy})
        with self.assertRaises(ValueError):
            check(PAGE, {**HEADERS, "Permissions-Policy": "camera=(), microphone=(self), geolocation=()"})

    def test_changed_page(self):
        for old, new in [(b"sample = 1", b"sample = 2"), (b"black", b"navy"),
                         (b"advisories/new", b"issues/new"), (b'id="f0"', b'id="other"')]:
            with self.subTest(change=old), self.assertRaises(ValueError):
                check(PAGE.replace(old, new), HEADERS)


if __name__ == "__main__":
    unittest.main()
