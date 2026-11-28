//! Private Linux MCP broker. Python oracle: engine/broker.py:36-222,382-579.
//! Same-user/ancestry checks are not hostile-code isolation.
use crate::{wire, Error, FutureResult, Result};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::fd::AsRawFd,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    sync::{watch, OwnedSemaphorePermit, Semaphore},
    task::{JoinHandle, JoinSet},
};

pub trait Handler: Send + Sync + 'static {
    fn handle<'a>(&'a self, request: Value) -> FutureResult<'a, Option<Value>>;
    /// Only an explicitly identified, independent read can share a lane.
    fn independent(&self, _request: &Value) -> bool {
        false
    }
    fn authorize_independent_reply<'a>(&'a self, _request: &'a Value) -> FutureResult<'a, ()> {
        Box::pin(async { Ok(()) })
    }
}
impl Handler for crate::gateway::Gateway {
    fn handle<'a>(&'a self, request: Value) -> FutureResult<'a, Option<Value>> {
        Box::pin(async move { Ok(self.handle(request).await) })
    }
    fn independent(&self, request: &Value) -> bool {
        self.independent_read(request)
    }
    fn authorize_independent_reply<'a>(&'a self, request: &'a Value) -> FutureResult<'a, ()> {
        Box::pin(self.authorize_read_reply(request))
    }
}

const READ_SLOTS: usize = 4;
const WRITE_DEADLINE: Duration = Duration::from_secs(30);

pub(crate) fn request_lane() -> Arc<Semaphore> {
    Arc::new(Semaphore::new(READ_SLOTS))
}

type ReadResult = (String, Value, Result<Option<Value>>, OwnedSemaphorePermit);

async fn send<W: tokio::io::AsyncWrite + Unpin>(write: &mut W, reply: &Value) -> Result<()> {
    // A peer that stops draining its end must eventually release the shared
    // permits. A timed-out partial frame closes the connection.
    tokio::time::timeout(WRITE_DEADLINE, wire::write_frame(write, reply))
        .await
        .map_err(|_| Error::Closed)?
}

