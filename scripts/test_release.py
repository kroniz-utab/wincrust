"""scripts/release.sh against stub gh, git, docker, sleep and package.sh."""
import hashlib
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REPO = "kroniz-utab/wincrust"
SHA = "a" * 40
ARCHIVE = "wincrust-0.1.0.tar.zst"

# One program for every stub: it keeps the "GitHub" state in state.json and fails call FAIL_AT.
STUB = r'''#!/usr/bin/env -S python3 -I -S
import hashlib, json, os, shutil, subprocess, sys, time
from pathlib import Path
root = Path(os.environ["STUB_ROOT"])
name, args = Path(sys.argv[0]).name, sys.argv[1:]
if name == "sleep":
    time.sleep(0.02)
    sys.exit()
state = json.loads((root / "state.json").read_text())
line = " ".join([name, *args])
state["calls"].append(line)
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
    if args[0] == "show":
        done(out='version = "0.1.0"')
    if args[0] == "ls-remote" and state["tag"]:
        done(out=state["tag"] + "\trefs/tags/v0.1.0^{}")
    if args[0] == "push":
        state["tag"] = "''' + SHA + r'''"
    done()
if name == "package.sh":
    work = root / "work"
    work.mkdir(exist_ok=True)
    for file in ("LICENSE", "NOTICE", "THIRD-PARTY-LICENSES.txt"):
        (work / file).write_text("text\n")
    (work / "wincrust").write_text("#!/bin/sh\necho wincrust %s\n" % state["binary_version"])
    (work / "wincrust").chmod(0o755)
    Path("dist").mkdir()
    subprocess.run(["tar", "--zstd", "-cf", "dist/''' + ARCHIVE + r'''", "-C", work, "."], check=True)
    digest = hashlib.sha256(Path("dist/''' + ARCHIVE + r'''").read_bytes()).hexdigest()
    Path("dist/marketplace.toml").write_text('sha256 = "%s"\n' % digest)
    done()
if name == "docker":
    done()
if args[0] == "api":
    path = next(a for a in args if a.startswith("repos/"))
    if "/rulesets/" in path:
        rule = path.rsplit("/", 1)[1]
        if "PUT" in args:
            value = args[-1].split("=")[1]
            if value == "active" and rule == state["stuck"]:
                done(1)
            state["rulesets"][rule] = value
            done()
        done(out=state["rulesets"][rule])
    if path.endswith("/rulesets"):
        done(out="phase0-freeze-stable\t11\nphase0-freeze-release-tags\t22")
    if "releases?" in path:
        rows = ["%s\tv0.1.0\t%s" % (r["id"], str(r["draft"]).lower()) for r in state["releases"]]
        done(out="\n".join(rows))
    release = state["releases"][0]
    if "PATCH" in args:
        release["draft"] = False
        done()
    done(out="\n".join([str(release["draft"]).lower(), *sorted(release["assets"])]))
if args[:2] == ["pr", "view"]:
    field = args[args.index("--json") + 1]
    done(out={"state": state["pr"], "baseRefName": "stable", "headRefOid": "b" * 40,
              "mergeCommit": "''' + SHA + r'''"}[field])
if args[:2] == ["pr", "merge"]:
    state["pr"] = "MERGED"
if args[:2] == ["run", "list"]:
    done(out="7")
if args[:2] == ["run", "view"]:
    done(out=state["ci"])
if args[:2] == ["release", "create"]:
    assets = root / "assets"
    assets.mkdir()
    for file in (a for a in args if a.startswith("dist/") and a != "dist/notes.md"):
        shutil.copy(file, assets)
    state["releases"].append({"id": 5, "draft": True, "assets": sorted(os.listdir(assets))})
if args[:2] == ["release", "download"]:
    for file in (root / "assets").iterdir():
        shutil.copy(file, args[args.index("--dir") + 1])
done()
'''


