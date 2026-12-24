"""Exercise release authorization and byte-binding offline, with synthetic host responses."""
import base64
import copy
import os
from pathlib import Path
import shutil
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
                responses = [{"permission":permission}, {"deployment_branch_policy":{"protected_branches":True}, "protection_rules":[{"type":"required_reviewers",
                              "prevent_self_review": True}]}, [{"state":"approved", "user":{"login":reviewer},
                              "environments":[{"name":"desktop-production"}]}]]
                with patch.object(gate, "api", side_effect=responses):
                    if success: self.assertEqual("peer", gate.approval())
                    else:
                        with self.assertRaises(ValueError): gate.approval()

    def test_environment_cannot_accept_unrestricted_branches_or_tags(self):
        context = {"GITHUB_REF":"refs/heads/main", "GITHUB_REF_PROTECTED":"true", "GITHUB_ACTOR":"owner",
                   "GITHUB_RUN_ID":"2","GITHUB_TRIGGERING_ACTOR":"owner","GITHUB_RUN_ATTEMPT":"1", "GITHUB_REPOSITORY":gate.REPO}
        with patch.dict(os.environ, context):
            for policy in (None, {"custom_branch_policies": True}):
                responses = [{"permission":"admin"}, {"deployment_branch_policy":policy},
                             {"total_count":1, "branch_policies":[{"type":"tag", "name":"main"}]}]
                with patch.object(gate, "api", side_effect=responses), self.assertRaises(ValueError):
                    gate.approval()

    def test_reviewed_key_is_required(self):
        with patch.dict(os.environ, {"PUBLIC_KEY":"dGVzdA==", "REVIEWED_UPDATER_SHA256":"0"*64}):
            with self.assertRaises(ValueError):
                gate.check_updater_pin()
            os.environ["REVIEWED_UPDATER_SHA256"] = gate.hashlib.sha256(b"test").hexdigest()
            gate.check_updater_pin()

    def test_native_asset_draft_manifest_and_qa(self):
        for delivery in ("manual", "updater"):
            with self.subTest(delivery=delivery):
                self.check_candidate(delivery)

    def check_candidate(self, delivery):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, {"SHA":SHA, "VERSION":VERSION, "GITHUB_RUN_ID":"12","GITHUB_RUN_ATTEMPT":"1","UNSIGNED_SHA256":"c"*64,"VERIFIED_PUBLISHER":"test-publisher","VERIFIED_EXE_SHA256":"a"*64,"PUBLIC_KEY":"dGVzdA=="}):
            directory = Path(tmp)
            originals = directory / "original"
            names = ["Tetituts.dmg","Tetituts.app.tar.gz","Tetituts-setup.exe"]
            for name in names: (directory / name).write_bytes(b"package")
            signature = base64.b64encode(b"untrusted comment: test\nsignature\ntrusted comment: timestamp:123\tversion:1.2.3\nmac\n").decode()
            (directory / (names[1]+".sig")).write_text(signature)
            if delivery == "updater":
                (directory / (names[2]+".sig")).write_text(signature)
            for target in gate.FILES:
                gate.native(target, directory, delivery)
                (originals / target).mkdir(parents=True)
                # Check historical full receipts and the new digest-only Actions artifacts.
                artifact = directory / (f"native-{target}.json" if delivery == "manual" else f"native-{target}.sha256")
                shutil.copy(artifact, originals / target)
                names.append(f"native-{target}.json")
            assets = [{"name": n, "state":"uploaded", "id":i,
                       "url":f"https://api.github.com/repos/{gate.REPO}/releases/assets/{i}"} for i,n in enumerate(names,1)]
            release = {"assets":assets,"tag_name":"v"+VERSION,"draft":True,"target_commitish":SHA}
            def verify(meta):
                return gate.verify_assets(directory,originals,meta,SHA,VERSION,"12")
            with patch.object(gate.subprocess, "run") as minisign:
                manifest, hashes = verify(release)
                platforms = manifest["platforms"]
                self.assertEqual(2 if delivery == "updater" else 1, minisign.call_count)
                expected = set(gate.TARGETS["darwin"])
                if delivery == "updater":
                    expected.update(gate.TARGETS["windows"])
                    for key in gate.TARGETS["windows"]:
                        self.assertEqual({"url":assets[2]["url"], "signature":signature}, platforms[key])
                self.assertEqual(expected, set(platforms))
                gate.verify_delivery(delivery, platforms)
                with self.assertRaises(ValueError):
                    gate.verify_delivery("manual" if delivery == "updater" else "updater", platforms)
                with self.assertRaises(ValueError):
                    gate.verify_delivery("", platforms)
                receipt = directory / "native-windows.json"
                original = receipt.read_bytes()
                altered = gate.read_json(receipt)
                altered["updater"] = gate.updater_config(delivery != "updater")
                gate.write_json(receipt, altered)
                with self.assertRaisesRegex(ValueError, "original native receipts"): verify(release)
                receipt.write_bytes(original)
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
            manual = {k:v for k,v in results.items() if k not in ("pilot_p_to_b","pilot_n_to_b","relaunch")}
            windows = dict(manual)
            if delivery == "updater":
                windows = dict(results)
                for name in ("interruption", "repair"):
                    windows[name] = {"result":"pass","evidence":"synthetic Windows fixture"}
            qa = {"sha":SHA,"version":VERSION,"candidate_run":"12","files":hashes,
                  "targets":{"darwin":results,"windows":windows}}
            with self.assertRaisesRegex(ValueError, "GF-DRAG"):
                gate.verify_qa(qa,SHA,VERSION,"12",hashes,platforms)
            qa["native_drag"] = self.drag_record()
            with patch.object(gate, "read_json", return_value=self.drag_matrix()):
                gate.verify_qa(qa,SHA,VERSION,"12",hashes,platforms)
            wrong = copy.deepcopy(qa)
            wrong["targets"]["darwin"]["pilot_n_to_b"]["result"] = "pending"
            with self.assertRaises(ValueError): gate.verify_qa(wrong,SHA,VERSION,"12",hashes,platforms)
            with self.assertRaises(ValueError): gate.verify_qa(qa,SHA,VERSION,"13",hashes,platforms)
            if delivery == "updater":
                for name in ("pilot_p_to_b", "pilot_n_to_b", "relaunch", "interruption", "repair"):
                    wrong = copy.deepcopy(qa)
                    del wrong["targets"]["windows"][name]
                    with self.assertRaisesRegex(ValueError, "gates missing"):
                        gate.verify_qa(wrong,SHA,VERSION,"12",hashes,platforms)

    @staticmethod
    def drag_record():
        return {"direction": "X-DRAG-windows-macos", "route": "lan",
                "result": "pass", "evidence": "fixture/physical/GF-DRAG/12"}

    @staticmethod
    def drag_matrix():
        return [{"os": os_id, "role": "both", "feature": "drag_native", "route": "lan",
                 "code_status": "app-compiled", "gate_status": "pending-validation"}
                for os_id in ("windows", "macos")]

    def test_native_drag_requires_passing_cross_os_record(self):
        with patch.object(gate, "read_json", return_value=self.drag_matrix()):
            for fields in ({"direction": "X-DRAG-windows-windows"}, {"direction": "X-DRAG-macos-macos"},
                           {"direction": "X-DRAG-linux_wayland-macos"}, {"direction": "X-DRAG-linux-linux"},
                           {"direction": "X-DRAG-windows-macos-extra"}, {"direction": "drop_zone"},
                           {"direction": None}, {"route": "other"}, {"route": None},
                           {"result": "pending-validation"}, {"result": "skip"}, {"evidence": "  "},
                           {"evidence": False}):
                with self.subTest(fields=fields), self.assertRaisesRegex(ValueError, "GF-DRAG"):
                    gate.verify_native_drag(self.drag_record() | fields)

    def test_native_drag_matches_both_endpoints_on_one_route(self):
        record = self.drag_record()
        matrix = self.drag_matrix()
        for endpoint in matrix:
            for fields in ({"code_status": "not-implemented"}, {"code_status": ""},
                           {"feature": "drop_zone"}, {"route": "ble"}, {"role": "target"}):
                rows = [row | fields if row is endpoint else row for row in matrix]
                with self.subTest(os=endpoint["os"], fields=fields), patch.object(gate, "read_json", return_value=rows):
                    with self.assertRaisesRegex(ValueError, "GF-DRAG"):
                        gate.verify_native_drag(record)
        with patch.object(gate, "read_json", return_value=matrix + matrix[:1]):
            with self.assertRaisesRegex(ValueError, "GF-DRAG"):
                gate.verify_native_drag(record)

    def test_native_drag_one_direction_suffices_without_granting_full_matrix_support(self):
        systems = ("macos", "linux", "windows")
        for route in ("lan", "ble", "tailscale"):
            for source in systems:
                for target in systems:
                    if source == target:
                        continue
                    rows = [row | {"os": system, "route": route}
                            for row, system in zip(self.drag_matrix(), (source, target))]
                    with patch.object(gate, "read_json", return_value=rows):
                        gate.verify_native_drag(self.drag_record() | {
                            "direction": f"X-DRAG-{source}-{target}", "route": route})

    def test_receipt_rejects_duplicate_qa_fields(self):
        with self.assertRaisesRegex(ValueError, "Duplicate"):
            gate.parse_qa(b'{"native_drag":{"result":"failed","result":"pass"}}')

    def test_version_bounds(self):
        gate.validate_inputs(SHA, "65535.65535.65535")
        for version in ("1.2.65536","1.2.03","1.2.-1","main"):
            with self.assertRaises(ValueError): gate.validate_inputs(SHA,version)

if __name__ == "__main__":
    unittest.main()
