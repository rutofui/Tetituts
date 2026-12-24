"""Verify GitHub run provenance and candidate bytes before changing draft visibility."""
import base64
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from urllib.parse import quote

REPO = "rutofui/Tetituts"
CI = {"test (linux)", "test (macos)", "test (windows)", "desktop --features dev-hooks (macos)",
      "desktop --features ble (macos)", "ui tests + rustfmt"}
TARGETS = {"darwin": ("darwin-aarch64", "darwin-x86_64", "darwin-aarch64-app", "darwin-x86_64-app"),
           "windows": ("windows-x86_64", "windows-x86_64-nsis")}
FILES = {"darwin": (".dmg", ".app.tar.gz"), "windows": ("-setup.exe",)}
UPDATE_FILE = {"darwin": ".app.tar.gz", "windows": "-setup.exe"}
GATES = {"clean_install", "upgrade", "uninstall_reinstall", "no_hooks", "pilot_n_to_b",
         "pilot_p_to_b", "native_signature", "relaunch", "accessibility", "bundled_claims",
         "dependency_review"}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def gh(*args):
    return subprocess.check_output(["gh", *map(str, args)])


def api(path):
    return json.loads(gh("api", f"repos/{REPO}/{path}"))


def digest(path):
    result = hashlib.sha256()
    with path.open("rb") as file:
        for chunk in iter(lambda: file.read(1024 * 1024), b""):
            result.update(chunk)
    return result.hexdigest()


def validate_inputs(sha, version):
    require(re.fullmatch(r"[0-9a-f]{40}", sha), "Invalid candidate SHA")
    parts = version.split(".")
    require(len(parts) == 3 and all(re.fullmatch(r"0|[1-9][0-9]{0,4}", x)
                                    and int(x) <= 65535 for x in parts), "Invalid Windows version")


def run_jobs(run_id, sha, workflow, required):
    require(re.fullmatch(r"[1-9][0-9]*", run_id), "Invalid run ID")
    workflow_id = api("actions/workflows/" + workflow)["id"]
    run = api("actions/runs/" + run_id)
    require(run["workflow_id"] == workflow_id and run["repository"]["full_name"] == REPO
            and run["head_repository"]["full_name"] == REPO and run["head_branch"] == "main"
            and run["event"] in ("push", "workflow_dispatch", "schedule")
            and run["head_sha"] == sha and run["status"] == "completed"
            and run["conclusion"] == "success", "Run provenance, SHA or conclusion mismatch")
    recent = api(f"actions/workflows/{workflow_id}/runs?branch=main&head_sha={sha}&per_page=100")
    require(len(recent["workflow_runs"]) == recent["total_count"], "Incomplete same-SHA run list")
    eligible = [item["id"] for item in recent["workflow_runs"] if item["event"] in ("push", "workflow_dispatch", "schedule")]
    # A later promotion dispatch shares the production workflow, but never replaces a candidate build.
    if workflow == "ci.yml":
        require(eligible and max(eligible) == int(run_id), "A more recent CI run exists at this SHA")
    attempt = run["run_attempt"]
    data = api(f"actions/runs/{run_id}/attempts/{attempt}/jobs?per_page=100")
    require(len(data["jobs"]) == data["total_count"], "Incomplete job list")
    for name in required:
        matches = [job for job in data["jobs"] if job["name"] == name]
        require(len(matches) == 1 and matches[0]["conclusion"] == "success"
                and matches[0]["head_sha"] == sha, f"Missing or unsuccessful job: {name}")


