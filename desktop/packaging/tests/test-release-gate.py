"""Exercise release authorization and byte-binding offline, with synthetic host responses."""
import base64
import copy
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import release_gate as gate

SHA = "a" * 40
VERSION = "1.2.3"


class Gates(unittest.TestCase):
    def test_ci_requires_exact_latest_attempt_and_all_jobs(self):
        run = {"workflow_id": 4, "repository": {"full_name": gate.REPO}, "head_repository": {"full_name": gate.REPO},
               "head_branch": "main", "event": "push", "head_sha": SHA, "status": "completed",
               "conclusion": "success", "run_attempt": 3}
        jobs = [{"name": name, "head_sha": SHA, "conclusion": "success"} for name in gate.CI]

        def verify(meta, checks, newest=12):
            def api(path):
                return {"actions/workflows/ci.yml": {"id": 4}, "actions/runs/12": meta,
                        f"actions/workflows/4/runs?branch=main&head_sha={SHA}&per_page=100":
                        {"total_count":1, "workflow_runs":[{"id":newest,"event":"push"}]},
                        "actions/runs/12/attempts/3/jobs?per_page=100": {"total_count": len(checks), "jobs": checks}}[path]
            with patch.object(gate, "api", api):
                gate.run_jobs("12", SHA, "ci.yml", gate.CI)
        verify(run, jobs)
        with self.assertRaises(ValueError): verify(run, jobs, newest=13)
        for change in ({"head_sha":"b"*40}, {"workflow_id":5}, {"conclusion":"failure"},
                       {"head_repository":{"full_name":"other/repo"}}, {"event":"pull_request"}):
            with self.assertRaises(ValueError): verify(run | change, jobs)
        for checks in (jobs[1:], jobs + jobs[:1], [jobs[0] | {"conclusion":"skipped"}, *jobs[1:]],
                       [jobs[0] | {"conclusion":"cancelled"}, *jobs[1:]]):
            with self.assertRaises(ValueError): verify(run, checks)

    def test_separate_reviewer_and_authorized_actor(self):
        env = {"GITHUB_REF":"refs/heads/main", "GITHUB_REF_PROTECTED":"true", "GITHUB_ACTOR":"owner",
               "GITHUB_RUN_ID":"2","GITHUB_TRIGGERING_ACTOR":"owner","GITHUB_RUN_ATTEMPT":"1", "GITHUB_REPOSITORY":gate.REPO}
        with patch.dict(os.environ, env):
            for permission, reviewer, success in (("admin","peer",True), ("write","peer",False), ("admin","owner",False)):
                responses = [{"permission":permission}, {"protection_rules":[{"type":"required_reviewers",
                              "prevent_self_review": True}]}, [{"state":"approved", "user":{"login":reviewer},
                              "environments":[{"name":"desktop-production"}]}]]
                with patch.object(gate, "api", side_effect=responses):
                    if success: self.assertEqual("peer", gate.approval())
                    else:
                        with self.assertRaises(ValueError): gate.approval()

    def test_native_asset_draft_manifest_and_qa(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, {"SHA":SHA, "VERSION":VERSION, "GITHUB_RUN_ID":"12","GITHUB_RUN_ATTEMPT":"1","VERIFIED_PUBLISHER":"test-publisher","VERIFIED_EXE_SHA256":"a"*64,"PUBLIC_KEY":"dGVzdA=="}):
            directory = Path(tmp)
            names = ["Tetituts.dmg","Tetituts.app.tar.gz","Tetituts-setup.exe"]
            for name in names: (directory / name).write_bytes(b"package")
            signature = base64.b64encode(b"trusted comment: timestamp:123\tversion:1.2.3\n").decode()
            (directory / (names[1]+".sig")).write_text(signature)
            for target in gate.FILES:
                gate.native(target, directory)
                names.append(f"native-{target}.json")
            assets = [{"name": n, "state":"uploaded", "id":i,
                       "url":f"https://api.github.com/repos/{gate.REPO}/releases/assets/{i}"} for i,n in enumerate(names,1)]
            release = {"assets":assets,"tag_name":"v"+VERSION,"draft":True,"target_commitish":SHA}
            def verify(meta):
                return gate.verify_assets(directory,meta,SHA,VERSION,"12")
            with patch.object(gate.subprocess, "run") as minisign:
                manifest, hashes = verify(release)
                self.assertEqual(1, minisign.call_count)
                self.assertEqual(set(gate.TARGETS["darwin"]),set(manifest["platforms"]))
                with self.assertRaises(ValueError): verify(release | {"draft":False})
                with self.assertRaises(ValueError): verify(release | {"target_commitish":"b"*40})
                (directory / names[2]).write_bytes(b"modified")
                with self.assertRaises(ValueError): verify(release)
                (directory / names[2]).write_bytes(b"package")
                for forbidden in ("linux.AppImage", "qa.json"):
                    with self.assertRaises(ValueError): verify(release | {"assets":assets + [{"name":forbidden}]})
                minisign.side_effect = RuntimeError("bad signature")
                with self.assertRaises(RuntimeError): verify(release)
            results = {k:{"result":"pass","evidence":"synthetic fixture"} for k in gate.GATES}
            qa = {"sha":SHA,"version":VERSION,"candidate_run":"12","files":hashes,
                  "targets":{"darwin":results,"windows":{k:v for k,v in results.items() if k not in
                             ("pilot_p_to_b","pilot_n_to_b","relaunch")}}}
            gate.verify_qa(qa,SHA,VERSION,"12",hashes)
            wrong = copy.deepcopy(qa)
            wrong["targets"]["darwin"]["pilot_n_to_b"]["result"] = "pending"
            with self.assertRaises(ValueError): gate.verify_qa(wrong,SHA,VERSION,"12",hashes)
            with self.assertRaises(ValueError): gate.verify_qa(qa,SHA,VERSION,"13",hashes)

    def test_version_bounds(self):
        gate.validate_inputs(SHA, "65535.65535.65535")
        for version in ("1.2.65536","1.2.03","1.2.-1","main"):
            with self.assertRaises(ValueError): gate.validate_inputs(SHA,version)

if __name__ == "__main__":
    unittest.main()