/// A single wire writer preserves whole replies. Each read retains its request
/// identity until it has been reauthorized and written. A barrier drains all
/// earlier calls from this stream and takes every slot shared by the broker.
pub(crate) async fn serve_requests<R, W>(
    read: R,
    mut write: W,
    handler: Arc<dyn Handler>,
    lane: Arc<Semaphore>,
    check: impl Fn() -> Result<()>,
    observe_list: impl Fn(&Value),
) -> Result<()>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    async fn publish<W: tokio::io::AsyncWrite + Unpin>(
        write: &mut W,
        handler: &dyn Handler,
        check: &impl Fn() -> Result<()>,
        ids: &mut BTreeSet<String>,
        completed: Option<std::result::Result<ReadResult, tokio::task::JoinError>>,
    ) -> Result<()> {
        let (key, request, result, _slot) = completed.ok_or(Error::Closed)?.map_err(|_| Error::Closed)?;
        if let Some(mut reply) = result? {
            if reply.get("id") != request.get("id") {
                return Err(Error::Protocol);
            }
            if reply.get("result").is_some()
                && handler.authorize_independent_reply(&request).await.is_err()
            {
                reply = json!({"jsonrpc":"2.0","id":request["id"],"error":{"code":-32001,
                    "message":"authority_refused: channel_authority_refused",
                    "data":{"code":"channel_authority_refused","retryable":false}}});
            }
            check()?;
            send(write, &reply).await?;
        }
        ids.remove(&key);
        Ok(())
    }

    let mut read = tokio::io::BufReader::new(read);
    let mut pending = JoinSet::new();
    let mut ids = BTreeSet::new();
    let terminal = loop {
        if pending.len() == READ_SLOTS {
            publish(&mut write, handler.as_ref(), &check, &mut ids, pending.join_next().await).await?;
        }
        // read_frame consumes partial input. Keep its future alive while
        // publishing a result, so a split NDJSON frame cannot lose bytes.
        let frame = wire::read_frame(&mut read);
        tokio::pin!(frame);
        let next = loop {
            tokio::select! {
                next = &mut frame => break next,
                completed = pending.join_next(), if !pending.is_empty() => {
                    publish(&mut write, handler.as_ref(), &check, &mut ids, completed).await?;
                }
            }
        };
        let request = match next {
            Ok(Some(request)) => request,
            Ok(None) => break Ok(()),
            Err(error) => break Err(error),
        };
        check()?;
        let id = request.get("id").map(Value::to_string);
        if id.as_ref().is_some_and(|id| ids.contains(id)) {
            // An ambiguous in-flight id cannot be safely answered twice.
            return Err(Error::Protocol);
        }
        let args = &request["params"];
        let independent = request["jsonrpc"] == "2.0"
            && request["method"] == "tools/call"
            && request.get("id").is_some_and(|id| id.as_i64().is_some()
                || id.as_str().is_some_and(|s| s.len() <= 256))
            && args.as_object().is_some_and(|p| p.keys().all(|key| matches!(key.as_str(), "name" | "arguments" | "_meta")))
            && args["name"].is_string()
            && args.get("arguments").is_none_or(Value::is_object)
            && handler.independent(&request);
        if independent {
            let key = id.unwrap();
            let acquire = lane.clone().acquire_owned();
            tokio::pin!(acquire);
            let slot = loop {
                tokio::select! {
                    permit = &mut acquire => break permit.map_err(|_| Error::Closed)?,
                    completed = pending.join_next(), if !pending.is_empty() => {
                        publish(&mut write, handler.as_ref(), &check, &mut ids, completed).await?;
                    }
                }
            };
            check()?;
            ids.insert(key.clone());
            let handler = handler.clone();
            // The authorization refresh needs only the request's identity and
            // tool, never retains a duplicate copy of model arguments.
            let identity = json!({"jsonrpc":"2.0","id":request["id"],"method":"tools/call",
                "params":{"name":args["name"]}});
            pending.spawn(async move {
                (key, identity, handler.handle(request).await, slot)
            });
        } else {
            while !pending.is_empty() {
                publish(&mut write, handler.as_ref(), &check, &mut ids, pending.join_next().await).await?;
            }
            let _barrier = lane.clone().acquire_many_owned(READ_SLOTS as u32).await.map_err(|_| Error::Closed)?;
            check()?;
            let listing = request["method"] == "tools/list";
            if let Some(reply) = handler.handle(request).await? {
                check()?;
                send(&mut write, &reply).await?;
                if listing {
                    observe_list(&reply);
                }
            }
        }
    };
    while !pending.is_empty() {
        publish(&mut write, handler.as_ref(), &check, &mut ids, pending.join_next().await).await?;
    }
    terminal
}
/// Only brokers construct ACP entries. No channel secret or relay token is serialized.
#[derive(Clone, Serialize)]
pub struct RelayEntry {
    name: String,
    command: PathBuf,
    args: Vec<String>,
    env: Vec<Value>,
}
impl RelayEntry {
    /// A service-owned stdio server that needs no broker, channel or secret (the
    /// side chat's read-only project files): an absolute existing executable,
    /// plain arguments and no environment.
    pub fn stdio(name: &str, command: &Path, args: Vec<String>) -> Result<Self> {
        if name.is_empty()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            || matches!(name, "cortex" | "worker" | "coordinator")
            || !command.is_absolute()
            || !command.is_file()
            || args.iter().any(|a| a.contains('\0'))
        {
            return Err(Error::Invalid);
        }
        Ok(Self { name: name.into(), command: command.into(), args, env: vec![] })
    }
}

