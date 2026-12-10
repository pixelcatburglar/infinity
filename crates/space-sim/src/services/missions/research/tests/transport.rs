//! Genuine Client request-loop TCP capture, with an independently frozen oracle.
//! Requests pass a loopback relay so retained request bytes, like replies, are
//! read from TCP. No expected consumer value is generated from a service result.
use super::*;
use infinity_core::hash::{hex_bytes, sha256_hex};
use infinity_wire::{framing::{read_frame, write_frame}, macho::{Address, Packet, cmd}};
use std::{io::Read, path::PathBuf, time::Duration};
use tokio::{io::AsyncWriteExt, net::{TcpListener, TcpStream}};
use sha2::Digest;
const WAIT: Duration = Duration::from_secs(30);

pub(super) struct Rig {
    peer: Option<TcpStream>,
    run: Option<crate::client::lifecycle::SessionRun>,
    relay_writer: TcpStream,
    relay_reader: TcpStream,
    agent: Agent,
    scenario: &'static str,
    account: i64,
    sequence: i64,
    records: Vec<Json>,
    directory: Option<PathBuf>,
    digest: String,
    receipt: Json,
    pub datacore_balances: Vec<f64>,
}
impl Rig {
    pub async fn new(c: Client, peer: TcpStream, agent: Agent, scenario: &'static str) -> Self {
        let directory = std::env::var_os("INFINITY_RESEARCH_NATIVE_CAPTURE_DIR").map(PathBuf::from);
        let (digest, receipt) = if directory.is_some() {
            let oracle = std::fs::read(std::env::var_os("INFINITY_RESEARCH_NATIVE_EXPECTATIONS_JSON").expect("independent oracle required")).unwrap();
            let digest = sha256_hex(&oracle);
            assert_eq!(digest, std::env::var("INFINITY_RESEARCH_NATIVE_EXPECTATIONS_SHA256").unwrap());
            let frozen: Json = serde_json::from_slice(&oracle).unwrap();
            assert_eq!(frozen["scenario"], scenario);
            let exact = format!("services::missions::research::tests::{scenario}");
            assert_eq!(frozen["exact"], exact);
            let source: Json = serde_json::from_slice(&std::fs::read(std::env::var_os("INFINITY_RESEARCH_NATIVE_SOURCE_RECEIPT").expect("source receipt required")).unwrap()).unwrap();
            let argv: Vec<_> = std::env::args().collect();
            assert_eq!(source["producer_argv"], json!(argv));
            assert!(argv.iter().any(|v| v == "--exact") && argv.iter().any(|v| v == &exact));
            let path = std::env::current_exe().unwrap();
            assert_eq!(PathBuf::from(source["binary_path"].as_str().unwrap()).canonicalize().unwrap(), path.canonicalize().unwrap());
            let mut file = std::fs::File::open(path).unwrap(); let mut hash = sha2::Sha256::new(); let mut buf = [0; 16384];
            loop { let n = file.read(&mut buf).unwrap(); if n == 0 { break; } hash.update(&buf[..n]); }
            let receipt = json!({"run_id":source["run_id"],"source":source,"argv":argv,"binary":hex_bytes(&hash.finalize())});
            (digest, receipt)
        } else { (String::new(), Json::Null) };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay_writer = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (relay_reader, _) = listener.accept().await.unwrap();
        let account = c.login.user_id;
        let mut rig = Self { peer: None, run: None, relay_writer, relay_reader, agent, scenario, account,
            sequence: 0, records: vec![], directory, digest, receipt, datacore_balances: vec![] };
        rig.reconnect(c, peer).await;
        rig
    }
    pub async fn reconnect(&mut self, mut c: Client, peer: TcpStream) {
        assert!(self.run.is_none());
        c.bound.insert("research-agent".into(), ("agentMgr".into(), Value::Int(self.agent.id)));
        let mut registration = crate::live_sessions::register(self.account, false).unwrap();
        registration.wait_for_predecessor().await;
        self.run = Some(c.run(registration)); self.peer = Some(peer);
    }
    fn push(&mut self, mut row: Json) {
        row["sequence"] = json!(self.records.len() + 1);
        self.records.push(row);
    }
    pub fn state(&mut self, id: &str, facts: Json) {
        self.push(json!({"id":id,"kind":"state","facts":facts}));
    }
    pub async fn action(&mut self, id: &str, action: Option<i64>) -> Result<Value, ()> {
        self.call(id, "DoAction", true, vec![action.map(Value::Int).unwrap_or(Value::None)]).await
    }
    pub async fn call(&mut self, id: &str, method: &str, bound: bool, args: Vec<Value>) -> Result<Value, ()> {
        self.sequence += 1;
        let source = Address::Client { client_id: self.account, call_id: Value::Int(self.sequence), service: None };
        let inner = Value::tuple([if bound { Value::str("research-agent") } else { Value::Int(1) }, Value::str(method), Value::Tuple(args.clone()), Value::Dict(vec![])]);
        let request = Packet::new(cmd::CALL_REQ, source.clone(), Address::Any {service:Some("agentMgr".into()),call_id:Value::None}, Value::Int(self.account),
            vec![Value::tuple([Value::Int(i64::from(bound)), Value::Bytes(marshal::dumps(&inner))])]);
        let raw = marshal::dumps(&request.to_value());
        write_frame(&mut self.relay_writer, &raw).await.unwrap();
        let raw = tokio::time::timeout(WAIT, read_frame(&mut self.relay_reader)).await.unwrap().unwrap().unwrap().payload;
        let actual = Packet::from_value(&marshal::loads(&raw).unwrap()).unwrap();
        let request_bytes = actual.body[0].items().unwrap()[1].as_bytes().unwrap().to_vec();
        write_frame(self.peer.as_mut().unwrap(), &raw).await.unwrap();
        loop {
            let frame = tokio::time::timeout(WAIT, read_frame(self.peer.as_mut().unwrap())).await.expect("research TCP response timeout").unwrap().expect("research TCP closed");
            let packet = Packet::from_value(&marshal::loads(&frame.payload).unwrap()).unwrap();
            if let Address::Broadcast { broadcast_id, .. } = &packet.destination {
                let name = broadcast_id.as_text().unwrap();
                let bytes = packet.body[0].items().unwrap()[1].as_bytes().unwrap();
                let notice = marshal::loads(bytes).unwrap();
                let args = notice.items().unwrap()[1].items().unwrap();
                if name == "OnAgentMissionChange" { assert_eq!(args[1], Value::None); }
                if name == "OnDatacoreBought" {
                    assert_eq!(args.len(), 3); assert_eq!(args[1].as_int(), Some(self.agent.id)); assert!(matches!(args[2], Value::Float(_)));
                    self.datacore_balances.push(args[2].as_float().unwrap());
                }
                self.push(json!({"id":format!("notice-{}",self.records.len()),"kind":"notification","name":name,
                    "evidence":"tcp-notification","packet_hex":hex_bytes(&frame.payload),"marshal_hex":hex_bytes(bytes)}));
                continue;
            }
            if packet.destination != source { continue; }
            let error = packet.command == cmd::ERRORRESPONSE;
            assert!(error || packet.command == cmd::CALL_RSP, "unexpected research response {packet:?}");
            let bytes = if error { packet.body[2].items().unwrap()[0].as_bytes().unwrap() } else { packet.body[0].as_bytes().unwrap() };
            let value = marshal::loads(bytes).unwrap();
            self.push(json!({"id":id,"kind":"rpc","service":"agentMgr","method":method,"args":args.iter().map(|v| v.as_int()).collect::<Vec<_>>(),
                "bound_agent":bound.then_some(self.agent.id),"outcome":if error {"error"} else {"return"},"evidence":"tcp-reply",
                "request_packet_hex":hex_bytes(&raw),"request_marshal_hex":hex_bytes(&request_bytes),
                "packet_hex":hex_bytes(&frame.payload),"marshal_hex":hex_bytes(bytes)}));
            return if error { Err(()) } else { Ok(value) };
        }
    }
    pub async fn close(&mut self) {
        if let Some(mut peer) = self.peer.take() {
            peer.shutdown().await.unwrap();
            tokio::time::timeout(WAIT, async { while read_frame(&mut peer).await.unwrap().is_some() {} }).await.unwrap();
        }
        if let Some(run) = self.run.take() { tokio::time::timeout(WAIT, run).await.unwrap().unwrap(); }
    }
    pub async fn finish(mut self) {
        self.close().await;
        if let Some(directory) = &self.directory {
            let value = json!({"schema":"research-service-capture-v1","scenario":self.scenario,
                "receipt":self.receipt,"expectations_sha256":self.digest,
                "first_action":{"sequence":1,"expectations_sha256":self.digest},"records":self.records});
            let file = std::fs::OpenOptions::new().write(true).create_new(true).open(directory.join(format!("{}.json", self.scenario))).unwrap();
            serde_json::to_writer_pretty(file, &value).unwrap();
        }
    }
}
