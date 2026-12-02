// Private, synthetic fixture. The store is modified only while its service is stopped.
import {createConnection} from "node:net";
import {readdir, realpath, readFile, writeFile, lstat, stat} from "node:fs/promises";
import {resolve, join, relative, isAbsolute, dirname} from "node:path";
import {DatabaseSync} from "node:sqlite";
import {setTimeout as delay} from "node:timers/promises";

const scratch = await realpath(process.env.WEBDEV_SCRATCH || "");
const root = await realpath(resolve(scratch, "projects/example"));
if (!scratch.startsWith("/tmp/cortex-web-dev.") || !root.startsWith(scratch + "/"))
  throw Error("A private web-dev run is required");
const seedFile = resolve(scratch, "seed.json");
const quote = s => "'" + s.replaceAll("'", "''") + "'";
function rpc(method, params) {
  return new Promise((ok, fail) => {
    const socket = createConnection(process.env.WEBDEV_SOCKET);
    let data = Buffer.alloc(0);
    const timer = setTimeout(() => {socket.destroy(); fail(Error("seed RPC timeout"));}, 30000);
    socket.on("error", e => {clearTimeout(timer); fail(e)});
    socket.on("connect", () => {
      const body = Buffer.from(JSON.stringify({jsonrpc:"2.0",id:"seed",method,params}));
      const h = Buffer.alloc(4); h.writeUInt32BE(body.length); socket.write(Buffer.concat([h,body]));
    });
    socket.on("data", chunk => {
      data = Buffer.concat([data,chunk]);
      if (data.length < 4 || data.length < data.readUInt32BE(0)+4) return;
      clearTimeout(timer); socket.destroy();
      const reply = JSON.parse(data.subarray(4,4+data.readUInt32BE(0)));
      if (reply.error) fail(Error("seed RPC refused: "+reply.error.message)); else ok(reply.result);
    });
  });
}
if (process.argv[2] === "register") {
  const project = await rpc("projects.register",{root,displayName:"Web development"});
  await rpc("projects.activate",{projectId:project.projectId});
  let ready = false;
  for (let i=0;i<300;i++) {
    if ((await rpc("projects.status",{projectId:project.projectId})).ready) {ready=true;break;}
    await delay(100);
  }
  if (!ready) throw Error("Fixture project did not activate");
  await writeFile(seedFile,JSON.stringify({projectId:project.projectId}),{mode:0o600});
} else if (process.argv[2] === "store") {
  const {projectId} = JSON.parse(await readFile(seedFile,"utf8"));
  try { await lstat(process.env.WEBDEV_SOCKET); throw Error("Stop the fixture service before seeding"); }
  catch (error) { if (error.code !== "ENOENT") throw error; }
  // Only enumerate the private state tree, without following symlinks.
  async function databases(dir) {
    const found=[];
    for (const entry of await readdir(dir,{withFileTypes:true})) {
      const path=join(dir,entry.name);
      if (entry.isDirectory()) found.push(...await databases(path));
      else if (entry.isFile() && entry.name==="cortex.sqlite3") found.push(path);
    }
    return found;
  }
  const candidates=await databases(resolve(scratch,"state"));
  if (candidates.length!==1) throw Error("Expected exactly one private project store");
  const metadata=await lstat(candidates[0]);
  if (!metadata.isFile() || metadata.nlink!==1) throw Error("Unsafe fixture database");
  const db=await realpath(candidates[0]);
  const rel=relative(scratch,db);
  if (rel.startsWith("..") || isAbsolute(rel)) throw Error("Store escaped private run");
  const database = new DatabaseSync(db);
  function sqlite(sql) {
    if (/^(SELECT|PRAGMA (?:user_version|application_id))/i.test(sql)) {
      const row = database.prepare(sql).get();
      return row ? String(Object.values(row)[0]) : "";
    }
    database.exec(sql);
    return "";
  }
  if (sqlite("PRAGMA application_id;")!=="1129467218" || sqlite("PRAGMA user_version;")!=="12")
    throw Error("Unexpected fixture store format");
  const binding=JSON.parse(sqlite("SELECT binding_json FROM store_location WHERE singleton=1;"));
  const rootStat=await stat(root);
  if(binding.project_root!==root || binding.directory!==dirname(db) || binding.channel!==".cortex-dev" ||
     !Array.isArray(binding.root_identity) || binding.root_identity[0]!==rootStat.dev ||
     binding.root_identity[1]!==rootStat.ino || !binding.store_id)
    throw Error("Fixture store binding mismatch");
  if (sqlite("SELECT project_root FROM workspace_projects WHERE project_id="+quote(projectId)+";")!==root)
    throw Error("Fixture store project mismatch");
  const at="2026-01-01T00:00:00Z";
  const sql=["PRAGMA foreign_keys=ON; BEGIN IMMEDIATE;"];
  for(let n=0;n<3;n++) {
    const task="webdev-runtime-"+n, draft="webdev-draft-"+n, session="webdev-session-"+n, execution="webdev-execution-"+n;
    sql.push(`INSERT INTO tasks VALUES (${quote(task)},${quote(root)},${quote(at)});
INSERT INTO runtime_tasks(task_id,state,revision,goal,created_at,updated_at) VALUES (${quote(task)},'COMPLETED',1,'Synthetic history fixture',${quote(at)},${quote(at)});
INSERT INTO task_owners VALUES (${quote(task)},'webdev',1,${quote(at)});
INSERT INTO acp_host_sessions VALUES (${quote(session)},${quote(root)},${quote(task)},'{}','{}','[]',${quote(at)},${quote(at)});
INSERT INTO workspace_tasks(task_id,project_id,description,execution_id,created_at) VALUES (${quote(draft)},${quote(projectId)},${quote("Synthetic history "+n)},${quote(execution)},${quote(at)});
INSERT INTO workspace_executions VALUES (${quote(execution)},${quote(draft)},${quote(task)},${quote(session)},1,1,${quote(at)});
WITH RECURSIVE c(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM c WHERE i<1199)
INSERT INTO host_transcript(session_id,seq,kind,text,created_at)
SELECT ${quote(session)},i,CASE WHEN i%2=0 THEN 'user_message' ELSE 'agent_message' END,
'Synthetic conversation ${n} message '||i,${quote(at)} FROM c;`);
    if(n===0) sql.push(`INSERT INTO runtime_nodes(task_id,revision,node_id,role,objective,dependencies_json,scope_json,stage,status,assignment_ref)
VALUES (${quote(task)},1,'worker','worker-general','Synthetic worker','[]','[]','execution','completed','webdev-worker');
INSERT INTO delegation_provisioning(idempotency_key,task_id,role_id,step,status,attempt_id,owner_epoch,created_at,updated_at)
VALUES ('webdev-worker',${quote(task)},'worker-general','ready','completed','webdev-attempt',1,${quote(at)},${quote(at)});
INSERT INTO runtime_events(task_id,type,actor,payload_json,created_at)
VALUES (${quote(task)},'NATIVE_GUIDANCE_QUEUED','webdev',${quote(JSON.stringify({request:"webdev-guidance",worker:"webdev-worker",text:"Synthetic queued worker guidance"}))},${quote(at)});`);
  }
  sql.push("COMMIT;");
  sqlite(sql.join("\n"));
  if(sqlite("SELECT count(*) FROM host_transcript WHERE session_id LIKE 'webdev-session-%';")!=="3600")
    throw Error("Fixture history count mismatch");
  database.close();
  console.log("Seeded three synthetic tasks, 3600 transcript rows, and one worker node.");
} else throw Error("Expected register or store");
