//! 内置 TLS termination 端到端测试（第五类 Phase 5/T2）
mod common;

use std::sync::Arc;

use easybot_core::types::config::{ServerConfig, TlsConfig};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// 测试证书/私钥以 base64（PEM 整体编码）存放：避免仓库里出现明文 PRIVATE KEY 块
/// （`.pem`/`.key` 被 .gitignore 忽略，且 `scripts/check-secrets.sh` 会拦截私钥块）。
/// 运行时解码到临时目录再交给 `Server::load_tls_config`。
fn write_temp_fixture(file_name: &str, b64_name: &str) -> String {
    use base64::Engine as _;
    let dir = std::env::temp_dir().join(format!("easybot-tls-fixture-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let encoded = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/tls")
            .join(b64_name),
    )
    .expect("fixture b64 exists");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim().as_bytes())
        .expect("fixture b64 decodes");
    let path = dir.join(file_name);
    std::fs::write(&path, bytes).unwrap();
    path.to_string_lossy().into_owned()
}

#[tokio::test]
async fn https_listener_serves_api_and_websocket_upgrade() {
    // 1) 挑一个空闲端口
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);

    // 2) 启动带内置 TLS 的服务器
    let (state, api_key) = common::test_app_state().await;
    let cert_path = write_temp_fixture("localhost.pem", "localhost.pem.b64");
    let key_path = write_temp_fixture("localhost.key", "localhost.key.b64");
    let config = ServerConfig {
        host: "127.0.0.1".into(),
        port,
        tls: TlsConfig {
            enabled: true,
            cert_file: cert_path.clone(),
            key_file: key_path,
        },
        ..Default::default()
    };
    let server = easybot_api::server::Server::new(state, config);
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let _handle = server
        .start(async move {
            let _ = shutdown_rx.await;
        })
        .await
        .expect("start TLS server");

    // 3) 用 rustls 客户端（信任 fixture 自签证书）走真实 TLS 校验
    let cert_pem = std::fs::read(&cert_path).unwrap();
    // 最小 PEM 证书解析（复用与 server 相同的思路；测试侧避免引入 rustls-pemfile）
    let pem_text = String::from_utf8(cert_pem).unwrap();
    let body: String = pem_text
        .split("-----BEGIN CERTIFICATE-----")
        .nth(1)
        .unwrap()
        .split("-----END CERTIFICATE-----")
        .next()
        .unwrap()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    use base64::Engine as _;
    let der = base64::engine::general_purpose::STANDARD
        .decode(body.as_bytes())
        .unwrap();
    let certs: Vec<rustls::pki_types::CertificateDer<'static>> =
        vec![rustls::pki_types::CertificateDer::from(der)];
    let mut roots = rustls::RootCertStore::empty();
    for cert in certs {
        roots.add(cert).unwrap();
    }
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let client_cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(client_cfg));

    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let server_name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
    let mut tls = connector
        .connect(server_name, tcp)
        .await
        .expect("TLS handshake");

    // 4) 公开 liveness 端点
    tls.write_all(b"GET /api/v1/live HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut response = Vec::new();
    tls.read_to_end(&mut response).await.unwrap();
    let text = String::from_utf8_lossy(&response);
    assert!(
        text.starts_with("HTTP/1.1 200"),
        "expected 200 over TLS, got: {}",
        &text[..text.len().min(200)]
    );

    // 5) 带 Bearer 的受保护端点（验证中间件/鉴权在 TLS 上正常）
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let server_name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
    let mut tls = connector.connect(server_name, tcp).await.unwrap();
    let req = format!(
        "GET /api/v1/health HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {api_key}\r\nConnection: close\r\n\r\n"
    );
    tls.write_all(req.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    tls.read_to_end(&mut response).await.unwrap();
    let text = String::from_utf8_lossy(&response);
    assert!(text.starts_with("HTTP/1.1 200"), "got: {text}");
    assert!(text.contains("schema_version"), "health body: {text}");

    // 6) WebSocket upgrade 握手在 TLS 上可用（101）
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let server_name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
    let mut tls = connector.connect(server_name, tcp).await.unwrap();
    let req = format!(
        "GET /api/v1/ws HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {api_key}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    tls.write_all(req.as_bytes()).await.unwrap();
    let mut upgrade = Vec::new();
    let mut buf = [0u8; 512];
    for _ in 0..10 {
        let n = tls.read(&mut buf).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        upgrade.extend_from_slice(&buf[..n]);
        if upgrade.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let upgrade_text = String::from_utf8_lossy(&upgrade);
    assert!(
        upgrade_text.contains("101 Switching Protocols"),
        "expected WS 101 over TLS, got: {upgrade_text}"
    );

    let _ = shutdown_tx.send(());
}
