"""scripts/publish-release.sh against stub gh, git, file and release-notes.sh."""
import hashlib
import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REPO = "kroniz-utab/wincrust"
SHA = "a" * 40
ARCHIVE = "wincrust-0.1.0.tar.zst"
ASSETS = ["marketplace.toml", ARCHIVE]

# One program for every stub: it keeps the "GitHub" state in state.json and fails call FAIL_AT.
STUB = r'''#!/usr/bin/env -S python3 -I -S
import json, os, shutil, sys
from pathlib import Path
root = Path(os.environ["STUB_ROOT"])
name, args = Path(sys.argv[0]).name, sys.argv[1:]
state = json.loads((root / "state.json").read_text())
state["calls"].append(" ".join([name, *args]))
def done(code=0, out=None):
    (root / "state.json").write_text(json.dumps(state))
    if out is not None:
        print(out)
    sys.exit(code)
if len(state["calls"]) == state["fail_at"]:
    done(1)
if name == "git":
    if args[:2] == ["remote", "get-url"]:
        done(out=state["push_url" if "--push" in args else "fetch_url"])
    if args[0] == "ls-remote" and state["tag"]:
        done(out=state["tag"] + "\trefs/tags/v0.1.0")
    done()
if name == "file":
    done(out=state["linking"])
if name == "release-notes.sh":
    done(out="- note")
if args[0] == "api":
    path = next(a for a in args if a.startswith("repos/"))
    if path.endswith("/git/refs"):
        state["tag"] = args[-1].split("=")[1]
        done()
    if "releases?" in path:
        rows = ["%s\tv0.1.0\t%s" % (r["id"], str(r["draft"]).lower()) for r in state["releases"]]
        done(out="\n".join(rows))
    release = state["releases"][0]
    if "PATCH" in args:
        release["draft"] = False
        done()
    done(out="\n".join([str(release["draft"]).lower(), *sorted(release["assets"])]))
if args[:2] == ["release", "create"]:
    assets = root / "assets"
    assets.mkdir()
    for file in (a for a in args if a.startswith("dist/")):
        shutil.copy(file, assets)
    state["releases"].append({"id": 5, "draft": True, "assets": sorted(os.listdir(assets))})
if args[:2] == ["release", "download"]:
    back = Path(args[args.index("--dir") + 1])
    back.mkdir()
    for file in (root / "assets").iterdir():
        shutil.copy(file, back)
done()
'''


