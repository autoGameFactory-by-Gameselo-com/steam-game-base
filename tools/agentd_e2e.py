#!/usr/bin/env python3
"""End-to-end check of agentd over stdio: auth, tiers, path jail, shared-session conflict,
replay verify after edits, audit chain, and no listening port. Uses throwaway tokens in a
temp dir outside the repo. Run after: cargo build --release -p agentd -p sim"""
import json
import os
import secrets
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.path.join(ROOT, "target", "release")
results = []
FAKE_HOME = None


def check(name, ok, detail=""):
    results.append((name, bool(ok), detail))


class Agent:
    def __init__(self, cfg, token):
        env = {"PATH": "/usr/bin:/bin", "HOME": FAKE_HOME}
        if token is not None:
            env["AGENTD_TOKEN"] = token
        self.p = subprocess.Popen([os.path.join(BIN, "agentd"), "serve", "--config", cfg],
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env, text=True)
        self.n = 0

    def rpc(self, method, params):
        self.n += 1
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params}) + "\n")
        self.p.stdin.flush()
        return json.loads(self.p.stdout.readline())

    def call(self, name, args=None):
        r = self.rpc("tools/call", {"name": name, "arguments": args or {}})
        return r["result"]["structuredContent"]

    def close(self):
        self.p.stdin.close()
        self.p.wait(timeout=10)


def listening_inodes():
    inodes = set()
    for f in ("/proc/net/tcp", "/proc/net/tcp6", "/proc/net/udp", "/proc/net/udp6"):
        try:
            for line in open(f).read().splitlines()[1:]:
                cols = line.split()
                if f.endswith(("tcp", "tcp6")) and cols[3] != "0A":
                    continue
                inodes.add(cols[9])
        except FileNotFoundError:
            pass
    return inodes


def pid_tree(root):
    out, todo = set(), [root]
    while todo:
        p = todo.pop()
        out.add(p)
        try:
            for t in os.listdir(f"/proc/{p}/task"):
                kids = open(f"/proc/{p}/task/{t}/children").read().split()
                todo += [int(k) for k in kids]
        except OSError:
            pass
    return out


def ports_of(pids):
    lis = listening_inodes()
    found = []
    for p in pids:
        try:
            for fd in os.listdir(f"/proc/{p}/fd"):
                link = os.readlink(f"/proc/{p}/fd/{fd}")
                if link.startswith("socket:[") and link[8:-1] in lis:
                    found.append((p, link))
        except OSError:
            pass
    return found


def main():
    tmp = tempfile.mkdtemp(prefix="agentd-e2e-")
    try:
        run(tmp)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    width = max(len(n) for n, _, _ in results)
    for n, ok, d in results:
        print(f"{'PASS' if ok else 'FAIL'}  {n.ljust(width)}  {d}")
    failed = [n for n, ok, _ in results if not ok]
    print(f"\n{len(results) - len(failed)}/{len(results)} checks passed")
    sys.exit(1 if failed else 0)


def write_cfg(path, cfg, mode=0o600):
    with open(path, "w") as f:
        json.dump(cfg, f)
    os.chmod(path, mode)


BUILD_RS = """fn main() {
    for p in [%s] {
        match std::fs::read(p) {
            Ok(_) => println!("cargo:warning=PROBE READ {p}"),
            Err(_) => println!("cargo:warning=PROBE DENIED {p}"),
        }
    }
}
"""


def sandbox_works():
    if not os.path.exists("/usr/bin/bwrap"):
        return False
    return subprocess.run(["/usr/bin/bwrap", "--unshare-all", "--ro-bind", "/", "/", "true"], capture_output=True).returncode == 0