pub struct Broker {
    endpoint: PathBuf,
    directory: PathBuf,
    // Pins the parent used by the short /proc endpoint for the broker lifetime.
    _parent: fs::File,
    root: Arc<Mutex<Option<(u32, u64)>>>,
    stop: watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
    receipt: Arc<Mutex<ToolsReceipt>>,
}
fn identity(pid: u32) -> Result<(u32, u64)> {
    let text = fs::read_to_string(format!("/proc/{pid}/stat"))?;
    let tail = text.rsplit_once(')').ok_or(Error::Forbidden)?.1;
    let fields: Vec<_> = tail.split_whitespace().collect();
    Ok((
        fields
            .get(1)
            .ok_or(Error::Forbidden)?
            .parse()
            .map_err(|_| Error::Forbidden)?,
        fields
            .get(19)
            .ok_or(Error::Forbidden)?
            .parse()
            .map_err(|_| Error::Forbidden)?,
    ))
}
fn descendant(mut pid: u32, root: (u32, u64)) -> bool {
    if !identity(root.0).is_ok_and(|(_, start)| start == root.1) {
        return false;
    }
    for _ in 0..64 {
        if pid == root.0 {
            return true;
        }
        if pid <= 1 {
            return false;
        }
        match identity(pid) {
            Ok((parent, _)) => pid = parent,
            Err(_) => return false,
        }
    }
    false
}
/// Metadata only. Unobserved/closed/incomplete is never readiness evidence.
#[derive(Clone, Debug, Serialize)]
pub struct ToolsReceipt {
    pub generation: u64,
    pub state: String,
    pub tool_count: Option<usize>,
    pub tool_names: Vec<String>,
    pub schema_digests: BTreeMap<String, String>,
    pub missing_required_tools: Vec<String>,
    pub worker_result_submit_present: Option<bool>,
}
impl Default for ToolsReceipt {
    fn default() -> Self {
        Self {
            generation: 0,
            state: "not_observed".into(),
            tool_count: None,
            tool_names: vec![],
            schema_digests: BTreeMap::new(),
            missing_required_tools: vec!["create_draft".into(), "write_report".into()],
            worker_result_submit_present: None,
        }
    }
}
impl ToolsReceipt {
    fn observe(generation: u64, reply: &Value) -> Self {
        let mut r = Self {
            generation,
            ..Self::default()
        };
        let Some(tools) = reply["result"]["tools"].as_array() else {
            r.state = "incomplete".into();
            return r;
        };
        let mut malformed = reply["result"]
            .get("nextCursor")
            .is_some_and(|v| !v.is_null());
        let mut names = BTreeSet::new();
        let mut valid = BTreeSet::new();
        for t in tools {
            let Some(name) = t["name"].as_str() else {
                malformed = true;
                continue;
            };
            let okay = !name.is_empty()
                && names.insert(name.to_owned())
                && t["inputSchema"]["type"] == "object";
            if okay {
                valid.insert(name.to_owned());
            } else {
                malformed = true;
            }
            r.schema_digests.insert(
                name.into(),
                format!(
                    "{:x}",
                    Sha256::digest(serde_json::to_vec(&t["inputSchema"]).unwrap())
                ),
            );
        }
        r.tool_names = names.into_iter().collect();
        r.tool_count = Some(tools.len());
        r.missing_required_tools.retain(|n| !valid.contains(n));
        r.worker_result_submit_present = Some(valid.contains("result_submit"));
        r.state = if malformed || !r.missing_required_tools.is_empty() {
            "incomplete"
        } else {
            "complete"
        }
        .into();
        r
    }
}
struct ConnectionGuard {
    receipt: Arc<Mutex<ToolsReceipt>>,
    generation: u64,
}
impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        let mut r = self.receipt.lock().unwrap();
        if r.generation == self.generation {
            r.state = "closed".into();
        }
    }
}
fn equal(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= (a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0)) as usize
    }
    diff == 0
}
fn private_dir(parent: &Path) -> Result<(PathBuf, String)> {
    if !parent.is_absolute() {
        return Err(Error::Invalid);
    }
    let mut random = [0u8; 32];
    fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
    let token = random
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect::<String>();
    let dir = parent.join(format!("cortex-mcp-{}", &token[..24]));
    std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    Ok((dir, token))
}
use std::os::unix::fs::DirBuilderExt;
impl Broker {
    pub fn new(parent: &Path, handler: Arc<dyn Handler>) -> Result<Self> {
        let (directory, token) = private_dir(parent)?;
        let setup = (|| -> Result<(UnixListener, fs::File, PathBuf)> {
            let parent = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC)
                .open(parent)?;
            // sockaddr_un has only 108 bytes, regardless of PATH_MAX. Keep the
            // socket in its private directory but address it through a pinned
            // parent fd, so long project/TMPDIR paths do not prevent startup.
            let endpoint = PathBuf::from(format!(
                "/proc/{}/fd/{}",
                std::process::id(),
                parent.as_raw_fd()
            ))
            .join(directory.file_name().ok_or(Error::Invalid)?)
            .join("broker.sock");
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(directory.join("relay.token"))?;
            f.write_all(token.as_bytes())?;
            let listener = UnixListener::bind(&endpoint)?;
            fs::set_permissions(&endpoint, fs::Permissions::from_mode(0o600))?;
            Ok((listener, parent, endpoint))
        })();
        let (listener, parent, endpoint) = match setup {
            Ok(l) => l,
            Err(e) => {
                let _ = fs::remove_dir_all(&directory);
                return Err(e);
            }
        };
        let root = Arc::new(Mutex::new(None));
        let (stop, mut stopped) = watch::channel(false);
        let roots = root.clone();
        let receipt = Arc::new(Mutex::new(ToolsReceipt::default()));
        let observation = receipt.clone();
        let lane = request_lane();
        let task = tokio::spawn(async move {
            let mut clients = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    _=stopped.changed()=>break,
                    Some(_)=clients.join_next(),if !clients.is_empty()=>{},
                    accepted=listener.accept()=>{
                        let Ok((mut stream,_))=accepted else{break};
                        if clients.len()>=16{continue}
                        let handler=handler.clone();let roots=roots.clone();let token=token.clone();let observation=observation.clone();
                        let lane=lane.clone();
                        clients.spawn(async move{
                            let peer=stream.peer_cred().map_err(|_|Error::Forbidden)?;
                            let root=(*roots.lock().unwrap()).ok_or(Error::Forbidden)?;
                            if peer.uid()!=unsafe{libc::geteuid()} || !peer.pid().is_some_and(|p|p>1&&descendant(p as u32,root)){return Err(Error::Forbidden)}
                            let auth=async{
                                let mut bytes=Vec::new();
                                loop{let b=stream.read_u8().await?;if b==b'\n'{break}if bytes.len()>=128{return Err(Error::Forbidden)}bytes.push(b)}
                                if !equal(&bytes,token.as_bytes()){return Err(Error::Forbidden)}
                                Ok(())
                            };
                            tokio::time::timeout(Duration::from_secs(5),auth).await.map_err(|_|Error::Unknown)??;
                            let generation={let mut r=observation.lock().unwrap();let g=r.generation+1;*r=ToolsReceipt{generation:g,..ToolsReceipt::default()};g};
                            let _guard=ConnectionGuard{receipt:observation.clone(),generation};
                            let (r,w)=stream.into_split();
                            serve_requests(r,w,handler,lane,
                                || if identity(root.0).is_ok_and(|(_,s)|s==root.1) {Ok(())} else {Err(Error::Forbidden)},
                                |reply| {
                                    let mut receipt=observation.lock().unwrap();
                                    if receipt.generation==generation && (receipt.state=="not_observed" || reply.get("error").is_some()) {
                                        *receipt=ToolsReceipt::observe(generation,reply);
                                    }
                                }
                            ).await
                        });
                    }
                }
            }
            clients.abort_all();
            while clients.join_next().await.is_some() {}
        });
        Ok(Self {
            endpoint,
            directory,
            _parent: parent,
            root,
            stop,
            task: Some(task),
            receipt,
        })
    }
    /// Bind once, immediately after launching the owned engine; never accept a model PID.
    pub fn bind_engine(&self, pid: u32) -> Result<()> {
        if pid <= 1 {
            return Err(Error::Invalid);
        }
        let (_, start) = identity(pid)?;
        let mut root = self.root.lock().unwrap();
        if root.is_some() {
            return Err(Error::Busy);
        }
        *root = Some((pid, start));
        Ok(())
    }
    pub fn entry(&self, name: &str, relay: &Path) -> Result<RelayEntry> {
        if name.is_empty()
            || matches!(name, "worker" | "coordinator")
            || !relay.is_absolute()
            || !relay.is_file()
        {
            return Err(Error::Invalid);
        }
        Ok(RelayEntry {
            name: name.into(),
            command: relay.into(),
            args: vec![self.endpoint.to_string_lossy().into_owned()],
            env: vec![],
        })
    }
    /// Codex reads its base instructions from a session-private file for this broker's lifetime.
    pub fn write_model_instructions(&self, text: &str) -> Result<PathBuf> {
        let path = self.directory.join("model-instructions.md");
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)?;
        file.write_all(text.as_bytes())?;
        Ok(path)
    }
    pub fn endpoint(&self) -> &Path {
        &self.endpoint
    }
    /// The broker's private directory: its socket, relay token and the
    /// session's model instructions.
    pub fn directory(&self) -> &Path {
        &self.directory
    }
    pub fn tools_receipt(&self) -> ToolsReceipt {
        self.receipt.lock().unwrap().clone()
    }
    pub async fn shutdown(mut self) -> Result<()> {
        let _ = self.stop.send(true);
        if let Some(task) = self.task.take() {
            task.await.map_err(|_| Error::Io)?
        }
        Ok(())
    }
}
impl Drop for Broker {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        if let Some(task) = self.task.take() {
            task.abort()
        }
        let _ = fs::remove_dir_all(&self.directory);
    }
}
/// Secret-free executable adapter: reads the owner-only, no-follow token file.
pub async fn relay(endpoint: &Path) -> Result<()> {
    if !endpoint.is_absolute() {
        return Err(Error::Invalid);
    }
    let dir = endpoint.parent().ok_or(Error::Invalid)?;
    let info = fs::symlink_metadata(dir)?;
    if !info.is_dir() || info.uid() != unsafe { libc::geteuid() } || info.mode() & 0o077 != 0 {
        return Err(Error::Forbidden);
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(dir.join("relay.token"))?;
    let info = file.metadata()?;
    if !info.is_file()
        || info.uid() != unsafe { libc::geteuid() }
        || info.mode() & 0o077 != 0
        || info.len() > 128
    {
        return Err(Error::Forbidden);
    }
    let mut token = String::new();
    Read::take(&mut file, 129).read_to_string(&mut token)?;
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Forbidden);
    }
    let mut stream = UnixStream::connect(endpoint).await?;
    stream.write_all(format!("{token}\n").as_bytes()).await?;
    let (mut r, mut w) = stream.into_split();
    let mut stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let upload = async {
        tokio::io::copy(&mut stdin, &mut w).await?;
        w.shutdown().await
    };
    // stdin may close while a reply is only partly written. Keep this same
    // download future alive across that half-close, including buffered bytes.
    let download = async {
        tokio::io::copy(&mut r, &mut stdout).await?;
        stdout.flush().await
    };
    tokio::pin!(download);
    tokio::select! {
        result=upload=>{result?;download.await?;},
        result=&mut download=>{result?;},
    }
    Ok(())
}