def approval():
    env = "desktop-production"
    require(os.environ["GITHUB_REPOSITORY"] == REPO and os.environ["GITHUB_REF"] == "refs/heads/main"
            and os.environ["GITHUB_REF_PROTECTED"] == "true", "Protected main required")
    actor = os.environ["GITHUB_ACTOR"]
    require(os.environ["GITHUB_TRIGGERING_ACTOR"] == actor and os.environ["GITHUB_RUN_ATTEMPT"] == "1",
            "A fresh dispatch by the original actor is required")
    perm = api("collaborators/" + quote(actor, safe="") + "/permission")
    require(perm["permission"] == "admin", "Release dispatch requires a repository administrator")
    environment = api("environments/" + env)
    policy = environment.get("deployment_branch_policy") or {}
    if policy.get("custom_branch_policies"):
        branches = api(f"environments/{env}/deployment-branch-policies?per_page=100")
        require(branches["total_count"] == 1 and
                [(p.get("type"), p["name"]) for p in branches["branch_policies"]] == [("branch", "main")],
                "Only main may deploy to production")
    else:
        require(policy.get("protected_branches") is True, "Unrestricted production environment")
    rules = environment["protection_rules"]
    require(any(rule["type"] == "required_reviewers" and rule.get("prevent_self_review")
                for rule in rules), "Independent required environment reviewer missing")
    reviews = api(f"actions/runs/{os.environ['GITHUB_RUN_ID']}/approvals")
    approved = [r for r in reviews if r["state"] == "approved" and r["user"]["login"] != actor
                and any(e["name"] == env for e in r["environments"])]
    require(approved, "Run lacks host-recorded independent production approval")
    return approved[-1]["user"]["login"]


def read_json(path):
    return json.loads(path.read_text())


def write_json(path, doc):
    path.write_text(json.dumps(doc, indent=2) + "\n")


def check_updater_pin():
    expected = os.environ.get("REVIEWED_UPDATER_SHA256", "")
    require(re.fullmatch("[0-9a-f]{64}", expected) and
            updater_config(True)["key_sha256"] == expected,
            "Updater key does not match the reviewed production fingerprint")


def updater_config(enabled):
    if not enabled:
        return {"enabled": False}
    key = base64.b64decode(os.environ["PUBLIC_KEY"].strip(), validate=True)
    return {"enabled": True, "key_sha256": hashlib.sha256(key).hexdigest(),
            "endpoint": f"https://github.com/{REPO}/releases/latest/download/latest.json"}


def native(target, directory, windows_delivery):
    """Called after the native verifier on the runner that produced these files."""
    require(windows_delivery in ("manual", "updater"), "Missing Windows candidate delivery mode")
    enabled = target == "darwin" or windows_delivery == "updater"
    files = {}
    for suffix in FILES[target]:
        matches = list(directory.glob("*" + suffix))
        require(len(matches) == 1, f"Expected one {suffix} on {target}")
        path = matches[0]
        item = {"sha256": digest(path)}
        if enabled and suffix == UPDATE_FILE[target]:
            item["signature"] = Path(str(path) + ".sig").read_text().strip()
        files[path.name] = item
    receipt = directory / f"native-{target}.json"
    write_json(receipt, {
        "repository": REPO, "sha": os.environ["SHA"], "version": os.environ["VERSION"],
        "unsigned_sha256": os.environ["UNSIGNED_SHA256"],
        "mode": "production", "run": os.environ["GITHUB_RUN_ID"], "target": target,
        "updater": updater_config(enabled), "installed_exe_sha256": os.environ["VERIFIED_EXE_SHA256"],
        "run_attempt": os.environ["GITHUB_RUN_ATTEMPT"], "publisher": os.environ["VERIFIED_PUBLISHER"],
        "native_verified": True, "files": files})
    receipt.with_suffix(".sha256").write_text(digest(receipt) + "\n")


