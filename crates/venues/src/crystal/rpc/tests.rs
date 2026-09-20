use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;

fn mock_rpc(script: Vec<(&'static str, Value)>) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        for (method, reply) in script {
            let deadline = Instant::now() + Duration::from_secs(5);
            let (mut stream, _) = loop {
                match listener.accept() {
                    Ok(connection) => break connection,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => panic!("mock RPC did not receive {method}: {e}"),
                }
            };
            // macOS can inherit nonblocking mode from the listener. Request
            // reads must wait for the client to send its HTTP headers and body.
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let header_end = loop {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
                if request.ends_with(b"\r\n\r\n") {
                    break request.len();
                }
            };
            let headers = String::from_utf8(request.clone()).unwrap();
            let length: usize = headers
                .lines()
                .find_map(|line| {
                    line.to_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse().unwrap())
                })
                .unwrap();
            request.resize(header_end + length, 0);
            stream.read_exact(&mut request[header_end..]).unwrap();
            let value: Value = serde_json::from_slice(&request[header_end..]).unwrap();
            assert_eq!(value["method"], method);
            if method == "eth_sendRawTransaction" {
                let raw = value["params"][0].as_str().unwrap();
                assert!(raw.starts_with("0x02"));
            }
            let body = reply.to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",body.len(),body).unwrap();
        }
    });
    (url, handle)
}

fn client(url: String) -> CrystalRpcTransport {
    // Public test key, used only against the in-process mock RPC server.
    let key = format!("{:064x}", 1);
    CrystalRpcTransport {
        http: reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap(),
        config: CrystalRpcConfig {
            rpc_url: url,
            private_key_hex: String::new(),
            router_address: super::super::DEFAULT_ROUTER.into(),
            confirmations: 2,
            gas_limit_cap: 100_000,
            max_fee_per_gas: 10,
            max_priority_fee_per_gas: 1,
            pending_timeout: Duration::from_secs(60),
        },
        signer: EvmLocalSigner::from_private_key_hex(&key).unwrap(),
        market: super::super::MON_USDC_MARKET.into(),
        next_nonce: 0,
        next_block: 10,
        anchor: None,
        pending: HashMap::new(),
        uncertain_send: None,
    }
}

#[test]
fn ambiguous_broadcast_reserves_nonce_and_does_not_report_rejection() {
    let (url, server) = mock_rpc(vec![
        ("eth_getTransactionCount", json!({"result":"0x0"})),
        ("eth_estimateGas", json!({"result":"0x5208"})),
        (
            "eth_sendRawTransaction",
            json!({"error":{"code":-32000,"message":"upstream timeout"}}),
        ),
    ]);
    let mut client = client(url);
    let hash = client.send(vec![1, 2, 3, 4]).unwrap();
    assert_eq!(hash.len(), 66);
    assert_eq!(client.next_nonce, 1);
    assert!(client.pending.contains_key(&hash));
    assert_eq!(client.uncertain_send, Some(hash));
    assert!(client.send(vec![1, 2, 3, 4]).is_err());
    server.join().unwrap();
}

#[test]
fn preflight_revert_never_broadcasts_or_reserves_nonce() {
    let (url, server) = mock_rpc(vec![
        ("eth_getTransactionCount", json!({"result":"0x0"})),
        (
            "eth_estimateGas",
            json!({"error":{"code":3,"message":"execution reverted"}}),
        ),
    ]);
    let mut client = client(url);
    assert!(client.send(vec![1]).is_err());
    assert_eq!(client.next_nonce, 0);
    assert!(client.pending.is_empty());
    server.join().unwrap();
}

#[test]
fn changed_account_nonce_stops_before_preflight() {
    let (url, server) = mock_rpc(vec![("eth_getTransactionCount", json!({"result":"0x1"}))]);
    let mut client = client(url);
    assert!(client.send(vec![1]).is_err());
    assert!(client.pending.is_empty());
    server.join().unwrap();
}

#[test]
fn poll_failure_does_not_advance_the_block_cursor() {
    let hash_a = format!("0x{:064x}", 10);
    let hash_b = format!("0x{:064x}", 11);
    let (url, server) = mock_rpc(vec![
        ("eth_blockNumber", json!({"result":"0xd"})),
        (
            "eth_getBlockByNumber",
            json!({"result":{"hash":hash_a,"timestamp":"0x64"}}),
        ),
        ("eth_getLogs", json!({"result":[]})),
        (
            "eth_getBlockByNumber",
            json!({"result":{"hash":hash_b,"parentHash":hash_a,"timestamp":"0x65"}}),
        ),
        (
            "eth_getLogs",
            json!({"error":{"code":-32000,"message":"temporary failure"}}),
        ),
    ]);
    let mut client = client(url);
    let error = client.poll().unwrap_err();
    assert!(error.to_string().contains("temporary failure"), "{error}");
    assert_eq!(client.next_block, 10);
    assert!(client.anchor.is_none());
    server.join().unwrap();
}

#[test]
fn confirmed_revert_is_returned_and_pending_hash_is_removed() {
    let hash = format!("0x{:064x}", 10);
    let tx = format!("0x{:064x}", 999);
    let (url, server) = mock_rpc(vec![
        ("eth_blockNumber", json!({"result":"0xc"})),
        (
            "eth_getTransactionReceipt",
            json!({"result":{"blockNumber":"0xa","blockHash":hash,
            "transactionIndex":"0x0","transactionHash":tx,"status":"0x0","logs":[]}}),
        ),
        (
            "eth_getBlockByNumber",
            json!({"result":{"hash":hash,"timestamp":"0x64"}}),
        ),
        ("eth_getLogs", json!({"result":[]})),
    ]);
    let mut client = client(url);
    client.pending.insert(
        tx.clone(),
        Pending {
            submitted: Instant::now(),
        },
    );
    client.uncertain_send = Some(tx.clone());
    let receipts = client.poll().unwrap();
    assert_eq!(receipts.len(), 1);
    assert!(!receipts[0].success);
    assert_eq!(receipts[0].transaction_hash, tx);
    assert_eq!(client.next_block, 11);
    assert!(client.pending.is_empty());
    assert!(client.uncertain_send.is_none());
    server.join().unwrap();
}

#[test]
fn confirmed_reorg_stops_before_loading_new_events() {
    let (url, server) = mock_rpc(vec![(
        "eth_getBlockByNumber",
        json!({"result":{"hash":"0xchanged"}}),
    )]);
    let mut client = client(url);
    client.anchor = Some((9, "0xoriginal".into()));
    assert!(client.poll().is_err());
    assert_eq!(client.next_block, 10);
    server.join().unwrap();
}