class Release(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.tmp = Path(temp.name)
        self.reset()

    def reset(self, **changes):
        shutil.rmtree(self.tmp)
        (self.tmp / "bin").mkdir(parents=True)
        (self.tmp / "repo/scripts").mkdir(parents=True)
        shutil.copy(ROOT / "scripts/release.sh", self.tmp / "repo/scripts")
        (self.tmp / "repo/CHANGELOG.md").write_text("## [0.1.0]\n\n- note\n")
        for stub in ("bin/gh", "bin/git", "bin/docker", "bin/sleep", "repo/scripts/package.sh"):
            (self.tmp / stub).write_text(STUB)
            (self.tmp / stub).chmod(0o755)
        url = f"https://github.com/{REPO}.git"
        state = {"calls": [], "fail_at": 0, "stuck": None, "fetch_url": url, "push_url": url,
                 "rulesets": {"11": "active", "22": "active"}, "pr": "OPEN", "tag": None,
                 "releases": [], "ci": "completed success", "binary_version": "0.1.0"}
        state.update(changes)
        (self.tmp / "state.json").write_text(json.dumps(state))

    def start(self):
        env = dict(os.environ, STUB_ROOT=str(self.tmp), PATH=f"{self.tmp}/bin:{os.environ['PATH']}")
        return subprocess.Popen(["bash", "scripts/release.sh", "7", "0.1.0"], cwd=self.tmp / "repo",
                                env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)

    def state(self):
        return json.loads((self.tmp / "state.json").read_text())

    def run_case(self, code=None, **changes):
        """Run once and check what holds in every case."""
        self.reset(**changes)
        process = self.start()
        out = process.communicate(timeout=60)[0]
        return self.check(process.returncode, out, code)

    def check(self, returncode, out, code):
        state = self.state()
        if code is not None:
            self.assertEqual(returncode, code, out)
        calls = state["calls"]
        self.assertFalse([c for c in calls if "delete" in c.lower()], calls)
        disabled = [i for i, c in enumerate(calls) if c.endswith("enforcement=disabled")]
        for rule in ("11", "22"):
            if disabled:
                restore = f"gh api -X PUT repos/{REPO}/rulesets/{rule} -f enforcement=active"
                self.assertIn(restore, calls[disabled[0]:], out)
            if rule != state["stuck"]:
                self.assertEqual(state["rulesets"][rule], "active", out)
        if any(not r["draft"] for r in state["releases"]) and returncode == 0:
            self.assertTrue(any("release download" in c for c in calls))
        return returncode, out, state

    def published(self, state):
        return [r for r in state["releases"] if not r["draft"]]

    def test_success(self):
        _, _, state = self.run_case(0)
        self.assertEqual(self.published(state)[0]["assets"], ["marketplace.toml", ARCHIVE])

    def test_success_when_already_merged_and_tagged(self):
        _, _, state = self.run_case(0, pr="MERGED", tag=SHA)
        self.assertFalse([c for c in state["calls"] if "disabled" in c or "git push" in c])
        self.assertTrue(self.published(state))

    def test_every_call_fails_in_turn(self):
        for merged in ("OPEN", "MERGED"):
            calls = self.run_case(0, pr=merged)[2]["calls"]
            puts = [i for i, c in enumerate(calls, 1) if "-X PUT" in c]
            publish = next(i for i, c in enumerate(calls, 1) if "-X PATCH" in c)
            for number, call in enumerate(calls, 1):
                with self.subTest(pr=merged, number=number, call=call):
                    # The handler's own PUTs may fail: the read-back shows "active".
                    expected = 0 if number in puts[-2:] else None
                    code, out, state = self.run_case(expected, pr=merged, fail_at=number)
                    if expected is None:
                        self.assertNotEqual(code, 0, out)
                    if number <= publish:
                        self.assertFalse(self.published(state), out)

    def test_sigterm_while_waiting_for_ci(self):
        self.reset(ci="in_progress ")
        process = self.start()
        deadline = time.time() + 30
        while not any("run view" in c for c in self.try_calls()) and time.time() < deadline:
            time.sleep(0.01)
        process.send_signal(signal.SIGTERM)
        out = process.communicate(timeout=30)[0]
        _, _, state = self.check(process.returncode, out, 143)
        self.assertFalse(state["releases"])
        self.assertIsNone(state["tag"])

    def try_calls(self):
        try:
            return self.state()["calls"]
        except ValueError:  # read while a stub was writing
            return []

    def refused(self, **changes):
        _, out, state = self.run_case(1, **changes)
        self.assertFalse([c for c in state["calls"] if "-X " in c or " merge " in c or "git push" in c
                          or "release create" in c], state["calls"])
        return out

    def test_leftover_draft(self):
        out = self.refused(releases=[{"id": 3, "draft": True, "assets": []}])
        self.assertIn("Delete it by hand", out)

    def test_release_exists(self):
        self.assertIn("already published", self.refused(releases=[{"id": 3, "draft": False, "assets": []}]))

    def test_tag_exists(self):
        self.refused(tag="c" * 40)
        self.refused(tag="c" * 40, pr="MERGED")

    def test_origin_wrong(self):
        self.refused(fetch_url="https://github.com/someone/wincrust")
        self.refused(push_url="https://github.com/someone/wincrust")

    def test_ruleset_not_active_at_the_start(self):
        self.reset(rulesets={"11": "disabled", "22": "active"})
        process = self.start()
        out = process.communicate(timeout=60)[0]
        self.assertEqual(process.returncode, 1, out)
        self.assertFalse([c for c in self.state()["calls"] if "-X " in c])

    def test_restore_of_the_first_ruleset_fails(self):
        _, out, state = self.run_case(1, stuck="11")
        self.assertIn("ruleset 11 is NOT RESTORED", out)
        self.assertEqual(state["rulesets"], {"11": "disabled", "22": "active"})

    def test_restore_fails_after_a_published_release(self):
        # Tag already there, so only the restore handler touches the rulesets.
        _, out, state = self.run_case(1, pr="MERGED", tag=SHA, stuck="22")
        self.assertIn("ruleset 22 is NOT RESTORED", out)
        self.assertTrue(self.published(state))

    def test_bad_asset_stays_a_draft(self):
        _, _, state = self.run_case(1, binary_version="0.0.9")
        self.assertTrue(state["releases"][0]["draft"])


if __name__ == "__main__":
    unittest.main()
