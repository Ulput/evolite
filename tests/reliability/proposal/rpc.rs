//! Loopback Core RPC. Reconstruct the object only from the wire request.
//! A submission is acknowledged only after the external journal commits.
use super::*;
use crate::governance::GovernanceService;
use dashcore::OutPoint;
use evolite_api::{Password, ProposalRpcAuth, ProposalSubmitConfig, ProposalSubmitTransport};
use evolite_gov::{GovernanceObject, ObjectKind};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

fn submit(params: &Value) -> Value {
    assert!(params.as_array().unwrap().len() == 6);
    assert!(params[0] == "submit" && params[1] == "0" && params[2] == 1);
    let hex = params[4].as_str().unwrap();
    assert!(hex.is_ascii() && hex.len().is_multiple_of(2));
    let object = GovernanceObject {
        parent_hash: [0; 32],
        revision: 1,
        time: params[3].as_i64().unwrap(),
        collateral_hash: params[5]
            .as_str()
            .unwrap()
            .parse::<Txid>()
            .unwrap()
            .to_byte_array(),
        data: (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect(),
        kind: ObjectKind::Proposal,
        outpoint: OutPoint::null(),
        signature: Vec::new(),
    };
    accept_object(&object.encode().unwrap());
    json!(Txid::from_byte_array(object.hash()).to_string())
}

async fn answer(socket: TcpStream) {
    let mut reader = BufReader::new(socket);
    let mut size = None;
    for _ in 0..64 {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).await.unwrap() > 0);
        if line.trim().is_empty() {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            size = Some(value.trim().parse::<usize>().unwrap());
        }
    }
    let size = size.filter(|n| *n <= 65536).unwrap();
    let mut bytes = vec![0; size];
    reader.read_exact(&mut bytes).await.unwrap();
    let request: Value = serde_json::from_slice(&bytes).unwrap();
    let height = source().unwrap().height;
    let result = match request["method"].as_str().unwrap() {
        "getnetworkinfo" => json!({"version":240005, "protocolversion":70242}),
        "getblockchaininfo" => json!({
            "chain":"test", "blocks":height, "headers":height, "initialblockdownload":false
        }),
        "gobject" => submit(&request["params"]),
        _ => panic!("unexpected RPC call"),
    };
    let body = json!({"result":result,"error":null,"id":request["id"]}).to_string();
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    reader
        .get_mut()
        .write_all(response.as_bytes())
        .await
        .unwrap();
}

pub(super) async fn configure(service: &mut GovernanceService) -> JoinHandle<()> {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    service
        .set_submit_config(ProposalSubmitConfig {
            transport: ProposalSubmitTransport::Rpc,
            rpc_host: Some(listener.local_addr().unwrap().to_string()),
            auth: Some(ProposalRpcAuth::Basic {
                username: Password::new("offline".into()),
                password: Password::new("synthetic".into()),
            }),
            remote_consent: None,
        })
        .unwrap();
    let task = tokio::spawn(async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            answer(socket).await;
        }
    });
    service.check_proposal_rpc().await.unwrap();
    task
}