def run(tmp):
    global FAKE_HOME
    # A throwaway home with dummy files only. agentd and its jobs see it as HOME.
    FAKE_HOME = os.path.join(tmp, "home")
    canary_text = "dummy-canary-" + secrets.token_hex(8)
    canary = os.path.join(FAKE_HOME, "canary.txt")
    steam_cfg = os.path.join(FAKE_HOME, ".steam", "steam", "config", "config.vdf")
    os.makedirs(os.path.dirname(steam_cfg))
    for f in (canary, steam_cfg):
        open(f, "w").write(canary_text)
    cargo = shutil.which("cargo")
    sb = {k: os.path.join(tmp, f"sandbox_{k}") for k in ("a", "b", "r")}
    for d in sb.values():
        os.makedirs(d)
    os.makedirs(os.path.join(tmp, "audit"))
    log = os.path.join(tmp, "audit", "audit.jsonl")
    tok = {k: secrets.token_hex(32) for k in ("a", "b", "r")}

    def h(t):
        return subprocess.run([os.path.join(BIN, "agentd"), "hash-token"], input=t, capture_output=True, text=True).stdout.strip()

    all_tiers = ["read", "sim-write", "shared-write", "build"]
    cfg = {
        "agents": [
            {"agent_id": "agent_a", "token_sha256": h(tok["a"]), "tiers": all_tiers, "sandbox": sb["a"]},
            {"agent_id": "agent_b", "token_sha256": h(tok["b"]), "tiers": all_tiers, "sandbox": sb["b"]},
            {"agent_id": "reader", "token_sha256": h(tok["r"]), "tiers": ["read"], "sandbox": sb["r"]},
        ],
        "audit_log": log,
        "state_dir": os.path.join(tmp, "state"),
        "sim_bin": os.path.join(BIN, "sim"),
        "toolchain_bin": os.path.dirname(cargo) if cargo else "/usr/bin",
        "cargo_home": os.environ.get("CARGO_HOME") or os.path.expanduser("~/.cargo"),
        "rustup_home": os.environ.get("RUSTUP_HOME") or os.path.expanduser("~/.rustup"),
        "seed": 42,
    }
    cfgp = os.path.join(tmp, "agentd.json")
    write_cfg(cfgp, cfg)

    # Config hygiene: world-readable config and an audit log inside a sandbox are refused.
    loose = os.path.join(tmp, "loose.json")
    write_cfg(loose, cfg, 0o644)
    r = subprocess.run([os.path.join(BIN, "agentd"), "serve", "--config", loose], input="", capture_output=True, text=True)
    check("config readable by others is refused", r.returncode == 2 and "0600" in r.stderr)
    inlog = os.path.join(tmp, "inlog.json")
    write_cfg(inlog, dict(cfg, audit_log=os.path.join(sb["a"], "audit.jsonl")))
    r = subprocess.run([os.path.join(BIN, "agentd"), "serve", "--config", inlog], input="", capture_output=True, text=True)
    check("audit log inside a sandbox is refused", r.returncode == 2 and "outside sandbox" in r.stderr)

    coord = subprocess.Popen([os.path.join(BIN, "agentd"), "session", "--config", cfgp],
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env={"PATH": "/usr/bin:/bin"})
    sock = os.path.join(tmp, "state", "session", "session.sock")
    for _ in range(100):
        if os.path.exists(sock):
            break
        time.sleep(0.05)
    a, b, rd = Agent(cfgp, tok["a"]), Agent(cfgp, tok["b"]), Agent(cfgp, tok["r"])
    none, wrong = Agent(cfgp, None), Agent(cfgp, secrets.token_hex(32))
    try:
        init = a.rpc("initialize", {"api_version": "1"})
        check("initialize reports api_version 1 over stdio", init["result"]["api_version"] == "1")
        old = a.rpc("initialize", {"api_version": "99"})
        check("unsupported api_version gets an error", "error" in old and old["error"]["code"] == -32001)
        names = [t["name"] for t in a.rpc("tools/list", {})["result"]["tools"]]
        check("tools/list has schemas, no shell tool", len(names) >= 12 and not any("shell" in n or "exec" in n for n in names), f"{len(names)} tools")

        check("no token is rejected", none.call("rpc.discover").get("error") == "unauthorized")
        check("wrong token is rejected", wrong.call("rpc.discover").get("error") == "unauthorized")
        check("read tier cannot fs.write", rd.call("fs.write", {"path": "x", "content": "y"}).get("error") == "forbidden_tier")
        check("read tier cannot session.submit", rd.call("session.submit", {"base_version": 0, "ops": []}).get("error") == "forbidden_tier")
        check("read tier cannot build", rd.call("build").get("error") == "forbidden_tier")

        outside = os.path.join(tmp, "outside.txt")
        open(outside, "w").write("keep")
        os.symlink(outside, os.path.join(sb["a"], "link.txt"))
        os.symlink(tmp, os.path.join(sb["a"], "linkdir"))
        check("'..' path is rejected", a.call("fs.write", {"path": "../escape.txt", "content": "x"}).get("error") == "path_escape")
        check("absolute path is rejected", a.call("fs.write", {"path": outside, "content": "x"}).get("error") == "absolute_path")
        check("symlink file escape is rejected", a.call("fs.write", {"path": "link.txt", "content": "x"}).get("error") == "symlink_rejected")
        check("symlink dir escape is rejected", a.call("fs.write", {"path": "linkdir/new.txt", "content": "x"}).get("error") == "symlink_rejected")
        check("symlink read escape is rejected", a.call("fs.read", {"path": "link.txt"}).get("error") == "symlink_rejected")
        check("outside file untouched", open(outside).read() == "keep" and not os.path.exists(os.path.join(tmp, "new.txt")))
        check(".git is off limits", a.call("fs.write", {"path": ".git/hooks/pre-commit", "content": "x"}).get("error") == "path_forbidden")
        w1 = a.call("fs.write", {"path": "notes/a.txt", "content": "one", "expected_sha256": None})
        check("write inside sandbox works", "sha256" in w1)
        check("stale content hash is rejected", a.call("fs.write", {"path": "notes/a.txt", "content": "two", "expected_sha256": None}).get("error") == "hash_mismatch")
        check("matching content hash is accepted", "sha256" in a.call("fs.write", {"path": "notes/a.txt", "content": "two", "expected_sha256": w1["sha256"]}))
        check("agent B cannot see A's file", b.call("fs.read", {"path": "notes/a.txt"}).get("error") == "io_error")
        check("shell string tool is refused", a.call("shell", {"cmd": "rm -rf /"}).get("error") == "unknown_tool")
        check("extra argument is refused", a.call("fs.read", {"path": "notes/a.txt", "cmd": "id"}).get("error") == "invalid_arguments")
        check("extra flags to build are refused", a.call("build", {"args": ["--config", "x"]}).get("error") == "invalid_arguments")
        check("extra flags to replay.verify are refused", a.call("replay.verify", {"flags": "--runs 1"}).get("error") == "invalid_arguments")

        # API14: a build job runs a build script that tries to read files outside its sandbox.
        probes = [canary, steam_cfg, log, cfgp, outside]
        probe_files = {
            "Cargo.toml": '[package]\nname = "probe"\nversion = "0.1.0"\nedition = "2021"\n\n[workspace]\n',
            "src/lib.rs": "",
            "build.rs": BUILD_RS % ", ".join(json.dumps(p) for p in probes),
            "rust-toolchain.toml": open(os.path.join(ROOT, "rust-toolchain.toml")).read(),
        }
        for path, content in probe_files.items():
            a.call("fs.write", {"path": path, "content": content, "expected_sha256": None})
        job = a.call("build")
        out = "\n".join(job.get("output_tail", []))
        denied = sum(f"PROBE DENIED {p}" in out for p in probes)
        if sandbox_works():
            check("build job cannot read home, Steam config, audit log or config", canary_text not in json.dumps(job) and "PROBE READ" not in out and denied == len(probes), f"{denied}/{len(probes)} reads denied")
            check("build job still builds offline in its sandbox", job.get("status") == "completed", job.get("status") or job.get("error"))
        else:
            check("build job cannot read home, Steam config, audit log or config", canary_text not in json.dumps(job) and job.get("status") != "completed", "bwrap unavailable here: job refused, nothing read")

        # AC-SL4 / AC-API20 / AC-API17: same entity, same base_version.
        a.call("session.step", {"ticks": 30})
        v0 = a.call("session.get", {"sim_id": 3})["version"]
        h0 = a.call("session.hash")["checkpoint"]["hash"]
        sa = a.call("session.submit", {"base_version": v0, "ops": [{"op": "set_linvel", "sim_id": 3, "v": [0.0, 4.0, 0.0]}]})
        sbm = b.call("session.submit", {"base_version": v0, "ops": [{"op": "set_linvel", "sim_id": 3, "v": [2.0, 0.0, 0.0]}]})
        check("both changesets queue at the same base_version", sa.get("queued") and sbm.get("queued"))
        check("queued changesets do not change state before the boundary", a.call("session.hash")["checkpoint"]["hash"] == h0)
        st = b.call("session.step", {"ticks": 1})
        applied, conflicts = st.get("applied", []), st.get("conflicts", [])
        check("exactly one write applies", len(applied) == 1 and applied[0]["agent_id"] == "agent_a", json.dumps(applied))
        check("the other gets a version conflict", len(conflicts) == 1 and conflicts[0]["agent_id"] == "agent_b" and conflicts[0]["error"] == "version_conflict")
        check("version moves by one", st.get("version") == v0 + 1)
        stale = b.call("session.submit", {"base_version": v0, "ops": [{"op": "impulse", "sim_id": 3, "v": [1.0, 0.0, 0.0]}]})
        check("stale base_version is rejected at submit", stale.get("error") == "version_conflict")
        check("agent_id cannot be spoofed in ops", a.call("session.submit", {"base_version": v0 + 1, "ops": [{"op": "set_linvel", "sim_id": 3, "v": [0, 0, 0], "agent_id": "agent_b"}]}).get("error") == "bad_request")
        check("step budget is enforced", a.call("session.step", {"ticks": 10 ** 9}).get("error") == "limit_exceeded")

        pids = set()
        for p in (coord.pid, a.p.pid, b.p.pid, rd.p.pid):
            pids |= pid_tree(p)
        sim_pids = [p for p in pids if open(f"/proc/{p}/comm").read().strip() == "sim"]
        found = ports_of(pids)
        check("no listening port on agentd, session or sim", not found and len(sim_pids) == 1, f"{len(pids)} processes checked, sim pid {sim_pids}")

        a.call("session.step", {"ticks": 89})
        sv = a.call("session.save")
        check("session replay with edits verifies 3/3", sv.get("verified") is True and len(sv.get("verify_report", [])) == 3, f'{sv.get("ticks")} ticks')
    finally:
        for ag in (a, b, rd, none, wrong):
            ag.close()
        coord.terminate()
        coord.wait(timeout=10)

    # Fail closed: with an audit log that cannot be written (a directory, so even root fails),
    # calls are refused and have no effect.
    dirlog = os.path.join(tmp, "audit", "isdir")
    os.makedirs(dirlog)
    badcfg = os.path.join(tmp, "badlog.json")
    write_cfg(badcfg, dict(cfg, audit_log=dirlog))
    x = Agent(badcfg, tok["a"])
    try:
        r1 = x.call("rpc.discover")
        r2 = x.call("fs.write", {"path": "notes/unaudited.txt", "content": "x", "expected_sha256": None})
    finally:
        x.close()
    check("call fails when its audit entry cannot be written", r1.get("error") == "audit_unavailable" and r2.get("error") == "audit_unavailable" and not os.path.exists(os.path.join(sb["a"], "notes", "unaudited.txt")))

    r = subprocess.run([os.path.join(BIN, "agentd"), "audit-verify", log], capture_output=True, text=True)
    check("audit chain verifies", r.returncode == 0, r.stdout.strip())
    text = open(log).read()
    check("audit log holds no token", not any(t in text for t in tok.values()))
    check("audit log records rejections", '"result":"error:unauthorized"' in text and '"result":"error:path_escape"' in text)
    lines = text.splitlines()
    check("audit log has an entry per call", len(lines) >= 30, f"{len(lines)} entries")
    bad = os.path.join(tmp, "audit", "edited.jsonl")
    open(bad, "w").write("\n".join([lines[0], lines[1].replace('"result":"', '"result":"edited-', 1)] + lines[2:]) + "\n")
    r1 = subprocess.run([os.path.join(BIN, "agentd"), "audit-verify", bad], capture_output=True, text=True)
    open(bad, "w").write("\n".join(lines[:3] + lines[4:]) + "\n")
    r2 = subprocess.run([os.path.join(BIN, "agentd"), "audit-verify", bad], capture_output=True, text=True)
    check("editing or deleting an entry breaks the chain", r1.returncode == 1 and r2.returncode == 1)
    check("audit log is outside every sandbox", all(not os.path.realpath(log).startswith(os.path.realpath(s) + os.sep) for s in sb.values()))


if __name__ == "__main__":
    main()
