#!/usr/bin/env python3
"""Reproducible no-network-provider Pi subagent benchmark; Python stdlib only.

Pin Pi 1.10.0 and @nijaru/pi-subagents@0.0.29. See accompanying report for setup.
"""
import argparse
import collections
import hashlib
import http.server
import json
import os
from pathlib import Path
import queue
import random
import re
import shutil
import statistics
import subprocess
import tempfile
import threading
import time

NAME = "zeron", "nijaru", "example"
FOREGROUND = "single", "parallel"
ALL = *FOREGROUND, "cancel", "resume"
EXTRA = "wait-sequential", "wait-parallel-tools", "wait-batch"
AUTH = {
    "zeron": "pi_spawn_agent",
    "nijaru": "subagent",
    "example": "subagent",
}
RESULT = {"A":"BENCHWORKER_DONE_A", "B":"BENCHWORKER_DONE_B"}
SECRET = {"A":"PROOF_FILE_A_EXACT", "B":"PROOF_FILE_B_EXACT"}
MARKER = "MOCK_ISOLATION_TURN"
EXPECTED_TESTS = {"zeron": {"single", "parallel", "cancel", "resume"},
                  "nijaru": {"single", "parallel", "cancel", "resume"},
                  "example": {"single", "parallel"}}

def encoded(value):
    return json.dumps(value, ensure_ascii=False, separators=(",",":")).encode()

def find_handle(value, package):
    pattern = r"pi_worker_[a-f0-9]{32}" if package == "zeron" else r"sa-\d+"
    return re.search(pattern, value).group(0)

def req_tool_names(request):
    return sorted(t["function"]["name"] for t in request.get("tools", []))

def delegate(package, label, *, background=False, persist=False):
    task = f"BENCHMARK_CHILD_{label}: read fixture{label}.txt, then return your finding compactly."
    if package == "zeron":
        return "pi_spawn_agent", {"role":"Explorer","task":task,"background":background}
    if package == "nijaru":
        return "subagent", {"prompt":task,"background":background,"persist":persist}
    return "subagent", {"agent":"bench-reader","task":task}

