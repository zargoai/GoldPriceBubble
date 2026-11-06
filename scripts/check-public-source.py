"""Check tracked/staged source without printing sensitive matching values."""
import argparse
from pathlib import PurePosixPath
import re
import subprocess
import sys


def git(*args):
    return subprocess.check_output(["git", *args])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--staged", action="store_true", help="Inspect the complete index, not worktree files")
    options = parser.parse_args()
    paths = [p for p in git("ls-files", "-z").decode().split("\0") if p]
    patterns = {
        "private deployment hostname": re.compile(r"(?:api|apk|ticket)\." + "zargo" + r"\.top|(?:apk|gold-price)-\d+\.cos\."),
        "private key block": re.compile(r"-----BEGIN (?:[A-Z ]+ )?PRIVATE KEY-----"),
        "credential in URL": re.compile(r"(?:https?|postgres(?:ql)?)://[^\s/:]+:[^\s$<{@]+@"),
        "personal profile path": re.compile(r"[A-Z]:[/\\]Users[/\\](?!Public(?:[/\\]|$)|<)[\w.-]+[/\\]", re.I),
        "generated co-author trailer": re.compile(r"^Co-authored-by:.*(?:" + "Open" + r"AI|Chat" + r"GPT|Co" + r"dex)", re.I | re.M),
    }
    own_identity = re.compile("Lucas" + r" Lee|GEM" + r"-Jay|240118" + r"3988@qq\.com|com\." + "lucas" + r"\.goldprice", re.I)
    errors = []
    for name in paths:
        parts = PurePosixPath(name).parts
        private = (
            any(part in {"node_modules", ".history", ".cursor", ".gocache", "__pycache__"} or part.startswith("target") for part in parts)
            or name == "src/config.js"
            or (PurePosixPath(name).name.startswith(".env") and not name.endswith(".example"))
            or name.endswith((".key", ".pem", ".pfx", ".sig", ".bak", ".exe", ".msi", ".tex"))
            or "/historyPrice/" in name or "/klineData/" in name
            or PurePosixPath(name).name in {"tauri-state.json", "tauri-state.previous.json", "session-state.json", "client-identity.json", "bubble-position.json"}
        )
        if private:
            errors.append((name, "private or generated file"))
            continue
        try:
            raw = git("show", ":" + name) if options.staged else open(name, "rb").read()
            if b"\0" in raw[:4096]:
                continue
            text = raw.decode("utf-8-sig")
        except UnicodeDecodeError:
            continue
        for reason, pattern in patterns.items():
            if pattern.search(text):
                errors.append((name, reason))
        # Legal notices retain upstream authorship; do not erase third-party attribution.
        if name != "THIRD_PARTY_NOTICES.txt" and own_identity.search(text):
            errors.append((name, "personal project attribution"))
    for name, reason in errors:
        print(f"FAIL {name}: {reason}")
    if errors:
        print(f"Public-source audit failed: {len(errors)} finding(s); matching values withheld.")
        return 1
    print(f"Public-source audit passed: {len(paths)} tracked files. This is a focused check, not a complete secret scanner.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
