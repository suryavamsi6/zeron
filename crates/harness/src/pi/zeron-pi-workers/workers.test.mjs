import assert from "node:assert/strict";
import { test } from "node:test";
import { mkdirSync, mkdtempSync, rmSync, readFileSync, writeFileSync, symlinkSync, linkSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { createServer } from "node:net";
import { once } from "node:events";
import { setTimeout as sleep } from "node:timers/promises";
import extension, { judgeEvidence, allowedReaders, registerWorkers } from "./workers.mjs";
import reader, { inspectWorkspace } from "./worker-reader.mjs";

function temp(t) {
  const dir = mkdtempSync(path.join(tmpdir(), "pi-worker-test-"));
  t.after(() => rmSync(dir, {force:true,recursive:true}));
  return dir;
}
function replace(t, obj, key, value) {
  const old = obj[key];
  obj[key] = value;
  t.after(() => { if (old === undefined) delete obj[key]; else obj[key] = old; });
}
function fixture(t, entries = []) {
  const cwd = temp(t);
  replace(t,process.env,"PI_CODING_AGENT_DIR",path.join(cwd,"agent"));
  const handlers = {}, tools = {}, commands = {}, notices = [], reports = [];
  const ctx = {
    cwd, model:{provider:"local",id:"test"}, hasUI:true,
    sessionManager:{
      getSessionId:() => "parent",
      getSessionDir:() => cwd,
      getSessionFile:() => path.join(cwd,"parent.jsonl"),
      getBranch:() => entries,
    },
    ui:{
      notify:text => notices.push(text.startsWith("zeron-pi-worker:nonce:") ? JSON.parse(text.split("nonce:")[1]) : text),
      confirm:async () => false,
    },
  };
  const pi = {
    getActiveTools:() => ["read","pi_spawn_agent"],
    registerTool:tool => { tools[tool.name] = tool; },
    registerCommand:(name,command) => { commands[name] = command; },
    on:(name,fn) => { handlers[name] = fn; },
    appendEntry:(customType,data) => entries.push({type:"custom",customType,data}),
    sendMessage:(message,options) => reports.push({message,options}),
  };
  t.after(() => handlers.session_shutdown?.());
  const call = async (name, args, signal) => {
    const answer = await tools[name].execute("tool", args, signal, null, ctx);
    return JSON.parse(answer.content[0].text);
  };
  return {pi,ctx,tools,commands,notices,reports,handlers,call,entries};
}

test("stock Pi grants confined search instead of shell, restricted parents remain restricted", () => {
  assert.deepEqual(allowedReaders(["read","bash","edit","write"]),["read","ls","find","grep"]);
  assert.deepEqual(allowedReaders(["read","find","edit"]),["read","find"]);
  assert.deepEqual(allowedReaders(["read"]),["read"]);
  assert.deepEqual(allowedReaders(["bash","ls","grep","find"]),[]);
});

test("reader limits, relative paths, private config, no shell, links and traversal", async t => {
  const cwd = temp(t);
  mkdirSync(path.join(cwd,"agent"));
  writeFileSync(path.join(cwd,"agent","credentials.txt"), "private marker");
  replace(t,process.env,"PI_CODING_AGENT_DIR",path.join(cwd,"agent"));
  replace(t,process.env,"ZERON_PI_READER_TOOLS","worker_read,worker_bash");
  const tools = [];
  reader({registerTool:tool => tools.push(tool.name)});
  assert.deepEqual(tools,["worker_read"]);
  const query = (kind,input) => inspectWorkspace(cwd,kind,input);
  writeFileSync(path.join(cwd,"project.txt"), "first\nSecond\n" + "marker".repeat(10000));
  writeFileSync(path.join(cwd,".env"), "hidden marker");
  writeFileSync(path.join(cwd,"binary"), Buffer.from([0,10,30]));
  assert.match(await query("read",{path:"project.txt",offset:2}), /^2: Second/);
  assert.match(await query("read",{path:"project.txt"}), /\[truncated\]$/);
  assert.equal(await query("find",{pattern:"project"}), "project.txt");
  assert.equal(await query("grep",{pattern:"second"}), "project.txt:2: Second");
  assert.doesNotMatch(await query("grep",{pattern:"marker"}),/private|hidden/);
  for (const file of [".env","binary","../parent","C:\\path","a/../project.txt","agent/credentials.txt","project.txt:secret",cwd]) {
    await assert.rejects(query("read",{path:file}));
  }
  if (process.platform !== "win32") {
    symlinkSync(path.join(cwd,"agent"),path.join(cwd,"link"));
    await assert.rejects(query("read",{path:"link/credentials.txt"}), /links/);
    linkSync(path.join(cwd,".env"),path.join(cwd,"ordinary"));
    await assert.rejects(query("read",{path:"ordinary"}), /ordinary/);
  }
});

test("standalone explicit manual confirms, and cannot duplicate Zeron's injected copy", async t => {
  const {pi,ctx,tools,commands,notices,handlers,call} = fixture(t);
  replace(t,process.env,"ZERON_PI_WORKERS_MODE","manual");
  replace(t,process.env,"ZERON_PI_WORKERS_HOST","1");
  extension(pi);
  assert.deepEqual(Object.keys(tools), []);
  assert.deepEqual(Object.keys(commands), []);
  delete process.env.ZERON_PI_WORKERS_HOST;
  extension(pi);
  handlers.session_start({},ctx);
  assert.match(handlers.before_agent_start({systemPrompt:"original"}).systemPrompt,/Only delegate when/);
  assert.equal(tools.pi_spawn_agent.executionMode,"sequential");
  await commands["pi-workers"].handler("",ctx);
  assert.equal(notices.at(-1),"No Pi workers in this session.");
  await commands["pi-workers"].handler("stop unknown",ctx);
  assert.match(notices.at(-1),/Unknown Pi worker/);
  await assert.rejects(call("pi_spawn_agent",{role:"Reviewer",task:"Check the PR"}),/not approved/);
  await assert.rejects(call("pi_spawn_agent",{role:"constructor",task:"Invalid"}),/Choose Explorer/);
  ctx.hasUI = false;
  ctx.ui.confirm = async () => true;
  await assert.rejects(call("pi_spawn_agent",{role:"Explorer",task:"Explore"}),/not approved/);
  await assert.rejects(call("pi_send_input",{id:"unknown",text:"go"}),/Unknown Pi worker/);
});

// A tiny child fixture drives the real spawn/stdin/stdout path without an
// installed Pi or a model. An ignored Rust test also uses an actual Pi binary.
function childFixture(t, f) {
  const fake = path.join(f.ctx.cwd,"mock.mjs");
  writeFileSync(fake, String.raw`
import { createInterface } from "node:readline";
import { appendFileSync } from "node:fs";
if (process.argv.includes("--version")) {
  appendFileSync("version-count.txt", "probe\n");
  console.log("1.10.0");
  process.exit(0);
}
const argv = process.argv;
const id = argv[argv.indexOf("--session-id")+1];
const post = obj => process.stdout.write(JSON.stringify(obj)+"\n");
const reply = (req,data) => post({type:"response",id:req.id,success:true,data});
const finish = (text = "ok\u2028end",stopReason="stop") => {
  post({type:"message_end",message:{role:"assistant",content:[{type:"text",text}],stopReason}});
  post({type:"agent_end"});
  post({type:"agent_settled"});
};
if (process.env.ZERON_PI_READER_TOOLS !== "worker_read" ||
    !argv.includes("--no-extensions") || !argv.includes("--no-mcp") ||
    !argv.includes("--no-builtin-tools")) process.exit(2);
createInterface({input:process.stdin}).on("line", line => {
  const req=JSON.parse(line);
  if(req.type==="get_state") {
    const thinking = argv.indexOf("--thinking");
    const thinkingLevel = thinking < 0 || argv[thinking+1] === "max" ? "off" : argv[thinking+1];
    const provider = argv[argv.indexOf("--provider")+1];
    const model = argv[argv.indexOf("--model")+1];
    return reply(req,{sessionId:id,model:{provider,id:model === "unavailable" ? "test" : model},thinkingLevel});
  }
  if(req.type==="prompt"){
    reply(req);
    if(req.message.includes("hold")) post({type:"message_start",message:{role:"assistant"}});
    else if(req.message.includes("invalid")) process.stdout.write("nope\n");
    else if(req.message.includes("shortened")) finish("main.js:12 resets the flag","length");
    else if(req.message.includes("cited")) finish("main.js:12 resets the flag, losing prior state.");
    else finish(req.message.includes("long") ? "long ".repeat(2000) : undefined);
  } else if(req.type==="steer"){reply(req);finish();}
  else if(req.type==="clear_queue") reply(req);
  else if(req.type==="abort") post({type:"agent_settled"});
});
`);
  replace(t,process.argv,1,fake);
}

async function hosted(t) {
  const f = fixture(t);
  childFixture(t,f);
  const server = createServer();
  server.listen(0,"127.0.0.1");
  await once(server,"listening");
  t.after(() => server.close());
  registerWorkers(f.pi, {nonce:"nonce",chatId:"chat",port:server.address().port,mode:"auto",readerPath:"reader",disableMcp:true});
  const connected = once(server,"connection");
  f.handlers.session_start({},f.ctx);
  const [socket] = await connected;
  t.after(() => socket.destroy());
  const [hello] = await once(socket,"data");
  assert.equal(JSON.parse(hello.toString()).nonce,"nonce");
  assert.equal(f.tools.pi_spawn_agent.executionMode,"parallel");
  assert.deepEqual(f.commands, {});
  return {...f,socket};
}

test("hosted background summaries, unique IDs and duplicate terminal suppression", async t => {
  const {call,notices,reports,entries} = await hosted(t);
  const running = await call("pi_spawn_agent",{role:"Explorer",task:"fast"});
  assert.equal(running.status,"running");
  for (let n=0; !reports.length && n<200; n++) await sleep(10);
  assert.equal(reports.length,1);
  assert.equal(reports[0].options.triggerTurn,true);
  assert.equal(reports[0].options.deliverAs,"followUp");
  assert.equal((await call("pi_wait_agent",{id:running.id})).result,"ok\u2028end");
  assert.equal(notices.filter(n=>n.kind==="finish").length,1);
  assert.equal(entries[0].data.id,running.id);
  await assert.rejects(call("pi_send_input",{id:running.id,text:"resume"}),/missing or ambiguous/);
  const bad = await call("pi_spawn_agent",{role:"Reviewer",task:"invalid",background:false});
  assert.equal(bad.status,"failed");
  assert.notEqual(bad.id,running.id);
  assert.equal(reports.length,1);
});

test("hosted concurrency bound, addressed steer and stop, foreground wait isolation", async t => {
  const {call,notices,socket,reports} = await hosted(t);
  const worker = role => call("pi_spawn_agent",{role,task:"hold"});
  const [a,b] = await Promise.all([worker("Explorer"),worker("Planner")]);
  await assert.rejects(worker("Reviewer"),/Two Pi workers/);
  for (let n=0; notices.filter(x=>x.kind==="frame").length<2 && n<200; n++) await sleep(10);
  const waited = call("pi_wait_agent",{id:b.id});
  socket.write(JSON.stringify({id:b.id,requestId:"command",action:"steer",text:"wrap up"})+"\n");
  assert.equal((await call("pi_stop_agent",{id:a.id})).status,"interrupted");
  assert.equal((await waited).status,"done");
  assert.ok(notices.some(e=>e.kind==="ack" && e.requestId==="command" && !e.error));
  assert.ok(notices.some(e=>e.kind==="input" && e.id===b.id && e.text==="wrap up"));
  assert.equal(reports.length,0);
});

test("losing the private connection settles active cards, without another model turn or reconnect", async t => {
  const {call,socket,notices,reports} = await hosted(t);
  const worker = await call("pi_spawn_agent",{role:"Planner",task:"hold"});
  socket.destroy();
  for (let n=0; !notices.some(e=>e.kind==="finish") && n<200; n++) await sleep(10);
  const finished = notices.filter(e=>e.kind==="finish" && e.id===worker.id);
  assert.equal(finished.length,1);
  assert.equal(finished[0].status,"interrupted");
  assert.equal(reports.length,0);
  await assert.rejects(call("pi_spawn_agent",{role:"Explorer",task:"try again"}),/bridge unavailable/);
});

test("wrong project and session deny resumed jobs; no read tool means no worker", async t => {
  const {pi,ctx,call,entries,notices} = await hosted(t);
  pi.getActiveTools = () => ["bash","write"];
  await assert.rejects(call("pi_spawn_agent",{role:"Explorer",task:"read"}),/no read/);
  assert.equal(entries.length,0);
  pi.getActiveTools = () => ["read"];
  const worker = await call("pi_spawn_agent",{role:"Explorer",task:"run",background:false});
  const send = () => call("pi_send_input",{id:worker.id,text:"follow-up"});
  ctx.cwd = temp(t);
  await assert.rejects(send(), /original project/);
  ctx.sessionManager.getSessionId = () => "different";
  await assert.rejects(send(), /Unknown Pi worker/);
  assert.equal(notices.filter(e=>e.kind==="reopen").length,0);
});

test("one batch wait gets both results in order without replaying background reports", async t => {
  const {call,notices,reports} = await hosted(t);
  const [a,b] = await Promise.all(["Explorer","Reviewer"].map(role => call("pi_spawn_agent",{role,task:"long"})));
  const answer = await call("pi_wait_agent",{ids:[b.id,a.id]});
  assert.equal(answer.timed_out,false);
  assert.deepEqual(answer.workers.map(x => [x.id,x.status]),[[b.id,"done"],[a.id,"done"]]);
  assert.ok(answer.workers.every(x => x.result.endsWith("[truncated]")));
  assert.ok(answer.workers.reduce((sum,x) => sum+x.result.length,0) <= 6000);
  assert.equal(reports.length,0);
  assert.equal(notices.filter(x => x.kind==="finish").length,2);
  await assert.rejects(call("pi_wait_agent",{id:a.id,ids:[b.id]}),/not both/);
  await assert.rejects(call("pi_wait_agent",{ids:[a.id,a.id]}),/distinct/);
});

test("any, deadline and abort return control without interrupting the pending sibling", async t => {
  const {call,notices,reports} = await hosted(t);
  const [a,b] = await Promise.all([call("pi_spawn_agent",{role:"Explorer",task:"hold"}),
    call("pi_spawn_agent",{role:"Planner",task:"fast"})]);
  const first = await call("pi_wait_agent",{ids:[a.id,b.id],until:"any"});
  assert.deepEqual(first.workers.map(x => x.status),["running","done"]);
  assert.equal(reports.length,0);
  const later = await call("pi_wait_agent",{ids:[a.id],timeout_seconds:1});
  assert.equal(later.timed_out,true);
  assert.equal(later.workers[0].status,"running");
  const control = new AbortController();
  const stoppedWaiting = call("pi_wait_agent",{ids:[a.id],until:"all"},control.signal);
  control.abort();
  await assert.rejects(stoppedWaiting,/wait interrupted/);
  assert.equal(notices.filter(x => x.id===a.id && x.kind==="finish").length,0);
  assert.equal((await call("pi_stop_agent",{id:a.id})).status,"interrupted");
});

test("standalone caches its successful version probe and lists/stops only this session's workers", async t => {
  const f = fixture(t);
  childFixture(t,f);
  const hostCwd = process.cwd();
  process.chdir(f.ctx.cwd);
  t.after(() => process.chdir(hostCwd));
  f.ctx.ui.confirm = async () => true;
  f.ctx.sessionManager.getSessionFile = () => undefined;
  extension(f.pi);
  f.handlers.session_start({},f.ctx);
  const first = await f.call("pi_spawn_agent",{role:"Reviewer",task:"read",background:false});
  assert.equal(first.status,"done");
  const second = await f.call("pi_spawn_agent",{role:"Explorer",task:"hold"});
  await f.commands["pi-workers"].handler("list",f.ctx);
  assert.match(f.notices.at(-1),new RegExp(second.id));
  const joined = f.call("pi_wait_agent",{id:second.id});
  await f.commands["pi-workers"].handler("stop " + second.id,f.ctx);
  assert.equal((await joined).status,"interrupted");
  assert.equal(readFileSync(path.join(f.ctx.cwd,"version-count.txt"),"utf8"),"probe\n");
});

test("standalone defaults to auto; host manual overrides the standalone setting", async t => {
  replace(t,process.env,"ZERON_PI_WORKERS_MODE","auto");
  delete process.env.ZERON_PI_WORKERS_MODE;
  const local = fixture(t);
  childFixture(t,local);
  const oldCwd = process.cwd();
  process.chdir(local.ctx.cwd);
  t.after(() => process.chdir(oldCwd));
  local.ctx.hasUI = false;
  extension(local.pi);
  local.handlers.session_start({},local.ctx);
  assert.equal(local.tools.pi_spawn_agent.executionMode,"parallel");
  assert.match(local.handlers.before_agent_start({systemPrompt:""}).systemPrompt,/Proactively/);
  assert.equal((await local.call("pi_spawn_agent",{role:"Planner",task:"plan",background:false})).status,"done");

  process.env.ZERON_PI_WORKERS_MODE = "auto";
  const host = fixture(t);
  registerWorkers(host.pi,{mode:"manual"});
  assert.equal(host.tools.pi_spawn_agent.executionMode,"sequential");
  assert.match(host.handlers.before_agent_start({systemPrompt:""}).systemPrompt,/Only delegate when/);
});

test("same-model effort is passed through and checked before dispatch", async t => {
  const {ctx,call,notices} = await hosted(t);
  ctx.thinkingLevel = "low";
  const a = await call("pi_spawn_agent",{role:"Explorer",task:"find code",background:false});
  assert.equal(a.status,"done");
  // Mock simulates Pi silently clamping an unsupported level to off.
  ctx.thinkingLevel = "max";
  const b = await call("pi_spawn_agent",{role:"Reviewer",task:"not dispatched",background:false});
  assert.equal(b.status,"failed");
  assert.match(b.result,/thinking level; no fallback/);
  assert.equal(notices.filter(e => e.id===b.id && e.kind==="frame").length,0);
});

test("profile routes are exact, inherited for unset roles and pinned on resume", async t => {
  const {ctx,call,notices,entries} = await hosted(t);
  const dir = process.env.PI_CODING_AGENT_DIR;
  mkdirSync(dir);
  const file = path.join(dir,"zeron-pi-workers.json");
  const route = {provider:"other",model:"vendor/review"};
  writeFileSync(file,JSON.stringify({roles:{Reviewer:route}}));
  ctx.thinkingLevel = "max"; // unavailable on the override, not forwarded
  const a = await call("pi_spawn_agent",{role:"Reviewer",task:"review",background:false});
  assert.equal(a.status,"done");
  assert.equal(notices.find(n=>n.id===a.id && n.kind==="start").model,"other/vendor/review");
  assert.equal(entries.at(-1).data.model,route.model);
  ctx.thinkingLevel = "low";
  const b = await call("pi_spawn_agent",{role:"Worker",task:"draft",background:false});
  assert.equal(b.status,"done");
  assert.match(b.result,/not applied or tested/);
  assert.equal(notices.find(n=>n.id===b.id && n.kind==="start").model,"local/test");
  writeFileSync(file,JSON.stringify({roles:{Reviewer:{provider:"other",model:"unavailable"}}}));
  await assert.rejects(call("pi_send_input",{id:a.id,text:"more"}),/original project and model/);
  const c = await call("pi_spawn_agent",{role:"Reviewer",task:"review",background:false});
  assert.equal(c.status,"failed");
  assert.match(c.result,/other\/unavailable.*no fallback/);
});

test("malformed profiles fail closed; standalone approvals show the selected route", async t => {
  const f = fixture(t);
  replace(t,process.env,"ZERON_PI_WORKERS_MODE","manual");
  extension(f.pi);
  f.handlers.session_start({},f.ctx);
  mkdirSync(process.env.PI_CODING_AGENT_DIR);
  const file = path.join(process.env.PI_CODING_AGENT_DIR,"zeron-pi-workers.json");
  const ask = () => f.call("pi_spawn_agent",{role:"Planner",task:"design"});
  const route = {provider:"local",model:"plan/v1"};
  for (const bad of ["{", "null", '{"roles":[]}', JSON.stringify({roles:{Other:route}}),
    JSON.stringify({roles:{Planner:{...route,mode:"auto"}}}),
    JSON.stringify({roles:{Planner:{...route,model:"--tools"}}})]) {
    writeFileSync(file,bad);
    await assert.rejects(ask(),/Invalid zeron-pi-workers/);
  }
  writeFileSync(file,JSON.stringify({roles:{Planner:route}}));
  let prompt;
  f.ctx.ui.confirm = async title => {prompt = title; return false;};
  await assert.rejects(ask(),/not approved/);
  assert.match(prompt,/local\/plan\/v1/);
});

const route = {provider:"typesafe",model:"jev-latest",shareReport:true};
const cited = "main.js:12 resets the flag, losing prior state.";
const classifier = {provider:route.provider,id:route.model};
const registryFor = classify => ({
  findOfType:(type,provider,id) => type==="classifier" && provider===route.provider && id===route.model ? classifier : undefined,
  classify,
});
const decision = probability => ({stopReason:"stop", answers:{supported:{type:"bool",probability}}});

test("judge only sees cited opted-in reports, never tasks, and cannot change worker success", async t => {
  const {ctx,call} = await hosted(t);
  const dir = process.env.PI_CODING_AGENT_DIR;
  mkdirSync(dir);
  const file = path.join(dir,"zeron-pi-workers.json");
  const calls=[];
  ctx.modelRegistry=registryFor(async (model,request,{signal})=>{
    calls.push({model,request,signal});
    return decision(0.05);
  });
  const run = (role="Reviewer",task="cited private instructions")=>call("pi_spawn_agent",{role,task,background:false});
  assert.equal((await run()).judge,undefined);
  writeFileSync(file,JSON.stringify({roles:{},judge:{...route,shareReport:false}}));
  await assert.rejects(run(),/Invalid zeron-pi-workers/);
  writeFileSync(file,JSON.stringify({roles:{},judge:route}));
  assert.equal((await run("Worker")).judge,undefined);
  assert.equal((await run("Explorer","unclear")).judge.verdict,"missing-evidence");
  assert.equal((await run("Reviewer","invalid")).status,"failed");
  assert.equal((await run("Reviewer","shortened")).judge.verdict,"withheld");
  const answer=await run();
  assert.equal(answer.status,"done");
  assert.equal(answer.result,cited);
  assert.deepEqual(answer.judge,{verdict:"review",probability:0.05});
  assert.equal(calls.length,1);
  assert.deepEqual(calls[0].request.state,{role:"Reviewer",report:cited});
  assert.equal(calls[0].request.questions.supported.type,"bool");
  assert.equal(calls[0].model,classifier);
});

test("judge rejects unsafe reports before any request and handles unsupported Pi",async ()=>{
  let calls=0;
  const registry=registryFor(()=>{calls++;});
  for(const report of [cited+" [truncated]",cited+"x".repeat(2000),cited+" password: hidden",cited+' "api_key":"hidden"',cited+" "+String.fromCharCode(96).repeat(3)])
    assert.equal((await judgeEvidence(registry,route,"Explorer",report)).verdict,"withheld");
  assert.equal(calls,0);
  assert.equal((await judgeEvidence({},route,"Explorer",cited)).verdict,"unavailable");
  for(const [p,v] of [[1,"supported"],[0.6,"uncertain"],[0,"review"],[NaN,"unavailable"],[2,"unavailable"]])
    assert.equal((await judgeEvidence(registryFor(()=>decision(p)),route,"Explorer",cited)).verdict,v);
  const bad=registryFor(()=>{throw Error("private provider error");});
  assert.deepEqual(await judgeEvidence(bad,route,"Explorer",cited),{verdict:"unavailable"});
});

test("a classifier ignoring cancellation cannot hang foreground settlement",async t=>{
  const {ctx,call}=await hosted(t);
  const dir=process.env.PI_CODING_AGENT_DIR;
  mkdirSync(dir);
  writeFileSync(path.join(dir,"zeron-pi-workers.json"),JSON.stringify({roles:{},judge:route}));
  let signal;
  ctx.modelRegistry=registryFor((_model,_req,options)=>{signal=options.signal;return new Promise(()=>{});});
  const answer=await call("pi_spawn_agent",{role:"Explorer",task:"cited",background:false});
  assert.equal(signal.aborted,true);
  assert.equal(answer.status,"done");
  assert.deepEqual(answer.judge,{verdict:"unavailable"});
});
