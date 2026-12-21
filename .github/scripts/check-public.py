"""Check a full public checkout for common desktop data and publishing material.

The history scan includes commits, annotated tags and binary blobs. Report object
IDs and categories only. A path, author field or matched text can be sensitive.
"""
import argparse
import json
import re
import subprocess
from pathlib import Path, PurePosixPath

FORBIDDEN_PARTS = {
    ".aws", ".ssh", ".gnupg", ".vercel", ".config", ".firebase", ".commabird-signing",
    "node_modules", "target", "dist", "recordings", "credentials", "secrets",
}
FORBIDDEN_NAMES = {
    "credentials.json", "service-account.json", "google-services.json", "googleservice-info.plist",
    "id_rsa", "id_ed25519", "id_ecdsa", ".netrc", ".pypirc", ".git-credentials",
    "account.json", "settings.json", "history.json", "sync.json", "cookies.txt",
    ".gitleaksignore", ".gitleaks.toml", ".gitmodules", ".ds_store",
}
FORBIDDEN_EXTENSIONS = set("""
    p8 p12 pfx key pem cer crt jks keystore keychain keychain-db mobileprovision provisionprofile
    wav aiff aif flac mp3 m4a m4b ogg opus webm mp4 mov caf log sqlite sqlite3 db sql dmp crash
    bin gguf onnx dmg deb appimage exe msi dll dylib so zip tgz gz tar 7z rar
""".split())
PATTERNS = {
    "home directory": rb"(?i)(?:/(?:users|home)/|[a-z]:[\\/]+users[\\/]+)(?!you[\\/])[\w.-]+[\\/]",
    "key material": rb"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----",
    "account config": rb"(?:AIza[\w-]{34,}|GOCSPX-[\w-]{24,}|[\w-]{15,}\.apps\.googleusercontent\.com)",
    "URL with credentials": rb"https?://[^/\s:@]+:[^/\s@]+@",
    "database connection": rb"(?i)(?:postgres(?:ql)?|mysql|mongodb(?:\+srv)?)://[^/\s]+@",
    "local network URL": rb"https?://(?:192\.168\.|10\.|172\.(?:1[6-9]|2\d|3[01])\.)\d+\.",
    "recording": rb"^(?:RIFF....WAVE|fLaC|OggS|ID3|FORM....AIFF)",
    "local database": rb"^SQLite format 3\0",
    "embedded application settings": rb'(?i)const (?:API_KEY|CLIENT_ID|CLIENT_SECRET|PROJECT_ID): &str = "[^"]+',
}
MATCHERS = {label: re.compile(pattern) for label, pattern in PATTERNS.items()}


def restricted(path):
    path = PurePosixPath(path.casefold())
    return (bool(FORBIDDEN_PARTS.intersection(path.parts))
            or path.name in FORBIDDEN_NAMES
            or path.name.startswith(".env")
            or path.suffix[1:] in FORBIDDEN_EXTENSIONS)


def git(*args):
    return subprocess.check_output(["git", *args])


def check_data(data, identifier):
    for label, pattern in MATCHERS.items():
        if pattern.search(data):
            raise SystemExit(f"Review {label} in {identifier}. Do not post the match in public.")


def history():
    if git("rev-parse", "--is-shallow-repository").strip() != b"false":
        raise SystemExit("Fetch the full history first.")
    # Inspect every name, even when a file has been deleted or renamed.
    names = git("log", "--all", "--no-renames", "--format=", "--name-only", "-z").split(b"\0")
    if any(restricted(name.decode("utf-8", "replace")) for name in set(names) if name):
        raise SystemExit("A restricted file appears in history. Review the changed paths privately.")
    objects = git("rev-list", "--objects", "--all", "--no-object-names").splitlines()
    count = 0
    with subprocess.Popen(["git", "cat-file", "--batch"], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE) as cat:
        for oid in objects:
            cat.stdin.write(oid + b"\n")
            cat.stdin.flush()
            obj, kind, size = cat.stdout.readline().split()
            if obj != oid or int(size) > 8 * 1024 * 1024:
                raise SystemExit("Unexpected or oversized object. Review privately.")
            content = cat.stdout.read(int(size))
            if len(content) != int(size) or cat.stdout.read(1) != b"\n":
                raise SystemExit("Incomplete Git object.")
            if kind != b"tree":
                check_data(content, oid.decode()[:12])
                count += 1
        cat.stdin.close()
        if cat.wait() != 0:
            raise SystemExit("Unable to read history.")
    print(f"Checked {count} Git objects including history and metadata.")


def standalone():
    modes = git("ls-files", "--stage", "-z").split(b"\0")
    if any(row and not row.startswith((b"100644 ", b"100755 ")) for row in modes):
        raise SystemExit("Review the new symlink or submodule privately.")
    config = json.loads(Path("apps/desktop/src-tauri/tauri.conf.json").read_text())
    if (config["identifier"] != "app.commabird.source"
            or config["bundle"].get("createUpdaterArtifacts") is not False
            or "updater" in config.get("plugins", {})
            or config["bundle"]["macOS"].get("signingIdentity") != "-"):
        raise SystemExit("Keep publisher configuration out of standalone builds.")
    print("Standalone identity, ad hoc signing and disabled updates confirmed.")


def demo():
    expected = {"CommaBird.html", "UI-NOTICES.txt", "LICENSE", "README.txt"}
    if {p.name for p in Path.cwd().iterdir()} != expected | {"CommaBird-demo.zip"}:
        raise SystemExit("Unexpected files in the demo.")
    for name in expected:
        path = Path(name)
        if not path.is_file() or path.is_symlink():
            raise SystemExit("Unexpected demo file type.")
        check_data(path.read_bytes(), name)
    print("Checked the published offline demo and notices.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--demo", action="store_true")
    if parser.parse_args().demo:
        demo()
    else:
        history()
        standalone()