class Model:
    def __init__(self, package, scenario, delay, overlap_gate=0, blocking_resume=False):
        self.package = package
        self.scenario = scenario
        self.delay = delay
        self.overlap_gate = overlap_gate
        self.blocking_resume = blocking_resume
        self.records = []
        self.failures = []
        self.child_first = {}
        self.child_finished = {}
        self.lock = threading.Lock()
        self.stop_a = threading.Event()
        self.both_started = threading.Event()
        self.stopped_observed = False
        self.a_continued = False
        self.started = time.perf_counter()

    def process(self, request, wire_bytes):
        messages = request["messages"]
        names = req_tool_names(request)
        users = [m for m in messages if m["role"]=="user"]
        assert users, "expected a user prompt"
        is_parent = any(MARKER in str(m["content"]) for m in users)
        # Keep bytes as sent, including tool schemas and conversation in each request.
        tools = len(encoded(request.get("tools", [])))
        prompt = len(encoded(messages))
        report = {
            "kind":"parent" if is_parent else "child","wire_bytes":wire_bytes,
            "message_bytes":prompt,"tool_schema_bytes":tools,"tool_names":names,
            "at_ms":(time.perf_counter()-self.started)*1000
        }
        with self.lock:
            self.records.append(report)
        if self.delay:
            time.sleep(self.delay)

        if not is_parent:
            assert AUTH[self.package] not in names, names
            assert not ({"bash","write","edit"} & set(names)), names
            assert "BENCH_PARENT_PRIVATE_" not in str(messages)
            latest = str(users[-1]["content"])
            if "BENCHMARK_RESUME" in latest:
                assert self.scenario == "resume" and SECRET["A"] in str(messages)
                self.child_finished["resume"] = time.perf_counter()
                return "BENCH_RESUMED_ORIGINAL_CONTEXT"
            label = re.search(r"BENCHMARK_CHILD_([AB])", latest).group(1)
            with self.lock:
                self.child_first.setdefault(label,time.perf_counter())
                if self.child_first.keys() >= {"A","B"}:
                    self.both_started.set()
            if self.overlap_gate and self.scenario == "parallel":
                self.both_started.wait(self.overlap_gate)
            post = messages[messages.index(users[-1])+1:]
            if not any(m["role"]=="tool" for m in post):
                # For the stop scenario, A stays busy in a single provider call.
                if self.scenario == "cancel" and label == "A":
                    self.stop_a.wait(8)
                    time.sleep(3)
                    self.a_continued = True
                    return "BENCH_FAILED_DID_NOT_STOP_A"
                reader = "worker_read" if self.package=="zeron" else "read"
                assert reader in names, names
                return [(reader,{"path":f"fixture{label}.txt"})]
            assert SECRET[label] in str(post), post
            if self.scenario == "cancel" and label == "B":
                assert self.stop_a.wait(12), "B never received release after target A stopped"
            self.child_finished[label] = time.perf_counter()
            return RESULT[label]

        assert AUTH[self.package] in names, names
        assert all(s not in str(messages) for s in SECRET.values()), "private child tool output entered parent context"
        # Include all post-prompt tool responses but ignore arbitrary tool wrappers.
        anchor = next(m for m in users if MARKER in str(m["content"]))
        post = messages[messages.index(anchor)+1:]
        results = [m["content"] for m in post if m["role"]=="tool"]
        current = str(post)
        if self.scenario == "single":
            if not results:
                return [delegate(self.package,"A")]
            assert RESULT["A"] in current, current
            return "BENCH_PARENT_COMPLETE_SINGLE"
        if self.scenario == "parallel":
            if not results:
                a,b = delegate(self.package,"A"),delegate(self.package,"B")
                if self.package == "example":
                    return [("subagent",{"tasks":[a[1],b[1]]})]
                return [a,b]
            assert RESULT["A"] in current and RESULT["B"] in current, current
            return "BENCH_PARENT_COMPLETE_PARALLEL"
        if self.scenario == "cancel":
            if not results:
                return [delegate(self.package,q,background=True) for q in "AB"]
            if len(results)==2:
                assert self.both_started.wait(10), "both children never became active"
                ida = find_handle(results[0],self.package)
                if self.package=="zeron":
                    return [("pi_stop_agent",{"id":ida})]
                return [("subagent_control",{"action":"stop","id":ida})]
            if len(results)==3 and not self.stopped_observed:
                assert re.search(r"cancelled|interrupted", str(results[2]), re.I), results[2]
                assert not self.a_continued
                self.stopped_observed = True
                self.stop_a.set()
            if RESULT["B"] in current:
                return "BENCH_PARENT_COMPLETE_CANCEL"
            if self.package=="zeron" and len(results)==3:
                return [("pi_wait_agent",{"id":find_handle(results[1],self.package)})]
            # Nijaru automatically delivers B, including after parent settles.
            return "BENCH_PARENT_WAITING_CANCEL"
        if self.scenario in EXTRA:
            assert self.package == "zeron"
            if not results:
                return [delegate(self.package,label,background=True) for label in "AB"]
            ids = [find_handle(r, self.package) for r in results[:2]]
            if len(results) == 2:
                if self.scenario == "wait-batch":
                    return [("pi_wait_agent",{"ids":ids,"until":"all"})]
                if self.scenario == "wait-parallel-tools":
                    return [("pi_wait_agent",{"id":id}) for id in ids]
                return [("pi_wait_agent",{"id":ids[0]})]
            if len(results) == 3 and self.scenario == "wait-sequential":
                return [("pi_wait_agent",{"id":ids[1]})]
            if self.scenario == "wait-batch":
                payload = json.loads(results[-1])
                workers = payload["workers"]
                assert payload["timed_out"] is False and len(workers) == 2, payload
                assert {worker["id"] for worker in workers} == set(ids), payload
                assert {worker["status"] for worker in workers} == {"done"}, payload
                assert {worker["result"] for worker in workers} == set(RESULT.values()), payload
            assert RESULT["A"] in current and RESULT["B"] in current, current
            return "BENCH_PARENT_COMPLETE_"+self.scenario.upper()
        if self.scenario == "resume":
            if not results:
                return [delegate(self.package,"A",persist=True)]
            assert RESULT["A"] in current, current
            run_id = find_handle(results[0],self.package)
            if len(results)==1:
                follow_up = "BENCHMARK_RESUME: confirm the same result using your previous context."
                if self.package=="zeron":
                    arguments = {"id":run_id,"text":follow_up}
                    if self.blocking_resume:
                        arguments["background"] = False
                    return [("pi_send_input",arguments)]
                return [("subagent",{"resume":run_id,"prompt":follow_up})]
            if len(results)==2 and self.package=="zeron" and "BENCH_RESUMED_ORIGINAL_CONTEXT" not in current:
                return [("pi_wait_agent",{"id":run_id})]
            assert "BENCH_RESUMED_ORIGINAL_CONTEXT" in current, current
            if self.package=="zeron":
                assert find_handle(results[1],self.package)==run_id, current
            if self.package=="nijaru":
                assert find_handle(results[1],self.package)!=run_id, current
            return "BENCH_PARENT_COMPLETE_RESUME"
        raise ValueError(self.scenario)