#[cfg(test)]
mod scheduler_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::sync::{mpsc, Notify};

    struct Fixture {
        started: mpsc::UnboundedSender<Value>,
        slow: Notify,
        fast: Notify,
        revoked: AtomicBool,
    }
    impl Handler for Fixture {
        fn handle<'a>(&'a self, request: Value) -> FutureResult<'a, Option<Value>> {
            Box::pin(async move {
                let id = request["id"].clone();
                self.started.send(id.clone()).map_err(|_| Error::Closed)?;
                match request["params"]["name"].as_str() {
                    Some("slow") => self.slow.notified().await,
                    Some("fast") => self.fast.notified().await,
                    _ => {}
                }
                Ok(Some(json!({"jsonrpc":"2.0","id":id,"result":{"identity":id}})))
            })
        }
        fn independent(&self, request: &Value) -> bool {
            matches!(request["params"]["name"].as_str(), Some("slow" | "fast" | "read"))
        }
        fn authorize_independent_reply<'a>(&'a self, _request: &'a Value) -> FutureResult<'a, ()> {
            Box::pin(async {
                if self.revoked.load(Ordering::Acquire) {
                    Err(Error::Forbidden)
                } else {
                    Ok(())
                }
            })
        }
    }
    fn request(id: Value, name: &str) -> Value {
        json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":{}}})
    }
    fn connection() -> (
        Arc<Fixture>,
        mpsc::UnboundedReceiver<Value>,
        tokio::io::DuplexStream,
        JoinHandle<Result<()>>,
    ) {
        let (started, events) = mpsc::unbounded_channel();
        let handler = Arc::new(Fixture {
            started, slow: Notify::new(), fast: Notify::new(), revoked: AtomicBool::new(false),
        });
        let (client, server) = tokio::io::duplex(4096);
        let (r, w) = tokio::io::split(server);
        let serve = tokio::spawn(serve_requests(r, w, handler.clone(), request_lane(), || Ok(()), |_| {}));
        (handler, events, client, serve)
    }

    #[tokio::test]
    async fn independent_ids_overlap_and_the_fragmented_barrier_stays_in_order() {
        tokio::time::timeout(Duration::from_secs(3), async {
            let (handler, mut events, client, serve) = connection();
            let (r, mut w) = tokio::io::split(client);
            let mut r = tokio::io::BufReader::new(r);
            wire::write_frame(&mut w, &request(json!(1), "slow")).await.unwrap();
            assert_eq!(events.recv().await.unwrap(), 1);
            wire::write_frame(&mut w, &request(json!("1"), "fast")).await.unwrap();
            assert_eq!(events.recv().await.unwrap(), "1");

            let barrier = request(json!("barrier"), "mutation");
            let encoded = serde_json::to_vec(&barrier).unwrap();
            w.write_all(&encoded[..encoded.len() / 2]).await.unwrap();
            tokio::task::yield_now().await;
            handler.fast.notify_one();
            assert_eq!(wire::read_frame(&mut r).await.unwrap().unwrap()["result"]["identity"], "1");
            w.write_all(&encoded[encoded.len() / 2..]).await.unwrap();
            w.write_all(b"\n").await.unwrap();
            wire::write_frame(&mut w, &request(json!("after"), "read")).await.unwrap();
            w.shutdown().await.unwrap();
            assert!(events.try_recv().is_err());

            handler.slow.notify_one();
            for id in [json!(1), json!("barrier"), json!("after")] {
                let reply = wire::read_frame(&mut r).await.unwrap().unwrap();
                assert_eq!(reply["id"], id);
                assert_eq!(reply["result"]["identity"], id);
            }
            assert_eq!(events.recv().await.unwrap(), "barrier");
            assert_eq!(events.recv().await.unwrap(), "after");
            assert!(wire::read_frame(&mut r).await.unwrap().is_none());
            serve.await.unwrap().unwrap();
        }).await.unwrap();
    }

    #[tokio::test]
    async fn an_independent_result_is_withheld_when_authority_is_lost() {
        tokio::time::timeout(Duration::from_secs(3), async {
            let (handler, mut events, client, serve) = connection();
            let (r, mut w) = tokio::io::split(client);
            let mut r = tokio::io::BufReader::new(r);
            wire::write_frame(&mut w, &request(json!("owned"), "slow")).await.unwrap();
            assert_eq!(events.recv().await.unwrap(), "owned");
            handler.revoked.store(true, Ordering::Release);
            handler.slow.notify_one();
            let reply = wire::read_frame(&mut r).await.unwrap().unwrap();
            assert_eq!(reply["id"], "owned");
            assert_eq!(reply["error"]["data"]["code"], "channel_authority_refused");
            assert!(reply.get("result").is_none());
            w.shutdown().await.unwrap();
            serve.await.unwrap().unwrap();
        }).await.unwrap();
    }

    #[tokio::test]
    async fn a_fifth_read_waits_for_one_of_the_four_slots() {
        tokio::time::timeout(Duration::from_secs(3), async {
            let (handler, mut events, client, serve) = connection();
            let (r, mut w) = tokio::io::split(client);
            let mut r = tokio::io::BufReader::new(r);
            for id in 0..=READ_SLOTS {
                wire::write_frame(&mut w, &request(json!(id), "slow")).await.unwrap();
            }
            let mut started = BTreeSet::new();
            for _ in 0..READ_SLOTS {
                started.insert(events.recv().await.unwrap().as_u64().unwrap());
            }
            assert_eq!(started, (0..READ_SLOTS as u64).collect());
            assert!(events.try_recv().is_err());
            handler.slow.notify_one();
            let finished = wire::read_frame(&mut r).await.unwrap().unwrap()["id"].as_u64().unwrap();
            assert!(started.contains(&finished));
            assert_eq!(events.recv().await.unwrap(), READ_SLOTS as u64);
            handler.slow.notify_waiters();
            for _ in 0..READ_SLOTS {
                assert!(wire::read_frame(&mut r).await.unwrap().is_some());
            }
            w.shutdown().await.unwrap();
            serve.await.unwrap().unwrap();
        }).await.unwrap();
    }
}