class Publish(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.tmp = Path(temp.name) / "case"

    def reset(self, **changes):
        shutil.rmtree(self.tmp, ignore_errors=True)
        (self.tmp / "bin").mkdir(parents=True)
        (self.tmp / "repo/scripts").mkdir(parents=True)
        shutil.copy(ROOT / "scripts/publish-release.sh", self.tmp / "repo/scripts")
        for stub in ("bin/gh", "bin/git", "bin/file", "repo/scripts/release-notes.sh"):
            (self.tmp / stub).write_text(STUB)
            (self.tmp / stub).chmod(0o755)
        url = f"https://github.com/{REPO}.git"
        state = {"calls": [], "fail_at": 0, "fetch_url": url, "push_url": url, "tag": None,
                 "releases": [], "linking": "static-pie linked"}
        binary_version = changes.pop("binary_version", "0.1.0")
        catalog_sha = changes.pop("catalog_sha", None)
        state.update(changes)
        (self.tmp / "state.json").write_text(json.dumps(state))

        work, dist = self.tmp / "work", self.tmp / "repo/dist/release"
        work.mkdir()
        dist.mkdir(parents=True)
        for file in ("LICENSE", "NOTICE", "THIRD-PARTY-LICENSES.txt"):
            (work / file).write_text("text\n")
        # Leaves a mark when it is run.
        (work / "wincrust").write_text(f'#!/bin/sh\ntouch "{self.tmp}/ran"\necho wincrust {binary_version}\n')
        (work / "wincrust").chmod(0o755 if binary_version else 0o644)
        subprocess.run(["tar", "--zstd", "-cf", dist / ARCHIVE, "-C", work, "."], check=True)
        digest = catalog_sha or hashlib.sha256((dist / ARCHIVE).read_bytes()).hexdigest()
        (dist / "marketplace.toml").write_text(
            f'version = "0.1.0"\narchive = "https://github.com/{REPO}/releases/download/v0.1.0/{ARCHIVE}"\n'
            f'sha256 = "{digest}"\n')
        if state["releases"]:  # GitHub already holds the assets
            shutil.copytree(dist, self.tmp / "assets")

    def run_case(self, code=None, *args, **changes):
        self.reset(**changes)
        env = dict(os.environ, STUB_ROOT=str(self.tmp), PATH=f"{self.tmp}/bin:{os.environ['PATH']}",
                   TAG="v0.1.0", GITHUB_SHA=SHA, GITHUB_OUTPUT=str(self.tmp / "output"))
        process = subprocess.run(["bash", "scripts/publish-release.sh", *args], cwd=self.tmp / "repo",
                                 env=env, capture_output=True, text=True, timeout=60)
        out = process.stdout + process.stderr
        state = json.loads((self.tmp / "state.json").read_text())
        if code is not None:
            self.assertEqual(process.returncode, code, out)
        self.assertFalse([c for c in state["calls"] if "delete" in c.lower()], state["calls"])
        return process.returncode, out, state

    def output(self):
        path = self.tmp / "output"
        return path.read_text() if path.exists() else ""

    def published(self, state):
        return [r for r in state["releases"] if not r["draft"]]

    def untouched(self, code=1, **changes):
        _, out, state = self.run_case(code, **changes)
        self.assertFalse([c for c in state["calls"] if "-X " in c or "release create" in c], state["calls"])
        return out

    def test_success(self):
        _, _, state = self.run_case(0)
        self.assertEqual(self.published(state)[0]["assets"], ASSETS)
        self.assertFalse((self.tmp / "ran").exists(), "the publish job ran the binary")
        self.assertEqual(self.output(), "published=true\n")

    def test_every_call_fails_in_turn(self):
        calls = self.run_case(0)[2]["calls"]
        publish = next(i for i, c in enumerate(calls, 1) if "-X PATCH" in c)
        for number, call in enumerate(calls, 1):
            with self.subTest(number=number, call=call):
                code, out, state = self.run_case(fail_at=number)
                self.assertNotEqual(code, 0, out)
                self.assertEqual(self.output(), "")
                if number <= publish:
                    self.assertFalse(self.published(state), out)

    def test_leftover_draft(self):
        out = self.untouched(releases=[{"id": 3, "draft": True, "assets": []}])
        self.assertIn("Delete it by hand", out)

    def test_release_exists(self):
        published = {"tag": SHA, "releases": [{"id": 3, "draft": False, "assets": ASSETS}]}
        self.untouched(0, **published)
        self.assertEqual(self.output(), "published=true\n")
        for changes in ({"binary_version": ""}, {"catalog_sha": "0" * 64},
                        {"releases": [{"id": 3, "draft": False, "assets": ASSETS[:1]}]},
                        *({"fail_at": n} for n in range(1, len(self.run_case(0, **published)[2]["calls"]) + 1))):
            with self.subTest(changes):
                code, out, _ = self.run_case(**{**published, **changes})
                self.assertNotEqual(code, 0, out)
                self.assertEqual(self.output(), "")

    def test_tag_exists_elsewhere(self):
        self.untouched(0, tag="c" * 40)
        self.assertEqual(self.output(), "")

    def test_tag_exists_on_the_commit(self):
        _, _, state = self.run_case(0, tag=SHA)
        self.assertFalse([c for c in state["calls"] if "git/refs" in c])

    def test_origin_wrong(self):
        self.untouched(fetch_url="https://github.com/someone/wincrust")
        self.untouched(push_url="https://github.com/someone/wincrust")

    def test_bad_assets_stay_a_draft(self):
        for changes in ({"binary_version": ""}, {"catalog_sha": "0" * 64}):
            with self.subTest(changes):
                _, _, state = self.run_case(1, **changes)
                self.assertTrue(state["releases"][0]["draft"])

    def test_check_mode_runs_the_binary_and_calls_no_github(self):
        _, _, state = self.run_case(0, "check", "dist/release")
        self.assertFalse([c for c in state["calls"] if not c.startswith("file ")])
        self.assertTrue((self.tmp / "ran").exists())
        self.run_case(1, "check", "dist/release", binary_version="0.0.9")
        self.run_case(1, "check", "dist/release", linking="dynamically linked")


if __name__ == "__main__":
    unittest.main()