def verify_assets(directory, originals, release, sha, version, run_id):
    require(release["draft"] and release["target_commitish"] == sha
            and release["tag_name"] == "v" + version, "Wrong draft, SHA or tag")
    names = {a["name"]: a for a in release["assets"]}
    require(len(names) == len(release["assets"]), "Duplicate draft asset")
    platforms, hashes = {}, {}
    for target, suffixes in FILES.items():
        receipt_name = f"native-{target}.json"
        receipt_path = directory / receipt_name
        hashes[receipt_name] = digest(receipt_path)
        original = originals / target / receipt_name
        seal = original.with_suffix(".sha256")
        # Earlier builds uploaded the native receipt itself to the original run.
        expected = seal.read_text().strip() if seal.is_file() else digest(original)
        require(hashes[receipt_name] == expected, "Draft and original native receipts differ")
        receipt = read_json(receipt_path)
        require(all(receipt[k] == v for k, v in {
            "repository": REPO, "sha": sha, "version": version, "run": run_id,
            "mode": "production", "target": target, "native_verified": True, "run_attempt": "1"}.items()), "Native receipt mismatch")
        require(isinstance(receipt["publisher"], str) and receipt["publisher"].strip(), "Missing verified publisher")
        require(re.fullmatch(r"[a-f0-9]{64}", receipt.get("unsigned_sha256", "")), "Missing unsigned executable hash")
        require(re.fullmatch(r"[a-f0-9]{64}", receipt["installed_exe_sha256"]), "Missing native executable hash")
        enabled = receipt["updater"]["enabled"]
        require(type(enabled) is bool and (target != "darwin" or enabled)
                and receipt["updater"] == updater_config(enabled), "Updater key, mode or endpoint mismatch")
        files = receipt["files"]
        require(len(files) == len(suffixes), "Unexpected number of packages")
        for suffix in suffixes:
            candidates = [k for k in files if k.endswith(suffix)]
            require(len(candidates) == 1, "Missing or ambiguous native package")
            name = candidates[0]
            require(re.fullmatch(r"[A-Za-z0-9_.+ -]+", name) and name in names, "Invalid asset name")
            asset = names[name]
            url = f"https://api.github.com/repos/{REPO}/releases/assets/{asset['id']}"
            require(asset["url"] == url and asset["state"] == "uploaded", "Wrong asset ID or URL")
            hashes[name] = digest(directory / name)
            require(hashes[name] == files[name]["sha256"], "Native package SHA-256 mismatch")
            if not enabled or suffix != UPDATE_FILE[target]:
                require("signature" not in files[name], "Unexpected updater signature on this package")
                continue
            signature = files[name]["signature"]
            sig = directory / "signature.minisig"
            sig.write_bytes(base64.b64decode(signature, validate=True))
            lines = sig.read_text().splitlines()
            require(len(lines) == 4 and lines[2].startswith("trusted comment: ")
                    and [x for x in lines[2].split("\t") if x.startswith("version:")] == ["version:" + version],
                    "Missing or ambiguous signed version")
            subprocess.run(["minisign", "-Vm", str(directory / name), "-p", str(directory / "updater.pub"),
                            "-x", str(sig)], check=True)
            for key in TARGETS[target]:
                platforms[key] = {"url": url, "signature": signature}
    require(set(names) - {"latest.json"} == set(hashes), "Unexpected or missing draft assets")
    return {"version": version, "platforms": platforms}, hashes


def verify_delivery(delivery, platforms):
    require(delivery in ("manual", "updater") and
            (TARGETS["windows"][0] in platforms) == (delivery == "updater"),
            "Windows native receipt disagrees with candidate dispatch")


def parse_qa(raw):
    def unique(pairs):
        data = dict(pairs)
        require(len(data) == len(pairs), "Duplicate field in QA receipt")
        return data
    return json.loads(raw, object_pairs_hook=unique)


def verify_native_drag(record):
    # Q-10(b) requires one physical cross-OS direction. A matrix gate covers
    # every direction for that OS, so check implementation status only here.
    require(isinstance(record, dict), "Missing GF-DRAG record")
    evidence = record.get("evidence")
    require(record.get("result") == "pass" and isinstance(evidence, str) and evidence.strip(),
            "Missing passing GF-DRAG evidence")
    direction = record.get("direction")
    route = record.get("route")
    match = isinstance(direction, str) and re.fullmatch(r"X-DRAG-(macos|windows|linux)-(macos|windows|linux)", direction)
    require(match and match[1] != match[2] and route in ("lan", "tailscale", "ble"),
            "GF-DRAG requires a cross-OS direction and route")
    matrix = read_json(Path(__file__).resolve().parents[1] / "support-matrix.json")
    for endpoint in match.groups():
        rows = [row for row in matrix if row["os"] == endpoint and row["role"] == "both"
                and row["feature"] == "drag_native" and row["route"] == route]
        require(len(rows) == 1 and rows[0].get("code_status") in
                ("verified-locally", "app-compiled", "adapter-compiled", "not-compiled"),
                f"GF-DRAG implementation missing or ambiguous: {endpoint}/{route}")


