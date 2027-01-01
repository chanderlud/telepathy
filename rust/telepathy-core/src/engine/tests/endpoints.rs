use iroh::endpoint::Connection;
use std::net::{Ipv4Addr, SocketAddr};

/// Two endpoints of this machine and both ends of the connection between them.
pub(in crate::engine) async fn iroh_pair()
-> (iroh::Endpoint, iroh::Endpoint, Connection, Connection) {
    let loopback_endpoint = || {
        iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
            .relay_mode(iroh::RelayMode::Disabled)
            .clear_ip_transports()
            .bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .unwrap()
    };
    let server = loopback_endpoint()
        .alpns(vec![crate::engine::ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let client = loopback_endpoint().bind().await.unwrap();
    let (connection, inbound) =
        tokio::join!(client.connect(server.addr(), crate::engine::ALPN), async {
            server.accept().await.unwrap().await
        });
    (client, server, connection.unwrap(), inbound.unwrap())
}
