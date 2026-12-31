"""Drive the real helper and fake interactive agent over local pipes and Unix sockets."""
import collections
import json
import os
from pathlib import Path
import signal
import socket
import struct
import subprocess
import sys
import tempfile

MAGIC = b"HIVE-REMOTE\n"
RUN = 913
CRITERION = "Changes are reviewed"

def framed(value):
    data = json.dumps({"version": 1, "value": {"operation": "pipeline", **value}}).encode()
    return MAGIC + struct.pack(">I", len(data)) + data

def agent():
    import re
    match = re.search(r"hive agent report '([^']+)'", " ".join(sys.argv[1:]))
    assert match, sys.argv
    ticket = json.loads(match[1])
    phase = "dev" if ticket["lane"] is not None else "qa" if ticket.get("review") is not None else "plan"
    with socket.socket(socket.AF_UNIX) as event:
        event.connect(os.environ["PIPELINE_FIXTURE_SOCKET"])
        event.sendall((phase + "\n").encode())
        if phase == "plan":
            assert event.recv(1) == b"!"
            report = {"kind": "plan", "assignments": [{"lane": i, "task": "Edit result.txt", "criteria": CRITERION} for i in range(2)]}
        elif phase == "dev":
            Path("result.txt").write_text(f"attempt {ticket['attempt']}\n")
            report = {"kind": "developed", "summary": "Updated result"}
        else:
            marker = Path(os.environ["HOME"]) / "first-review"
            findings = [] if marker.exists() else [{"lane": 0, "severity": "major", "description": "Revise result.txt"}]
            marker.touch()
            report = {"kind": "review", "summary": "Reviewed", "findings": findings}
        subprocess.run(["hive","agent","report",match[1],json.dumps(report)], check=True, timeout=15)

def check():
    with socket.socket(socket.AF_UNIX) as event:
        event.connect(os.environ["PIPELINE_FIXTURE_SOCKET"])
        event.sendall(f"check {os.getppid()}\n".encode())
        assert event.recv(1) == b"!"

def provider():
    # Simulate the hosting service creating a PR and then losing its CLI response.
    home = Path(os.environ["HOME"])
    second = sys.argv[sys.argv.index("--repo") + 1].endswith("/web")
    path = home / ("provider-web.json" if second else "provider.json")
    if sys.argv[2:4] == ["pr", "list"]:
        hidden = not second and (home / "hide-request").exists()
        print(path.read_text() if path.exists() and not hidden else "[]")
        return
    assert sys.argv[2:4] == ["pr", "create"], sys.argv
    with (home / "creation-attempts").open("a") as log:
        log.write(path.name + "\n")
    assert not path.exists(), "Duplicate pull request creation"
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    url = f"https://github.com/fixture/{'web' if second else 'repo'}/pull/17"
    path.write_text(json.dumps([{"number": 17, "isCrossRepository": False, "headRefOid": head,
                                "state": "OPEN", "url": url}]))
    if second:
        print(url)
    else:
        sys.exit(1)


def git_transport():
    # Only the two Git wire-protocol services can reach this disposable bare repository.
    operation = sys.argv[-1].split()[0]
    assert operation in ("git-upload-pack", "git-receive-pack"), sys.argv
    remote = "web.git" if "fixture/web.git" in sys.argv[-1] else "origin.git"
    os.execlp(operation, operation, str(Path(os.environ["HOME"]) / remote))