class Provider(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_request(self,*args):
        pass

    def do_POST(self):
        try:
            assert self.path=="/v1/chat/completions", self.path
            raw = self.rfile.read(int(self.headers["Content-Length"]))
            model = self.server.model
            answer = model.process(json.loads(raw),len(raw))
            delta = {"role":"assistant"}
            if isinstance(answer,str):
                delta["content"] = answer
                finish = "stop"
            else:
                with model.lock:
                    model.server_calls = getattr(model,"server_calls",0)+1
                    key = model.server_calls
                delta["tool_calls"] = [{
                    "index":i,"id":f"bench_{key}_{i}","type":"function",
                    "function":{"name":name,"arguments":encoded(params).decode()}
                } for i,(name,params) in enumerate(answer)]
                finish = "tool_calls"
            def chunk(content,stop):
                return b"data: "+encoded({
                    "model":"mock","object":"chat.completion.chunk","created":1,"id":"benchmark",
                    "choices":[{"index":0,"delta":content,"finish_reason":stop}]
                })+b"\n\n"
            body = chunk(delta,None)+chunk({},finish)+b"data: [DONE]\n\n"
            self.send_response(200)
            self.send_header("Content-Type","text/event-stream")
            self.send_header("Content-Length",str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        except (BrokenPipeError,ConnectionResetError):
            pass
        except Exception as e:
            self.server.model.failures.append(f"{type(e).__name__}: {e}")
            self.send_error(400, "Benchmark failed")

def run(pi, paths, package, scenario, delay, artifacts=None, overlap_gate=0, blocking_resume=False, zeron_auto=False):
    work = tempfile.TemporaryDirectory(prefix="pi-bench-")
    root = Path(work.name)
    agent, repo, home = (root/p for p in ("agent","repo","home"))
    for folder in (agent,repo,home,agent/"agents",agent/"extensions"):
        folder.mkdir()
    srv = http.server.ThreadingHTTPServer(("127.0.0.1",0),Provider)
    srv.model = model = Model(package,scenario,delay,overlap_gate,blocking_resume)
    threading.Thread(target=srv.serve_forever,daemon=True).start()
    (agent/"models.json").write_bytes(encoded({"providers":{"bench":{
        "baseUrl":f"http://127.0.0.1:{srv.server_port}/v1","api":"openai-completions",
        "apiKey":"not-a-real-key","models":[{"id":"mock"}]
    }}}))
    config={"defaultProvider":"bench","defaultModel":"mock","defaultThinkingLevel":"off",
            "showReleaseNotes":False,"enableAnalytics":False}
    if package=="example":
        (agent/"extensions"/"subagent").symlink_to(paths[package],target_is_directory=True)
        (agent/"agents"/"bench-reader.md").write_text("---\nname: bench-reader\ndescription: Inspect fixture files\ntools: read\n---\nUse read to find the evidence and report briefly.\n")
    else:
        config["packages"]=[str(paths[package])]
    (agent/"settings.json").write_bytes(encoded(config))
    for label,secret in SECRET.items():
        (repo/f"fixture{label}.txt").write_text(secret+"\n")
    # Do not inherit provider keys, proxy credentials, user Pi settings or host tokens.
    node=shutil.which("node")
    assert node, "Node is required"
    env={"PATH":f"{pi.parent}:{Path(node).parent}:/usr/bin:/bin","HOME":str(home),
         "PI_CODING_AGENT_DIR":str(agent),"PI_SKIP_VERSION_CHECK":"1",
         "XDG_CONFIG_HOME":str(home/"config"),"XDG_CACHE_HOME":str(home/"cache"),
         "XDG_DATA_HOME":str(home/"data"),"TMPDIR":str(root)}
    if zeron_auto and package=="zeron":
        env["ZERON_PI_WORKERS_MODE"]="auto"
    events = queue.Queue()
    seen = []
    approval_response_ms = 0
    approvals = 0
    result = {"package":package,"case":scenario,"passed":False,"blocking_resume":blocking_resume,"zeron_auto":zeron_auto and package=="zeron"}
    with (root/"stderr").open("w") as stderr:
        start = time.perf_counter()
        proc = subprocess.Popen([pi,"--mode","rpc","--provider","bench","--model","mock"],
                                  cwd=repo, env=env, stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=stderr, text=True,
                                  start_new_session=True)
        def read():
            for ln in proc.stdout:
                try: events.put(json.loads(ln))
                except ValueError: events.put({"non_json_output":ln.strip()})
            events.put({"eof":True})
        threading.Thread(target=read,daemon=True).start()
        def send(message):
            proc.stdin.write(json.dumps(message)+"\n")
            proc.stdin.flush()
        def get(deadline):
            item = events.get(timeout=max(0,deadline-time.perf_counter()))
            seen.append(item)
            assert not item.get("eof"), "Pi exited"
            return item
        try:
            ready_deadline=time.perf_counter()+15
            send({"type":"get_state","id":"ready"})
            while get(ready_deadline).get("id")!="ready":
                pass
            ready_ms = (time.perf_counter()-start)*1000
            run_started=time.perf_counter()
            send({"type":"prompt","id":"probe","message":f"{MARKER} BENCH_PARENT_PRIVATE_SALT: {scenario}. Delegate and report."})
            correct = "BENCH_PARENT_COMPLETE_"+scenario.upper()
            found_result=False
            deadline=time.perf_counter()+30
            while True:
                ev=get(deadline)
                if ev.get("type")=="extension_ui_request" and ev.get("method")=="confirm":
                    approvals+=1
                    now=time.perf_counter()
                    send({"type":"extension_ui_response","id":ev["id"],"confirmed":True})
                    approval_response_ms+=(time.perf_counter()-now)*1000
                if ev.get("type")=="message_end" and ev.get("message",{}).get("role")=="assistant":
                    for p in ev["message"].get("content",[]):
                        if p.get("text")==correct:
                            found_result=True
                if ev.get("type")=="agent_settled" and found_result:
                    break
                if model.failures:
                    raise AssertionError(model.failures)
            assert model.child_finished.get("B",0)>0 if scenario in ("parallel","cancel") else model.child_finished.get("A",0)>0
            if scenario=="parallel":
                assert model.both_started.is_set()
                result["simultaneously_active"] = max(model.child_first.values()) < min(model.child_finished.values())
            if scenario=="cancel":
                assert model.stopped_observed and not model.a_continued
            result.update(passed=True,prompt_ms=(time.perf_counter()-run_started)*1000,ready_ms=ready_ms)
        except Exception as e:
            result["error"]=f"{type(e).__name__}: {e}"
            result["stderr"]=(root/"stderr").read_text(errors="replace")[-5000:]
            result["last_events"]=seen[-5:]
        finally:
            proc.stdin.close()
            try: proc.wait(timeout=4)
            except subprocess.TimeoutExpired:
                os.killpg(proc.pid,15)
                proc.wait(timeout=10)
            srv.shutdown()
            srv.server_close()
            result.update(approval_count=approvals,fixture_approval_response_ms=approval_response_ms,
                          model=model.records,fixture_errors=model.failures)
            if artifacts:
                artifacts.write(encoded(result)+b"\n")
                artifacts.flush()
            work.cleanup()
    return result

def main():
    ap=argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--pi",type=Path,required=True)
    ap.add_argument("--zeron",type=Path,required=True)
    ap.add_argument("--nijaru",type=Path,required=True)
    ap.add_argument("--example",type=Path,required=True)
    ap.add_argument("--trials",type=int,default=7)
    ap.add_argument("--delay-ms",type=float,default=80)
    ap.add_argument("--seed",type=int,default=52)
    ap.add_argument("--case",choices=(*ALL,*EXTRA),action="append")
    ap.add_argument("--overlap-gate-ms",type=float,default=0,help="Concurrency proof only; discard resulting latency. Hold first parallel child request until sibling enters or timeout.")
    ap.add_argument("--package",choices=NAME,action="append")
    ap.add_argument("--zeron-auto",action="store_true",help="Enable the standalone package’s explicit Auto opt-in for this process.")
    ap.add_argument("--blocking-resume",action="store_true",help="Use the optional Zeron blocking resume argument.")
    ap.add_argument("--raw",type=Path,required=True)
    opts=ap.parse_args()
    if opts.trials < 1 or opts.delay_ms < 0 or opts.overlap_gate_ms < 0:
        ap.error("Use a positive trial count and nonnegative delays")
    pi=opts.pi.absolute()
    paths={k:getattr(opts,k).resolve() for k in NAME}
    assert subprocess.check_output([pi,"--version"], text=True).strip()=="1.10.0"
    assert json.loads((paths["nijaru"]/"package.json").read_text())["version"]=="0.0.29"
    rng=random.Random(opts.seed)
    results=collections.defaultdict(list)
    hash_names={"zeron":"workers.mjs","nijaru":"extensions/pi-subagents/index.ts","example":"index.ts"}
    print("SHA-256:",{k:hashlib.sha256((paths[k]/f).read_bytes()).hexdigest() for k,f in hash_names.items()})
    with opts.raw.open("wb") as artifacts:
        for trial in range(1,opts.trials+1):
            pairs=[(p,c) for p in (opts.package or NAME) for c in (opts.case or ALL) if c in EXPECTED_TESTS[p] or p=="zeron" and c in EXTRA]
            rng.shuffle(pairs)
            for package,case in pairs:
                row=run(pi, paths, package, case, opts.delay_ms / 1000, artifacts,
                        opts.overlap_gate_ms / 1000, opts.blocking_resume, opts.zeron_auto)
                results[package,case].append(row)
                by_kind = {k:[r for r in row["model"] if r["kind"]==k] for k in ("parent","child")}
                if row["passed"]:
                    fields=(round(row["prompt_ms"]),round(row["ready_ms"]),
                            [(len(rs),sum(p["wire_bytes"] for p in rs)) for rs in by_kind.values()],
                            row["approval_count"],row.get("simultaneously_active",""))
                else:
                    fields=(row.get("error"),row["stderr"])
                print(trial,package,case,row["passed"],fields,flush=True)
    for key,rows in sorted(results.items()):
        passed=[r for r in rows if r["passed"]]
        print(key,"passed",len(passed),"/",len(rows))
        if not passed: continue
        nums=sorted(r["prompt_ms"] for r in passed)
        print(" prompt ms med[min,max]",[round(n) for n in (statistics.median(nums),min(nums),max(nums))])
        for k in ("parent","child"):
            rs=[[m for m in r["model"] if m["kind"]==k] for r in passed]
            print(" ",k, "calls,wire,message,tools (med):",
                  [statistics.median(v) for v in ([len(q) for q in rs],*(
                      [sum(m[col] for m in q) for q in rs]
                      for col in ("wire_bytes","message_bytes","tool_schema_bytes")))])
    return 0 if all(r["passed"] for rs in results.values() for r in rs) else 1

if __name__=="__main__":
    raise SystemExit(main())