def verify_qa(qa, sha, version, run_id, hashes, platforms):
    require(qa["sha"] == sha and qa["version"] == version and qa["candidate_run"] == run_id
            and qa["files"] == hashes and set(qa["targets"]) == set(TARGETS), "QA receipt identity mismatch")
    for target, results in qa["targets"].items():
        required = GATES
        if TARGETS[target][0] not in platforms:
            required = GATES - {"pilot_n_to_b", "pilot_p_to_b", "relaunch"}
        elif target == "windows":
            required = GATES | {"interruption", "repair"}
        require(set(results) == required, "QA gates missing or unexpected: " + target)
        for name, result in results.items():
            require(result["result"] == "pass" and isinstance(result["evidence"], str)
                    and result["evidence"].strip(), f"Missing passing QA evidence: {target}/{name}")
    verify_native_drag(qa.get("native_drag"))


if __name__ == "__main__":
    mode = sys.argv[1]
    sha, version = os.environ["SHA"], os.environ["VERSION"]
    validate_inputs(sha, version)
    check_updater_pin()
    if mode == "native":
        native(sys.argv[2], Path(sys.argv[3]), os.environ["WINDOWS_DELIVERY"])
    elif mode == "authorize":
        print(approval())
        run_jobs(os.environ["CI_RUN"], sha, "ci.yml", CI)
    else:
        require(mode in ("manifest", "promote"), "Invalid mode")
        directory = Path("release")
        release = read_json(Path("draft.json")) if mode == "promote" else api("releases/" + str(int(os.environ["RELEASE_ID"])))
        run_id = os.environ["CANDIDATE_RUN"]
        (directory / "updater.pub").write_bytes(base64.b64decode(os.environ["PUBLIC_KEY"].strip(), validate=True))
        manifest, hashes = verify_assets(directory, Path("original"), release, sha, version, run_id)
        if mode == "manifest":
            verify_delivery(os.environ["WINDOWS_DELIVERY"], manifest["platforms"])
            write_json(directory / "latest.json", manifest)
        else:
            reviewer = approval()
            run_jobs(os.environ["CI_RUN"], sha, "ci.yml", CI)
            run_jobs(run_id, sha, "desktop-production.yml", {"Compile darwin", "Compile windows", "Sign darwin", "Sign windows", "Build darwin", "Build windows", "Seal draft"})
            require(read_json(directory / "latest.json") == manifest, "Updater manifest mismatch")
            hashes["latest.json"] = digest(directory / "latest.json")
            qa_bytes = base64.b64decode(os.environ["QA_RECEIPT_B64"], validate=True)
            require(hashlib.sha256(qa_bytes).hexdigest() == os.environ["QA_DIGEST"], "QA digest mismatch")
            verify_qa(parse_qa(qa_bytes), sha, version, run_id, hashes, manifest["platforms"])
            write_json(Path("promotion.json"), {"tag": "v" + version, "sha": sha, "files": hashes,
                       "qa_digest": os.environ["QA_DIGEST"], "reviewer": reviewer,
                       "asset_ids": {asset["name"]: asset["id"] for asset in release["assets"]},
                       "actor": os.environ["GITHUB_ACTOR"], "candidate_run": run_id,
                       "ci_run": os.environ["CI_RUN"], "promotion_run": os.environ["GITHUB_RUN_ID"],
                       "approved_at": datetime.now(timezone.utc).isoformat(), "release_id": release["id"]})