def exercise(exe, recipe, tmp):
    fixture=Path(tmp).resolve()
    bin_dir=fixture/"bin"
    bin_dir.mkdir()
    repo=fixture/"repo"
    repo.mkdir()
    sock=fixture/"s"
    script=Path(__file__).resolve()
    for name in ("codex", "check", "gh", "git-transport"):
        path=bin_dir/name
        path.write_text(f'#!/bin/sh\nexec "{sys.executable}" "{script}" --{name} "$@"\n')
        path.chmod(0o700)
    env={"HOME":str(fixture),"HIVE_DEV_DATA_DIR":str(fixture/".hive"),"PATH":f"{bin_dir}:{os.defpath}",
         "PIPELINE_FIXTURE_SOCKET":str(sock),"SHELL":"/bin/sh","GIT_CONFIG_NOSYSTEM":"1",
         "GIT_CONFIG_GLOBAL":os.devnull,"GIT_TERMINAL_PROMPT":"0","LC_ALL":"C",
         "GIT_AUTHOR_NAME":"Fixture","GIT_AUTHOR_EMAIL":"fixture@example.invalid",
         "GIT_COMMITTER_NAME":"Fixture","GIT_COMMITTER_EMAIL":"fixture@example.invalid"}
    # A non-login test shell that returns the fixture PATH to Host::environment::load.
    shell=bin_dir/"shell"
    shell.write_text('#!/bin/sh\nfor arg do last="$arg"; done\nexec /bin/sh -c "$last"\n')
    shell.chmod(0o700)
    env["SHELL"] = str(shell)
    env["GIT_SSH_COMMAND"] = str(bin_dir / "git-transport")
    env["GIT_SSH_VARIANT"] = "ssh"
    def git(*args):
        return subprocess.check_output(["git",*args],cwd=repo,env=env,text=True).strip()
    git("init", "--bare", "-q", str(fixture / "origin.git"))
    git("init","-b","main")
    git("remote", "add", "origin", "git@github.com:fixture/repo.git")
    (repo/"README").write_text("fixture\n")
    git("add","README")
    git("commit","-qm","fixture")
    head=git("rev-parse","HEAD")
    web = fixture / "web"
    git("clone", "--quiet", "--no-hardlinks", str(repo), str(web))
    git("-C", str(web), "remote", "set-url", "origin", "git@github.com:fixture/web.git")
    git("init", "--bare", "-q", str(fixture / "web.git"))
    host={"kind":"ssh","target":"fixture"}
    sub={"id":RUN,"host":host,"owner":str(repo),"task":"Edit result.txt","template":recipe,
         "lanes":[{"name":"Development","project":str(repo),"worktree":"","base":head,
                   "branch":"remote-task","command":f'exec "{bin_dir}/check"',
                   "profile":{"agent":"Codex"}}],"direct_criteria":None,"regression":False,"images":{}}
    sub["lanes"].append({**sub["lanes"][0], "name":"Web", "project":str(web),
                         "branch":"remote-web", "command":""})
    def raw(value,ack=True):
        if not ack:
            p=subprocess.Popen([exe],stdin=subprocess.PIPE,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,env=env)
            _,err=p.communicate(framed(value),timeout=15)
            assert p.returncode==0,err
            return
        response=subprocess.run([exe],input=framed(value),capture_output=True,env=env,timeout=15)
        assert response.returncode==0,(response.stdout,response.stderr)
        packet=response.stdout
        assert packet.startswith(MAGIC),packet
        frame=json.loads(packet[len(MAGIC)+4:])["value"]
        assert "Ok" in frame,frame
        return frame["Ok"]["value"]
    def op(value):
        res=raw(value)
        assert "Ok" in res,res
        return res["Ok"]
    def snapshot(): return op({"Inspect":RUN})["State"]
    def decide(state, action):
        return op({"Decide":{"id":RUN,"revision":state["revision"],"decision":action}})["State"]
    def drain():
        return subprocess.run([exe,"pipeline","drive",str(RUN)],env=env,capture_output=True,timeout=20)
    def event():
        conn,_=listener.accept()
        conn.settimeout(12)
        name=conn.makefile("rb",buffering=0).readline().decode().strip()
        assert name
        return name,conn
    def closed(conn):
        with conn:
            while conn.recv(4096): pass
    with socket.socket(socket.AF_UNIX) as listener:
        listener.bind(str(sock));listener.listen(12);listener.settimeout(15)
        try:
            raw({"Start":sub},False)
            name,plan=event()
            assert name=="plan",name
            first=snapshot()
            assert first["sessions"] and first["error"] is None,first
            assert op({"Start":sub})["State"]["sessions"]==first["sessions"]
            plan.sendall(b"!"); closed(plan)
            drain()
            gate=snapshot()
            assert gate["run"]["phase"]=="approve_plan",gate
            assert "Err" in raw({"Delete": {"id":RUN, "revision":gate["revision"]}})
            decide(gate,"ApproveCurrent")
            stale=raw({"Decide":{"id":RUN,"revision":gate["revision"],"decision":"ApproveCurrent"}})
            assert "Err" in stale,stale
            for _ in range(2):
                name, dev = event()
                assert name == "dev", name
                closed(dev)
            name,proc=event(); assert name.startswith("check "),name
            pid=int(name.split()[1])
            process=subprocess.check_output(["ps","-o","command=","-p",str(pid)],text=True)
            assert process.rstrip().endswith(f" pipeline drive {RUN}"),process
            assert os.path.samefile(process.rsplit(" pipeline drive ",1)[0].strip(),exe),process
            os.kill(pid,signal.SIGKILL)
            proc.sendall(b"!"); closed(proc)
            drain()
            state=snapshot()
            assert state["error"] and state["run"]["phase"].get("commands") is not None,state
            decide(state,"Retry")
            # No Hive desktop or request process exists during the remaining repair cycle.
            seen=collections.Counter()
            while seen["qa"]<2:
                name,con=event()
                if name.startswith("check "):
                    con.sendall(b"!");name="check"
                seen[name]+=1;closed(con)
            drain()
            state=snapshot()
            assert state["error"] is None and state["run"]["phase"]=="acceptance",(seen,state)
            assert seen["dev"]==1 and seen["check"]>=2,seen
            state = decide(state, {"RequestChanges": "Polish result.txt"})
            first_decision, = state["run"]["review_decisions"]
            assert first_decision["outcome"] == "changes_requested", first_decision
            for _ in range(2):
                name, dev = event()
                assert name == "dev", name
                closed(dev)
            name, check_in_progress = event()
            assert name.startswith("check "), name
            # Editing a previous review during a check must preserve that check's result.
            state = decide(snapshot(), {"SetReviewMinutes": [first_decision["id"], 4]})
            assert state["run"]["review_decisions"][0]["attention_minutes"] == 4, state
            check_in_progress.sendall(b"!")
            closed(check_in_progress)
            name, qa = event()
            assert name == "qa", name
            closed(qa)
            drain()
            state = snapshot()
            files=op({"Review":{"id":RUN,"since_feedback":False}})["Files"]
            assert [f["path"] for repo in files for f in repo["files"]]==["result.txt"]*2,files
            patch=op({"Patch":{"id":RUN,"since_feedback":False,"lane":0,"path":"result.txt"}})["Patch"]
            assert "attempt" in patch,patch
            revision=state["run"]["review_revision"]
            state=decide(state,{"Criterion":[0,CRITERION,revision,{"Manual":"Opened the remote file."}]})
            state=decide(state,{"Criterion":[1,CRITERION,revision,{"Manual":"Opened the remote file."}]})
            accepted=decide(state,"Accept")
            assert accepted["run"]["phase"]=="accepted",accepted
            assert len(accepted["run"]["reports"])==9,accepted["run"]["reports"]
            first, final = accepted["run"]["review_decisions"]
            assert first["attention_minutes"] == 4 and final["outcome"] == "accepted", (first, final)
            # The user has committed and pushed the exact accepted tree. Losing the hosting
            # response after creation must reconcile its URL without calling create twice.
            for lane in accepted["run"]["lanes"]:
                checkout = lane["worktree"]
                git("-C", checkout, "add", "result.txt")
                git("-C", checkout, "commit", "-qm", "Accept result")
                git("-C", checkout, "push", "-q", "-u", "origin", "HEAD")
            draft = {"title": "Result", "body": "Evidence", "base": "main"}
            publish = {"Publish": [0, draft]}
            def rejected(state, action):
                response = raw({"Decide": {"id": RUN, "revision": state["revision"], "decision": action}})
                assert "Err" in response, response
                return response["Err"]
            # Preflight rejects this draft without reserving the lane or launching the CLI.
            assert "title" in rejected(accepted, {"Publish": [0, {**draft, "title": ""}]})
            assert not (fixture / "creation-attempts").exists()
            # execve rejects an argument over ARG_MAX before a hosting process exists.
            # Both checkpoint writes are observed (reserve, then release the same lane).
            before = snapshot()
            large = "x" * (os.sysconf("SC_ARG_MAX") + 4096)
            rejected(before, {"Publish": [0, {**draft, "body": large}]})
            after = snapshot()
            assert after["revision"] == before["revision"] + 2, (before["revision"], after["revision"])
            assert not (fixture / "creation-attempts").exists()
            rejected(snapshot(), publish)
            assert (fixture / "provider.json").exists()
            hidden = fixture / "hide-request"
            hidden.touch()
            state = decide(snapshot(), {"Publish": [1, draft]})
            assert "https://github.com/fixture/web/pull/17" in json.dumps(state["run"]), state
            assert "already sent" in rejected(state, publish)
            note = {"path": "result.txt", "source": "WorkingTree", "start": {"Modified": 1},
                    "end": {"Modified": 1}, "text": "No remaining comments"}
            edit = {"RemoveComment": [0, revision, note]}
            state = decide(state, edit)
            assert "already sent" in rejected(state, publish)
            assert (fixture / "creation-attempts").read_text().splitlines() == ["provider.json", "provider-web.json"]

            # Restore a v1 disk snapshot from before per-lane publication reservations.
            # An unrelated decision must migrate its in-flight marker before clearing worker intent.
            path = fixture / ".hive" / "pipelines" / str(RUN) / "run.json"
            old = json.loads(path.read_text())
            old.update(version=1, intent="publish:0")
            del old["publications"]
            path.write_text(json.dumps(old))
            state = decide(snapshot(), edit)
            assert "already sent" in rejected(state, publish)
            hidden.unlink()
            provider_path = fixture / "provider.json"
            truth = provider_path.read_text()
            stale = json.loads(truth)
            stale[0]["headRefOid"] = "0" * 40
            provider_path.write_text(json.dumps(stale))
            assert "different source commit" in rejected(state, publish)
            provider_path.write_text(truth)
            published = decide(state, publish)
            assert "https://github.com/fixture/repo/pull/17" in json.dumps(published["run"]), published
            assert decide(state, publish)["revision"] == published["revision"]
            drain()
            assert "Err" in raw({"Delete": {"id": RUN, "revision": gate["revision"]}})
            assert path.exists()
            revision = snapshot()["revision"]
            assert op({"Delete": {"id": RUN, "revision": revision}}) == {"Deleted": RUN}
            assert not path.parent.exists()
            for lane in published["run"]["lanes"]:
                assert (Path(lane["worktree"]) / "result.txt").is_file()
                assert not git("-C", lane["project"], "for-each-ref", f"refs/hive/pipelines/{RUN}/")
        except BaseException:
            record=fixture/".hive"/"pipelines"/str(RUN)/"run.json"
            if record.exists():
                data=json.loads(record.read_text())
                print("Checkpoint",data["run"]["phase"],data["error"],data["intent"],data["run"]["history"],file=sys.stderr)
                for a in data["attempts"]:
                    subprocess.run([exe,"pty","stop",a["pane"]],env=env,timeout=10)
            raise

if __name__=="__main__":
    if sys.argv[1]=="--codex": agent()
    elif sys.argv[1]=="--check": check()
    elif sys.argv[1] == "--gh": provider()
    elif sys.argv[1] == "--git-transport": git_transport()
    else:
        with tempfile.TemporaryDirectory(prefix="hive-pipe-",dir="/tmp") as directory:
            exercise(sys.argv[1],json.loads(sys.argv[2]),directory)
